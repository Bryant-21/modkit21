//! `creation_lib.inspection.quest_status.QuestStatusAudit`: batch quest triage of start wiring and
//! empty or missing Papyrus bodies, without following the full record closure.

use super::papyrus_sources::{PapyrusSources, array_of, cf, str_of, truthy};
use super::{Row, catalog, esp_error, form_key, inspect_record, references, resolve_path, vmad_bindings};
use crate::error::CliError;
use esp_authoring_core::plugin_api::Plugin;
use esp_authoring_core::plugin_runtime as rt;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const LINKED_SIGNATURES: [&str; 5] = ["TERM", "SCEN", "INFO", "PACK", "PERK"];

fn owner_subrecord(signature: &str) -> Option<&'static str> {
    Some(match signature {
        "SCEN" => "PNAM",
        "PACK" => "QNAM",
        "DIAL" => "QNAM",
        "SMQN" => "NNAM",
        _ => return None,
    })
}

fn english(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(_) => {
            let values = array_of(value, "Values");
            let target = value.get("TargetLanguage").and_then(Value::as_str).unwrap_or("English");
            let hit = values.iter().find(|v| v.get("Language").and_then(Value::as_str) == Some(target)).or_else(|| values.first());
            hit.map(|h| str_of(h, "String").to_string()).unwrap_or_default()
        }
        _ => String::new(),
    }
}

fn field<'a>(record: &'a Value, name: &str) -> Option<&'a Value> {
    array_of(record, "fields").iter().find_map(|f| f.get(name))
}

fn script_key(name: &str) -> String {
    cf(&name.replace(['/', '\\'], ":"))
}

/// INFO form id -> parent DIAL form id from GRUP headers (type 7 = topic children); reads headers only.
fn topic_children(path: &Path) -> std::io::Result<HashMap<u32, u32>> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    let le32 = |bytes: &[u8]| u32::from_le_bytes(bytes[..4].try_into().expect("four bytes"));
    let mut header = [0u8; 24];
    let mut read_header = |file: &mut std::fs::File, at: u64| -> std::io::Result<[u8; 24]> {
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut header)?;
        Ok(header)
    };
    let first = read_header(&mut file, 0)?;
    let mut result = HashMap::new();
    let mut stack = vec![(24 + le32(&first[4..]) as u64, length, None::<u32>)];
    while let Some((mut offset, mut end, mut dial)) = stack.pop() {
        while offset < end {
            let head = read_header(&mut file, offset)?;
            let size = le32(&head[4..]) as u64;
            if &head[..4] == b"GRUP" {
                let (label, kind) = (le32(&head[8..]), le32(&head[12..]) as i32);
                stack.push((offset + size, end, dial));
                end = offset + size;
                offset += 24;
                if kind == 7 {
                    dial = Some(label);
                }
                continue;
            }
            if &head[..4] == b"INFO" {
                if let Some(dial) = dial {
                    result.insert(le32(&head[12..]), dial);
                }
            }
            offset += 24 + size;
        }
    }
    Ok(result)
}

fn pending_index(roots: &[String]) -> HashMap<String, HashSet<String>> {
    let header = Regex::new(r"(?im)^\s*(?:[\w:\[\]]+\s+)?(?:Function|Event)\s+([\w.]+)\s*\(").expect("member header pattern");
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, out);
            } else if path.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("psc")) {
                out.push(path);
            }
        }
    }
    let mut index: HashMap<String, HashSet<String>> = HashMap::new();
    for root in roots.iter().map(|r| resolve_path(r)) {
        let mut files = vec![];
        collect(&root, &mut files);
        for path in files {
            let relative = path.strip_prefix(&root).unwrap_or(&path).with_extension("");
            let key = cf(&relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join(":"));
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).into_owned();
            let text = text.trim_start_matches('\u{feff}');
            index.entry(key).or_default().extend(header.captures_iter(text).map(|c| cf(&c[1])));
        }
    }
    index
}

pub(super) struct QuestStatusAudit<'a> {
    plugin: &'a Plugin,
    base_roots: Vec<PathBuf>,
    sources: PapyrusSources,
    pending: HashMap<String, HashSet<String>>,
    rows: Vec<Row>,
    by_key: HashMap<String, usize>,
    linked: Option<HashMap<String, Vec<Value>>>,
    nodes: Option<HashMap<String, Vec<String>>>,
}

