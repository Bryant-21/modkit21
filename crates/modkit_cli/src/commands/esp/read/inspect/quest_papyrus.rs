//! `creation_lib.inspection.quest_papyrus.QuestPapyrusAudit`: the Papyrus dependency closure of a
//! quest, VMAD/PSC coverage, stage producers and source/output freshness.

use super::papyrus_sources::{PapyrusSources, array_of, audit_binding, cf, evaluate, sha256_hex, str_of, truthy, walked};
use super::{Graph, Resolver, esp_error, form_key, inspect_record, references, vmad_bindings};
use crate::error::CliError;
use esp_authoring_core::plugin_runtime as rt;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;

fn is_int(value: &Value) -> bool {
    value.is_i64() || value.is_u64()
}

/// `json.dumps(value, sort_keys=True)`-equivalent identity for de-duplication.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, String> = map.iter().map(|(k, v)| (k, canonical(v))).collect();
            format!("{{{}}}", sorted.iter().map(|(k, v)| format!("{k:?}:{v}")).collect::<Vec<_>>().join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

fn has_any(field: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|k| field.get(*k).is_some())
}

/// `quest_stages`: the stage/item inventory of a QUST with each fragment callback attached.
fn quest_stages(record: &Value, bindings: &[&Value]) -> (Vec<Value>, Vec<Value>) {
    let mut stages: Vec<Value> = vec![];
    let (mut current, mut item): (Option<usize>, Option<usize>) = (None, None);
    for field in array_of(record, "fields") {
        let indx = field.get("INDX").filter(|i| i.is_object() && i.get("StageIndex").is_some());
        if let Some(indx) = indx {
            stages.push(json!({"stage": indx["StageIndex"], "flags": indx.get("Flags").cloned().unwrap_or(json!([])), "items": []}));
            current = Some(stages.len() - 1);
            item = None;
        } else if let (Some(flags), Some(at)) = (field.get("StageFlags"), current) {
            let items = stages[at]["items"].as_array_mut().expect("items");
            items.push(json!({"index": items.len(), "flags": flags, "fields": [], "callbacks": []}));
            item = Some(items.len() - 1);
        } else if has_any(field, &["QOBJ", "Objective", "AliasID", "ALST", "ALLS", "ANAM"]) {
            current = None;
            item = None;
        } else if let (Some(at), Some(slot)) = (current, item) {
            if has_any(field, &["Note", "SCFC", "CTDA", "Conditions"]) {
                stages[at]["items"][slot]["fields"].as_array_mut().expect("fields").push(field.clone());
            }
        }
    }
    let mut unmatched = vec![];
    for binding in bindings {
        let Some(fragment) = binding.get("fragment") else { continue };
        let Some(stage) = fragment.get("Quest Stage") else { continue };
        let index = fragment.get("Quest Stage Index").cloned().unwrap_or(json!(0));
        let callback = json!({"script": binding["script"], "name": fragment.get("FragmentName").cloned().unwrap_or(Value::Null),
            "status": binding.get("callback_status").cloned().unwrap_or(Value::Null),
            "bodies": binding.get("callbacks").cloned().unwrap_or(json!([]))});
        let matches: Vec<usize> = (0..stages.len()).filter(|&i| &stages[i]["stage"] == stage).collect();
        let slot = index.as_i64().filter(|_| is_int(&index));
        match (matches.as_slice(), slot) {
            ([only], Some(i)) if i >= 0 && (i as usize) < stages[*only]["items"].as_array().map_or(0, Vec::len) => {
                stages[*only]["items"][i as usize]["callbacks"].as_array_mut().expect("callbacks").push(callback);
            }
            _ => {
                let mut row = Map::new();
                row.insert("stage".into(), stage.clone());
                row.insert("item".into(), index);
                row.extend(callback.as_object().cloned().unwrap_or_default());
                unmatched.push(Value::Object(row));
            }
        }
    }
    (stages, unmatched)
}

