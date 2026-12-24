//! Record-inspection commands of `modkit esp`: race-subgraphs, query, vmad, explain, placed-models and the
//! semantic `diff`. The Papyrus source model, quest audits and collision decoding live in child modules.

mod collision;
mod papyrus_sources;
mod quest_papyrus;
mod quest_status;

use super::{
    check_existing, esp_error, json_error, leaf_parser, load_plugin, parse_leaf, py_int, py_path,
    record_type_sig, rt,
};
use crate::commands::GroupArgs;
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::query::{fnmatch, select_rows};
use clap::Parser;
use esp_authoring_core::plugin_api::Plugin;
use nif_core_native::model::{NifFile, NifValue};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const PLACED_SIGNATURES: [&str; 10] =
    ["REFR", "ACHR", "PGRE", "PHZD", "PMIS", "PARW", "PBAR", "PBEA", "PCON", "PFLA"];

struct Row {
    signature: String,
    editor_id: String,
    form_key: String,
    form_id: u32,
}

fn resolve_path(path: &str) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let real = absolute.canonicalize().unwrap_or(absolute);
    PathBuf::from(real.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

fn open(path: &str, ctx: &Ctx) -> Result<Plugin, CliError> {
    load_plugin(Path::new(path), ctx, None, None, true)
}

fn form_key(plugin: &Plugin, form_id: u32) -> Result<String, CliError> {
    let masters = plugin.masters().map_err(esp_error)?;
    let owner = masters.get(((form_id >> 24) & 0xFF) as usize).cloned().unwrap_or_else(|| plugin.name().to_string());
    Ok(format!("{owner}:{:06X}", form_id & 0xFF_FFFF))
}

fn catalog(plugin: &Plugin, signatures: &[String]) -> Result<Vec<Row>, CliError> {
    let refs: Vec<&str> = signatures.iter().map(String::as_str).collect();
    let rows = plugin.record_index_rows((!refs.is_empty()).then_some(refs.as_slice()), None).map_err(esp_error)?;
    Ok(rows.into_iter().map(|r| Row { signature: r.2, editor_id: r.1, form_key: r.0, form_id: r.4 }).collect())
}

fn inspect_record(plugin: &Plugin, form_id: u32) -> Result<Option<Value>, CliError> {
    match rt::plugin_handle_inspect_record_native(plugin.handle(), form_id).map_err(esp_error)? {
        Some(text) => Ok(Some(serde_json::from_str(&text).map_err(json_error)?)),
        None => Ok(None),
    }
}

/// `_ids`: EditorIDs, FormKeys or hex FormIDs to unique raw FormIDs.
fn ids(plugin: &Plugin, record_ids: &[String]) -> Result<Vec<u32>, CliError> {
    if record_ids.is_empty() {
        return Ok(vec![]);
    }
    let rows = catalog(plugin, &[])?;
    let mut result = vec![];
    for value in record_ids {
        let text = value.trim();
        let matches: Vec<&Row> = match py_int(text, 16) {
            None => rows
                .iter()
                .filter(|r| r.editor_id.to_lowercase() == text.to_lowercase() || r.form_key.to_lowercase() == text.to_lowercase())
                .collect(),
            Some(number) => {
                let number = number as u32;
                if text.strip_prefix("0x").unwrap_or(text).chars().count() > 6 {
                    rows.iter().filter(|r| r.form_id == number).collect()
                } else {
                    let local: Vec<&Row> = rows.iter().filter(|r| r.form_id & 0xFF_FFFF == number).collect();
                    let owned: Vec<&Row> = local
                        .iter()
                        .copied()
                        .filter(|r| r.form_key.split(':').next().unwrap_or_default().to_lowercase() == plugin.name().to_lowercase())
                        .collect();
                    if owned.is_empty() { local } else { owned }
                }
            }
        };
        let [only] = matches.as_slice() else {
            return Err(CliError::failed(format!("Record not found or ambiguous: {value}")));
        };
        result.push(only.form_id);
    }
    Ok(result)
}

fn types(signatures: &[String]) -> Result<Vec<String>, CliError> {
    signatures.iter().map(|s| record_type_sig(s)).collect()
}

fn named_fields(record: &Value) -> Value {
    let mut result = Map::new();
    let mut repeated: HashSet<String> = HashSet::new();
    for field in record["fields"].as_array().into_iter().flatten() {
        for (name, value) in field.as_object().into_iter().flatten() {
            if repeated.contains(name) {
                if let Some(Value::Array(list)) = result.get_mut(name) {
                    list.push(value.clone());
                }
            } else if let Some(existing) = result.get(name).cloned() {
                result.insert(name.clone(), json!([existing, value]));
                repeated.insert(name.clone());
            } else {
                result.insert(name.clone(), value.clone());
            }
        }
    }
    let mut out = Map::new();
    let mut placed = false;
    for (key, value) in record.as_object().into_iter().flatten() {
        if key == "raw_payload_hex" {
            continue;
        }
        if key == "fields" {
            placed = true;
            out.insert("fields".into(), Value::Object(result.clone()));
        } else {
            out.insert(key.clone(), value.clone());
        }
    }
    if !placed {
        out.insert("fields".into(), Value::Object(result));
    }
    Value::Object(out)
}

fn is_vmad(name: &str, value: &Value) -> bool {
    name == "VMAD" || name == "VirtualMachineAdapter" || value.get("kind").and_then(Value::as_str) == Some("vmad")
}

fn walk_vmad(node: &Value, path: &str, alias: Option<&Value>, out: &mut Vec<Value>) {
    match node {
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                walk_vmad(item, &format!("{path}.{index}"), alias, out);
            }
        }
        Value::Object(map) => {
            let mut alias = alias;
            if map.contains_key("Alias Scripts") {
                alias = map.get("Object").filter(|v| !v.is_null());
            }
            if let Some(script) = map.get("ScriptName").filter(|v| v.as_str().is_none_or(|s| !s.is_empty())) {
                if !script.is_null() && script != &json!(0) && script != &json!(false) {
                    let scope = if alias.is_some() {
                        "alias"
                    } else if map.contains_key("FragmentName") {
                        "fragment"
                    } else if path.contains(".Script Fragments.") {
                        "fragment_script"
                    } else {
                        "record"
                    };
                    let mut binding = Map::new();
                    binding.insert("script".into(), script.clone());
                    binding.insert("scope".into(), json!(scope));
                    binding.insert("path".into(), json!(path));
                    binding.insert("flags".into(), map.get("Flags").cloned().unwrap_or(json!(0)));
                    binding.insert("properties".into(), map.get("Properties").cloned().unwrap_or(json!([])));
                    if let Some(alias) = alias {
                        binding.insert("alias".into(), alias.clone());
                    }
                    if map.contains_key("FragmentName") {
                        let fragment: Map<String, Value> =
                            map.iter().filter(|(k, _)| *k != "ScriptName").map(|(k, v)| (k.clone(), v.clone())).collect();
                        binding.insert("fragment".into(), Value::Object(fragment));
                    }
                    out.push(Value::Object(binding));
                }
            }
            for (key, value) in map {
                if key != "Properties" && key != "Value" {
                    walk_vmad(value, &format!("{path}.{key}"), alias, out);
                }
            }
        }
        _ => {}
    }
}

