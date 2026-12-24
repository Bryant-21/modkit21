//! Placed-reference deletion, plus the cell and race lookups it shares with strip-cell-achr-pose.

use super::args::{Pos, Spec};
use super::io::*;
use super::raw::subrecords;
use crate::commands::GroupArgs;
use crate::error::CliError;
use crate::output::Ctx;
use esp_authoring_core::plugin_api::{LoadOptions, Plugin, RecordSummary};
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::record_types::record_type_signature;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const PLACED_SIGNATURES: [&str; 10] =
    ["REFR", "ACHR", "PGRE", "PHZD", "PMIS", "PARW", "PBAR", "PBEA", "PCON", "PFLA"];
const KNOWN_RACES: [(&str, &str); 2] = [("fallout4.esm:013746", "HumanRace"), ("fallout4.esm:0eafb6", "GhoulRace")];
const NO_RNAM: &str = "<no RNAM>";

pub struct CellChild {
    pub form_id: u32,
    pub form_key: String,
    pub signature: String,
}

pub fn form_key_object_id(form_key: &str) -> Option<u32> {
    form_key.rsplit_once(':').and_then(|(_, id)| py_hex(id)).map(|v| (v & 0x00FF_FFFF) as u32)
}

pub fn cell_children(plugin: &Plugin, cell_object_id: u32) -> Result<Vec<CellChild>, CliError> {
    let text = rt::plugin_handle_collect_cell_children_json(plugin.handle(), cell_object_id).map_err(esp_err)?;
    let rows: Vec<Value> = serde_json::from_str(&text).map_err(|e| fail(e.to_string()))?;
    Ok(rows
        .iter()
        .map(|row| CellChild {
            form_id: row["form_id"].as_u64().unwrap_or(0) as u32,
            form_key: row["form_key"].as_str().unwrap_or("").to_string(),
            signature: row["signature"].as_str().unwrap_or("").to_string(),
        })
        .collect())
}

pub fn resolve_cell_object_id(plugin: &Plugin, cell_id: &str) -> Result<u32, CliError> {
    let text = cell_id.trim();
    if let Some(value) = py_hex(text) {
        return Ok((value & 0x00FF_FFFF) as u32);
    }
    let rows = plugin.record_index_rows(Some(&["CELL"]), None).map_err(esp_err)?;
    for (_, editor_id, _, object_id, _) in rows {
        if !editor_id.is_empty() && editor_id.to_lowercase() == text.to_lowercase() {
            return Ok(object_id & 0x00FF_FFFF);
        }
    }
    Err(fail(format!("Could not resolve CELL '{cell_id}' (pass a local hex FormID like 6240BB or a CELL EditorID).")))
}

/// Lowercased RACE form key to display text, in `--race` order.
type RaceFilter = Vec<(String, String)>;

fn resolve_race_specs(plugin: &Plugin, specs: &[String]) -> Result<RaceFilter, CliError> {
    let mut resolved: RaceFilter = vec![];
    let mut own: Option<HashMap<String, String>> = None;
    for spec in specs {
        let s = spec.trim();
        if s.is_empty() {
            continue;
        }
        let known = KNOWN_RACES.iter().find(|(_, name)| name.eq_ignore_ascii_case(s));
        let form_key = if s.contains(':') && form_key_object_id(s).is_some() {
            Some(s.to_string())
        } else if let Some((fk, _)) = known {
            Some((*fk).to_string())
        } else {
            if own.is_none() {
                let mut index = HashMap::new();
                let ids = rt::plugin_handle_record_form_ids_native(plugin.handle(), Some(vec!["RACE".into()])).map_err(esp_err)?;
                for rid in ids {
                    if let Some(eid) = plugin.record_summary(rid).map_err(esp_err)?.and_then(|r| r.editor_id).filter(|e| !e.is_empty()) {
                        index.insert(eid.to_uppercase(), format!("{}:{}", plugin.name(), hex6(rid)));
                    }
                }
                own = Some(index);
            }
            own.as_ref().and_then(|m| m.get(&s.to_uppercase()).cloned())
        };
        let Some(form_key) = form_key else {
            return Err(fail(format!(
                "Could not resolve --race '{spec}'. Pass a form key (Fallout4.esm:013746), an alias (HumanRace/GhoulRace), or a RACE EditorID defined in this plugin."
            )));
        };
        let low = form_key.to_lowercase();
        let display = KNOWN_RACES.iter().find(|(fk, _)| *fk == low).map_or_else(|| s.to_string(), |(_, n)| (*n).to_string());
        match resolved.iter_mut().find(|e| e.0 == low) {
            Some(entry) => entry.1 = display,
            None => resolved.push((low, display)),
        }
    }
    Ok(resolved)
}