impl<'a> QuestStatusAudit<'a> {
    pub fn new(plugin: &'a Plugin, source_roots: &[String], base_roots: &[String], pending_roots: &[String]) -> Result<Self, CliError> {
        let mut rows: Vec<Row> = vec![];
        let mut by_key: HashMap<String, usize> = HashMap::new();
        for row in catalog(plugin, &[])? {
            let key = row.form_key.to_lowercase();
            match by_key.get(&key) {
                Some(&at) => rows[at] = row,
                None => {
                    by_key.insert(key, rows.len());
                    rows.push(row);
                }
            }
        }
        let combined: Vec<String> = base_roots.iter().chain(source_roots).cloned().collect();
        Ok(QuestStatusAudit {
            plugin,
            base_roots: base_roots.iter().map(|r| resolve_path(r)).collect(),
            sources: PapyrusSources::new(&combined, &[]),
            pending: pending_index(pending_roots),
            rows,
            by_key,
            linked: None,
            nodes: None,
        })
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    fn row(&self, key: &str) -> Option<&Row> {
        self.by_key.get(&key.to_lowercase()).map(|&at| &self.rows[at])
    }

    fn owners(&self, form_id: u32, signature: &str) -> Result<Vec<String>, CliError> {
        let wanted = owner_subrecord(signature).unwrap_or_default();
        let subrecords = rt::plugin_handle_record_subrecords_native(self.plugin.handle(), form_id).map_err(esp_error)?.unwrap_or_default();
        let mut keys = vec![];
        for (sig, data, _) in subrecords {
            if sig == wanted && data.len() >= 4 {
                let id = u32::from_le_bytes(data[..4].try_into().expect("four bytes"));
                if id != 0 {
                    keys.push(form_key(self.plugin, id)?);
                }
            }
        }
        Ok(keys)
    }

    fn story_manager_nodes(&mut self) -> Result<&HashMap<String, Vec<String>>, CliError> {
        if self.nodes.is_none() {
            let mut nodes: HashMap<String, Vec<String>> = HashMap::new();
            for row in self.rows.iter().filter(|r| r.signature == "SMQN") {
                for quest in self.owners(row.form_id, "SMQN")? {
                    nodes.entry(quest.to_lowercase()).or_default().push(row.form_key.clone());
                }
            }
            self.nodes = Some(nodes);
        }
        Ok(self.nodes.as_ref().expect("nodes"))
    }

    pub fn resolve(&self, value: &str) -> Result<Option<&Row>, CliError> {
        let text = value.trim();
        let text = text.strip_prefix("0x").unwrap_or(text);
        if (1..=8).contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit()) {
            let number = u32::from_str_radix(text, 16).unwrap_or(0);
            let id = if text.len() > 6 { number } else { ((self.plugin.masters().map_err(esp_error)?.len() as u32) << 24) | number };
            return Ok(self.row(&form_key(self.plugin, id)?));
        }
        Ok(self.rows.iter().find(|r| r.editor_id.to_lowercase() == text.to_lowercase()))
    }

    fn record(&self, form_id: u32) -> Result<Value, CliError> {
        Ok(inspect_record(self.plugin, form_id)?.map(|i| i["record"].clone()).unwrap_or(json!({})))
    }