fn vmad_bindings(record: &Value) -> (Vec<Value>, Vec<String>) {
    let vmads: Vec<(&String, &Value)> = record["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|field| field.as_object().into_iter().flatten())
        .filter(|(name, value)| is_vmad(name, value))
        .collect();
    if vmads.is_empty() {
        return (vec![], vec!["VMAD could not be decoded into the authoring schema".to_string()]);
    }
    let (mut bindings, mut issues) = (vec![], vec![]);
    for (index, (name, vmad)) in vmads.into_iter().enumerate() {
        if !vmad.get("Scripts").is_some_and(Value::is_array) {
            issues.push(format!("{name}[{index}]: undecoded VMAD payload"));
            continue;
        }
        let retained = |key: &str| vmad.get(key).is_some_and(|v| !v.is_null() && v != &json!("") && v != &json!(0) && v != &json!([]));
        if retained("tail_hex") || retained("raw_hex") {
            issues.push(format!("{name}[{index}]: decoder retained raw bytes; attachment coverage may be incomplete"));
        }
        walk_vmad(vmad, &format!("fields.{name}.{index}"), None, &mut bindings);
    }
    (bindings, issues)
}

fn references(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            if let (Some(plugin), Some(object_id)) = (map.get("plugin"), map.get("object_id")) {
                let number = match object_id {
                    Value::String(text) => i64::from_str_radix(text.trim_start_matches("0x"), 16).unwrap_or(0),
                    other => other.as_i64().unwrap_or(0),
                };
                if number != 0 {
                    let plugin = plugin.as_str().map(String::from).unwrap_or_else(|| plugin.to_string());
                    out.push((path.to_string(), format!("{plugin}:{number:06X}")));
                }
            } else {
                for (key, item) in map {
                    let next = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                    references(item, &next, out);
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                references(item, &format!("{path}.{index}"), out);
            }
        }
        _ => {}
    }
}

fn normalize_references(value: &Value, own_plugin: &str) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(|i| normalize_references(i, own_plugin)).collect()),
        Value::Object(map) => {
            let mut result: Map<String, Value> =
                map.iter().map(|(k, v)| (k.clone(), normalize_references(v, own_plugin))).collect();
            if result.contains_key("plugin") && result.contains_key("object_id") {
                let name = match &result["plugin"] {
                    Value::String(s) => s.to_lowercase(),
                    other => other.to_string().to_lowercase(),
                };
                result["plugin"] = json!(if name == own_plugin.to_lowercase() { "$self".to_string() } else { name });
                let number = match &result["object_id"] {
                    Value::String(text) => i64::from_str_radix(text.trim_start_matches("0x"), 16).unwrap_or(0),
                    other => other.as_i64().unwrap_or(0),
                };
                result["object_id"] = json!(format!("{number:06X}"));
            }
            Value::Object(result)
        }
        other => other.clone(),
    }
}

fn field_differences(
    before: Option<&Value>,
    after: Option<&Value>,
    path: &str,
    fields: &[String],
    exclude: &[String],
    out: &mut Vec<Value>,
) {
    let matches = |field: &str, p: &String| field == p || field.starts_with(&format!("{p}.")) || fnmatch(field, p);
    if exclude.iter().any(|p| matches(path, p)) {
        return;
    }
    let nonempty_object = |v: Option<&Value>| v.and_then(Value::as_object).is_some_and(|m| !m.is_empty());
    let (both_objects, added, removed) = (
        matches!((before, after), (Some(Value::Object(_)), Some(Value::Object(_)))),
        before.is_none() && nonempty_object(after),
        after.is_none() && nonempty_object(before),
    );
    if both_objects || added || removed {
        let empty = Map::new();
        let before_map = if added { &empty } else { before.and_then(Value::as_object).unwrap_or(&empty) };
        let after_map = if removed { &empty } else { after.and_then(Value::as_object).unwrap_or(&empty) };
        let mut keys: Vec<&String> = before_map.keys().chain(after_map.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
            field_differences(before_map.get(key), after_map.get(key), &child, fields, exclude, out);
        }
        return;
    }
    if let (Some(Value::Array(a)), Some(Value::Array(b))) = (before, after) {
        for index in 0..a.len().max(b.len()) {
            field_differences(a.get(index), b.get(index), &format!("{path}.{index}"), fields, exclude, out);
        }
        return;
    }
    if before.is_some() && before == after {
        return;
    }
    if fields.is_empty() || fields.iter().any(|p| matches(path, p)) {
        out.push(json!({
            "path": path,
            "before": before.cloned().unwrap_or(Value::Null),
            "after": after.cloned().unwrap_or(Value::Null),
            "before_present": before.is_some(),
            "after_present": after.is_some(),
        }));
    }
}

pub(super) struct SemanticDiff<'a> {
    pub a: &'a Path,
    pub b: &'a Path,
    pub record_type: Option<&'a str>,
    pub record_ids: &'a [String],
    pub fields: &'a [String],
    pub exclude: &'a [String],
    pub normalize: bool,
}