fn race_display_name(plugin: &Plugin, own_plugin: &str, race_form_key: &str) -> Result<Option<String>, CliError> {
    let low = race_form_key.to_lowercase();
    if let Some((_, name)) = KNOWN_RACES.iter().find(|(fk, _)| *fk == low) {
        return Ok(Some((*name).to_string()));
    }
    if race_form_key.split(':').next().unwrap_or("").to_lowercase() == own_plugin
        && let Some(oid) = form_key_object_id(race_form_key)
    {
        return Ok(plugin.record_summary(oid).map_err(esp_err)?.and_then(|s| s.editor_id).filter(|e| !e.is_empty()));
    }
    Ok(None)
}

fn referenced_first(plugin: &Plugin, form_key: &str, subrecord: &str) -> Result<Option<String>, CliError> {
    let refs = rt::plugin_handle_get_referenced_form_keys_by_subrecord_native(plugin.handle(), form_key, subrecord)
        .map_err(esp_err)?;
    Ok(refs.into_iter().next())
}

fn npc_race_form_key(plugin: &Plugin, base_form_key: &str, cache: &mut HashMap<String, Option<String>>) -> Result<Option<String>, CliError> {
    if let Some(hit) = cache.get(base_form_key) {
        return Ok(hit.clone());
    }
    let race = referenced_first(plugin, base_form_key, "RNAM")?;
    cache.insert(base_form_key.to_string(), race.clone());
    Ok(race)
}

fn xloc_level(subs: Option<Vec<super::raw::Sub>>) -> Option<u8> {
    subs?.into_iter().find(|s| s.0 == "XLOC").and_then(|s| s.1.first().copied())
}

fn model_paths(subs: Option<Vec<super::raw::Sub>>) -> Vec<String> {
    let mut paths: Vec<String> = vec![];
    for (sig, data, _) in subs.unwrap_or_default() {
        if sig != "MODL" {
            continue;
        }
        let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
        let text: String = data[..end].iter().map(|b| *b as char).collect();
        if !text.is_empty() && !paths.iter().any(|p| p == &text) {
            paths.push(text);
        }
    }
    paths
}

fn level_rows(levels: &BTreeMap<Option<u8>, usize>) -> Vec<Value> {
    levels.iter().map(|(level, count)| json!({"level": level, "count": count})).collect()
}

#[derive(Default)]
struct BaseCounts {
    matched: usize,
    with_lock_data: usize,
    deleted: usize,
}