struct Run {
    records: Vec<Value>,
    bindings: Vec<Value>,
    edges: Vec<Value>,
    issues: Vec<Value>,
    pending: VecDeque<String>,
    scripts_pending: VecDeque<(String, String, String)>,
    seen: HashSet<String>,
    script_seen: HashSet<String>,
    script_reports: Vec<Value>,
    owners: HashMap<String, String>,
    producers: Vec<Value>,
    stage_records: Vec<(String, Value)>,
    queued: HashSet<String>,
}

impl Run {
    fn enqueue(&mut self, key: &str, origin: &str, kind: &str, field: Option<Value>) {
        let mut edge = json!({"from": origin, "to": key, "kind": kind});
        if let Some(field) = field {
            edge["field"] = field;
        }
        self.edges.push(edge);
        if self.queued.insert(key.to_lowercase()) {
            self.pending.push_back(key.to_string());
        }
    }
}

pub(super) struct QuestPapyrusAudit<'a> {
    graph: &'a mut Graph,
    sources: &'a PapyrusSources,
    resolver: &'a Resolver,
    max_records: usize,
    max_scripts: usize,
    reverse: HashMap<String, Vec<String>>,
    reverse_indexes: Option<Vec<rt::ReverseRefIndex>>,
    vmad_reverse: Option<HashMap<String, BTreeSet<String>>>,
    index_issues: Vec<Value>,
}

/// Referenced FormKeys of one record version, each once, in subrecord order.
fn referenced_form_keys(graph: &Graph, at: usize, form_id: u32, subrecord: Option<&str>) -> Result<Vec<String>, CliError> {
    let mut seen = HashSet::new();
    let mut keys: Vec<String> = vec![];
    for (signature, key) in rt::plugin_handle_record_references_native(graph.plugins[at].handle(), form_id).map_err(esp_error)? {
        if subrecord.is_none_or(|wanted| wanted == signature) && seen.insert(key.clone()) {
            keys.push(key);
        }
    }
    Ok(keys)
}

impl<'a> QuestPapyrusAudit<'a> {
    pub fn new(graph: &'a mut Graph, sources: &'a PapyrusSources, resolver: &'a Resolver, max_records: usize, max_scripts: usize) -> Self {
        QuestPapyrusAudit {
            graph,
            sources,
            resolver,
            max_records,
            max_scripts,
            reverse: HashMap::new(),
            reverse_indexes: None,
            vmad_reverse: None,
            index_issues: vec![],
        }
    }

    fn vmad_reverse(&mut self) -> Result<&HashMap<String, BTreeSet<String>>, CliError> {
        if self.vmad_reverse.is_none() {
            let mut reverse: HashMap<String, BTreeSet<String>> = HashMap::new();
            for at in 0..self.graph.plugins.len() {
                let handle = self.graph.plugins[at].handle();
                let candidates = rt::plugin_handle_record_form_ids_with_subrecords_native(handle, vec!["VMAD".to_string()]).map_err(esp_error)?;
                for form_id in candidates {
                    let key = form_key(&self.graph.plugins[at], form_id)?;
                    if self.graph.resolve(&key)?.last().is_none_or(|(winner, _)| *winner != at) {
                        continue;
                    }
                    // Uncached: holding every scripted record's JSON is most of a large plugin's peak.
                    let outcome = inspect_record(&self.graph.plugins[at], form_id).map(|i| i.map(|i| i["record"].clone()).unwrap_or(json!({})));
                    match outcome {
                        Ok(record) => {
                            let (attached, errors) = vmad_bindings(&record);
                            for error in errors {
                                self.index_issues.push(json!({"code": "REVERSE_VMAD_INCOMPLETE", "record": key, "message": error}));
                            }
                            for binding in &attached {
                                let mut found = vec![];
                                references(binding, "", &mut found);
                                for (_, target) in found {
                                    reverse.entry(target.to_lowercase()).or_default().insert(key.clone());
                                }
                            }
                        }
                        Err(error) => {
                            self.index_issues.push(json!({"code": "REVERSE_VMAD_INCOMPLETE", "record": key, "message": error.message}));
                        }
                    }
                }
            }
            self.vmad_reverse = Some(reverse);
        }
        Ok(self.vmad_reverse.as_ref().expect("reverse"))
    }