pub(super) fn semantic_diff(request: &SemanticDiff, ctx: &Ctx) -> Result<(), CliError> {
    let left = open(&request.a.to_string_lossy(), ctx)?;
    let right = open(&request.b.to_string_lossy(), ctx)?;
    let signatures = request.record_type.map(|t| types(&[t.to_string()])).transpose()?.unwrap_or_default();
    type Key = (String, u32);
    let identity = |plugin: &Plugin, row: &Row| -> Key {
        let (owner, oid) = row.form_key.rsplit_once(':').unwrap_or(("", "0"));
        let owner = if owner.to_lowercase() == plugin.name().to_lowercase() { "$self".to_string() } else { owner.to_lowercase() };
        (owner, u32::from_str_radix(oid, 16).unwrap_or(0))
    };
    let index_of = |plugin: &Plugin| -> Result<BTreeMap<Key, Row>, CliError> {
        Ok(catalog(plugin, &signatures)?.into_iter().map(|row| (identity(plugin, &row), row)).collect())
    };
    let (a_index, b_index) = (index_of(&left)?, index_of(&right)?);
    let mut selected: Vec<Key> = a_index.keys().chain(b_index.keys()).cloned().collect();
    if !request.record_ids.is_empty() {
        let mut chosen: Vec<Key> = vec![];
        for value in request.record_ids {
            let mut found = false;
            for (plugin, index) in [(&left, &a_index), (&right, &b_index)] {
                let Ok(fids) = ids(plugin, std::slice::from_ref(value)) else { continue };
                for (key, row) in index {
                    if row.form_id == fids[0] {
                        chosen.push(key.clone());
                        found = true;
                    }
                }
            }
            if !found {
                return Err(CliError::failed(format!("Record not found in either plugin: {value}")));
            }
        }
        selected = chosen;
    }
    selected.sort();
    selected.dedup();
    let decoded = |plugin: &Plugin, row: Option<&Row>| -> Result<Value, CliError> {
        let Some(row) = row else { return Ok(json!({})) };
        let Some(inspected) = inspect_record(plugin, row.form_id)? else { return Ok(json!({})) };
        let mut value = named_fields(&inspected["record"]);
        value["signature"] = inspected["signature"].clone();
        Ok(value)
    };
    let (mut counts, mut changes) = ((0, 0, 0), vec![]);
    for key in selected {
        let (a_row, b_row) = (a_index.get(&key), b_index.get(&key));
        let (mut before, mut after) = (decoded(&left, a_row)?, decoded(&right, b_row)?);
        if request.normalize {
            before = normalize_references(&before, left.name());
            after = normalize_references(&after, right.name());
        }
        let mut differences = vec![];
        field_differences(Some(&before), Some(&after), "", request.fields, request.exclude, &mut differences);
        if differences.is_empty() {
            continue;
        }
        let status = match (a_row, b_row) {
            (None, _) => {
                counts.0 += 1;
                "added"
            }
            (_, None) => {
                counts.1 += 1;
                "removed"
            }
            _ => {
                counts.2 += 1;
                "changed"
            }
        };
        let row = b_row.or(a_row).expect("selected key has a row");
        changes.push(json!({
            "object_id": format!("{:06X}", key.1), "form_key": row.form_key, "signature": row.signature,
            "editor_id": row.editor_id, "status": status, "changes": differences,
        }));
    }
    let report = json!({
        "plugin_a": resolve_path(&request.a.to_string_lossy()).display().to_string(),
        "plugin_b": resolve_path(&request.b.to_string_lossy()).display().to_string(),
        "semantic": true,
        "normalized_references": request.normalize,
        "counts": {"added": counts.0, "removed": counts.1, "changed": counts.2},
        "changes": changes,
    });
    output(report, ctx, Some("changes"), false, &[])
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct RaceSubgraphsArgs {
    plugin_path: String,
    record_id: Option<String>,
}

pub fn run_race_subgraphs(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "race-subgraphs", RaceSubgraphsArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    let form_id = match &a.record_id {
        Some(record_id) => Some(ids(&open(&a.plugin_path, &ctx)?, std::slice::from_ref(record_id))?[0]),
        None => None,
    };
    let text = ck_native::anim_text_data::race_decode::inspect_race_subgraphs(Path::new(&a.plugin_path), &ctx.game, form_id)
        .map_err(CliError::failed)?;
    let report: Value = serde_json::from_str(&text).map_err(json_error)?;
    output(report, &ctx, Some("races"), false, &[])
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct QueryArgs {
    plugin_path: String,
    #[arg(long = "record")]
    record_ids: Vec<String>,
    #[arg(long = "type")]
    signatures: Vec<String>,
    #[arg(long = "match", default_value = "*")]
    pattern: String,
}

fn queried(report: &mut Value, extra: Vec<(&str, Value)>, ctx: &Ctx) -> Result<(), CliError> {
    for (key, value) in extra {
        report["meta"][key] = value;
    }
    output(report.clone(), ctx, None, true, &[])
}

pub fn run_query(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "query", QueryArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    let plugin = open(&a.plugin_path, &ctx)?;
    let signatures = types(&a.signatures)?;
    let wanted = ids(&plugin, &a.record_ids)?;
    let candidates: Vec<Row> = catalog(&plugin, &signatures)?
        .into_iter()
        .filter(|r| {
            if wanted.is_empty() { fnmatch(&r.editor_id.to_lowercase(), &a.pattern.to_lowercase()) } else { wanted.contains(&r.form_id) }
        })
        .collect();
    let mut rows = vec![];
    for row in candidates {
        let Some(inspected) = inspect_record(&plugin, row.form_id)? else { continue };
        let mut value = named_fields(&inspected["record"]);
        value["signature"] = json!(row.signature);
        value["form_key"] = json!(row.form_key);
        rows.push(value);
    }
    let mut report = select_rows(&rows, &ctx.report)?;
    let meta = vec![
        ("plugin", json!(resolve_path(&a.plugin_path).display().to_string())),
        ("game", json!(plugin.game())),
    ];
    queried(&mut report, meta, &ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct VmadArgs {
    plugin_path: String,
    record_id: Option<String>,
    #[arg(long = "type")]
    signatures: Vec<String>,
    #[arg(long)]
    script: Option<String>,
    #[arg(long = "script-glob")]
    script_glob: Option<String>,
    #[arg(long = "property")]
    property_name: Option<String>,
    #[arg(long = "fail-on-incomplete")]
    fail_on_incomplete: bool,
}

pub fn run_vmad(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "vmad", VmadArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    let plugin = open(&a.plugin_path, &ctx)?;
    let signatures = types(&a.signatures)?;
    let requested: Vec<u32> = match &a.record_id {
        Some(id) => ids(&plugin, std::slice::from_ref(id))?,
        None => vec![],
    };
    let candidates = rt::plugin_handle_record_form_ids_with_subrecords_native(plugin.handle(), vec!["VMAD".to_string()])
        .map_err(esp_error)?;
    let (mut scanned, mut complete) = (0, true);
    let mut issues: Vec<Value> = vec![];
    let mut rows: Vec<Value> = vec![];
    for form_id in &candidates {
        if !requested.is_empty() && !requested.contains(form_id) {
            continue;
        }
        let context = rt::plugin_handle_record_context_for_form_id_native(plugin.handle(), *form_id).map_err(esp_error)?;
        let signature = context.map(|c| c.0);
        if !signatures.is_empty() && !signature.as_ref().is_some_and(|s| signatures.contains(s)) {
            continue;
        }
        scanned += 1;
        let mut identity = Map::new();
        identity.insert("form_key".into(), json!(form_key(&plugin, *form_id)?));
        identity.insert("form_id".into(), json!(format!("{form_id:08X}")));
        identity.insert("signature".into(), json!(signature));
        identity.insert("editor_id".into(), Value::Null);
        let (bindings, problems) = match inspect_record(&plugin, *form_id) {
            Ok(inspected) => {
                let record = inspected.as_ref().map(|i| i["record"].clone());
                identity["editor_id"] = record.as_ref().map(|r| r["eid"].clone()).unwrap_or(Value::Null);
                vmad_bindings(&record.unwrap_or(json!({})))
            }
            Err(error) => (vec![], vec![error.message]),
        };
        if !problems.is_empty() {
            complete = false;
            let mut issue = identity.clone();
            issue.insert("messages".into(), json!(problems));
            issues.push(Value::Object(issue));
        }
        for binding in bindings {
            let script = binding["script"].as_str().unwrap_or_default().to_lowercase();
            if a.script.as_ref().is_some_and(|s| script != s.to_lowercase()) {
                continue;
            }
            if a.script_glob.as_ref().is_some_and(|g| !fnmatch(&script, &g.to_lowercase())) {
                continue;
            }
            if let Some(property) = &a.property_name {
                let has = binding["properties"].as_array().is_some_and(|props| {
                    props.iter().any(|p| p["propertyName"].as_str().unwrap_or_default().to_lowercase() == property.to_lowercase())
                });
                if !has {
                    continue;
                }
            }
            let mut row = identity.clone();
            row.extend(binding.as_object().cloned().unwrap_or_default());
            rows.push(Value::Object(row));
        }
    }
    let mut report = select_rows(&rows, &ctx.report)?;
    let meta = vec![
        ("plugin", json!(resolve_path(&a.plugin_path).display().to_string())),
        ("game", json!(plugin.game())),
        ("candidate_records", json!(candidates.len())),
        ("scanned_records", json!(scanned)),
        ("issues", json!(issues)),
        ("complete", json!(complete)),
    ];
    queried(&mut report, meta, &ctx)?;
    if a.fail_on_incomplete && !complete {
        std::process::exit(1);
    }
    Ok(())
}

struct Graph {
    game_ctx: Ctx,
    search_paths: Vec<PathBuf>,
    plugins: Vec<Plugin>,
    issues: Vec<Value>,
    indexes: HashMap<String, Vec<Row>>,
    /// Per plugin: lowercased FormKey -> first row in `indexes`, so `resolve` is not a full scan.
    row_by_key: HashMap<String, HashMap<String, usize>>,
    records: HashMap<(String, u32), Option<Value>>,
    lazy_index: bool,
}

impl Graph {
    fn new(ctx: &Ctx, search_paths: Vec<PathBuf>, lazy_index: bool) -> Self {
        Graph {
            game_ctx: ctx.clone(), search_paths, plugins: vec![], issues: vec![], indexes: HashMap::new(), row_by_key: HashMap::new(), records: HashMap::new(),
            lazy_index,
        }
    }

    fn find(&self, filename: &str) -> Option<PathBuf> {
        let path = Path::new(filename);
        if path.is_absolute() && path.is_file() {
            return Some(path.to_path_buf());
        }
        for root in &self.search_paths {
            let candidate = root.join(path);
            if candidate.is_file() {
                return Some(candidate);
            }
            if path.parent().is_none_or(|p| p.as_os_str().is_empty()) && root.is_dir() {
                let hit = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).find(|p| {
                    p.is_file() && p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == filename.to_lowercase())
                });
                if hit.is_some() {
                    return hit;
                }
            }
        }
        None
    }

    /// Loads `path` and, first, its masters; returns the index into `plugins`.
    fn load(&mut self, path: &Path, visiting: &mut Vec<String>) -> Result<usize, CliError> {
        let path = resolve_path(&path.to_string_lossy());
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let key = name.to_lowercase();
        if visiting.contains(&key) {
            return Err(CliError::failed(format!("Cyclic plugin master: {name}")));
        }
        if let Some(existing) = self.plugins.iter().position(|p| p.name().to_lowercase() == key) {
            let existing_path = self.plugins[existing].file_path().map(|p| resolve_path(&p.to_string_lossy()));
            if existing_path.as_deref() != Some(path.as_path()) {
                return Err(CliError::failed(format!("Two different paths supplied for {name}")));
            }
            return Ok(existing);
        }
        let plugin = load_plugin(&path, &self.game_ctx, None, None, self.lazy_index)?;
        if let Some(parent) = path.parent() {
            if !self.search_paths.iter().any(|p| p == parent) {
                self.search_paths.push(parent.to_path_buf());
            }
        }
        visiting.push(key);
        for master in plugin.masters().map_err(esp_error)? {
            match self.find(&master) {
                Some(master_path) => {
                    self.load(&master_path, visiting)?;
                }
                None => {
                    let issue = json!({"code": "MISSING_MASTER", "plugin": name, "master": master});
                    if !self.issues.contains(&issue) {
                        self.issues.push(issue);
                    }
                }
            }
        }
        visiting.pop();
        self.plugins.push(plugin);
        Ok(self.plugins.len() - 1)
    }

    fn index(&mut self, at: usize) -> Result<&[Row], CliError> {
        let name = self.plugins[at].name().to_lowercase();
        if !self.indexes.contains_key(&name) {
            let rows = catalog(&self.plugins[at], &[])?;
            self.indexes.insert(name.clone(), rows);
        }
        Ok(&self.indexes[&name])
    }

    /// Every plugin's row for `key`, in load order.
    fn resolve(&mut self, key: &str) -> Result<Vec<(usize, Row)>, CliError> {
        let mut versions = vec![];
        let lower = key.to_lowercase();
        for at in 0..self.plugins.len() {
            self.index(at)?;
            let name = self.plugins[at].name().to_lowercase();
            let rows = &self.indexes[&name];
            let lookup = self.row_by_key.entry(name).or_insert_with(|| {
                let mut lookup = HashMap::with_capacity(rows.len());
                for (i, row) in rows.iter().enumerate() {
                    lookup.entry(row.form_key.to_lowercase()).or_insert(i);
                }
                lookup
            });
            if let Some(row) = lookup.get(&lower).map(|&i| &rows[i]) {
                versions.push((at, Row { signature: row.signature.clone(), editor_id: row.editor_id.clone(), form_key: row.form_key.clone(), form_id: row.form_id }));
            }
        }
        Ok(versions)
    }

    fn inspect(&mut self, at: usize, form_id: u32) -> Result<Option<Value>, CliError> {
        let key = (self.plugins[at].name().to_string(), form_id);
        if !self.records.contains_key(&key) {
            let value = inspect_record(&self.plugins[at], form_id)?;
            self.records.insert(key.clone(), value);
        }
        Ok(self.records[&key].clone())
    }
}

struct ResolutionArgs<'a> {
    asset_roots: &'a [String],
    archives: &'a [String],
    master_paths: &'a [String],
    load_order: &'a Option<String>,
}

fn check_resolution_paths(r: &ResolutionArgs) -> Result<(), CliError> {
    for root in r.asset_roots {
        check_existing("'--asset-root'", root, false, true)?;
    }
    for archive in r.archives {
        check_existing("'--archive'", archive, true, false)?;
    }
    for path in r.master_paths {
        check_existing("'--master-search-path'", path, false, true)?;
    }
    if let Some(order) = r.load_order {
        check_existing("'--load-order'", order, true, false)?;
    }
    Ok(())
}

fn open_graph(ctx: &Ctx, plugin_path: &str, r: &ResolutionArgs, lazy_index: bool) -> Result<(Graph, usize), CliError> {
    let mut roots = vec![resolve_path(plugin_path).parent().map(Path::to_path_buf).unwrap_or_default()];
    roots.extend(r.master_paths.iter().map(|p| resolve_path(p)));
    if let Some(order) = r.load_order {
        roots.push(resolve_path(order).parent().map(Path::to_path_buf).unwrap_or_default());
    }
    let mut graph = Graph::new(ctx, roots, lazy_index);
    if let Some(order) = r.load_order {
        let text = std::fs::read_to_string(order).map_err(CliError::io)?;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let name = line.trim().trim_start_matches('*');
            if name.is_empty() || name.starts_with('#') {
                continue;
            }
            let Some(path) = graph.find(name) else {
                return Err(CliError::failed(format!("Load-order plugin not found: {name}")));
            };
            graph.load(&path, &mut vec![])?;
        }
    }
    let at = graph.load(Path::new(plugin_path), &mut vec![])?;
    Ok((graph, at))
}