pub fn delete_placed_by_base(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")])
        .multi("--base-type")
        .multi("--race")
        .flag("--details")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["delete-placed-by-base"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let (mut requested, mut delete_all) = (BTreeSet::new(), false);
    for base_type in p.multi("base_type") {
        let text = base_type.trim().to_uppercase();
        if text == "ALL" || text == "*" {
            delete_all = true;
            continue;
        }
        let sig = record_type_signature(&text).map_err(esp_err)?.to_uppercase();
        if sig.chars().count() != 4 {
            return Err(fail(format!("Base record type must be a 4-character signature or ALL: {base_type}")));
        }
        requested.insert(sig);
    }
    let race_specs: Vec<String> = p.multi("race").iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if !race_specs.is_empty() {
        if delete_all {
            return Err(fail("--race cannot be combined with --base-type ALL; race filtering only applies to NPC_ actors."));
        }
        requested.insert("NPC_".to_string());
    }
    if !delete_all && requested.is_empty() {
        return Err(fail("Pass at least one --base-type, or --base-type ALL."));
    }
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let handle = plugin.handle();
    let own_plugin = plugin.name().to_lowercase();
    let race_filter = resolve_race_specs(&plugin, &race_specs)?;
    let placed_ids: Vec<u32> = {
        let scan: Vec<String> = if race_specs.is_empty() {
            PLACED_SIGNATURES.iter().map(|s| s.to_string()).collect()
        } else {
            vec!["ACHR".to_string()]
        };
        rt::plugin_handle_record_form_ids_native(handle, Some(scan)).map_err(esp_err)?
    };
    let xloc_ids: HashSet<u32> =
        rt::plugin_handle_record_form_ids_with_subrecords_native(handle, vec!["XLOC".into()]).map_err(esp_err)?.into_iter().collect();

    let details = p.flag("details");
    let mut matched: Vec<u32> = vec![];
    let mut matched_base_keys: HashMap<u32, String> = HashMap::new();
    let mut matched_race_keys: HashMap<u32, String> = HashMap::new();
    let mut base_records: HashMap<String, (usize, Vec<String>)> = HashMap::new();
    let mut by_base: BTreeMap<String, BaseCounts> = requested.iter().map(|s| (s.clone(), BaseCounts::default())).collect();
    let mut by_race: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut lock_levels: BTreeMap<Option<u8>, usize> = BTreeMap::new();
    #[allow(clippy::type_complexity)]
    let mut locked_bases: HashMap<String, (usize, BTreeMap<Option<u8>, usize>, Vec<u32>)> = HashMap::new();
    let mut placed_counts: Vec<(&str, usize)> = PLACED_SIGNATURES.iter().map(|s| (*s, 0)).collect();
    let mut base_sig_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut race_cache: HashMap<String, Option<String>> = HashMap::new();
    let (mut unresolved, mut external, mut missing_name) = (0usize, 0usize, 0usize);

    for &form_id in &placed_ids {
        let summary = plugin.record_summary(form_id).map_err(esp_err)?;
        if !race_specs.is_empty() && summary.as_ref().is_none_or(|s| s.signature != "ACHR") {
            continue;
        }
        if let Some(s) = &summary
            && let Some(slot) = placed_counts.iter_mut().find(|e| e.0 == s.signature)
        {
            slot.1 += 1;
        }
        if delete_all {
            let counts = by_base.entry("ALL".into()).or_default();
            counts.matched += 1;
            if xloc_ids.contains(&form_id) {
                counts.with_lock_data += 1;
            }
            matched.push(form_id);
            matched_base_keys.insert(form_id, "ALL".into());
            continue;
        }
        let form_key = format!("{}:{}", plugin.name(), hex6(form_id));
        let (mut base_signature, mut base_form_key) = (None, None);
        match referenced_first(&plugin, &form_key, "NAME")? {
            None => missing_name += 1,
            Some(base_key) => {
                base_form_key = Some(base_key.clone());
                let base_plugin = base_key.split(':').next().unwrap_or("").to_string();
                match form_key_object_id(&base_key) {
                    None => unresolved += 1,
                    Some(_) if base_plugin.to_lowercase() != own_plugin => external += 1,
                    Some(oid) => {
                        if !base_sig_cache.contains_key(&base_key) {
                            let sig = plugin.record_summary(oid).map_err(esp_err)?.map(|s| s.signature);
                            base_sig_cache.insert(base_key.clone(), sig);
                        }
                        base_signature = base_sig_cache[&base_key].clone();
                        if base_signature.is_none() {
                            unresolved += 1;
                        }
                    }
                }
            }
        }
        let base_key = base_signature.clone().unwrap_or_else(|| "UNRESOLVED".into());
        if !base_signature.as_ref().is_some_and(|s| requested.contains(s)) {
            continue;
        }
        let mut race_key = None;
        if base_signature.as_deref() == Some("NPC_")
            && let Some(bfk) = &base_form_key
        {
            race_key = Some(npc_race_form_key(&plugin, bfk, &mut race_cache)?.unwrap_or_else(|| NO_RNAM.to_string()));
        }
        if !race_filter.is_empty() {
            let ok = race_key.as_ref().is_some_and(|r| r != NO_RNAM && race_filter.iter().any(|(k, _)| *k == r.to_lowercase()));
            if !ok {
                continue;
            }
        }
        let counts = by_base.entry(base_key.clone()).or_default();
        counts.matched += 1;
        if xloc_ids.contains(&form_id) {
            counts.with_lock_data += 1;
            let level = xloc_level(subrecords(&plugin, form_id)?);
            *lock_levels.entry(level).or_default() += 1;
            if let Some(bfk) = &base_form_key {
                let entry = locked_bases.entry(bfk.clone()).or_default();
                entry.0 += 1;
                entry.2.push(form_id & 0x00FF_FFFF);
                *entry.1.entry(level).or_default() += 1;
            }
        }
        matched.push(form_id);
        matched_base_keys.insert(form_id, base_key);
        if details && let Some(bfk) = &base_form_key {
            let entry = base_records.entry(bfk.clone()).or_default();
            entry.0 += 1;
            if entry.1.len() < 10 {
                entry.1.push(hex6(form_id));
            }
        }
        if let Some(race) = race_key {
            by_race.entry(race.clone()).or_default().0 += 1;
            matched_race_keys.insert(form_id, race);
        }
    }

    let dry_run = p.flag("dry_run");
    let mut deleted = 0;
    if !matched.is_empty() && !dry_run {
        if p.val("output").is_some() && let Some(parent) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(CliError::io)?;
        }
        deleted = rt::plugin_handle_remove_records_native(handle, matched.clone()).map_err(esp_err)?;
        for form_id in &matched {
            if let Some(counts) = by_base.get_mut(&matched_base_keys[form_id]) {
                counts.deleted += 1;
            }
            if let Some(race) = matched_race_keys.get(form_id) {
                by_race.entry(race.clone()).or_default().1 += 1;
            }
        }
        if deleted > 0 {
            save(&mut plugin, &target, false)?;
        }
    }

    let summary_of = |form_key: &str| -> Result<Option<(u32, RecordSummary)>, CliError> {
        match form_key_object_id(form_key) {
            Some(oid) => Ok(plugin.record_summary(oid).map_err(esp_err)?.map(|s| (oid, s))),
            None => Ok(None),
        }
    };
    let mut locked_rows = vec![];
    for (bfk, (count, levels, ids)) in &locked_bases {
        let summary = summary_of(bfk)?;
        locked_rows.push((
            *count,
            bfk.clone(),
            json!({
                "form_key": bfk,
                "editor_id": summary.and_then(|(_, s)| s.editor_id),
                "count": count,
                "form_ids": ids.iter().map(|i| format!("{i:06X}")).collect::<Vec<_>>(),
                "levels": level_rows(levels),
            }),
        ));
    }
    locked_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut detail_rows = vec![];
    for (bfk, (count, samples)) in &base_records {
        let summary = summary_of(bfk)?;
        let paths = match &summary {
            Some((oid, _)) => model_paths(subrecords(&plugin, *oid)?),
            None => vec![],
        };
        detail_rows.push((
            *count,
            bfk.clone(),
            json!({
                "form_key": bfk,
                "editor_id": summary.as_ref().and_then(|(_, s)| s.editor_id.clone()),
                "signature": summary.as_ref().map(|(_, s)| s.signature.clone()),
                "model_paths": if form_key_object_id(bfk).is_some() { json!(paths) } else { json!([]) },
                "placement_count": count,
                "sample_placed_form_ids": samples,
            }),
        ));
    }
    detail_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut race_rows: Vec<(&String, &(usize, usize))> = by_race.iter().collect();
    race_rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(b.0)));
    let mut race_json = vec![];
    for (race, (m, d)) in race_rows {
        let editor_id = if race == NO_RNAM { None } else { race_display_name(&plugin, &own_plugin, race)? };
        race_json.push(json!({"race": race, "editor_id": editor_id, "matched": m, "deleted": d}));
    }
    let result = json!({
        "plugin": plugin.name(),
        "base_types": if delete_all { vec!["ALL".to_string()] } else { requested.iter().cloned().collect() },
        "placed_scanned": placed_ids.len(),
        "placed_with_lock_data": xloc_ids.len(),
        "matched": matched.len(),
        "matched_with_lock_data": by_base.values().map(|c| c.with_lock_data).sum::<usize>(),
        "matched_lock_levels": level_rows(&lock_levels),
        "locked_base_records": locked_rows.into_iter().map(|r| r.2).collect::<Vec<_>>(),
        "matched_base_records": detail_rows.into_iter().map(|r| r.2).collect::<Vec<_>>(),
        "deleted": deleted,
        "dry_run": dry_run,
        "output": shown,
        "race_filter": race_filter.iter().map(|(fk, disp)| json!({"form_key": fk, "display": disp})).collect::<Vec<_>>(),
        "by_base_signature": by_base
            .iter()
            .filter(|(sig, c)| c.matched > 0 || requested.contains(*sig))
            .map(|(sig, c)| json!({"signature": sig, "matched": c.matched, "with_lock_data": c.with_lock_data, "deleted": c.deleted}))
            .collect::<Vec<_>>(),
        "by_race": race_json,
        "placed_signature_counts": placed_counts.iter().filter(|(_, c)| *c > 0).map(|(s, c)| json!({"signature": s, "count": c})).collect::<Vec<_>>(),
        "external_bases": external,
        "unresolved_bases": unresolved,
        "missing_name": missing_name,
    });
    emit(result, ctx)
}

