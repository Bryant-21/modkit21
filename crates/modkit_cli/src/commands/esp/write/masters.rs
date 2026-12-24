use super::args::{Pos, Spec};
use super::io::*;
use crate::commands::GroupArgs;
use crate::error::CliError;
use crate::output::Ctx;
use esp_authoring_core::editor::header_flags;
use esp_authoring_core::editor::session::{EditorSession, SessionOptions};
use esp_authoring_core::editor::{cleanup, validate};
use esp_authoring_core::plugin_runtime as rt;
use serde_json::{Value, json};
use std::collections::HashSet;

fn master_size(name: &str, search_paths: &[std::path::PathBuf]) -> u64 {
    search_paths
        .iter()
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| std::fs::metadata(candidate).ok())
        .map_or(0, |meta| meta.len())
}

fn header_masters(plugin: &esp_authoring_core::plugin_api::Plugin) -> Result<(Vec<String>, Vec<u64>), CliError> {
    let header = plugin.header().map_err(esp_err)?;
    Ok((header.masters, header.master_sizes))
}

pub fn masters_add(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path"), Pos::Many("master_names")]).dry_run_output().val("--backend");
    let Some(run) = begin(args, ctx, &["masters", "add"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (out, shown) = target_of(p, p.pos("plugin_path"));
    let search_paths = master_search_paths(&run.game, &plugin_file);
    let mut plugin = load_bare(&plugin_file, &run.game)?;
    let dry_run = p.flag("dry_run");
    let mut existing: HashSet<String> = header_masters(&plugin)?.0.iter().map(|m| m.to_lowercase()).collect();
    let mut added = vec![];
    for name in p.many("master_names") {
        if existing.contains(&name.to_lowercase()) {
            continue;
        }
        let size = master_size(name, &search_paths);
        if !dry_run {
            plugin.add_master(name, size).map_err(esp_err)?;
        }
        added.push(json!({"name": name, "size": size}));
        existing.insert(name.to_lowercase());
    }
    if !added.is_empty() && !dry_run {
        save(&mut plugin, &out, false)?;
    }
    emit(
        json!({
            "plugin": plugin.name(),
            "added": added,
            "masters": header_masters(&plugin)?.0,
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
        }),
        ctx,
    )
}

pub fn masters_remove(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path"), Pos::Many("master_names")])
        .flag("--force")
        .dry_run_output()
        .val("--backend");
    let Some(run) = begin(args, ctx, &["masters", "remove"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (out, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_bare(&plugin_file, &run.game)?;
    let (names, sizes) = header_masters(&plugin)?;
    let mut remove: Vec<usize> = vec![];
    for name in p.many("master_names") {
        let Some(index) = names.iter().position(|n| n.to_lowercase() == name.to_lowercase()) else {
            return Err(fail(format!("Not a master of {}: {name}", plugin.name())));
        };
        if !remove.contains(&index) {
            remove.push(index);
        }
    }
    remove.sort_unstable();
    let used: HashSet<usize> = rt::plugin_handle_used_master_indices_native(plugin.handle())
        .map_err(esp_err)?
        .into_iter()
        .map(usize::from)
        .collect();
    let blocked: Vec<usize> = remove.iter().copied().filter(|i| used.contains(i)).collect();
    let force = p.flag("force");
    if !blocked.is_empty() && !force {
        let listed: Vec<&str> = blocked.iter().map(|i| names[*i].as_str()).collect();
        return Err(fail(format!("Referenced master(s) require --force to remove: {}", listed.join(", "))));
    }
    let dry_run = p.flag("dry_run");
    let survivors: Vec<(String, u64)> = names
        .iter()
        .enumerate()
        .filter(|(i, _)| !remove.contains(i))
        .map(|(i, n)| (n.clone(), sizes.get(i).copied().unwrap_or(0)))
        .collect();
    let mut result = json!({
        "plugin": plugin.name(),
        "removed": remove.iter().map(|i| names[*i].clone()).collect::<Vec<_>>(),
        "forced": !blocked.is_empty() && force,
        "refs_nulled": 0,
        "overrides_dropped": 0,
        "dry_run": dry_run,
        "masters": survivors.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
        "output": Value::Null,
    });
    if !dry_run {
        if !blocked.is_empty() && force {
            let form_ids = rt::plugin_handle_record_form_ids_native(plugin.handle(), None).map_err(esp_err)?;
            let (mut dropped, mut nulled) = (0, 0);
            for index in &blocked {
                for form_id in &form_ids {
                    if (form_id >> 24) as usize == *index && plugin.remove_record_by_form_id(*form_id).map_err(esp_err)? {
                        dropped += 1;
                    }
                }
                nulled += rt::plugin_handle_null_refs_to_master_native(plugin.handle(), *index as u8).map_err(esp_err)?;
            }
            result["overrides_dropped"] = json!(dropped);
            result["refs_nulled"] = json!(nulled);
        }
        plugin.set_masters(&survivors).map_err(esp_err)?;
        save(&mut plugin, &out, false)?;
        result["masters"] = json!(header_masters(&plugin)?.0);
        result["output"] = json!(shown);
    }
    emit(result, ctx)
}

pub fn masters_reorder(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path"), Pos::Many("master_names")]).dry_run_output().val("--backend");
    let Some(run) = begin(args, ctx, &["masters", "reorder"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (out, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_bare(&plugin_file, &run.game)?;
    let (names, sizes) = header_masters(&plugin)?;
    let sorted_lower = |items: &[String]| {
        let mut v: Vec<String> = items.iter().map(|n| n.to_lowercase()).collect();
        v.sort();
        v
    };
    if sorted_lower(p.many("master_names")) != sorted_lower(&names) {
        return Err(fail(format!("reorder requires a permutation of the current masters: {}", names.join(", "))));
    }
    let size_of = |name: &str| {
        names.iter().position(|n| n.to_lowercase() == name.to_lowercase()).and_then(|i| sizes.get(i).copied()).unwrap_or(0)
    };
    let ordered: Vec<(String, u64)> = p.many("master_names").iter().map(|n| (n.clone(), size_of(n))).collect();
    let dry_run = p.flag("dry_run");
    if !dry_run {
        plugin.set_masters(&ordered).map_err(esp_err)?;
        save(&mut plugin, &out, false)?;
    }
    emit(
        json!({
            "plugin": plugin.name(),
            "masters": ordered.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
            "dry_run": dry_run,
            "output": if dry_run { Value::Null } else { json!(shown) },
        }),
        ctx,
    )
}

pub fn compact_esl(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .val("--floor")
        .toggle("--set-esl", "--no-set-esl")
        .dry_run_output()
        .val("--backend");
    let Some(run) = begin(args, ctx, &["compact-esl"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (out, shown) = target_of(p, p.pos("plugin_path"));
    let floor_text = p.val("floor").unwrap_or("0x800");
    let floor = py_int_base0(floor_text)
        .map(|v| (v & 0x00FF_FFFF) as u32)
        .ok_or_else(|| fail(format!("--floor must be decimal or 0x-hex: {floor_text}")))?;
    if floor == 0 || floor >= 0x1000 {
        return Err(fail(format!("--floor must be in (0x000, 0x1000): {floor_text}")));
    }
    let capacity = (0x1000 - floor) as usize;
    let mut plugin = load_bare(&plugin_file, &run.game)?;
    let own_index = header_masters(&plugin)?.0.len();
    let mut owned = rt::plugin_handle_owned_object_ids_native(plugin.handle()).map_err(esp_err)?;
    owned.sort_unstable();
    if owned.len() > capacity {
        return Err(fail(format!(
            "too many records for ESL: {} owned > {capacity} slots in [0x{floor:03X}, 0x1000)",
            owned.len()
        )));
    }
    let in_window = |o: &u32| (floor..0x1000).contains(o);
    let taken: HashSet<u32> = owned.iter().copied().filter(in_window).collect();
    let mut free = (floor..0x1000).filter(|slot| !taken.contains(slot));
    let mapping: Vec<(u32, u32)> =
        owned.iter().copied().filter(|o| !in_window(o)).map(|old| (old, free.next().unwrap_or(old))).collect();
    let final_max = taken.iter().copied().chain(mapping.iter().map(|(_, new)| *new)).max();
    let new_next = final_max.map_or(floor, |m| m + 1);
    let set_esl = p.toggle("set_esl").unwrap_or(true);
    let dry_run = p.flag("dry_run");
    let mut result = json!({
        "plugin": plugin.name(),
        "owned": owned.len(),
        "remapped": mapping.len(),
        "floor": format!("0x{floor:03X}"),
        "next_object_id": hex6(new_next),
        "esl_flag": set_esl,
        "dry_run": dry_run,
        "output": Value::Null,
    });
    if !dry_run {
        if !mapping.is_empty() {
            rt::plugin_handle_apply_object_id_mapping_native(plugin.handle(), own_index as u8, own_index as u8, mapping)
                .map_err(esp_err)?;
        }
        plugin.set_header_field("next_object_id", &json!(new_next)).map_err(esp_err)?;
        if set_esl {
            header_flags::set_light(&plugin, true).map_err(esp_err)?;
        }
        save(&mut plugin, &out, false)?;
        result["output"] = json!(shown);
    }
    emit(result, ctx)
}

fn hex8_list(ids: impl IntoIterator<Item = u32>) -> Vec<String> {
    ids.into_iter().map(|id| format!("{id:08X}")).collect()
}

pub fn clean(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .toggle("--itm", "--no-itm")
        .toggle("--udr", "--no-udr")
        .dry_run_output();
    let Some(run) = begin(args, ctx, &["clean"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (out, shown) = target_of(p, p.pos("plugin_path"));
    let (do_itm, do_udr) = (p.toggle("itm").unwrap_or(true), p.toggle("udr").unwrap_or(true));
    let mut session = EditorSession::new(SessionOptions {
        default_game: run.game.clone(),
        auto_scan_conflicts: false,
        master_search_paths: master_search_paths(&run.game, &plugin_file),
        ..SessionOptions::default()
    });
    let outcome = clean_loaded(&mut session, &run.game, &plugin_file, do_itm, do_udr, p.flag("dry_run"), &out, &shown);
    print_session_log(session.take_log());
    session.close_all();
    emit(outcome?, ctx)
}

#[allow(clippy::too_many_arguments)]
fn clean_loaded(
    session: &mut EditorSession,
    game: &str,
    plugin_file: &std::path::Path,
    do_itm: bool,
    do_udr: bool,
    dry_run: bool,
    out: &std::path::Path,
    shown: &str,
) -> Result<Value, CliError> {
    let loaded = session.load(plugin_file, Some(game), None).map_err(esp_err)?;
    let (handle, plugin_name) = (loaded.handle, loaded.plugin_name.clone());
    let target_masters = loaded.plugin().masters().map_err(esp_err)?;
    let loaded_names: HashSet<String> = session.plugins().iter().map(|l| l.plugin_name.to_lowercase()).collect();
    let missing: Vec<String> = target_masters.into_iter().filter(|m| !loaded_names.contains(&m.to_lowercase())).collect();
    let itm_possible = do_itm && missing.is_empty();
    let mut result = json!({
        "plugin": plugin_name,
        "itm_removed": [],
        "udr_fixed": [],
        "missing_masters": missing,
        "itm_skipped": do_itm && !missing.is_empty(),
        "dry_run": dry_run,
        "output": Value::Null,
    });
    if dry_run {
        let report = validate::validate(session, Some(handle)).map_err(esp_err)?;
        let ids = |category: validate::IssueCategory| report.by_category(category).into_iter().filter_map(|i| i.form_id).collect::<Vec<_>>();
        if itm_possible {
            result["itm_removed"] = json!(hex8_list(ids(validate::IssueCategory::Itm)));
        }
        if do_udr {
            result["udr_fixed"] = json!(hex8_list(ids(validate::IssueCategory::Udr)));
        }
    } else {
        if itm_possible {
            let removed = cleanup::remove_itm_records(session, Some(&[handle])).map_err(esp_err)?;
            result["itm_removed"] = json!(hex8_list(removed));
        }
        if do_udr {
            let fixed = cleanup::undelete_and_disable_refs(session, Some(&[handle])).map_err(esp_err)?;
            result["udr_fixed"] = json!(hex8_list(fixed));
        }
        rt::plugin_handle_save_native(handle, &out.to_string_lossy()).map_err(esp_err)?;
        result["output"] = json!(shown);
    }
    Ok(result)
}