    fn origin(&self, source: &Value) -> &'static str {
        if str_of(source, "status") == "missing" {
            return "missing";
        }
        let path = source
            .get("path")
            .and_then(Value::as_str)
            .or_else(|| array_of(source, "locations").last().and_then(Value::as_str))
            .unwrap_or_default();
        let lower = |p: &Path| p.to_string_lossy().to_lowercase();
        let path = PathBuf::from(lower(Path::new(path)));
        if self.base_roots.iter().any(|root| path.starts_with(lower(root))) { "base" } else { "mod" }
    }

    fn member_status(&self, script: &str, member: &str) -> Value {
        let effective = self.sources.effective(script);
        let wanted = cf(member);
        let found = effective.definitions.values().filter(|d| cf(str_of(&d.node, "name")) == wanted).last();
        let pending = self.pending.get(&script_key(script)).is_some_and(|p| p.contains(&wanted));
        let Some(found) = found else {
            return json!({"status": "missing", "pending_patch": pending, "inheritance_issue": effective.issue});
        };
        let node = &found.node;
        let status = if truthy(node.get("is_native").unwrap_or(&Value::Null)) {
            "native"
        } else if truthy(node.get("body").unwrap_or(&Value::Null)) {
            "implemented"
        } else {
            "empty"
        };
        json!({"status": status, "pending_patch": pending, "defined_in": str_of(&found.source, "script")})
    }

    fn script_report(&self, binding: &Value) -> Value {
        let script = str_of(binding, "script");
        let source = self.sources.get(script);
        let origin = self.origin(&source);
        let mut report = json!({"script": script, "scope": binding["scope"], "origin": origin, "source_status": source["status"]});
        if let Some(alias) = binding.get("alias") {
            report["alias"] = if alias.is_object() { alias.get("Alias").cloned().unwrap_or(Value::Null) } else { alias.clone() };
        }
        if origin == "mod" {
            let members = array_of(&source, "members");
            let key = script_key(script);
            let pending = self.pending.get(&key);
            let empty: Vec<&str> = members.iter().filter(|m| str_of(m, "status") == "empty").map(|m| str_of(m, "name")).collect();
            let pending_members: BTreeSet<&str> =
                empty.iter().copied().filter(|n| pending.is_some_and(|p| p.contains(&cf(n)))).collect();
            report["members"] = json!(members.len());
            report["empty_members"] = json!(empty);
            report["pending_members"] = json!(pending_members);
            report["has_patch"] = json!(self.pending.contains_key(&key));
        }
        report
    }

    fn fragments(&self, bindings: &[Value]) -> Vec<Value> {
        let mut rows = vec![];
        for binding in bindings {
            let Some(fragment) = binding.get("fragment") else { continue };
            let name = str_of(fragment, "FragmentName");
            if name.is_empty() {
                continue;
            }
            let script = str_of(binding, "script");
            let mut row = json!({"script": script, "fragment": name});
            if let Some(stage) = fragment.get("Quest Stage") {
                row["stage"] = stage.clone();
                row["item"] = fragment.get("Quest Stage Index").cloned().unwrap_or(json!(0));
            }
            if self.origin(&self.sources.get(script)) == "missing" {
                row["status"] = json!("missing_script");
                row["pending_patch"] = json!(self.pending.contains_key(&script_key(script)));
            } else {
                for (key, value) in self.member_status(script, name).as_object().into_iter().flatten() {
                    row[key.as_str()] = value.clone();
                }
            }
            rows.push(row);
        }
        rows
    }

    fn linked_index(&mut self) -> Result<&HashMap<String, Vec<Value>>, CliError> {
        if self.linked.is_some() {
            return Ok(self.linked.as_ref().expect("linked"));
        }
        let handle = self.plugin.handle();
        let info_dial = match self.plugin.file_path() {
            Some(path) => topic_children(path).map_err(CliError::io)?,
            None => HashMap::new(),
        };
        let quests: HashSet<String> =
            self.rows.iter().filter(|r| r.signature == "QUST").map(|r| r.form_key.to_lowercase()).collect();
        let mut dial_owner: HashMap<u32, Option<String>> = HashMap::new();
        let mut linked: HashMap<String, Vec<Value>> = HashMap::new();
        let candidates = rt::plugin_handle_record_form_ids_with_subrecords_native(handle, vec!["VMAD".to_string()]).map_err(esp_error)?;
        for form_id in candidates {
            let key = form_key(self.plugin, form_id)?;
            let Some(row) = self.row(&key) else { continue };
            if !LINKED_SIGNATURES.contains(&row.signature.as_str()) {
                continue;
            }
            let (signature, editor_id) = (row.signature.clone(), row.editor_id.clone());
            let (bindings, _) = vmad_bindings(&self.record(form_id)?);
            if bindings.is_empty() {
                continue;
            }
            let mut links: Vec<(String, &str)> = vec![];
            let mut link = |target: String, via: &'static str, overwrite: bool| {
                match links.iter_mut().find(|(k, _)| *k == target) {
                    Some(existing) if overwrite => existing.1 = via,
                    Some(_) => {}
                    None => links.push((target, via)),
                }
            };
            if signature == "INFO" {
                let dial = info_dial.get(&form_id).copied();
                if let Some(dial) = dial {
                    if !dial_owner.contains_key(&dial) {
                        let owners = self.owners(dial, "DIAL")?;
                        dial_owner.insert(dial, (owners.len() == 1).then(|| owners[0].clone()));
                    }
                    if let Some(Some(owner)) = dial_owner.get(&dial) {
                        link(owner.to_lowercase(), "owner", true);
                    }
                }
            } else if owner_subrecord(&signature).is_some() {
                for owner in self.owners(form_id, &signature)? {
                    link(owner.to_lowercase(), "owner", true);
                }
            }
            for binding in &bindings {
                let mut found = vec![];
                references(binding.get("properties").unwrap_or(&json!([])), "", &mut found);
                for (_, target) in found {
                    if quests.contains(&target.to_lowercase()) {
                        link(target.to_lowercase(), "property", false);
                    }
                }
            }
            let fragments = self.fragments(&bindings);
            let scripts: BTreeSet<&str> = bindings.iter().filter(|b| b.get("fragment").is_none()).map(|b| str_of(b, "script")).collect();
            for (quest, via) in links {
                linked.entry(quest).or_default().push(json!({
                    "record": key, "signature": signature, "editor_id": editor_id, "via": via,
                    "fragments": fragments, "scripts": scripts,
                }));
            }
        }
        self.linked = Some(linked);
        Ok(self.linked.as_ref().expect("linked"))
    }

    pub fn audit(&mut self, query: &str) -> Result<Value, CliError> {
        let Some(row) = self.resolve(query)? else {
            return Ok(json!({"query": query, "found": false, "issues": ["not_found"]}));
        };
        if row.signature != "QUST" {
            return Ok(json!({"query": query, "found": false, "issues": [format!("not_a_quest:{}", row.signature)]}));
        }
        let (key, form_id, editor_id) = (row.form_key.clone(), row.form_id, row.editor_id.clone());
        let record = self.record(form_id)?;
        let has_vmad = field(&record, "VirtualMachineAdapter").is_some_and(truthy);
        let (bindings, vmad_issues) = if has_vmad { vmad_bindings(&record) } else { (vec![], vec![]) };
        let general = field(&record, "General").filter(|v| truthy(v)).cloned().unwrap_or(json!({}));
        let enam = field(&record, "ENAM");
        let nodes = self.story_manager_nodes()?.get(&key.to_lowercase()).cloned().unwrap_or_default();
        let fields = array_of(&record, "fields");
        let stages: BTreeSet<i64> = fields
            .iter()
            .filter_map(|f| f.get("INDX").filter(|i| i.is_object()).and_then(|i| i.get("StageIndex")))
            .filter_map(Value::as_i64)
            .collect();
        let scripts: Vec<Value> = bindings.iter().filter(|b| b.get("fragment").is_none()).map(|b| self.script_report(b)).collect();
        let fragments = self.fragments(&bindings);
        let linked = self.linked_index()?.get(&key.to_lowercase()).cloned().unwrap_or_default();
        let unfinished = ["empty", "missing", "missing_script"];
        let open = |rows: &[Value]| -> usize {
            rows.iter().filter(|r| unfinished.contains(&str_of(r, "status")) && r["pending_patch"] != json!(true)).count()
        };
        let mut linked_open = serde_json::Map::new();
        for entry in &linked {
            let count = open(array_of(entry, "fragments"));
            if count > 0 {
                let signature = str_of(entry, "signature").to_string();
                let total = linked_open.get(&signature).and_then(Value::as_u64).unwrap_or(0) + count as u64;
                linked_open.insert(signature, json!(total));
            }
        }
        let names_of = |origin: Option<&str>, hollow: bool| -> Vec<Value> {
            scripts
                .iter()
                .filter(|s| match origin {
                    Some(o) if hollow => {
                        str_of(s, "origin") == o && s["members"].as_u64().unwrap_or(0) > 0 && {
                            let empty = array_of(s, "empty_members").len() as i64;
                            empty - array_of(s, "pending_members").len() as i64 > 0
                        }
                    }
                    Some(o) => str_of(s, "origin") == o,
                    None => false,
                })
                .map(|s| s["script"].clone())
                .collect()
        };
        let summary = json!({
            "stages": stages.len(),
            "objectives": fields.iter().filter(|f| f.get("ObjectiveIndex").is_some()).count(),
            "aliases": fields.iter().filter(|f| ["ALST", "ALLS", "ALCS"].iter().any(|k| f.get(*k).is_some())).count(),
            "quest_fragments": fragments.len(),
            "open_quest_fragments": open(&fragments),
            "pending_quest_fragments": fragments.iter().filter(|r| r["pending_patch"] == json!(true) && unfinished.contains(&str_of(r, "status"))).count(),
            "missing_scripts": names_of(Some("missing"), false),
            "hollow_scripts": names_of(Some("mod"), true),
            "open_linked_fragments": linked_open,
        });
        let mut issues: Vec<Value> = vmad_issues.iter().map(|m| json!(m)).collect();
        if enam.is_some() && nodes.is_empty() {
            issues.push(json!("event_scoped_without_story_manager_node"));
        }
        if bindings.is_empty() {
            issues.push(json!("no_vmad"));
        }
        let event = match enam {
            Some(Value::Number(n)) if n.is_u64() || n.is_i64() => {
                let bytes = (n.as_u64().unwrap_or(0) as u32).to_le_bytes();
                json!(bytes.iter().map(|b| *b as char).collect::<String>())
            }
            Some(other) => other.clone(),
            None => Value::Null,
        };
        let name_field = field(&record, "Name").filter(|v| truthy(v)).or_else(|| field(&record, "FULL"));
        Ok(json!({
            "query": query, "found": true, "form_key": key, "editor_id": editor_id,
            "name": name_field.map(english).unwrap_or_default(),
            "start": {"event_scoped": enam.is_some(), "event": event,
                "flags": general.get("Flags").cloned().unwrap_or(json!([])), "type": general.get("Type").cloned().unwrap_or(Value::Null),
                "story_manager_nodes": nodes},
            "summary": summary, "scripts": scripts, "fragments": fragments, "linked": linked, "issues": issues,
        }))
    }
}
