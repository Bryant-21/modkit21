use super::args::{Parsed, Pos, Spec};
use super::io::*;
use super::placed::{form_key_object_id, resolve_cell_object_id};
use crate::commands::GroupArgs;
use crate::commands::archive::parse_int;
use crate::error::CliError;
use crate::output::Ctx;
use esp_authoring_core::plugin_api::Plugin;
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::record_types::record_type_signature;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub type Sub = (String, Vec<u8>, Option<String>);

pub fn subrecords(plugin: &Plugin, form_id: u32) -> Result<Option<Vec<Sub>>, CliError> {
    rt::plugin_handle_record_subrecords_native(plugin.handle(), form_id).map_err(esp_err)
}

fn set_subrecords(plugin: &Plugin, form_id: u32, rows: Vec<Sub>) -> Result<(), CliError> {
    rt::plugin_handle_set_record_subrecords_native(plugin.handle(), form_id, rows).map(|_| ()).map_err(esp_err)
}

fn form_ids(plugin: &Plugin, signatures: &[&str]) -> Result<Vec<u32>, CliError> {
    let wanted = Some(signatures.iter().map(|s| s.to_string()).collect());
    rt::plugin_handle_record_form_ids_native(plugin.handle(), wanted).map_err(esp_err)
}

fn form_key(plugin: &Plugin, form_id: u32) -> String {
    format!("{}:{}", plugin.name(), hex6(form_id))
}

fn removed_row(sig: &str, data: &[u8], semantic: &Option<String>) -> Value {
    json!({"signature": sig, "bytes": data.len(), "semantic_type": semantic})
}

fn four_cc(text: &str) -> String {
    text.trim().to_uppercase()
}

fn save_if_changed(plugin: &mut Plugin, p: &Parsed, changed: bool, target: &std::path::Path) -> Result<(), CliError> {
    if changed && !p.flag("dry_run") {
        save(plugin, target, p.val("output").is_some())?;
    }
    Ok(())
}

fn finish_manifest(p: &Parsed, manifest: Value, ctx: &Ctx) -> Result<(), CliError> {
    if let Some(path) = p.val("manifest") {
        write_manifest(path, &manifest)?;
    }
    emit(manifest, ctx)
}