/// `AssetResolver`: loose roots plus archive member listings (later entries win).
pub(super) struct Resolver {
    roots: Vec<PathBuf>,
    archives: Vec<(PathBuf, HashMap<String, String>)>,
}

fn asset_key(path: &str) -> Result<String, String> {
    let text = path.replace('\\', "/");
    let parts: Vec<&str> = text.split('/').collect();
    if text.starts_with('/') || text.contains(':') || parts.contains(&"..") || text.contains('\0') {
        return Err(format!("Asset must be a Data-relative path: {path}"));
    }
    let suffix = Path::new(&text).extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase()));
    let root = match suffix.as_deref() {
        Some(".nif" | ".hkx" | ".kf") => Some("meshes"),
        Some(".dds") => Some("textures"),
        Some(".bgsm" | ".bgem" | ".mat") => Some("materials"),
        Some(".pex") => Some("scripts"),
        Some(".wav" | ".xwm" | ".fuz") => Some("sound"),
        Some(".swf") => Some("interface"),
        _ => None,
    };
    let text = match root {
        Some(root) if parts.first().is_some_and(|p| p.to_lowercase() != root) => format!("{root}/{text}"),
        _ => text,
    };
    Ok(text.to_lowercase())
}

impl Resolver {
    pub(super) fn new(plugin_path: &str, asset_roots: &[String], archives: &[String]) -> Result<Self, CliError> {
        let mut roots: Vec<PathBuf> = asset_roots.iter().map(|r| resolve_path(r)).collect();
        if roots.is_empty() {
            let root = resolve_path(plugin_path).parent().map(Path::to_path_buf).unwrap_or_default();
            roots.push(root.clone());
            if root.join("data").is_dir() {
                roots.push(root.join("data"));
            }
        }
        let archives = archives
            .iter()
            .map(|archive| {
                let path = resolve_path(archive);
                let members = bsarchive_native::list_archive_files(&path).map_err(CliError::failed)?;
                let members = members.into_iter().map(|m| (m.replace('\\', "/").to_lowercase(), m)).collect();
                Ok((path, members))
            })
            .collect::<Result<_, CliError>>()?;
        Ok(Resolver { roots, archives })
    }

    /// `AssetResolver.read`: the winning location's bytes.
    fn read(&self, result: &Value) -> Result<Vec<u8>, String> {
        let winner = &result["winner"];
        let path = winner["path"].as_str().ok_or_else(|| result["path"].to_string())?;
        match winner["kind"].as_str() {
            Some("loose") => std::fs::read(path).map_err(|e| e.to_string()),
            _ => bsarchive_native::extract_one_impl(Path::new(path), winner["member"].as_str().unwrap_or_default()),
        }
    }

