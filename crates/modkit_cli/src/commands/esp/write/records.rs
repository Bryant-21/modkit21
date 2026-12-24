use super::args::{Pos, Spec};
use super::io::*;
use crate::commands::GroupArgs;
use crate::error::CliError;
use crate::output::Ctx;
use esp_authoring_core::plugin_api::{Plugin, RecordSummary};
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::record_types::record_type_signature;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::io::Read;

const MERGE_RECORD_CAP: usize = 100;

pub fn set_record(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path"), Pos::One("source")]).val("--type").dry_run_output().loader();
    let Some(run) = begin(args, ctx, &["set-record"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let text = match p.pos("source") {
        "-" => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf).map_err(CliError::io)?;
            buf
        }
        path => std::fs::read_to_string(path).map_err(CliError::io)?,
    };
    let data: Value = serde_json::from_str(&text).map_err(|e| fail(format!("Invalid record JSON: {e}")))?;
    let single = data.is_object();
    let mut records = match data {
        Value::Object(_) => vec![data],
        Value::Array(items) if items.iter().all(Value::is_object) => items,
        Value::Array(_) => return Err(fail("Record JSON array must contain only objects.")),
        _ => return Err(fail("Record JSON must be an object or an array of objects.")),
    };
    let dry_run = p.flag("dry_run");
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let mut results = vec![];
    for record in &mut records {
        results.push(upsert_authoring(&plugin, record, p.val("type"), dry_run)?);
    }
    if !results.is_empty() && !dry_run {
        save(&mut plugin, &target, false)?;
    }
    let output_field = if dry_run { Value::Null } else { json!(shown) };
    let payload = if single {
        let first = &results[0];
        let mut payload = json!({
            "plugin": plugin.name(),
            "signature": first["signature"],
            "upserted": first["upserted"],
            "created": first["created"],
            "output": output_field,
        });
        if dry_run {
            payload["dry_run"] = json!(true);
        }
        payload
    } else {
        json!({
            "plugin": plugin.name(),
            "count": results.len(),
            "created": results.iter().filter(|r| r["created"] == json!(true)).count(),
            "dry_run": dry_run,
            "output": output_field,
            "records": results,
        })
    };
    emit(payload, ctx)
}

fn upsert_authoring(plugin: &Plugin, record: &mut Value, record_type: Option<&str>, dry_run: bool) -> Result<Value, CliError> {
    let fid_text = record.get("form_id").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let mut existing = fid_text
        .split(':')
        .next()
        .and_then(py_hex)
        .map(|v| (v & 0x00FF_FFFF) as u32)
        .filter(|v| *v != 0);
    if existing.is_none()
        && let Some(eid) = record.get("eid").and_then(Value::as_str).filter(|e| !e.is_empty())
    {
        existing = resolve_record_id(plugin, eid)?.filter(|v| *v != 0);
    }
    let summary = match existing {
        Some(fid) => plugin.record_summary(fid).map_err(esp_err)?,
        None => None,
    };
    if let Some(record_type) = record_type {
        record["signature"] = json!(record_type_signature(record_type).map_err(esp_err)?);
    }
    let has_signature = record.get("signature").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    if !has_signature {
        match summary.as_ref().filter(|s| !s.signature.is_empty()) {
            Some(existing) => record["signature"] = json!(existing.signature),
            None => return Err(fail("record type required for a new record (pass --type, e.g. --type WEAP).")),
        }
    }
    let upserted = if dry_run {
        match record.get("eid").and_then(Value::as_str).filter(|e| !e.is_empty()) {
            Some(eid) => json!(eid),
            None if !fid_text.is_empty() => json!(fid_text),
            None => Value::Null,
        }
    } else {
        json!(plugin.upsert_authoring_record(record).map_err(esp_err)?)
    };
    Ok(json!({"signature": record["signature"], "created": summary.is_none(), "upserted": upserted}))
}