pub fn remove_formid_subrecord(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .req("--type")
        .req("--subrecord")
        .req("--form-id")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["remove-formid-subrecord"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let record_type = p.val("type").unwrap_or_default();
    let signature = record_type_signature(record_type).map_err(esp_err)?;
    if signature.is_empty() {
        return Err(fail(format!("Unknown record type: {record_type}")));
    }
    let subrecord = four_cc(p.val("subrecord").unwrap_or_default());
    if subrecord.chars().count() != 4 {
        return Err(fail("--subrecord must be a four-character signature"));
    }
    let id_text = p.val("form_id").unwrap_or_default().trim();
    let digits = id_text.strip_prefix("0x").or_else(|| id_text.strip_prefix("0X")).unwrap_or(id_text);
    let bad_id = || fail("--form-id must be an eight-digit hexadecimal FormID");
    let target_id = py_hex(digits).filter(|v| *v <= 0xFFFF_FFFF).ok_or_else(bad_id)? as u32;
    if digits.len() != 8 {
        return Err(bad_id());
    }
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let dry_run = p.flag("dry_run");
    let changes = rt::plugin_handle_remove_formid_subrecords_native(
        plugin.handle(),
        signature.clone(),
        subrecord.clone(),
        target_id,
        dry_run,
    )
    .map_err(esp_err)?;
    save_if_changed(&mut plugin, p, !changes.is_empty(), &target)?;
    let records: Vec<Value> = changes
        .iter()
        .map(|(fid, eid, removed)| json!({"form_id": hex6(*fid), "editor_id": eid, "removed": removed}))
        .collect();
    emit(
        json!({
            "plugin": plugin.name(),
            "type": signature,
            "subrecord": subrecord,
            "target_form_id": format!("{target_id:08X}"),
            "modified": changes.len(),
            "removed": changes.iter().map(|c| c.2).sum::<usize>(),
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
            "records": records.iter().take(100).collect::<Vec<_>>(),
            "records_truncated": changes.len().saturating_sub(100),
        }),
        ctx,
    )
}

pub fn repair_term_marker_parameters(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")]).req("--source").dry_run_output().loader();
    let Some(run) = begin(args, ctx, &["repair-term-marker-parameters"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let source_text = p.val("source").unwrap_or_default();
    let source_file = std::path::PathBuf::from(source_text);
    if !source_file.is_file() {
        return Err(fail(format!("Source plugin not found: {}", py_path(source_text))));
    }
    let same = |a: &std::path::Path, b: &std::path::Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    };
    if same(&plugin_file, &source_file) {
        return Err(fail("PLUGIN_PATH and --source must be different files"));
    }
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let source = load_bare(&source_file, "fo76")?;
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let dry_run = p.flag("dry_run");
    let changes =
        rt::plugin_handle_repair_term_marker_parameters_from_source_native(plugin.handle(), source.handle(), dry_run)
            .map_err(esp_err)?;
    save_if_changed(&mut plugin, p, !changes.is_empty(), &target)?;
    let records: Vec<Value> = changes
        .iter()
        .map(|(fid, eid, removed, inserted)| {
            json!({"form_id": hex6(*fid), "editor_id": eid, "removed": removed, "inserted": inserted})
        })
        .collect();
    emit(
        json!({
            "plugin": plugin.name(),
            "source": py_path(source_text),
            "modified": changes.len(),
            "removed": changes.iter().map(|c| c.2).sum::<usize>(),
            "inserted": changes.iter().map(|c| c.3).sum::<usize>(),
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
            "records": records.iter().take(100).collect::<Vec<_>>(),
            "records_truncated": records.len().saturating_sub(100),
        }),
        ctx,
    )
}

/// `_resolve_raw_edit_record_form_id`: the file-order FormID of one record, by EditorID or hex.
pub fn resolve_raw_edit_record(plugin: &Plugin, record_id: &str, signatures: Option<&[String]>) -> Result<u32, CliError> {
    let wanted: Option<Vec<String>> = signatures.map(|s| s.iter().map(|x| x.to_uppercase()).collect());
    let ids = rt::plugin_handle_record_form_ids_native(plugin.handle(), wanted.clone()).map_err(esp_err)?;
    let text = record_id.trim();
    let Some(parsed) = resolve_record_id(plugin, text)? else {
        return Err(fail(format!("Could not resolve record '{record_id}' (pass an EditorID or hex FormID).")));
    };
    let mut matches: Vec<u32> = ids.iter().copied().filter(|f| *f == parsed).collect();
    if matches.is_empty() {
        matches = ids.iter().copied().filter(|f| f & 0x00FF_FFFF == parsed & 0x00FF_FFFF).collect();
    }
    if matches.is_empty() {
        let hint = wanted.map(|w| format!(" of type {}", w.join(", "))).unwrap_or_default();
        return Err(fail(format!("Record not found{hint}: {record_id}")));
    }
    if matches.len() > 1 {
        let choices: Vec<String> = matches.iter().take(8).map(|f| format!("{f:08X}")).collect();
        return Err(fail(format!("Record '{record_id}' is ambiguous: {}", choices.join(", "))));
    }
    Ok(matches[0])
}

pub fn strip_record_subrecords(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .multi_req("--record")
        .multi_req("--subrecord")
        .val("--type")
        .val("--manifest")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["strip-record-subrecords"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let remove: BTreeSet<String> =
        p.multi("subrecord").iter().map(|s| four_cc(s)).filter(|s| !s.is_empty()).collect();
    let bad: Vec<&str> = remove.iter().filter(|s| s.chars().count() != 4).map(String::as_str).collect();
    if !bad.is_empty() {
        return Err(fail(format!("Subrecord signatures must be raw 4CC values: {}", bad.join(", "))));
    }
    let record_sigs = match p.val("type") {
        Some(t) => Some(vec![record_type_signature(t.trim()).map_err(esp_err)?.to_uppercase()]),
        None => None,
    };
    let (target, _) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let dry_run = p.flag("dry_run");
    let mut rows = vec![];
    let mut total_removed = 0;
    for record_id in p.multi("record") {
        let form_id = resolve_raw_edit_record(&plugin, record_id, record_sigs.as_deref())?;
        let Some(subs) = subrecords(&plugin, form_id)? else {
            return Err(fail(format!("Could not read subrecords for record '{record_id}'")));
        };
        let (mut kept, mut removed) = (vec![], vec![]);
        for (sig, data, semantic) in subs {
            if remove.contains(&sig.to_uppercase()) {
                removed.push(removed_row(&sig, &data, &semantic));
            } else {
                kept.push((sig, data, semantic));
            }
        }
        if !removed.is_empty() && !dry_run {
            set_subrecords(&plugin, form_id, kept)?;
        }
        let summary = plugin.record_summary(form_id).map_err(esp_err)?;
        total_removed += removed.len();
        rows.push(json!({
            "input": record_id,
            "form_id": format!("{form_id:08X}"),
            "form_key": form_key(&plugin, form_id),
            "signature": summary.as_ref().map(|s| s.signature.clone()),
            "editor_id": summary.as_ref().and_then(|s| s.editor_id.clone()),
            "removed": removed,
            "removed_count": removed.len(),
        }));
    }
    save_if_changed(&mut plugin, p, total_removed > 0, &target)?;
    let changed = rows.iter().filter(|r| r["removed_count"].as_u64().unwrap_or(0) > 0).count();
    let manifest = json!({
        "plugin": plugin.name(),
        "input": py_path(p.pos("plugin_path")),
        "output": target_of(p, p.pos("plugin_path")).1,
        "dry_run": dry_run,
        "record_type": record_sigs.as_ref().map(|s| s[0].clone()),
        "subrecords": remove.iter().collect::<Vec<_>>(),
        "records": rows,
        "records_changed": changed,
        "subrecords_removed": total_removed,
    });
    finish_manifest(p, manifest, ctx)
}

const RACE_SUBGRAPH_SIGNATURES: [&str; 5] = ["STKD", "SAKD", "SGNM", "SAPT", "SRAF"];

fn retain_race_subgraph_blocks(subs: &[Sub], selector: u32) -> Result<(Vec<Sub>, usize, usize), String> {
    let is = |sub: &Sub, sig: &str| sub.0.eq_ignore_ascii_case(sig);
    let anchors: Vec<usize> = (0..subs.len()).filter(|i| is(&subs[*i], "SADD")).collect();
    if anchors.len() != 1 {
        return Err(format!("expected one RACE SADD anchor, found {}", anchors.len()));
    }
    let anchor = anchors[0];
    let Some(last_sraf) = (anchor + 1..subs.len()).rev().find(|i| is(&subs[*i], "SRAF")) else {
        return Err("RACE has no subgraph blocks after SADD".to_string());
    };
    let (mut kept_blocks, mut block, mut total) = (vec![], vec![], 0);
    for sub in &subs[anchor + 1..=last_sraf] {
        if !RACE_SUBGRAPH_SIGNATURES.iter().any(|s| is(sub, s)) {
            return Err(format!("unexpected {} inside RACE subgraph block range", sub.0));
        }
        block.push(sub.clone());
        if !is(sub, "SRAF") {
            continue;
        }
        total += 1;
        let hit = block.iter().any(|b| is(b, "STKD") && b.1.len() == 4 && u32::from_le_bytes([b.1[0], b.1[1], b.1[2], b.1[3]]) == selector);
        if hit {
            kept_blocks.append(&mut block);
        }
        block.clear();
    }
    let kept = kept_blocks.iter().filter(|s| is(s, "SRAF")).count();
    if kept == 0 {
        return Err(format!("no subgraph block contains STKD 0x{selector:08X}"));
    }
    let mut out = subs[..=anchor].to_vec();
    out.extend(kept_blocks);
    out.extend_from_slice(&subs[last_sraf + 1..]);
    Ok((out, total, kept))
}

fn replace_editor_id(subs: Vec<Sub>, editor_id: &str) -> Result<Vec<Sub>, String> {
    let mut replaced = false;
    let rows = subs
        .into_iter()
        .map(|(sig, data, semantic)| {
            if sig.eq_ignore_ascii_case("EDID") && !replaced {
                replaced = true;
                let mut bytes = editor_id.as_bytes().to_vec();
                bytes.push(0);
                (sig, bytes, semantic)
            } else {
                (sig, data, semantic)
            }
        })
        .collect();
    if replaced { Ok(rows) } else { Err("record has no EDID subrecord".to_string()) }
}

pub fn retain_race_subgraphs(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .req("--record")
        .req("--selector-object-id")
        .val("--editor-id")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["retain-race-subgraphs"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let selector_text = p.val("selector_object_id").unwrap_or_default();
    let selector_object_id = py_hex(selector_text.trim().trim_start_matches("0x"))
        .ok_or_else(|| fail(format!("Invalid selector object ID: {selector_text}")))?;
    if selector_object_id == 0 || selector_object_id > 0x00FF_FFFF {
        return Err(fail("Selector object ID must be between 000001 and FFFFFF"));
    }
    let (target, _) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let record_id = p.val("record").unwrap_or_default();
    let form_id = resolve_raw_edit_record(&plugin, record_id, Some(&["RACE".to_string()]))?;
    let Some(subs) = subrecords(&plugin, form_id)? else {
        return Err(fail(format!("Could not read subrecords for RACE '{record_id}'")));
    };
    let own_index = plugin.header().map_err(esp_err)?.masters.len();
    if own_index > 0xFF {
        return Err(fail("Plugin has too many masters to encode a self-owned selector"));
    }
    let selector = ((own_index as u32) << 24) | selector_object_id as u32;
    let editor_id = p.val("editor_id");
    let (filtered, total, kept) = retain_race_subgraph_blocks(&subs, selector).map_err(fail)?;
    let filtered = match editor_id.filter(|e| !e.is_empty()) {
        Some(eid) => replace_editor_id(filtered, eid).map_err(fail)?,
        None => filtered,
    };
    let dry_run = p.flag("dry_run");
    if !dry_run {
        set_subrecords(&plugin, form_id, filtered)?;
        save(&mut plugin, &target, p.val("output").is_some())?;
    }
    emit(
        json!({
            "plugin": plugin.name(),
            "input": py_path(p.pos("plugin_path")),
            "output": py_path(&target.to_string_lossy()),
            "dry_run": dry_run,
            "form_id": format!("{form_id:08X}"),
            "editor_id": editor_id,
            "selector_form_id": format!("{selector:08X}"),
            "blocks_before": total,
            "blocks_after": kept,
            "blocks_removed": total - kept,
        }),
        ctx,
    )
}

const QUEST_START_GAME_ENABLED: u16 = 0x0001;

type DnamResult = (Vec<Sub>, Vec<Value>, usize, usize);

fn clear_quest_start_game_enabled(subs: Vec<Sub>) -> DnamResult {
    let (mut kept, mut changes, mut dnam, mut short) = (vec![], vec![], 0, 0);
    for (sig, data, semantic) in subs {
        if !sig.eq_ignore_ascii_case("DNAM") {
            kept.push((sig, data, semantic));
            continue;
        }
        dnam += 1;
        if data.len() < 2 {
            short += 1;
            kept.push((sig, data, semantic));
            continue;
        }
        let old = u16::from_le_bytes([data[0], data[1]]);
        let mut blob = data.clone();
        if old & QUEST_START_GAME_ENABLED != 0 {
            let new = old & !QUEST_START_GAME_ENABLED;
            blob[..2].copy_from_slice(&new.to_le_bytes());
            changes.push(json!({"old_flags": format!("0x{old:04X}"), "new_flags": format!("0x{new:04X}"), "bytes": data.len()}));
        }
        kept.push((sig, blob, semantic));
    }
    (kept, changes, dnam, short)
}

pub fn disable_quest_autostart(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .val("--manifest")
        .dry_run_output()
        .val("--keep-first")
        .multi("--keep-editor-id")
        .loader();
    let Some(run) = begin(args, ctx, &["disable-quest-autostart"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let keep_first = match p.val("keep_first") {
        Some(text) => {
            let value = parse_int("'--keep-first'", text)?;
            if value < 0 {
                return Err(CliError::bad_parameter("'--keep-first'", format!("{value} is not in the range x>=0.")));
            }
            value as usize
        }
        None => 0,
    };
    let kept_ids: BTreeSet<String> = p.multi("keep_editor_id").iter().map(|e| e.to_lowercase()).collect();
    let (target, _) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let dry_run = p.flag("dry_run");
    let mut quest_ids = form_ids(&plugin, &["QUST"])?;
    quest_ids.sort_unstable();
    let (mut rows, mut kept_rows) = (vec![], vec![]);
    let (mut with_dnam, mut with_short, mut changed_dnam, mut enabled_seen) = (0, 0, 0, 0);
    for form_id in &quest_ids {
        let Some(subs) = subrecords(&plugin, *form_id)? else { continue };
        let (kept, changes, dnam, short) = clear_quest_start_game_enabled(subs);
        with_dnam += usize::from(dnam > 0);
        with_short += usize::from(short > 0);
        if changes.is_empty() {
            continue;
        }
        let editor_id = plugin.record_summary(*form_id).map_err(esp_err)?.and_then(|s| s.editor_id);
        let row = json!({
            "form_id": format!("{form_id:08X}"),
            "form_key": form_key(&plugin, *form_id),
            "editor_id": editor_id,
            "dnam": changes,
        });
        enabled_seen += 1;
        if enabled_seen <= keep_first || editor_id.as_ref().is_some_and(|e| kept_ids.contains(&e.to_lowercase())) {
            kept_rows.push(row);
            continue;
        }
        changed_dnam += changes.len();
        if !dry_run {
            set_subrecords(&plugin, *form_id, kept)?;
        }
        rows.push(row);
    }
    save_if_changed(&mut plugin, p, !rows.is_empty(), &target)?;
    let manifest = json!({
        "plugin": plugin.name(),
        "input": py_path(p.pos("plugin_path")),
        "output": py_path(&target_of(p, p.pos("plugin_path")).1),
        "dry_run": dry_run,
        "quests_scanned": quest_ids.len(),
        "records_with_dnam": with_dnam,
        "records_missing_dnam": quest_ids.len() - with_dnam,
        "records_with_short_dnam": with_short,
        "records_kept_enabled": kept_rows.len(),
        "records_changed": rows.len(),
        "dnam_subrecords_changed": changed_dnam,
        "kept_records": kept_rows,
        "records": rows,
    });
    finish_manifest(p, manifest, ctx)
}

const DISTANT_LOD_FLAG: u32 = 0x8000;
const DISTANT_LOD_SIGNATURES: [&str; 6] = ["STAT", "SCOL", "MSTT", "TREE", "FLOR", "ACTI"];

pub fn strip_distant_lod(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")]).val("--type").val("--manifest").dry_run_output().loader();
    let Some(run) = begin(args, ctx, &["strip-distant-lod"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let wanted: Vec<String> = match p.val("type") {
        Some(t) => vec![record_type_signature(t.trim()).map_err(esp_err)?.to_uppercase()],
        None => DISTANT_LOD_SIGNATURES.iter().map(|s| s.to_string()).collect(),
    };
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let dry_run = p.flag("dry_run");
    let ids = rt::plugin_handle_record_form_ids_native(plugin.handle(), Some(wanted.clone())).map_err(esp_err)?;
    let (mut rows, mut scanned, mut mnam_removed, mut flags_cleared) = (vec![], 0, 0, 0);
    for form_id in ids {
        scanned += 1;
        let Some(subs) = subrecords(&plugin, form_id)? else { continue };
        let flags = rt::plugin_handle_record_flags_native(plugin.handle(), form_id).map_err(esp_err)?.unwrap_or(0);
        let before = subs.len();
        let kept: Vec<Sub> = subs.into_iter().filter(|s| !s.0.eq_ignore_ascii_case("MNAM")).collect();
        let record_mnam = before - kept.len();
        let flag_cleared = flags & DISTANT_LOD_FLAG != 0;
        let new_flags = flags & !DISTANT_LOD_FLAG;
        if record_mnam == 0 && !flag_cleared {
            continue;
        }
        if !dry_run {
            if record_mnam > 0 {
                set_subrecords(&plugin, form_id, kept)?;
            }
            if flag_cleared {
                rt::plugin_handle_set_record_flags_native(plugin.handle(), form_id, new_flags).map_err(esp_err)?;
            }
        }
        let summary = plugin.record_summary(form_id).map_err(esp_err)?;
        rows.push(json!({
            "form_id": format!("{form_id:08X}"),
            "form_key": form_key(&plugin, form_id),
            "signature": summary.as_ref().map(|s| s.signature.clone()),
            "editor_id": summary.as_ref().and_then(|s| s.editor_id.clone()),
            "mnam_removed": record_mnam,
            "flag_cleared": flag_cleared,
            "old_flags": format!("0x{flags:08X}"),
            "new_flags": format!("0x{new_flags:08X}"),
        }));
        mnam_removed += record_mnam;
        flags_cleared += usize::from(flag_cleared);
    }
    save_if_changed(&mut plugin, p, !rows.is_empty(), &target)?;
    let manifest = json!({
        "plugin": plugin.name(),
        "input": py_path(p.pos("plugin_path")),
        "output": shown,
        "dry_run": dry_run,
        "record_type": if p.val("type").is_some() { json!(wanted[0]) } else { Value::Null },
        "signatures_scanned": wanted,
        "records_scanned": scanned,
        "records_changed": rows.len(),
        "mnam_removed": mnam_removed,
        "flags_cleared": flags_cleared,
        "records": rows,
    });
    finish_manifest(p, manifest, ctx)
}

fn xrgd_is_empty_bone_payload(blob: &[u8]) -> bool {
    const ROW: usize = 28;
    if blob.is_empty() {
        return true;
    }
    if !blob.len().is_multiple_of(ROW) {
        return false;
    }
    blob.chunks(ROW).all(|row| {
        row[..4].iter().all(|b| *b == 0)
            && (4..=24).step_by(4).all(|o| f32::from_le_bytes([row[o], row[o + 1], row[o + 2], row[o + 3]]) == 0.0)
    })
}

pub fn strip_empty_refr_xrgd(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")]).val("--manifest").dry_run_output().loader();
    let Some(run) = begin(args, ctx, &["strip-empty-refr-xrgd"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let dry_run = p.flag("dry_run");
    let (mut rows, mut total) = (vec![], 0);
    for form_id in form_ids(&plugin, &["REFR"])? {
        let Some(subs) = subrecords(&plugin, form_id)? else { continue };
        let (mut kept, mut removed) = (vec![], vec![]);
        for (sig, data, semantic) in subs {
            if sig.eq_ignore_ascii_case("XRGD") && xrgd_is_empty_bone_payload(&data) {
                removed.push(removed_row(&sig, &data, &semantic));
            } else {
                kept.push((sig, data, semantic));
            }
        }
        if removed.is_empty() {
            continue;
        }
        if !dry_run {
            set_subrecords(&plugin, form_id, kept)?;
        }
        total += removed.len();
        rows.push(json!({
            "form_id": format!("{form_id:08X}"),
            "form_key": form_key(&plugin, form_id),
            "removed": removed,
            "removed_count": removed.len(),
        }));
    }
    save_if_changed(&mut plugin, p, total > 0, &target)?;
    let manifest = json!({
        "plugin": plugin.name(),
        "input": py_path(p.pos("plugin_path")),
        "output": shown,
        "dry_run": dry_run,
        "records_changed": rows.len(),
        "subrecords_removed": total,
        "records": rows,
    });
    finish_manifest(p, manifest, ctx)
}

const ACHR_POSE_SUBRECORDS: [(&str, &str); 2] = [("XRGD", "Bones"), ("XRGB", "BipedRotation")];

pub fn strip_cell_achr_pose(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path"), Pos::One("cell_id")]).val("--manifest").dry_run_output().loader();
    let Some(run) = begin(args, ctx, &["strip-cell-achr-pose"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let dry_run = p.flag("dry_run");
    let own_plugin = plugin.name().to_lowercase();
    let cell_oid = resolve_cell_object_id(&plugin, p.pos("cell_id"))?;
    let children = super::placed::cell_children(&plugin, cell_oid)?;
    let (mut rows, mut total, mut changed) = (vec![], 0, 0);
    let mut counts = [0usize; 2];
    for child in &children {
        if !child.signature.eq_ignore_ascii_case("ACHR") {
            continue;
        }
        let form_id = child.form_id;
        let child_key = if child.form_key.is_empty() { form_key(&plugin, form_id) } else { child.form_key.clone() };
        let name_refs = rt::plugin_handle_get_referenced_form_keys_by_subrecord_native(plugin.handle(), &child_key, "NAME")
            .map_err(esp_err)?;
        let base_fk = name_refs.first().cloned();
        let (mut base_sig, mut base_eid) = (None, None);
        if let Some(fk) = base_fk.as_ref().filter(|fk| fk.split(':').next().unwrap_or("").to_lowercase() == own_plugin)
            && let Some(oid) = form_key_object_id(fk)
            && let Some(summary) = plugin.record_summary(oid).map_err(esp_err)?
        {
            base_sig = Some(summary.signature);
            base_eid = summary.editor_id;
        }
        let Some(subs) = subrecords(&plugin, form_id)? else { continue };
        let (mut kept, mut removed) = (vec![], vec![]);
        for (sig, data, semantic) in subs {
            let upper = sig.to_uppercase();
            if let Some(slot) = ACHR_POSE_SUBRECORDS.iter().position(|(s, _)| *s == upper) {
                removed.push(json!({
                    "signature": upper,
                    "field": ACHR_POSE_SUBRECORDS[slot].1,
                    "bytes": data.len(),
                    "semantic_type": semantic,
                }));
                counts[slot] += 1;
            } else {
                kept.push((sig, data, semantic));
            }
        }
        if !removed.is_empty() {
            changed += 1;
            total += removed.len();
            if !dry_run {
                set_subrecords(&plugin, form_id, kept)?;
            }
        }
        rows.push(json!({
            "form_key": child_key,
            "base_form_key": base_fk,
            "base_signature": base_sig,
            "base_editor_id": base_eid,
            "removed": removed,
            "removed_count": removed.len(),
        }));
    }
    save_if_changed(&mut plugin, p, total > 0, &target)?;
    let manifest = json!({
        "plugin": plugin.name(),
        "input": py_path(p.pos("plugin_path")),
        "output": shown,
        "cell": hex6(cell_oid),
        "dry_run": dry_run,
        "total_children": children.len(),
        "achr_children": rows.len(),
        "records_changed": changed,
        "subrecords_removed": total,
        "subrecords": ACHR_POSE_SUBRECORDS.iter().enumerate().map(|(i, (sig, field))| json!({"signature": sig, "field": field, "removed": counts[i]})).collect::<Vec<_>>(),
        "records": rows,
    });
    finish_manifest(p, manifest, ctx)
}