    fn loose_path(root: &Path, key: &str) -> Option<PathBuf> {
        let mut parts: Vec<&str> = key.split('/').collect();
        if parts.first().is_some_and(|p| root.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == *p)) {
            parts.remove(0);
        }
        let mut current = root.to_path_buf();
        for part in parts {
            let entries = if current.is_dir() { std::fs::read_dir(&current).ok()? } else { return None };
            current = entries.flatten().map(|e| e.path()).find(|p| {
                p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == part)
            })?;
        }
        current.is_file().then_some(current)
    }

    fn locations(&self, key: &str) -> Vec<Value> {
        let loose = self.roots.iter().rev().filter_map(|root| {
            Self::loose_path(root, key)
                .map(|p| json!({"kind": "loose", "path": p.display().to_string(), "root": root.display().to_string()}))
        });
        let archived = self.archives.iter().rev().filter_map(|(archive, members)| {
            members.get(key).map(|member| json!({"kind": "archive", "path": archive.display().to_string(), "member": member}))
        });
        loose.chain(archived).collect()
    }

    pub(super) fn resolve(&self, path: &str) -> Value {
        let key = match asset_key(path) {
            Ok(key) => key,
            Err(issue) => {
                return json!({"path": path, "status": "invalid_path", "locations": [], "winner": null, "issue": issue});
            }
        };
        let locations = self.locations(&key);
        let mut result = json!({
            "path": path, "asset_key": key, "status": if locations.is_empty() { "missing" } else { "available" },
            "locations": locations, "winner": locations.first().cloned().unwrap_or(Value::Null),
        });
        if locations.is_empty() {
            let trimmed = key.split('/').map(str::trim).collect::<Vec<_>>().join("/");
            let alternatives = if trimmed != key { self.locations(&trimmed) } else { vec![] };
            if !alternatives.is_empty() {
                result["status"] = json!("malformed_path");
                result["repair_candidate"] = json!(trimmed);
                result["repair_locations"] = json!(alternatives);
            }
        }
        result
    }

    /// Sets each collected asset's `status`; the count is of assets that resolve nowhere.
    pub(super) fn mark_missing(&self, assets: &mut [Value]) -> usize {
        let mut missing = 0;
        for asset in assets {
            let status = self.resolve(asset["source_path"].as_str().unwrap_or_default())["status"].clone();
            missing += usize::from(status != "available");
            asset["status"] = status;
        }
        missing
    }

    pub(super) fn describe(&self) -> Value {
        json!({
            "roots": self.roots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "archives": self.archives.iter().map(|(p, _)| p.display().to_string()).collect::<Vec<_>>(),
            "precedence": "Loose files before archives; later supplied roots/archives win. This describes the supplied configuration.",
        })
    }
}

/// `inspection.assets.asset_dependencies`: asset paths named by a NIF's string fields or a
/// BGSM/BGEM's texture slots.
fn asset_dependencies(suffix: &str, data: &[u8]) -> Result<Vec<(String, String)>, String> {
    const ROOTED: [&str; 12] = [".nif", ".hkx", ".kf", ".dds", ".bgsm", ".bgem", ".mat", ".pex", ".wav", ".xwm", ".fuz", ".swf"];
    fn walk(value: &NifValue, field: String, found: &mut Vec<(String, String)>) {
        match value {
            NifValue::String(text) | NifValue::Char(text) => {
                let ext = Path::new(&text.replace('\\', "/")).extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase()));
                if ext.is_some_and(|e| ROOTED.contains(&e.as_str())) {
                    found.push((text.clone(), field));
                }
            }
            NifValue::Struct(map) => map.iter().for_each(|(k, v)| walk(v, format!("{field}.{k}"), found)),
            NifValue::Array(items) => items.iter().enumerate().for_each(|(i, v)| walk(v, format!("{field}.{i}"), found)),
            _ => {}
        }
    }
    let mut found = vec![];
    if suffix == "nif" {
        let nif = NifFile::from_bytes(data, None).map_err(|e| e.to_string())?;
        for (index, block) in nif.blocks.iter().enumerate() {
            for (name, value) in &block.fields {
                walk(value, format!("blocks.{index}.fields.{name}"), &mut found);
            }
        }
    } else {
        let o = |v: &Option<String>| v.clone().unwrap_or_default();
        let slots: Vec<(&str, String)> = if suffix == "bgsm" {
            let m = materials_native::bgsm::parse(data).map_err(|e| e.to_string())?;
            vec![
                ("DiffuseTexture", m.DiffuseTexture.clone()), ("NormalTexture", m.NormalTexture.clone()),
                ("SmoothSpecTexture", m.SmoothSpecTexture.clone()), ("GreyscaleTexture", m.GreyscaleTexture.clone()),
                ("EnvmapTexture", o(&m.EnvmapTexture)), ("GlowTexture", o(&m.GlowTexture)),
                ("InnerLayerTexture", o(&m.InnerLayerTexture)), ("WrinklesTexture", o(&m.WrinklesTexture)),
                ("DisplacementTexture", o(&m.DisplacementTexture)), ("SpecularTexture", o(&m.SpecularTexture)),
                ("LightingTexture", o(&m.LightingTexture)), ("FlowTexture", o(&m.FlowTexture)),
                ("DistanceFieldAlphaTexture", o(&m.DistanceFieldAlphaTexture)), ("RootMaterialPath", m.RootMaterialPath.clone()),
            ]
        } else {
            let m = materials_native::bgem::parse(data).map_err(|e| e.to_string())?;
            vec![
                ("BaseTexture", m.BaseTexture.clone()), ("GrayscaleTexture", m.GrayscaleTexture.clone()),
                ("EnvmapTexture", m.EnvmapTexture.clone()), ("NormalTexture", m.NormalTexture.clone()),
                ("EnvmapMaskTexture", m.EnvmapMaskTexture.clone()), ("SpecularTexture", o(&m.SpecularTexture)),
                ("LightingTexture", o(&m.LightingTexture)), ("GlowTexture", o(&m.GlowTexture)),
                ("GlassRoughnessScratch", o(&m.GlassRoughnessScratch)), ("GlassDirtOverlay", o(&m.GlassDirtOverlay)),
            ]
        };
        for (slot, path) in slots {
            let path = path.trim_end_matches('\0');
            if !path.is_empty() {
                found.push((path.to_string(), slot.to_string()));
            }
        }
    }
    Ok(found)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct ExplainArgs {
    plugin_path: String,
    record_id: String,
    #[arg(long = "asset-root")]
    asset_roots: Vec<String>,
    #[arg(long = "archive")]
    archives: Vec<String>,
    #[arg(long = "master-search-path")]
    master_paths: Vec<String>,
    #[arg(long = "load-order")]
    load_order: Option<String>,
    #[arg(long, default_value = "2", allow_hyphen_values = true)]
    depth: String,
    #[arg(long = "max-records", default_value = "100", allow_hyphen_values = true)]
    max_records: String,
    #[arg(long = "max-assets", default_value = "500", allow_hyphen_values = true)]
    max_assets: String,
}

fn int_range(hint: &str, text: &str, min: i64) -> Result<usize, CliError> {
    let value = crate::commands::archive::parse_int(hint, text)?;
    if value < min {
        return Err(CliError::bad_parameter(hint, format!("{value} is not in the range x>={min}.")));
    }
    Ok(value as usize)
}

pub fn run_explain(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "explain", ExplainArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    let resolution = ResolutionArgs { asset_roots: &a.asset_roots, archives: &a.archives, master_paths: &a.master_paths, load_order: &a.load_order };
    check_resolution_paths(&resolution)?;
    let depth = int_range("'--depth'", &a.depth, 0)?;
    let max_records = int_range("'--max-records'", &a.max_records, 1)?;
    let max_assets = int_range("'--max-assets'", &a.max_assets, 1)?;
    let (mut graph, at) = open_graph(&ctx, &a.plugin_path, &resolution, true)?;
    let form_id = ids(&graph.plugins[at], std::slice::from_ref(&a.record_id))?[0];
    let mut matches: Vec<u32> = graph.index(at)?.iter().filter(|r| r.form_id == form_id).map(|r| r.form_id).collect();
    if matches.is_empty() {
        matches = graph.index(at)?.iter().filter(|r| r.form_id & 0xFF_FFFF == form_id & 0xFF_FFFF).map(|r| r.form_id).collect();
    }
    let [only] = matches.as_slice() else {
        return Err(CliError::failed(format!("Ambiguous record: {}; specify a raw FormID", a.record_id)));
    };
    let root_key = form_key(&graph.plugins[at], *only)?;
    let resolver = Resolver::new(&a.plugin_path, &a.asset_roots, &a.archives)?;
    let mut report = explain_record(&mut graph, &root_key, &resolver, depth, max_records, max_assets)?;
    report["load_order"] = json!(graph.plugins.iter().map(|p| p.name().to_string()).collect::<Vec<_>>());
    output(report, &ctx, None, false, &[])
}