    fn reverse(&mut self, key: &str) -> Result<Vec<String>, CliError> {
        let lower = key.to_lowercase();
        if let Some(found) = self.reverse.get(&lower) {
            return Ok(found.clone());
        }
        let vmad = self.vmad_reverse()?.get(&lower).cloned().unwrap_or_default();
        let mut candidates: BTreeSet<String> = vmad.clone();
        if self.reverse_indexes.is_none() {
            let indexes = self.graph.plugins.iter().map(|plugin| rt::plugin_handle_reverse_ref_index_native(plugin.handle()));
            self.reverse_indexes = Some(indexes.collect::<Result<_, _>>().map_err(esp_error)?);
        }
        for index in self.reverse_indexes.as_ref().expect("reverse indexes") {
            candidates.extend(index.referencing_form_keys(key));
        }
        let mut found = vec![];
        for candidate in candidates {
            let versions = self.graph.resolve(&candidate)?;
            let Some((winner, row)) = versions.last() else { continue };
            let referenced = referenced_form_keys(self.graph, *winner, row.form_id, None)?;
            if vmad.contains(&candidate) || referenced.iter().any(|r| r.to_lowercase() == lower) {
                found.push(candidate);
            }
        }
        self.reverse.insert(lower, found.clone());
        Ok(found)
    }

    /// INFOs of every version of the DIAL `key` across the load order.
    fn topic_children(&mut self, key: &str) -> Result<BTreeSet<String>, CliError> {
        let mut children = BTreeSet::new();
        for (at, row) in self.graph.resolve(key)? {
            if row.signature != "DIAL" {
                continue;
            }
            let plugin = &self.graph.plugins[at];
            for info in rt::plugin_handle_topic_info_form_ids_native(plugin.handle(), row.form_id).map_err(esp_error)? {
                children.insert(form_key(plugin, info)?);
            }
        }
        Ok(children)
    }

    fn output_status(&self, source: &Value) -> Value {
        let asset = self.resolver.resolve(&format!("scripts/{}.pex", str_of(source, "script").replace(':', "/")));
        let available = asset["status"] == "available";
        let mut result = json!({"resolution": asset, "status": if available { "unverified" } else { "missing" }});
        if available {
            match self.resolver.read(&asset) {
                Ok(data) => {
                    result["sha256"] = json!(sha256_hex(&data));
                    if asset["winner"]["kind"] == "loose" {
                        let path = asset["winner"]["path"].as_str().unwrap_or_default();
                        match std::fs::metadata(Path::new(path)).and_then(|m| m.modified()) {
                            Ok(modified) => {
                                let ns = modified.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
                                result["mtime_ns"] = json!(ns);
                                if source.get("mtime_ns").and_then(Value::as_u64).unwrap_or(0) > ns {
                                    result["status"] = json!("older_than_source");
                                }
                            }
                            Err(error) => {
                                result["status"] = json!("unreadable");
                                result["error"] = json!(error.to_string());
                            }
                        }
                    }
                }
                Err(error) => {
                    result["status"] = json!("unreadable");
                    result["error"] = json!(error);
                }
            }
        }
        result
    }