pub fn delete_record(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec =
        Spec::new(vec![Pos::One("plugin_path"), Pos::One("record_id")]).flag("--cascade").dry_run_output().loader();
    let Some(run) = begin(args, ctx, &["delete-record"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let record_id = p.pos("record_id");
    let Some(form_id) = resolve_record_id(&plugin, record_id)? else {
        return emit(json!({"error": format!("not a FormID or EditorID: {record_id}")}), ctx);
    };
    let Some(found) = plugin.record_summary(form_id).map_err(esp_err)? else {
        return emit(json!({"error": format!("record not found: {record_id}")}), ctx);
    };
    // The native delete matches full load-order FormIDs.
    let full_form_id = found.form_id;
    let dry_run = p.flag("dry_run");
    let mut report = None;
    if !dry_run {
        let result = rt::plugin_handle_delete_records_native(plugin.handle(), vec![full_form_id], p.flag("cascade"))
            .map_err(esp_err)?;
        if result.0 != 1 {
            return emit(json!({"error": format!("failed to remove record: {record_id}")}), ctx);
        }
        report = Some(result);
        save(&mut plugin, &target, false)?;
    }
    let mut result = json!({
        "plugin": plugin.name(),
        "deleted": record_id,
        "form_id": hex6(form_id),
        "dry_run": dry_run,
        "output": if dry_run { Value::Null } else { json!(shown) },
    });
    if let (true, Some((_, modified, removed))) = (p.flag("cascade"), report) {
        result["cascade"] = json!({"records_modified": modified, "refs_removed": removed});
    }
    emit(result, ctx)
}

fn two_plugins(p: &super::args::Parsed, game: &str) -> Result<(Plugin, Plugin, std::path::PathBuf, String), CliError> {
    let source_text = p.pos("source_plugin");
    let target_text = p.pos("target_plugin");
    let src = std::path::PathBuf::from(source_text);
    let dst = std::path::PathBuf::from(target_text);
    if !src.is_file() {
        return Err(fail(format!("Source plugin not found: {}", py_path(source_text))));
    }
    if !dst.is_file() {
        return Err(fail(format!("Target plugin not found: {}", py_path(target_text))));
    }
    let (out, shown) = target_of(p, target_text);
    Ok((load_plugin(&src, game, p)?, load_plugin(&dst, game, p)?, out, shown))
}

fn copy_entry(summary: &RecordSummary) -> Map<String, Value> {
    let mut entry = Map::new();
    entry.insert("editor_id".into(), json!(summary.editor_id));
    entry.insert("source_form_id".into(), json!(hex6(summary.form_id)));
    entry
}

pub fn copy_record(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("source_plugin"), Pos::One("target_plugin"), Pos::Optional("record_id")])
        .val("--match")
        .search()
        .flag("--override")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["copy-record"], spec)? else { return Ok(()) };
    let p = &run.p;
    if p.opt_pos("record_id").is_some() == p.val("match").is_some() {
        return Err(fail("Provide exactly one of RECORD_ID or --match."));
    }
    let (source, mut dest, out, shown) = two_plugins(p, &run.game)?;
    let source_ids: Vec<u32> = if let Some(record_id) = p.opt_pos("record_id") {
        let found = match resolve_record_id(&source, record_id)? {
            Some(fid) => source.record_summary(fid).map_err(esp_err)?.map(|_| fid),
            None => None,
        };
        let Some(fid) = found else {
            return emit(json!({"error": format!("record not found in source: {record_id}")}), ctx);
        };
        vec![fid]
    } else {
        search(&source, p.val("match").unwrap_or_default(), p)?.into_iter().map(|h| h.form_id).collect()
    };
    let (dry_run, override_mode) = (p.flag("dry_run"), p.flag("override"));
    let mut copied = vec![];
    for fid in source_ids {
        let Some(summary) = source.record_summary(fid).map_err(esp_err)? else { continue };
        let mut entry = copy_entry(&summary);
        if !dry_run {
            let result = if override_mode { dest.copy_override(&source, summary.form_id) } else { dest.copy_record(&source, summary.form_id) };
            let Some(new) = result.map_err(esp_err)? else { continue };
            entry.insert("new_form_id".into(), json!(hex6(new.form_id)));
        }
        copied.push(Value::Object(entry));
    }
    if !copied.is_empty() && !dry_run {
        save(&mut dest, &out, false)?;
    }
    emit(
        json!({
            "source": source.name(),
            "target": dest.name(),
            "copied": copied.len(),
            "override": override_mode,
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
            "records": copied,
        }),
        ctx,
    )
}