fn explain_record(
    graph: &mut Graph,
    root_key: &str,
    resolver: &Resolver,
    depth: usize,
    max_records: usize,
    max_assets: usize,
) -> Result<Value, CliError> {
    let (mut records, mut edges, mut assets) = (vec![], vec![], vec![]);
    let mut issues: Vec<Value> = graph.issues.clone();
    let mut pending: std::collections::VecDeque<(String, usize)> = [(root_key.to_string(), 0)].into();
    let (mut seen, mut asset_seen): (HashSet<String>, HashSet<String>) = Default::default();
    let mut asset_pending: std::collections::VecDeque<(String, String, String)> = Default::default();
    let (mut truncated_records, mut truncated_assets) = (false, false);
    while let Some((key, level)) = pending.pop_front() {
        if seen.contains(&key.to_lowercase()) {
            continue;
        }
        if records.len() >= max_records {
            truncated_records = true;
            break;
        }
        seen.insert(key.to_lowercase());
        let versions = graph.resolve(&key)?;
        let Some((at, row)) = versions.last() else {
            issues.push(json!({"code": "UNRESOLVED_REFERENCE", "form_key": key}));
            continue;
        };
        let inspected = graph.inspect(*at, row.form_id)?.unwrap_or(json!({}));
        let record = inspected["record"].clone();
        let (bindings, vmad_issues) = vmad_bindings(&record);
        let has_vmad = record["fields"].as_array().is_some_and(|fields| {
            fields.iter().any(|f| f.get("VirtualMachineAdapter").is_some() || f.get("VMAD").is_some())
        });
        if has_vmad {
            issues.extend(vmad_issues.iter().map(|m| json!({"code": "INCOMPLETE_VMAD", "form_key": key, "message": m})));
        }
        let scripts = if has_vmad { bindings.clone() } else { vec![] };
        records.push(json!({
            "form_key": key, "signature": row.signature, "editor_id": row.editor_id,
            "winner": graph.plugins[*at].name(), "overrides": versions.iter().map(|(i, _)| graph.plugins[*i].name().to_string()).collect::<Vec<_>>(),
            "depth": level, "scripts": scripts,
        }));
        let mut targets = vec![];
        references(&record, "", &mut targets);
        for (field, target) in targets {
            edges.push(json!({"from": key, "to": target, "field": field, "followed": level < depth}));
            if level < depth {
                pending.push_back((target, level + 1));
            }
        }
        for asset in inspected["assets"].as_array().into_iter().flatten() {
            asset_pending.push_back((
                asset["path"].as_str().unwrap_or_default().to_string(),
                key.clone(),
                asset["field"].as_str().unwrap_or_default().to_string(),
            ));
        }
        for binding in &scripts {
            let script = binding["script"].as_str().unwrap_or_default().replace(':', "/");
            asset_pending.push_back((format!("scripts/{script}.pex"), key.clone(), binding["path"].as_str().unwrap_or_default().to_string()));
        }
    }
    while let Some((path, owner, field)) = asset_pending.pop_front() {
        let key = path.replace('\\', "/").to_lowercase();
        edges.push(json!({"from": owner, "to": key, "field": field, "kind": "asset"}));
        if asset_seen.contains(&key) {
            continue;
        }
        if assets.len() >= max_assets {
            truncated_assets = true;
            break;
        }
        asset_seen.insert(key.clone());
        let mut result = resolver.resolve(&path);
        let suffix = Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if result["status"] == "available" && ["nif", "bgsm", "bgem"].contains(&suffix.as_str()) {
            match resolver.read(&result).and_then(|data| asset_dependencies(&suffix, &data)) {
                Ok(found) => {
                    for (dependency, field) in found {
                        asset_pending.push_back((dependency, key.clone(), field));
                    }
                }
                Err(error) => {
                    result["inspection_error"] = json!(error);
                    issues.push(json!({"code": "ASSET_PARSE_FAILED", "path": path, "message": error}));
                }
            }
        }
        assets.push(result);
    }
    Ok(json!({
        "root": root_key, "records": records, "edges": edges, "assets": assets, "issues": issues,
        "limits": {"record_depth": depth, "max_records": max_records, "max_assets": max_assets,
            "records_truncated": truncated_records, "assets_truncated": truncated_assets},
        "resolution": resolver.describe(),
    }))
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct PlacedModelsArgs {
    plugin_path: String,
    #[arg(long)]
    cell: Option<String>,
    #[arg(long = "base-type")]
    base_types: Vec<String>,
    #[arg(long = "fail-on-missing")]
    fail_on_missing: bool,
    #[arg(long = "asset-root")]
    asset_roots: Vec<String>,
    #[arg(long = "archive")]
    archives: Vec<String>,
    #[arg(long = "master-search-path")]
    master_paths: Vec<String>,
    #[arg(long = "load-order")]
    load_order: Option<String>,
}

struct Placement {
    signature: String,
    form_id: u32,
    group_type: Option<i64>,
}

fn placements(plugin: &Plugin, cell: &Option<String>) -> Result<Vec<Placement>, CliError> {
    if let Some(cell) = cell {
        let cell_id = super::resolve_cell_raw_form_id(plugin, cell)?;
        let text = rt::plugin_handle_collect_cell_children_json(plugin.handle(), cell_id).map_err(esp_error)?;
        let children: Vec<Value> = serde_json::from_str(&text).map_err(json_error)?;
        return Ok(children
            .iter()
            .map(|c| Placement {
                signature: c["signature"].as_str().unwrap_or_default().to_string(),
                form_id: c["form_id"].as_u64().unwrap_or(0) as u32,
                group_type: c["group_type"].as_i64(),
            })
            .collect());
    }
    let signatures: Vec<String> = PLACED_SIGNATURES.iter().map(|s| s.to_string()).collect();
    let rows = catalog(plugin, &signatures)?;
    Ok(rows.into_iter().map(|r| Placement { signature: r.signature, form_id: r.form_id, group_type: None }).collect())
}

/// `placed_rows`: one row per placement with its base record and resolved models; with
/// `collision`, also the placement transform and each model's decoded collision.
fn placed_rows(
    graph: &mut Graph,
    at: usize,
    placed: Vec<Placement>,
    resolver: &Resolver,
    base_types: &[String],
    collision: bool,
) -> Result<Vec<Value>, CliError> {
    let mut cache: HashMap<Option<String>, Value> = HashMap::new();
    let mut collision_cache: HashMap<String, Value> = HashMap::new();
    let mut rows: Vec<Value> = vec![];
    for placement in placed {
        if !PLACED_SIGNATURES.contains(&placement.signature.as_str()) {
            continue;
        }
        let inspected = graph.inspect(at, placement.form_id)?.unwrap_or(json!({}));
        let base_key = match inspected["base_form_id"].as_u64().filter(|id| *id != 0) {
            Some(raw) => Some(form_key(&graph.plugins[at], raw as u32)?),
            None => None,
        };
        if !cache.contains_key(&base_key) {
            let versions = match &base_key {
                Some(key) => graph.resolve(key)?,
                None => vec![],
            };
            let base = if let Some((source, summary)) = versions.last() {
                let models = graph.inspect(*source, summary.form_id)?.unwrap_or(json!({}));
                let resolved: Vec<Value> = models["assets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|asset| ["MODL", "MOD2", "MOD3", "MOD4", "MOD5"].contains(&asset["field"].as_str().unwrap_or_default()))
                    .map(|asset| resolver.resolve(asset["path"].as_str().unwrap_or_default()))
                    .collect();
                let statuses: HashSet<&str> = resolved.iter().filter_map(|r| r["status"].as_str()).collect();
                let status = ["invalid_path", "missing", "malformed_path"]
                    .into_iter()
                    .find(|s| statuses.contains(s))
                    .unwrap_or(if resolved.is_empty() { "no_model_path" } else { "available" });
                json!({"form_key": base_key, "signature": summary.signature, "editor_id": summary.editor_id,
                    "winner": graph.plugins[*source].name(), "models": resolved, "status": status})
            } else {
                json!({"form_key": base_key, "signature": null, "editor_id": null, "models": [],
                    "status": if base_key.is_some() { "unresolved_base" } else { "missing_base" }})
            };
            cache.insert(base_key.clone(), base);
        }
        let base = cache[&base_key].clone();
        if !base_types.is_empty() && base["signature"].as_str().is_some_and(|s| !base_types.iter().any(|t| t == s)) {
            continue;
        }
        let mut row = json!({"form_key": form_key(&graph.plugins[at], placement.form_id)?, "signature": placement.signature,
            "group_type": placement.group_type, "base": base, "status": base["status"]});
        if collision {
            let fields = named_fields(&inspected["record"])["fields"].clone();
            let wanted = ["DATA", "Placement", "Position", "Rotation", "XSCL", "Scale"];
            row["placement"] = Value::Object(
                fields.as_object().into_iter().flatten().filter(|(k, _)| wanted.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
            );
            let mut reports = vec![];
            for model in base["models"].as_array().into_iter().flatten() {
                let key = model["path"].as_str().unwrap_or_default().to_string();
                if !collision_cache.contains_key(&key) {
                    let report = if model["status"] == "available" {
                        match resolver.read(model).and_then(|data| collision::collision_report_bytes(&data)) {
                            Ok(report) => report,
                            Err(error) => json!({"complete": false, "issues": [{"message": error}]}),
                        }
                    } else {
                        json!({"complete": false, "issues": [{"message": model["status"]}]})
                    };
                    collision_cache.insert(key.clone(), report);
                }
                let mut entry = Map::new();
                entry.insert("model".into(), json!(key));
                entry.extend(collision_cache[&key].as_object().cloned().unwrap_or_default());
                reports.push(Value::Object(entry));
            }
            row["collision"] = Value::Array(reports);
        }
        rows.push(row);
    }
    Ok(rows)
}

pub fn run_placed_models(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "placed-models", PlacedModelsArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    let resolution = ResolutionArgs { asset_roots: &a.asset_roots, archives: &a.archives, master_paths: &a.master_paths, load_order: &a.load_order };
    check_resolution_paths(&resolution)?;
    let base_types = types(&a.base_types)?;
    let (mut graph, at) = open_graph(&ctx, &a.plugin_path, &resolution, true)?;
    let resolver = Resolver::new(&a.plugin_path, &a.asset_roots, &a.archives)?;
    let placed = placements(&graph.plugins[at], &a.cell)?;
    let rows = placed_rows(&mut graph, at, placed, &resolver, &base_types, false)?;
    let mut bases: Vec<Value> = vec![];
    let mut position: HashMap<String, usize> = HashMap::new();
    for row in &rows {
        let key = row["base"]["form_key"].as_str().unwrap_or("<missing>").to_string();
        let slot = *position.entry(key).or_insert_with(|| {
            let mut base = row["base"].clone();
            base["placement_count"] = json!(0);
            base["sample_placements"] = json!([]);
            bases.push(base);
            bases.len() - 1
        });
        let count = bases[slot]["placement_count"].as_i64().unwrap_or(0) + 1;
        bases[slot]["placement_count"] = json!(count);
        let samples = bases[slot]["sample_placements"].as_array_mut().expect("samples");
        if samples.len() < 10 {
            samples.push(row["form_key"].clone());
        }
    }
    let mut status_counts = Map::new();
    for base in &bases {
        let status = base["status"].as_str().unwrap_or_default().to_string();
        let count = status_counts.get(&status).and_then(Value::as_i64).unwrap_or(0) + 1;
        status_counts.insert(status, json!(count));
    }
    let failed = !graph.issues.is_empty() || bases.iter().any(|b| b["status"] != "available");
    let report = json!({
        "records": bases,
        "summary": {"bases": bases.len(), "placements": bases.iter().map(|b| b["placement_count"].as_i64().unwrap_or(0)).sum::<i64>(),
            "status_counts": status_counts},
        "plugin": resolve_path(&a.plugin_path).display().to_string(),
        "cell": a.cell, "issues": graph.issues, "resolution": resolver.describe(),
    });
    output(report, &ctx, Some("records"), false, &[])?;
    if a.fail_on_missing && failed {
        std::process::exit(1);
    }
    Ok(())
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct QuestStatusArgs {
    plugin_path: String,
    quest_ids: Vec<String>,
    #[arg(long = "ids-file")]
    ids_file: Option<String>,
    #[arg(long = "all-quests")]
    all_quests: bool,
    #[arg(long = "source-root", required = true)]
    source_roots: Vec<String>,
    #[arg(long = "base-root")]
    base_roots: Vec<String>,
    #[arg(long = "pending-root")]
    pending_roots: Vec<String>,
}

pub fn run_quest_status(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "quest-status", QuestStatusArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    if let Some(file) = &a.ids_file {
        check_existing("'--ids-file'", file, true, false)?;
    }
    for (hint, roots) in [("'--source-root'", &a.source_roots), ("'--base-root'", &a.base_roots), ("'--pending-root'", &a.pending_roots)] {
        for root in roots {
            check_existing(hint, root, false, true)?;
        }
    }
    let mut queries = a.quest_ids.clone();
    if let Some(file) = &a.ids_file {
        let text = std::fs::read_to_string(file).map_err(CliError::io)?;
        queries.extend(text.trim_start_matches('\u{feff}').lines().map(|l| l.split('#').next().unwrap_or_default().trim().to_string()));
        queries.retain(|q| !q.is_empty());
    }
    if queries.is_empty() && !a.all_quests {
        return Err(CliError::usage("Pass quest IDs, --ids-file or --all-quests"));
    }
    let plugin = open(&a.plugin_path, &ctx)?;
    let mut base_roots = a.base_roots.clone();
    if base_roots.is_empty() {
        // Without vanilla sources every Default* script the plugin reuses from the game reads as missing.
        let base = super::super::check::game_data_dir(plugin.game().unwrap_or(&ctx.game)).map(|d| d.join("Scripts/Source/Base"));
        base_roots.extend(base.filter(|d| d.is_dir()).map(|d| d.to_string_lossy().into_owned()));
    }
    let mut auditor = quest_status::QuestStatusAudit::new(&plugin, &a.source_roots, &base_roots, &a.pending_roots)?;
    if a.all_quests {
        let own = format!("{}:", plugin.name().to_lowercase());
        queries.extend(
            auditor
                .rows()
                .iter()
                .filter(|r| r.signature == "QUST" && r.form_key.to_lowercase().starts_with(&own))
                .filter_map(|r| r.form_key.split_once(':').map(|(_, id)| id.to_string())),
        );
    }
    let mut seen = HashSet::new();
    let mut audited = vec![];
    for query in queries.into_iter().filter(|q| seen.insert(q.clone())) {
        audited.push(auditor.audit(&query)?);
    }
    let mut report = select_rows(&audited, &ctx.report)?;
    let shown = |roots: &[String]| roots.iter().map(|r| py_path(r)).collect::<Vec<_>>();
    let meta = vec![
        ("plugin", json!(resolve_path(&a.plugin_path).display().to_string())),
        ("game", json!(plugin.game())),
        ("source_roots", json!(shown(&a.source_roots))),
        ("base_roots", json!(shown(&base_roots))),
        ("pending_roots", json!(shown(&a.pending_roots))),
        ("runtime_reachability", json!("not_proven")),
    ];
    queried(&mut report, meta, &ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CellCollisionArgs {
    plugin_path: String,
    cell: String,
    #[arg(long = "base-type")]
    base_types: Vec<String>,
    #[arg(long = "asset-root")]
    asset_roots: Vec<String>,
    #[arg(long = "archive")]
    archives: Vec<String>,
    #[arg(long = "master-search-path")]
    master_paths: Vec<String>,
    #[arg(long = "load-order")]
    load_order: Option<String>,
}

pub fn run_cell_collision(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "cell-collision", CellCollisionArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    let resolution = ResolutionArgs { asset_roots: &a.asset_roots, archives: &a.archives, master_paths: &a.master_paths, load_order: &a.load_order };
    check_resolution_paths(&resolution)?;
    let base_types = types(&a.base_types)?;
    let (mut graph, at) = open_graph(&ctx, &a.plugin_path, &resolution, true)?;
    let resolver = Resolver::new(&a.plugin_path, &a.asset_roots, &a.archives)?;
    let placed = placements(&graph.plugins[at], &Some(a.cell.clone()))?;
    let rows = placed_rows(&mut graph, at, placed, &resolver, &base_types, true)?;
    let mut report = select_rows(&rows, &ctx.report)?;
    let meta = vec![
        ("plugin", json!(resolve_path(&a.plugin_path).display().to_string())),
        ("cell", json!(a.cell)),
        ("issues", json!(graph.issues)),
        ("resolution", resolver.describe()),
    ];
    queried(&mut report, meta, &ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct QuestPapyrusArgs {
    plugin_path: String,
    #[arg(required = true)]
    quest_ids: Vec<String>,
    #[arg(long = "source-root", required = true)]
    source_roots: Vec<String>,
    #[arg(long = "generated-source-root")]
    generated_roots: Vec<String>,
    #[arg(long = "asset-root")]
    asset_roots: Vec<String>,
    #[arg(long = "archive")]
    archives: Vec<String>,
    #[arg(long = "master-search-path")]
    master_paths: Vec<String>,
    #[arg(long = "load-order")]
    load_order: Option<String>,
    #[arg(long = "max-records", default_value = "10000", allow_hyphen_values = true)]
    max_records: String,
    #[arg(long = "max-scripts", default_value = "10000", allow_hyphen_values = true)]
    max_scripts: String,
    #[arg(long = "fail-on-incomplete")]
    fail_on_incomplete: bool,
}

pub fn run_quest_papyrus(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "quest-papyrus", QuestPapyrusArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    for root in a.source_roots.iter() {
        check_existing("'--source-root'", root, false, true)?;
    }
    for root in a.generated_roots.iter() {
        check_existing("'--generated-source-root'", root, false, true)?;
    }
    let resolution = ResolutionArgs { asset_roots: &a.asset_roots, archives: &a.archives, master_paths: &a.master_paths, load_order: &a.load_order };
    check_resolution_paths(&resolution)?;
    let max_records = int_range("'--max-records'", &a.max_records, 0)?;
    let max_scripts = int_range("'--max-scripts'", &a.max_scripts, 0)?;
    let (mut graph, at) = open_graph(&ctx, &a.plugin_path, &resolution, true)?;
    let form_ids = ids(&graph.plugins[at], &a.quest_ids)?;
    let mut keys: Vec<String> = vec![];
    for form_id in form_ids {
        let key = form_key(&graph.plugins[at], form_id)?;
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    for key in &keys {
        if graph.resolve(key)?.last().is_none_or(|(_, row)| row.signature != "QUST") {
            return Err(CliError::failed("All requested records must be quests (QUST)"));
        }
    }
    let sources = papyrus_sources::PapyrusSources::new(&a.source_roots, &a.generated_roots);
    let resolver = Resolver::new(&a.plugin_path, &a.asset_roots, &a.archives)?;
    let mut rows = vec![];
    {
        let mut auditor = quest_papyrus::QuestPapyrusAudit::new(&mut graph, &sources, &resolver, max_records, max_scripts);
        for key in &keys {
            rows.push(auditor.audit(key)?);
        }
    }
    if let Some(destination) = ctx.report.output.as_deref().filter(|d| !d.is_empty()) {
        let target = resolve_path(destination);
        let mut inputs: HashSet<PathBuf> = graph.plugins.iter().filter_map(|p| p.file_path().map(|f| resolve_path(&f.to_string_lossy()))).collect();
        for entries in sources.files.values().chain(sources.generated.values()) {
            inputs.extend(entries.iter().map(|(_, p)| p.clone()));
        }
        for row in &rows {
            for script in row["scripts"].as_array().into_iter().flatten() {
                for location in script["output"]["resolution"]["locations"].as_array().into_iter().flatten() {
                    inputs.insert(resolve_path(location["path"].as_str().unwrap_or_default()));
                }
            }
        }
        if inputs.contains(&target) {
            return Err(CliError::bad_parameter(
                "--output",
                "Report output must differ from inspected plugin, source and script output files",
            ));
        }
    }
    let items = ctx.report.items.clone().filter(|i| !i.is_empty());
    let complete = rows.iter().all(|row| row["complete"] == json!(true));
    // Moved, not cloned, and dropped before rendering: one closure report can be 100+ MB of JSON.
    let selected: Vec<Value> = match items.as_deref() {
        None => std::mem::take(&mut rows),
        Some("stages") => rows
            .iter()
            .flat_map(|row| {
                array_of_value(row, "quests").flat_map(move |quest| {
                    array_of_value(quest, "stages").map(move |stage| {
                        let mut out = Map::new();
                        out.insert("root_quest".into(), row["quest"].clone());
                        out.insert("quest".into(), quest["quest"].clone());
                        out.extend(stage.as_object().cloned().unwrap_or_default());
                        Value::Object(out)
                    })
                })
            })
            .collect(),
        Some(kind @ ("scripts" | "bindings" | "stage_producers" | "records" | "edges" | "issues")) => rows
            .iter()
            .flat_map(|row| {
                array_of_value(row, kind).map(move |entry| {
                    let mut out = Map::new();
                    out.insert("root_quest".into(), row["quest"].clone());
                    out.extend(entry.as_object().cloned().unwrap_or_default());
                    Value::Object(out)
                })
            })
            .collect(),
        Some(_) => {
            return Err(CliError::bad_parameter(
                "--items",
                "Choose scripts, bindings, stages, stage_producers, records, edges or issues",
            ));
        }
    };
    let mut report = select_rows(&selected, &ctx.report)?;
    drop((selected, rows));
    if let Some(items) = &items {
        report["meta"]["items"] = json!(items);
    }
    let shown = |roots: &[PathBuf]| roots.iter().map(|r| r.display().to_string()).collect::<Vec<_>>();
    let meta = vec![
        ("schema_version", json!(1)),
        ("plugin", json!(resolve_path(&a.plugin_path).display().to_string())),
        ("game", json!(graph.plugins[at].game())),
        ("complete", json!(complete)),
        ("scope", json!("Static record references, reverse QUST references, DIAL children, PSC dependencies and literal form lookups")),
        ("runtime_reachability", json!("not_proven")),
        ("bytecode_matches_source", json!("unverified")),
        ("source_roots", json!(shown(&sources.roots))),
        ("generated_source_roots", json!(shown(&sources.generated_roots))),
        ("load_order", json!(graph.plugins.iter().map(|p| p.file_path().map(|f| f.display().to_string())).collect::<Vec<_>>())),
        ("resolution", resolver.describe()),
    ];
    queried(&mut report, meta, &ctx)?;
    if a.fail_on_incomplete && !complete {
        std::process::exit(1);
    }
    Ok(())
}

fn array_of_value<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_missing_stamps_each_asset_and_counts_the_unresolved() {
        let root = tempfile::tempdir().unwrap();
        let rover = root.path().join("Meshes/Actors/RoverA");
        std::fs::create_dir_all(&rover).unwrap();
        std::fs::write(rover.join("Rev8.nif"), b"x").unwrap();
        let resolver = Resolver::new("unused.esm", &[root.path().display().to_string()], &[]).unwrap();
        let mut assets = vec![
            json!({"source_path": r"actors\rovera\rev8.nif"}),
            json!({"source_path": "Actors/RoverA/Turret.nif"}),
        ];
        assert_eq!(resolver.mark_missing(&mut assets), 1);
        assert_eq!(assets[0]["status"], "available");
        assert_eq!(assets[1]["status"], "missing");
    }
}