    fn process_record(&mut self, run: &mut Run, key: &str) -> Result<(), CliError> {
        let versions = self.graph.resolve(key)?;
        let Some((at, row)) = versions.last() else {
            run.issues.push(json!({"code": "UNRESOLVED_RECORD", "record": key}));
            return Ok(());
        };
        let (at, signature, form_id) = (*at, row.signature.clone(), row.form_id);
        // Uncached and moved out: each record is processed once, and a worldspace's JSON is GBs.
        let mut inspected = inspect_record(&self.graph.plugins[at], form_id)?
            .ok_or_else(|| CliError::failed("Native record inspection returned no record"))?;
        let record = inspected["record"].take();
        let native_refs = referenced_form_keys(self.graph, at, form_id, None)?;
        let mut decoded = vec![];
        references(&record, "", &mut decoded);
        let mut fields_by_target: HashMap<String, Vec<String>> = HashMap::new();
        for (field, target) in &decoded {
            fields_by_target.entry(target.to_lowercase()).or_default().push(field.clone());
        }
        let targets: BTreeSet<String> = native_refs.into_iter().chain(decoded.into_iter().map(|(_, t)| t)).collect();
        for target in targets {
            let fields = fields_by_target.get(&target.to_lowercase()).cloned().unwrap_or_else(|| vec!["native_reference".to_string()]);
            run.enqueue(&target, key, "record_reference", Some(json!(fields)));
        }
        let lower = key.to_lowercase();
        if signature == "QUST" {
            run.owners.insert(lower.clone(), key.to_string());
            for dependent in self.reverse(key)? {
                run.enqueue(&dependent, key, "quest_referenced_by", None);
            }
        } else if ["DIAL", "SCEN", "PACK"].contains(&signature.as_str()) {
            let sub = if signature == "SCEN" { "PNAM" } else { "QNAM" };
            let owners = referenced_form_keys(self.graph, at, form_id, Some(sub))?;
            if let [only] = owners.as_slice() {
                run.owners.insert(lower.clone(), only.clone());
            }
        }
        if signature == "DIAL" {
            let children: Vec<String> = self.topic_children(key)?.into_iter().collect();
            let expected = array_of(&record, "fields").iter().find_map(|f| f.get("InfoCount"));
            if let Some(expected) = expected.filter(|e| e.as_u64() != Some(children.len() as u64)) {
                run.issues.push(json!({"code": "DIALOGUE_COUNT_MISMATCH", "record": key, "expected": expected, "found": children.len()}));
            }
            for child in children {
                if let Some(owner) = run.owners.get(&lower).cloned() {
                    run.owners.insert(child.to_lowercase(), owner);
                }
                run.enqueue(&child, key, "topic_child", None);
            }
        }
        let fields = array_of(&record, "fields");
        let has_vmad = fields.iter().any(|f| f.as_object().is_some_and(|o| o.keys().any(|k| k == "VMAD" || k == "VirtualMachineAdapter")));
        let (attached, vmad_issues) = if has_vmad { vmad_bindings(&record) } else { (vec![], vec![]) };
        run.issues.extend(vmad_issues.iter().map(|m| json!({"code": "INCOMPLETE_VMAD", "record": key, "message": m})));
        run.records.push(json!({"form_key": key, "signature": signature, "editor_id": row.editor_id,
            "winner": self.graph.plugins[at].name(),
            "overrides": versions.iter().map(|(i, _)| self.graph.plugins[*i].name().to_string()).collect::<Vec<_>>(),
            "bindings": attached.len()}));
        for binding in &attached {
            let mut binding = binding.clone();
            if binding.get("fragment").is_some() {
                let containers: Vec<&Value> = attached
                    .iter()
                    .filter(|b| {
                        b.get("fragment").is_none() && cf(str_of(b, "script")) == cf(str_of(&binding, "script")) && b.get("alias") == binding.get("alias")
                    })
                    .collect();
                if let [only] = containers.as_slice() {
                    binding["properties"] = only["properties"].clone();
                }
            }
            let mut row = Map::new();
            row.insert("record".into(), json!(key));
            row.insert("signature".into(), json!(signature));
            row.extend(binding.as_object().cloned().unwrap_or_default());
            run.scripts_pending.push_back((str_of(&binding, "script").to_string(), key.to_string(), "attachment".to_string()));
            run.bindings.push(Value::Object(row));
        }
        if signature == "QUST" {
            run.stage_records.push((key.to_string(), record.clone()));
            for field in fields {
                if let Some(indx) = field.get("INDX") {
                    if !indx.is_object() || indx.get("StageIndex").is_none() {
                        run.issues.push(json!({"code": "UNDECODED_STAGE", "record": key, "value": indx}));
                    }
                }
            }
        }
        for (index, field) in fields.iter().enumerate() {
            for label in ["SCQS", "TIQS", "Set Parent Quest Stage", "SetParentQuestStage"] {
                let Some(value) = field.get(label) else { continue };
                let entries: Vec<(String, &Value)> = match value {
                    Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
                    other => vec![("stage".to_string(), other)],
                };
                for (trigger, stage) in entries {
                    // INFO's TIQS stores the unset stage (-1) as an unsigned short.
                    if stage.as_i64().is_some_and(|s| s <= 0 || (signature == "INFO" && s == i64::from(u16::MAX))) {
                        continue;
                    }
                    let resolved = is_int(stage) && run.owners.contains_key(&lower);
                    run.producers.push(json!({"kind": "record", "record": key, "field": format!("fields.{index}.{label}.{trigger}"),
                        "value": stage, "target": run.owners.get(&lower), "stage": if is_int(stage) { stage.clone() } else { Value::Null },
                        "status": if resolved { "resolved" } else { "unresolved" }}));
                }
            }
        }
        Ok(())
    }