struct MatchedChild {
    form_id: u32,
    form_key: String,
    signature: String,
    base_signature: Option<String>,
    base_form_key: Option<String>,
    base_editor_id: Option<String>,
    race: Option<String>,
    base_key: String,
    deleted: bool,
}

struct MasterPlugins {
    paths: Vec<std::path::PathBuf>,
    game: String,
    options: LoadOptions,
    cache: HashMap<String, Option<Plugin>>,
}

impl MasterPlugins {
    fn summary(&mut self, plugin_name: &str, oid: u32) -> Result<Option<RecordSummary>, CliError> {
        let key = plugin_name.to_lowercase();
        if !self.cache.contains_key(&key) {
            let found = self
                .paths
                .iter()
                .flat_map(|dir| [dir.join(plugin_name), dir.join("Data").join(plugin_name)])
                .find(|c| c.is_file());
            let loaded = match found {
                Some(path) => Some(Plugin::load(&path, &self.options).map_err(esp_err)?),
                None => None,
            };
            self.cache.insert(key.clone(), loaded);
        }
        let _ = &self.game;
        match &self.cache[&key] {
            Some(master) => master.record_summary(oid).map_err(esp_err),
            None => Ok(None),
        }
    }
}

pub fn delete_cell_children(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path"), Pos::One("cell_id")])
        .multi("--base-type")
        .multi("--keep-base-type")
        .flag("--keep-external")
        .multi("--child-type")
        .multi("--race")
        .multi("--keep-race")
        .val("--manifest")
        .dry_run_output()
        .loader();
    let Some(run) = begin(args, ctx, &["delete-cell-children"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let signatures = |name: &str| -> Result<BTreeSet<String>, CliError> {
        let mut out = BTreeSet::new();
        for item in p.multi(name).iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            out.insert(record_type_signature(item).map_err(esp_err)?.to_uppercase());
        }
        Ok(out)
    };
    let (base_filter, keep_base, child_filter) = (signatures("base_type")?, signatures("keep_base_type")?, signatures("child_type")?);
    if !base_filter.is_empty() && !keep_base.is_empty() {
        return Err(fail("--base-type and --keep-base-type are mutually exclusive."));
    }
    let specs = |name: &str| p.multi(name).iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
    let (race_specs, keep_race_specs) = (specs("race"), specs("keep_race"));
    if !race_specs.is_empty() && !keep_race_specs.is_empty() {
        return Err(fail("--race and --keep-race are mutually exclusive."));
    }
    let (target, shown) = target_of(p, p.pos("plugin_path"));
    let mut plugin = load_plugin(&plugin_file, &run.game, p)?;
    let own_plugin = plugin.name().to_lowercase();
    let mut masters = MasterPlugins {
        paths: master_search_paths(&run.game, &plugin_file),
        game: run.game.clone(),
        options: LoadOptions {
            game: Some(run.game.clone()),
            strings_dir: p.val("strings_dir").map(Into::into),
            language: p.val("language").map(String::from),
            ..LoadOptions::default()
        },
        cache: HashMap::new(),
    };
    let race_filter = resolve_race_specs(&plugin, &race_specs)?;
    let keep_race_filter = resolve_race_specs(&plugin, &keep_race_specs)?;
    let cell_oid = resolve_cell_object_id(&plugin, p.pos("cell_id"))?;
    let children = cell_children(&plugin, cell_oid)?;

    let mut base_cache: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    let mut race_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut by_child_sig: Vec<(String, usize)> = vec![];
    let mut by_base_sig: Vec<(String, usize, usize)> = vec![];
    let mut matched: Vec<MatchedChild> = vec![];
    for child in &children {
        let child_sig = child.signature.to_uppercase();
        match by_child_sig.iter_mut().find(|e| e.0 == child_sig) {
            Some(slot) => slot.1 += 1,
            None => by_child_sig.push((child_sig.clone(), 1)),
        }
        let base_fk = referenced_first(&plugin, &child.form_key, "NAME")?;
        let (mut base_sig, mut base_eid) = (None, None);
        if let Some(fk) = &base_fk {
            if !base_cache.contains_key(fk) {
                let summary = match form_key_object_id(fk) {
                    None => None,
                    Some(oid) => {
                        let plugin_name = fk.rsplit_once(':').map_or("", |(n, _)| n);
                        if plugin_name.to_lowercase() == own_plugin {
                            plugin.record_summary(oid).map_err(esp_err)?
                        } else {
                            masters.summary(plugin_name, oid)?
                        }
                    }
                };
                let external = summary.is_none() && fk.rsplit_once(':').map_or("", |(n, _)| n).to_lowercase() != own_plugin;
                let sig = if external { Some("<external>".to_string()) } else { summary.as_ref().map(|s| s.signature.clone()) };
                base_cache.insert(fk.clone(), (sig, summary.and_then(|s| s.editor_id)));
            }
            (base_sig, base_eid) = base_cache[fk].clone();
        }
        let base_key = base_sig.clone().unwrap_or_else(|| "<no-base>".into());
        if !by_base_sig.iter().any(|(s, _, _)| *s == base_key) {
            by_base_sig.push((base_key.clone(), 0, 0));
        }
        if !child_filter.is_empty() && !child_filter.contains(&child_sig) {
            continue;
        }
        if !base_filter.is_empty() && !base_sig.as_ref().is_some_and(|s| base_filter.contains(s)) {
            continue;
        }
        if base_sig.as_ref().is_some_and(|s| keep_base.contains(s)) {
            continue;
        }
        if p.flag("keep_external") && base_sig.as_deref() == Some("<external>") {
            continue;
        }
        let mut race_disp = None;
        if base_sig.as_deref() == Some("NPC_") && let Some(fk) = &base_fk {
            let race_fk = npc_race_form_key(&plugin, fk, &mut race_cache)?;
            let race_key = race_fk.as_ref().map(|r| r.to_lowercase());
            let in_filter = |filter: &RaceFilter| race_key.as_ref().is_some_and(|k| filter.iter().any(|(f, _)| f == k));
            if !race_filter.is_empty() && !in_filter(&race_filter) {
                continue;
            }
            if !keep_race_filter.is_empty() && in_filter(&keep_race_filter) {
                continue;
            }
            race_disp = match &race_fk {
                Some(r) => Some(race_display_name(&plugin, &own_plugin, r)?.unwrap_or_else(|| r.clone())),
                None => None,
            };
        } else if !race_filter.is_empty() {
            continue;
        }
        if let Some(slot) = by_base_sig.iter_mut().find(|e| e.0 == base_key) {
            slot.1 += 1;
        }
        matched.push(MatchedChild {
            form_id: child.form_id,
            form_key: child.form_key.clone(),
            signature: child_sig,
            base_signature: base_sig,
            base_form_key: base_fk,
            base_editor_id: base_eid,
            race: race_disp,
            base_key,
            deleted: false,
        });
    }

    let dry_run = p.flag("dry_run");
    let mut deleted = 0;
    if !matched.is_empty() && !dry_run {
        if p.val("output").is_some() && let Some(parent) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(CliError::io)?;
        }
        deleted = rt::plugin_handle_remove_records_native(plugin.handle(), matched.iter().map(|m| m.form_id).collect())
            .map_err(esp_err)?;
        for row in &mut matched {
            row.deleted = true;
            if let Some(slot) = by_base_sig.iter_mut().find(|e| e.0 == row.base_key) {
                slot.2 += 1;
            }
        }
        if deleted > 0 {
            save(&mut plugin, &target, false)?;
        }
    }
    let filters_plain = |filter: &RaceFilter| filter.iter().map(|(_, d)| json!(d)).collect::<Vec<_>>();
    if let Some(path) = p.val("manifest") {
        let mut ordered: Vec<&MatchedChild> = matched.iter().collect();
        let sort_key = |m: &MatchedChild| {
            (
                m.base_signature.clone().unwrap_or_else(|| "None".into()),
                m.base_editor_id.clone().or_else(|| m.base_form_key.clone()).unwrap_or_else(|| "None".into()),
                m.form_key.clone(),
            )
        };
        ordered.sort_by_key(|m| sort_key(m));
        let manifest = json!({
            "plugin": plugin.name(),
            "cell": hex6(cell_oid),
            "dry_run": dry_run,
            "filters": {
                "base_type": base_filter,
                "keep_base_type": keep_base,
                "child_type": child_filter,
                "race": filters_plain(&race_filter),
                "keep_race": filters_plain(&keep_race_filter),
            },
            "count": matched.len(),
            "records": ordered.iter().map(|m| json!({
                "form_key": m.form_key,
                "signature": m.signature,
                "base": m.base_editor_id.clone().or_else(|| m.base_form_key.clone()),
                "base_signature": m.base_signature,
                "race": m.race,
                "deleted": m.deleted,
            })).collect::<Vec<_>>(),
        });
        write_manifest(path, &manifest)?;
    }
    let pairs = |filter: &RaceFilter| filter.iter().map(|(fk, d)| json!({"form_key": fk, "display": d})).collect::<Vec<_>>();
    let mut child_rows = by_child_sig.clone();
    child_rows.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let mut base_rows = by_base_sig.clone();
    base_rows.sort_by_key(|(_, m, _)| if *m > 0 { -(*m as i64) } else { 0 });
    emit(
        json!({
            "plugin": plugin.name(),
            "cell": hex6(cell_oid),
            "total_children": children.len(),
            "matched": matched.len(),
            "deleted": deleted,
            "dry_run": dry_run,
            "output": shown,
            "manifest": p.val("manifest").map(py_path),
            "filters": {
                "base_type": base_filter,
                "keep_base_type": keep_base,
                "child_type": child_filter,
                "race": pairs(&race_filter),
                "keep_race": pairs(&keep_race_filter),
            },
            "by_child_signature": child_rows.iter().map(|(s, c)| json!({"signature": s, "count": c})).collect::<Vec<_>>(),
            "by_base_signature": base_rows.iter().map(|(s, m, d)| json!({"signature": s, "matched": m, "deleted": d})).collect::<Vec<_>>(),
        }),
        ctx,
    )
}