pub fn copy(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("source_plugin"), Pos::One("target_plugin"), Pos::One("record_id")])
        .val("--mode")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["copy"], spec)? else { return Ok(()) };
    let p = &run.p;
    let mode = p.val("mode").unwrap_or("new");
    crate::commands::archive::check_choice("'--mode'", mode, &["new", "override"])?;
    let (source, mut dest, out, shown) = two_plugins(p, &run.game)?;
    let record_id = p.pos("record_id");
    let summary = match resolve_record_id(&source, record_id)? {
        Some(fid) => source.record_summary(fid).map_err(esp_err)?,
        None => None,
    };
    let Some(summary) = summary else {
        return emit(json!({"error": format!("record not found in source: {record_id}")}), ctx);
    };
    let mut entry = copy_entry(&summary);
    let dry_run = p.flag("dry_run");
    if !dry_run {
        let result = if mode == "override" { dest.copy_override(&source, summary.form_id) } else { dest.copy_record(&source, summary.form_id) };
        let copied = match result {
            Ok(copied) => copied,
            Err(esp_authoring_core::error::EspError::Value(message)) => {
                return emit(json!({"error": message}), ctx);
            }
            Err(other) => return Err(esp_err(other)),
        };
        let Some(new) = copied else {
            return emit(json!({"error": format!("copy failed for record: {record_id}")}), ctx);
        };
        entry.insert("new_form_id".into(), json!(hex6(new.form_id)));
        save(&mut dest, &out, false)?;
    }
    emit(
        json!({
            "source": source.name(),
            "target": dest.name(),
            "mode": mode,
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
            "record": entry,
        }),
        ctx,
    )
}

pub fn merge(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("source_plugin"), Pos::One("target_plugin")])
        .val("--mode")
        .val("--match")
        .search()
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["merge"], spec)? else { return Ok(()) };
    let p = &run.p;
    let mode = p.val("mode").unwrap_or("new");
    crate::commands::archive::check_choice("'--mode'", mode, &["new", "override"])?;
    let (source, mut dest, out, shown) = two_plugins(p, &run.game)?;
    let source_ids: Vec<u32> = match p.val("match") {
        Some(pattern) => search(&source, pattern, p)?.into_iter().map(|h| h.form_id).collect(),
        None => {
            let signatures = p.val("type").map(|t| vec![t.to_string()]);
            rt::plugin_handle_record_form_ids_native(source.handle(), signatures).map_err(esp_err)?
        }
    };
    let (dry_run, override_mode) = (p.flag("dry_run"), mode == "override");
    let mut copied = vec![];
    for fid in source_ids {
        let Some(summary) = source.record_summary(fid).map_err(esp_err)? else { continue };
        let mut entry = copy_entry(&summary);
        if !dry_run {
            let result = if override_mode { dest.copy_override(&source, summary.form_id) } else { dest.copy_record(&source, summary.form_id) };
            let Some(new) = result.map_err(esp_err)? else { continue };
            entry.insert("new_form_id".into(), json!(hex6(new.form_id)));
        }
        copied.push(Value::Object(entry));
    }
    if !copied.is_empty() && !dry_run {
        save(&mut dest, &out, false)?;
    }
    emit(
        json!({
            "source": source.name(),
            "target": dest.name(),
            "mode": mode,
            "merged": copied.len(),
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
            "records": copied.iter().take(MERGE_RECORD_CAP).collect::<Vec<_>>(),
            "records_truncated": copied.len().saturating_sub(MERGE_RECORD_CAP),
        }),
        ctx,
    )
}