    pub fn audit(&mut self, root_key: &str) -> Result<Value, CliError> {
        let versions = self.graph.resolve(root_key)?;
        let Some((root_at, root)) = versions.last().filter(|(_, r)| r.signature == "QUST") else {
            return Err(CliError::failed(format!("Quest not found: {root_key}")));
        };
        let root_editor_id = root.editor_id.clone();
        let _ = root_at;
        let mut run = Run {
            records: vec![],
            bindings: vec![],
            edges: vec![],
            issues: self.graph.issues.clone(),
            pending: VecDeque::from([root_key.to_string()]),
            scripts_pending: VecDeque::new(),
            seen: HashSet::new(),
            script_seen: HashSet::new(),
            script_reports: vec![],
            owners: HashMap::new(),
            producers: vec![],
            stage_records: vec![],
            queued: HashSet::from([root_key.to_lowercase()]),
        };
        while !run.pending.is_empty() || !run.scripts_pending.is_empty() {
            while !run.pending.is_empty() && (self.max_records == 0 || run.seen.len() < self.max_records) {
                let key = run.pending.pop_front().expect("pending");
                if !run.seen.insert(key.to_lowercase()) {
                    continue;
                }
                if let Err(error) = self.process_record(&mut run, &key) {
                    run.issues.push(json!({"code": "RECORD_INSPECTION_FAILED", "record": key, "message": error.message}));
                }
            }
            while let Some((name, origin, kind)) = run.scripts_pending.pop_front() {
                if run.script_seen.contains(&name.to_lowercase()) {
                    run.edges.push(json!({"from": origin, "to": name, "kind": kind}));
                    continue;
                }
                if self.max_scripts != 0 && run.script_seen.len() >= self.max_scripts {
                    run.scripts_pending.push_front((name, origin, kind));
                    break;
                }
                run.edges.push(json!({"from": origin, "to": name, "kind": kind}));
                run.script_seen.insert(name.to_lowercase());
                let source = self.sources.get(&name);
                let mut report: Map<String, Value> =
                    source.as_object().into_iter().flatten().filter(|(k, _)| !k.starts_with('_')).map(|(k, v)| (k.clone(), v.clone())).collect();
                report.insert("output".into(), self.output_status(&source));
                run.script_reports.push(Value::Object(report));
                for dependency in array_of(&source, "dependencies") {
                    run.scripts_pending.push_back((str_of(dependency, "script").to_string(), name.clone(), str_of(dependency, "kind").to_string()));
                }
                for node in walked(&source["_ast"]) {
                    if str_of(node, "node") == "DotCallExpr" && cf(str_of(node, "method")) == "getformfromfile" {
                        let target = evaluate(node, &HashMap::new(), &Value::Null, &Value::Null);
                        match target.as_str().filter(|t| !t.is_empty()) {
                            Some(target) => run.enqueue(target, &name, "source_form_literal", None),
                            None => run.issues.push(json!({"code": "DYNAMIC_FORM_REFERENCE", "script": name, "line": node["pos"]["line"]})),
                        }
                    }
                }
            }
            let records_limited = !run.pending.is_empty() && self.max_records != 0 && run.seen.len() >= self.max_records;
            let scripts_limited = !run.scripts_pending.is_empty() && self.max_scripts != 0 && run.script_seen.len() >= self.max_scripts;
            if records_limited || scripts_limited {
                break;
            }
        }

        let mut audited_bindings: Vec<Value> = vec![];
        let mut stage_producers: Vec<Value> = vec![];
        for binding in &run.bindings {
            if !self.sources.cached_lineage(str_of(binding, "script"), &run.script_seen) {
                let mut row = binding.as_object().cloned().unwrap_or_default();
                row.insert("callback_status".into(), json!("incomplete_source"));
                row.insert("inheritance_issue".into(), json!("script_limit"));
                row.insert("property_coverage".into(), json!([]));
                row.insert("callbacks".into(), json!([]));
                audited_bindings.push(Value::Object(row));
                continue;
            }
            let owner = run.owners.get(&str_of(binding, "record").to_lowercase()).map_or(Value::Null, |o| json!(o));
            let mut audited = audit_binding(binding, self.sources, &binding["record"], &owner, &binding["signature"]);
            if let Some(Value::Array(found)) = audited.as_object_mut().and_then(|m| m.shift_remove("stage_producers")) {
                for producer in found {
                    let mut row = Map::new();
                    row.insert("record".into(), binding["record"].clone());
                    row.insert("binding_path".into(), binding["path"].clone());
                    row.extend(producer.as_object().cloned().unwrap_or_default());
                    stage_producers.push(Value::Object(row));
                }
            }
            audited_bindings.push(audited);
        }
        let mut producers = std::mem::take(&mut run.producers);
        producers.extend(stage_producers);
        let site = |p: &Value| format!("{}\0{}\0{}\0{}", cf(str_of(p, "script")), cf(str_of(p, "state")), p["line"], p["column"]);
        let mut represented: HashSet<String> = producers.iter().filter(|p| p["kind"] == "papyrus").map(site).collect();
        for report in &run.script_reports {
            if !self.sources.cached_lineage(str_of(report, "script"), &run.script_seen) {
                continue;
            }
            let dependency = audit_binding(
                &json!({"script": report["script"], "scope": "dependency"}),
                self.sources,
                &Value::Null,
                &Value::Null,
                &Value::Null,
            );
            for producer in array_of(&dependency, "stage_producers") {
                if represented.insert(site(producer)) {
                    let mut row = Map::new();
                    row.insert("record".into(), Value::Null);
                    row.insert("binding_path".into(), Value::Null);
                    row.extend(producer.as_object().cloned().unwrap_or_default());
                    producers.push(Value::Object(row));
                }
            }
        }
        for producer in producers.iter_mut() {
            if producer["kind"] == "record" {
                let owner = run.owners.get(&str_of(producer, "record").to_lowercase()).cloned();
                producer["target"] = owner.as_ref().map_or(Value::Null, |o| json!(o));
                if owner.is_some() && is_int(&producer["stage"]) {
                    producer["status"] = json!("resolved");
                }
            }
            if producer["status"] != "unresolved" {
                let target = producer["target"].as_str().unwrap_or_default().to_string();
                let versions = self.graph.resolve(&target)?;
                if versions.last().is_none_or(|(_, r)| r.signature != "QUST") {
                    producer["status"] = json!("unresolved");
                    producer["reason"] = json!("Stage target does not resolve to a quest");
                }
            }
        }
        let mut seen_producers = HashSet::new();
        producers.retain(|p| seen_producers.insert(canonical(p)));

        let mut stages: Vec<Value> = vec![];
        for (key, record) in &run.stage_records {
            let mine: Vec<&Value> = audited_bindings.iter().filter(|b| str_of(b, "record") == key).collect();
            let (inventory, unmatched) = quest_stages(record, &mine);
            stages.push(json!({"quest": key, "stages": inventory}));
            for entry in unmatched {
                let mut row = Map::new();
                row.insert("code".into(), json!("UNMATCHED_STAGE_CALLBACK"));
                row.insert("record".into(), json!(key));
                row.extend(entry.as_object().cloned().unwrap_or_default());
                run.issues.push(Value::Object(row));
            }
        }
        let stage_indices: HashMap<String, Vec<Value>> = stages
            .iter()
            .map(|q| (str_of(q, "quest").to_lowercase(), array_of(q, "stages").iter().map(|s| s["stage"].clone()).collect()))
            .collect();
        for producer in producers.iter_mut() {
            let target = producer.get("target").and_then(Value::as_str).unwrap_or_default().to_lowercase();
            let declared = match (stage_indices.get(&target), &producer["stage"]) {
                (Some(indices), stage) if !stage.is_null() => json!(indices.contains(stage)),
                _ => Value::Null,
            };
            producer["target_stage_declared"] = declared.clone();
            if declared == json!(false) {
                producer["status"] = json!("missing_stage");
            }
        }
        for quest in stages.iter_mut() {
            let quest_key = str_of(quest, "quest").to_lowercase();
            for stage in quest["stages"].as_array_mut().expect("stages") {
                let number = stage["stage"].clone();
                stage["producers"] = Value::Array(
                    producers
                        .iter()
                        .filter(|p| {
                            p.get("target").and_then(Value::as_str).is_some_and(|t| !t.is_empty() && t.to_lowercase() == quest_key)
                                && p.get("stage") == Some(&number)
                        })
                        .cloned()
                        .collect(),
                );
            }
        }
        if !run.pending.is_empty() {
            run.issues.push(json!({"code": "RECORD_LIMIT", "pending": run.pending.len()}));
        }
        run.scripts_pending.retain(|p| !run.script_seen.contains(&p.0.to_lowercase()));
        if !run.scripts_pending.is_empty() {
            run.issues.push(json!({"code": "SCRIPT_LIMIT", "pending": run.scripts_pending.len()}));
        }
        run.issues.extend(self.index_issues.clone());

        let completeness = json!({
            "records": run.pending.is_empty() && run.issues.is_empty(),
            "sources": run.scripts_pending.is_empty() && run.script_reports.iter().all(|s| s["status"] == "parsed"),
            "callbacks": audited_bindings.iter().all(|b| {
                b.get("callback_status").is_none_or(|s| s == "covered") && !truthy(&b["inheritance_issue"])
            }),
            "properties": audited_bindings.iter().all(|b| array_of(b, "property_coverage").iter().all(|p| p["status"] != "undeclared")),
            "stage_targets": producers.iter().all(|p| p["status"] != "unresolved" && p["status"] != "missing_stage"),
        });
        let complete = completeness.as_object().expect("completeness").values().all(|v| v == &json!(true));
        let counter = |values: Vec<String>| -> Value {
            let mut counts = Map::new();
            for value in values {
                let next = counts.get(&value).and_then(Value::as_u64).unwrap_or(0) + 1;
                counts.insert(value, json!(next));
            }
            Value::Object(counts)
        };
        let stage_entries: usize = stages.iter().map(|s| array_of(s, "stages").len()).sum();
        Ok(json!({
            "quest": {"form_key": root_key, "editor_id": root_editor_id},
            "complete": complete, "completeness": completeness,
            "counts": {"records": run.records.len(), "scripts": run.script_reports.len(), "bindings": run.bindings.len(),
                "stage_entries": stage_entries, "stage_producers": producers.len()},
            "records": run.records, "edges": run.edges, "scripts": run.script_reports, "bindings": audited_bindings,
            "quests": stages, "stage_producers": producers, "issues": run.issues,
            "freshness": {
                "pex": counter(run.script_reports.iter().map(|s| str_of(&s["output"], "status").to_string()).collect()),
                "generated_source": counter(run.script_reports.iter().map(|s| s.get("generated_source").map_or("not_requested", |g| str_of(g, "status")).to_string()).collect()),
                "bytecode_matches_source": "unverified",
            },
            "limits": {"max_records": self.max_records, "max_scripts": self.max_scripts,
                "pending_records": run.pending, "pending_scripts": run.scripts_pending.iter().map(|p| p.0.clone()).collect::<Vec<_>>()},
        }))
    }
}