/// Python `==` on JSON values, where 1 == 1.0.
fn py_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

pub fn set_field(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .req("--match")
        .search()
        .req("--field")
        .req("--value")
        .flag("--add-missing")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["set-field"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let value_text = p.val("value").unwrap_or_default();
    let value: Value = serde_json::from_str(value_text).unwrap_or_else(|_| json!(value_text));
    let field = p.val("field").unwrap_or_default();
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let matches = search(&plugin, p.val("match").unwrap_or_default(), p)?;
    let (dry_run, add_missing) = (p.flag("dry_run"), p.flag("add_missing"));
    let mut changes = vec![];
    for hit in &matches {
        let Some(mut record) = plugin.read_authoring_record(hit.form_id, false).map_err(esp_err)? else { continue };
        let Some(fields) = record.get_mut("fields").and_then(Value::as_array_mut) else { continue };
        let (mut found, mut changed, mut old_values) = (false, false, vec![]);
        for item in fields.iter_mut() {
            if let Some(map) = item.as_object_mut().filter(|m| m.len() == 1 && m.contains_key(field)) {
                found = true;
                old_values.push(map[field].clone());
                if !py_equal(&map[field], &value) {
                    map.insert(field.to_string(), value.clone());
                    changed = true;
                }
            }
        }
        if !found && add_missing {
            fields.push(Value::Object(Map::from_iter([(field.to_string(), value.clone())])));
            changed = true;
        }
        if !changed {
            continue;
        }
        changes.push(json!({
            "form_id": hex6(hit.form_id),
            "editor_id": hit.editor_id,
            "old": old_values.first().cloned().unwrap_or(Value::Null),
            "added": !found,
        }));
        if !dry_run {
            record["signature"] = json!(hit.signature);
            plugin.upsert_authoring_record(&record).map_err(esp_err)?;
        }
    }
    if !changes.is_empty() && !dry_run {
        save(&mut plugin, &target, false)?;
    }
    emit(
        json!({
            "plugin": plugin.name(),
            "field": field,
            "value": value,
            "matched": matches.len(),
            "modified": changes.len(),
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
            "changes": changes,
        }),
        ctx,
    )
}

pub fn delete_matching(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")]).req("--match").search().flag("--cascade").dry_run_output().loader();
    let Some(run) = begin(args, ctx, &["delete-matching"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let matches = search(&plugin, p.val("match").unwrap_or_default(), p)?;
    let deleted: Vec<Value> =
        matches.iter().map(|m| json!({"form_id": hex6(m.form_id), "editor_id": m.editor_id})).collect();
    let (dry_run, cascade) = (p.flag("dry_run"), p.flag("cascade"));
    let mut report = None;
    if !deleted.is_empty() && !dry_run {
        let ids = matches.iter().map(|m| m.form_id).collect();
        report = Some(rt::plugin_handle_delete_records_native(plugin.handle(), ids, cascade).map_err(esp_err)?);
        save(&mut plugin, &target, false)?;
    }
    let (removed, modified, refs) = report.unwrap_or((0, 0, 0));
    let mut result = json!({
        "plugin": plugin.name(),
        "matched": matches.len(),
        "deleted": if dry_run { deleted.len() } else { removed },
        "dry_run": dry_run,
        "output": if dry_run { Value::Null } else { json!(shown) },
        "records": deleted,
    });
    if cascade {
        result["cascade"] = json!({"records_modified": modified, "refs_removed": refs});
    }
    emit(result, ctx)
}

/// Python `re.sub` replacement text as a `regex` replacement: `\1` and `\g<1>` become `${1}`, `$` is literal.
fn python_replacement(text: &str) -> String {
    let group = Regex::new(r"\\g<(\w+)>|\\(\d+)").expect("static pattern");
    let escaped = text.replace('$', "$$");
    group
        .replace_all(&escaped, |c: &regex::Captures| format!("${{{}}}", c.get(1).or(c.get(2)).map_or("", |m| m.as_str())))
        .into_owned()
}

type EidTransform = Box<dyn Fn(&str) -> String>;

fn eid_transformer(p: &super::args::Parsed, match_count: usize) -> Result<EidTransform, CliError> {
    let (prefix, regex_sub, rename_to) = (p.val("prefix"), p.val("regex_sub"), p.val("to"));
    if [prefix, regex_sub, rename_to].iter().filter(|o| o.is_some()).count() != 1 {
        return Err(fail("rename needs exactly one of --prefix, --regex-sub, or --to."));
    }
    if let Some(to) = rename_to {
        if match_count > 1 {
            return Err(fail(format!("--to renames a single record, but {match_count} matched. Use --prefix or --regex-sub.")));
        }
        let to = to.to_string();
        return Ok(Box::new(move |_| to.clone()));
    }
    if let Some(spec) = prefix {
        let Some((old, new)) = spec.split_once('=') else { return Err(fail("--prefix must be OLD=NEW.")) };
        if old.is_empty() {
            return Err(fail("--prefix OLD part must be non-empty."));
        }
        let (old, new) = (old.to_string(), new.to_string());
        return Ok(Box::new(move |eid| match eid.strip_prefix(old.as_str()) {
            Some(rest) => format!("{new}{rest}"),
            None => eid.to_string(),
        }));
    }
    let spec = regex_sub.unwrap_or_default();
    let Some((pattern, replacement)) = spec.split_once('=') else {
        return Err(fail("--regex-sub must be PATTERN=REPLACEMENT."));
    };
    let compiled = Regex::new(pattern).map_err(|e| fail(e.to_string()))?;
    let replacement = python_replacement(replacement);
    Ok(Box::new(move |eid| compiled.replace_all(eid, replacement.as_str()).into_owned()))
}

pub fn rename(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .req("--match")
        .search()
        .val("--prefix")
        .val("--regex-sub")
        .val("--to")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["rename"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let matches = search(&plugin, p.val("match").unwrap_or_default(), p)?;
    let transform = eid_transformer(p, matches.len())?;
    let mut taken: HashSet<String> = plugin.eid_index().map_err(esp_err)?.keys().map(|k| k.to_lowercase()).collect();
    let mut renames = vec![];
    for hit in &matches {
        let Some(old) = hit.editor_id.as_deref().filter(|e| !e.is_empty()) else { continue };
        let new = transform(old);
        if new.is_empty() || new == old {
            continue;
        }
        taken.remove(&old.to_lowercase());
        if taken.contains(&new.to_lowercase()) {
            return Err(fail(format!("rename collision: '{new}' already exists (from '{old}').")));
        }
        taken.insert(new.to_lowercase());
        renames.push((hit, old.to_string(), new));
    }
    let dry_run = p.flag("dry_run");
    if !dry_run {
        for (hit, _, new) in &renames {
            let Some(mut record) = plugin.read_authoring_record(hit.form_id, false).map_err(esp_err)? else { continue };
            record["eid"] = json!(new);
            record["signature"] = json!(hit.signature);
            plugin.upsert_authoring_record(&record).map_err(esp_err)?;
        }
        if !renames.is_empty() {
            save(&mut plugin, &target, false)?;
        }
    }
    emit(
        json!({
            "plugin": plugin.name(),
            "matched": matches.len(),
            "renamed": renames.len(),
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
            "changes": renames.iter().map(|(hit, old, new)| json!({"form_id": hex6(hit.form_id), "from": old, "to": new})).collect::<Vec<_>>(),
        }),
        ctx,
    )
}