pub(super) fn truthy_value(value: &Value) -> bool {
    super::papyrus_sources::truthy(value)
}

#[test]
fn dialogue_stages_follow_the_owning_topic_and_skip_unset_slots() {
    use crate::commands::{GroupArgs, esp};
    use crate::output::Ctx;
    use esp_authoring_core::plugin_api::Plugin;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("Dialogue.esp");
    let mut plugin = Plugin::new("Dialogue.esp", "fo4").unwrap();
    let record = |signature: &str, form_id, subs: Vec<(&str, Vec<u8>)>| rt::ParsedRecord {
        signature: signature.into(), form_id, flags: 0, version_control: 0, form_version: Some(131), version2: None,
        subrecords: subs.into_iter().map(|(sig, data)| rt::ParsedSubrecord {
            signature: sig.into(), data: data.into(), semantic_type: None,
        }).collect(),
        raw_payload: None, parse_error: None,
    };
    {
        let mut store = rt::plugin_handle_store_ref().lock().unwrap();
        let slot = store.get_mut(&plugin.handle()).unwrap();
        let stages = [410u32, 430].map(|stage| ("INDX", stage.to_le_bytes().to_vec()));
        rt::insert_parsed_record_in_slot(slot, record("QUST", 0x800, stages.to_vec()));
        let topic = record("DIAL", 0x801, vec![("QNAM", 0x800u32.to_le_bytes().to_vec())]);
        assert!(rt::insert_quest_child_record_in_slot(slot, 0x800, topic).unwrap());
        for (id, begin, end) in [(0x802, 410u16, 430u16), (0x803, u16::MAX, 410), (0x804, 0, u16::MAX)] {
            let info = record("INFO", id, vec![("TIQS", [begin.to_le_bytes(), end.to_le_bytes()].concat())]);
            assert!(rt::insert_topic_child_record_in_slot(slot, 0x801, info).unwrap());
        }
    }
    plugin.save(Some(&path)).unwrap();
    let output = root.path().join("audit.json");
    let mut ctx = Ctx { game: "fo4".into(), game_explicit: true, fmt: "json".into(), db_dir: root.path().into(), report: Default::default() };
    ctx.report.output = Some(output.display().to_string());
    let args = vec!["quest-papyrus".into(), path.display().to_string(), "000800".into(), "--source-root".into(), root.path().display().to_string()];
    esp::run(&GroupArgs { args }, &ctx).unwrap();
    let result: Value = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    let report = &result["data"][0];
    assert_eq!(report["counts"]["records"], 5);
    let producers = array_of(report, "stage_producers");
    assert_eq!(producers.len(), 3, "{report}");
    assert!(producers.iter().all(|p| p["target"] == "Dialogue.esp:000800" && p["status"] == "resolved" && p["target_stage_declared"] == true));
    assert!(producers.iter().any(|p| p["record"] == "Dialogue.esp:000802" && p["stage"] == 410 && str_of(p, "field").ends_with(".OnBegin")));
    assert!(producers.iter().any(|p| p["record"] == "Dialogue.esp:000802" && p["stage"] == 430 && str_of(p, "field").ends_with(".OnEnd")));
    assert!(producers.iter().any(|p| p["record"] == "Dialogue.esp:000803" && p["stage"] == 410 && str_of(p, "field").ends_with(".OnEnd")));
}
