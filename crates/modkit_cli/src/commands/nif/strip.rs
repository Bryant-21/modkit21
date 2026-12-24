use super::ops::py_json_error;
use super::{emit, fail, leaf_args, normpath_abs};
use crate::commands::archive::parse_int;
use crate::error::CliError;
use crate::output::Ctx;
use crate::pyjson::{self, py_str};
use clap::Parser;
use esp_authoring_core::plugin_api::{LoadOptions, Plugin};
use esp_authoring_core::plugin_runtime as rt;
use nif_core_native::convert_file::{ConvertFileOptions, convert_nif_file};
use nif_core_native::model::{NifFile, NifValue};
use nif_core_native::operations::collision::remove_collision;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

fn collision_object(nif: &NifFile, block_id: usize) -> Option<usize> {
    let id = nif.ref_index(block_id, "Collision Object")?;
    matches!(nif.blocks[id].type_name.as_str(), "bhkCollisionObject" | "bhkNPCollisionObject").then_some(id)
}

/// Re-scans after each removal because `remove_collision` shifts block indices.
fn strip_all_collision_subtrees(nif: &mut NifFile) -> usize {
    let mut removed = 0;
    for _ in 0..64 {
        let Some(target) = (0..nif.blocks.len()).find(|id| collision_object(nif, *id).is_some()) else { break };
        if !remove_collision(nif, target).success {
            break;
        }
        removed += 1;
    }
    removed
}

fn has_havok_collision_blocks(nif: &NifFile) -> bool {
    nif.blocks.iter().any(|block| block.type_name.starts_with("bhk"))
}

fn clear_havok_bsx_flag_if_no_collision(nif: &mut NifFile) -> usize {
    if has_havok_collision_blocks(nif) {
        return 0;
    }
    let mut cleared = 0;
    for block in nif.blocks.iter_mut().filter(|b| b.type_name == "BSXFlags") {
        let Some(slot) = block.get_field_mut("Integer Data") else { continue };
        let updated = match slot {
            NifValue::Int(v) if *v & 0x02 != 0 => NifValue::Int(*v & !0x02),
            NifValue::UInt(v) if *v & 0x02 != 0 => NifValue::UInt(*v & !0x02),
            _ => continue,
        };
        *slot = updated;
        cleared += 1;
    }
    cleared
}

/// `str(Path(text))` on Windows.
fn windows_path(text: &str) -> String {
    if cfg!(windows) { text.replace('/', "\\") } else { text.to_string() }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct StripArgs {
    path: String,
    #[arg(long = "output", default_value = "")]
    output_path: String,
}

pub fn strip_all_collision(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: StripArgs = leaf_args("strip-all-collision", rest)?;
    let source = normpath_abs(&args.path);
    let destination = normpath_abs(if args.output_path.is_empty() { &args.path } else { &args.output_path });
    if !Path::new(&source).is_file() {
        return fail(format!("File not found: {source}"), ctx);
    }
    let result = (|| -> Result<Value, String> {
        let mut nif = NifFile::load(&source).map_err(|e| e.to_string())?;
        let before = nif.blocks.len();
        let removed = strip_all_collision_subtrees(&mut nif);
        let cleared = clear_havok_bsx_flag_if_no_collision(&mut nif);
        nif.save(Some(PathBuf::from(&destination))).map_err(|e| e.to_string())?;
        Ok(json!({
            "path": source,
            "output": destination,
            "removed_collision_roots": removed,
            "cleared_bsx_flags": cleared,
            "blocks_before": before,
            "blocks_after": nif.blocks.len(),
        }))
    })();
    match result {
        Ok(data) => emit(data, ctx),
        Err(error) => fail(error, ctx),
    }
}

fn job_count(jobs: i64) -> usize {
    if jobs > 0 {
        return jobs as usize;
    }
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    8.min(1.max(cpus.saturating_sub(1)))
}

fn truthy(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    })
}

fn batch_item(item: &Map<String, Value>, backup_base: Option<&Path>) -> Value {
    let model = truthy(item.get("model")).map(py_str).unwrap_or_default();
    let source = truthy(item.get("source"));
    let output = truthy(item.get("output")).or_else(|| truthy(item.get("target")));
    let (Some(source), Some(output)) = (source, output) else {
        return json!({
            "model": model,
            "source": source.map(py_str).unwrap_or_default(),
            "output": output.map(py_str).unwrap_or_default(),
            "success": false,
            "error": "missing source/output",
        });
    };
    let (source, output) = (windows_path(&py_str(source)), windows_path(&py_str(output)));
    let (src, dst) = (Path::new(&source), Path::new(&output));
    if !src.is_file() {
        return json!({"model": model, "source": source, "output": output, "success": false, "error": "source missing"});
    }
    let failure = |error: String| json!({"model": model, "source": source, "output": output, "success": false, "error": error});
    if let Some(parent) = dst.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return failure(error.to_string());
    }
    let mut backup = String::new();
    if let Some(base) = backup_base
        && dst.exists()
    {
        let relative = if model.is_empty() {
            PathBuf::from(dst.file_name().unwrap_or_default())
        } else {
            model.replace(['\\', '/'], std::path::MAIN_SEPARATOR_STR).into()
        };
        let backup_path = base.join(relative);
        let copied = (|| -> std::io::Result<()> {
            if let Some(parent) = backup_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if !backup_path.exists() {
                std::fs::copy(dst, &backup_path)?;
            }
            Ok(())
        })();
        if let Err(error) = copied {
            return failure(error.to_string());
        }
        backup = backup_path.display().to_string();
    }
    let outcome = (|| -> Result<(usize, usize, usize, usize, bool), String> {
        let mut nif = NifFile::load(src).map_err(|e| e.to_string())?;
        let before = nif.blocks.len();
        let removed = strip_all_collision_subtrees(&mut nif);
        let cleared = clear_havok_bsx_flag_if_no_collision(&mut nif);
        let remains = has_havok_collision_blocks(&nif);
        nif.save(Some(dst.to_path_buf())).map_err(|e| e.to_string())?;
        Ok((removed, cleared, before, nif.blocks.len(), remains))
    })();
    match outcome {
        Ok((removed, cleared, before, after, remains)) => json!({
            "model": model,
            "source": source,
            "output": output,
            "backup": backup,
            "success": !remains,
            "removed_collision_roots": removed,
            "cleared_bsx_flags": cleared,
            "blocks_before": before,
            "blocks_after": after,
            "error": if remains { "collision remains after strip" } else { "" },
        }),
        Err(error) => failure(error),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct StripBatchArgs {
    manifest_path: String,
    #[arg(long, default_value = "0", allow_hyphen_values = true)]
    jobs: String,
    #[arg(long = "backup-root", default_value = "")]
    backup_root: String,
    #[arg(long = "manifest-out", default_value = "")]
    manifest_out: String,
}

fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

pub fn strip_all_collision_batch(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: StripBatchArgs = leaf_args("strip-all-collision-batch", rest)?;
    let jobs = parse_int("'--jobs'", &args.jobs)?;
    let manifest_file = normpath_abs(&args.manifest_path);
    if !Path::new(&manifest_file).is_file() {
        return fail(format!("Manifest not found: {manifest_file}"), ctx);
    }
    let text = match std::fs::read_to_string(&manifest_file) {
        Ok(text) => text,
        Err(error) => return fail(format!("Could not read manifest: {error}"), ctx),
    };
    let payload: Value = match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(payload) => payload,
        Err(error) => return fail(format!("Could not read manifest: {}", py_json_error(&text, &error)), ctx),
    };
    let items = match &payload {
        Value::Object(map) => map.get("items").unwrap_or(&payload),
        other => other,
    };
    let Some(items) = items.as_array() else {
        return fail("Manifest must be a JSON array or an object with an items array", ctx);
    };
    let mut objects = Vec::with_capacity(items.len());
    for item in items {
        match item.as_object() {
            Some(object) => objects.push(object),
            None => return Err(CliError::failed(format!("'{}' object has no attribute 'get'", py_type_name(item)))),
        }
    }
    let jobs = job_count(jobs);
    let backup_base = (!args.backup_root.is_empty()).then(|| PathBuf::from(&args.backup_root));
    let total = objects.len();
    let results = Mutex::new(Vec::<Value>::with_capacity(total));
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..jobs.min(total.max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(item) = objects.get(index) else { break };
                    let row = batch_item(item, backup_base.as_deref());
                    let mut rows = results.lock().unwrap();
                    rows.push(row);
                    let completed = rows.len();
                    if completed == total || completed.is_multiple_of(25) {
                        let errors = rows.iter().filter(|r| !r["success"].as_bool().unwrap_or(false)).count();
                        eprintln!("strip-all-collision-batch: completed {completed}/{total} errors={errors}");
                    }
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    let sort_text = |row: &Value| {
        truthy(row.get("model")).or_else(|| truthy(row.get("output"))).map(py_str).unwrap_or_default()
    };
    results.sort_by_key(sort_text);
    if !args.manifest_out.is_empty() {
        let out = PathBuf::from(&args.manifest_out);
        let written = (|| -> std::io::Result<()> {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&out, pyjson::dumps(&Value::Array(results.clone()), &pyjson::PRETTY))
        })();
        if let Err(error) = written {
            return Err(CliError::io(error));
        }
    }
    let errors: Vec<&Value> = results.iter().filter(|r| !r["success"].as_bool().unwrap_or(false)).collect();
    emit(
        json!({
            "count": results.len(),
            "success": results.len() - errors.len(),
            "errors": errors,
            "manifest_out": args.manifest_out,
            "jobs": jobs,
        }),
        ctx,
    )
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct PortCellArgs {
    plugin_path: String,
    cell_id: String,
    #[arg(long = "base-type", required = true)]
    base_types: Vec<String>,
    #[arg(long = "source-dir", required = true)]
    source_dir: String,
    #[arg(long = "output-dir", required = true)]
    output_dir: String,
    #[arg(long = "source-game", default_value = "fo76")]
    source_game: String,
    #[arg(long = "target-game", default_value = "fo4")]
    target_game: String,
    #[arg(long = "strip-collision")]
    strip_collision: bool,
    #[arg(long = "include-external")]
    include_external: bool,
    #[arg(long = "model")]
    model_filters: Vec<String>,
    #[arg(long, default_value = "0", allow_hyphen_values = true)]
    jobs: String,
}

fn normalize_model_filter(model: &str) -> String {
    rt::nif_model_key(model)
}

fn esp_message(error: impl std::fmt::Display) -> CliError {
    CliError::failed(error.to_string())
}

/// Hex FormID (`6240BB`, `0x6240BB`) or a CELL EditorID in the plugin.
fn resolve_cell_object_id(plugin: &Plugin, cell_id: &str) -> Result<u32, CliError> {
    let text = cell_id.trim();
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    if let Ok(value) = u64::from_str_radix(digits, 16) {
        return Ok((value & 0x00FF_FFFF) as u32);
    }
    let rows = plugin.record_index_rows(Some(&["CELL"]), None).map_err(esp_message)?;
    for (_, editor_id, _, object_id, _) in rows {
        if !editor_id.is_empty() && editor_id.to_lowercase() == text.to_lowercase() {
            return Ok(object_id & 0x00FF_FFFF);
        }
    }
    Err(CliError::failed(format!(
        "Could not resolve CELL '{cell_id}' (pass a local hex FormID like 6240BB or a CELL EditorID)."
    )))
}

struct Converted {
    model: String,
    owner: String,
    converted: bool,
    stripped: usize,
    error: String,
}

fn convert_one(model: &str, owner: &str, movable_world_model: Option<bool>, args: &PortCellArgs) -> Converted {
    let outcome = |converted: bool, stripped: usize, error: String| Converted {
        model: model.to_string(),
        owner: owner.to_string(),
        converted,
        stripped,
        error,
    };
    let separator = std::path::MAIN_SEPARATOR_STR;
    let normalized = model.replace(['/', '\\'], separator);
    let mut relative = normalized.trim_start_matches(separator).to_string();
    let prefix = format!("meshes{separator}");
    if relative.to_lowercase().starts_with(&prefix) {
        relative = relative[prefix.len()..].to_string();
    }
    let source = Path::new(&args.source_dir).join("Meshes").join(&relative);
    let destination = Path::new(&args.output_dir).join("Meshes").join(&relative);
    if !source.is_file() {
        return outcome(false, 0, format!("source NIF missing: {}", source.display()));
    }
    if let Some(parent) = destination.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return outcome(false, 0, error.to_string());
    }
    let options = ConvertFileOptions { movable_world_model, ..ConvertFileOptions::default() };
    match convert_nif_file(&source, &destination, &args.source_game, &args.target_game, None, &options) {
        Err(error) => outcome(false, 0, error.to_string()),
        Ok(report) if !report.supported => {
            let errors = if report.errors.is_empty() { "unsupported".to_string() } else { report.errors.join("; ") };
            outcome(false, 0, errors)
        }
        Ok(_) => {
            let mut stripped = 0;
            if args.strip_collision {
                let result = NifFile::load(&destination).map_err(|e| e.to_string()).and_then(|mut nif| {
                    stripped = strip_all_collision_subtrees(&mut nif);
                    nif.save(Some(destination.clone())).map_err(|e| e.to_string())
                });
                if let Err(error) = result {
                    return outcome(false, 0, error);
                }
            }
            outcome(true, stripped, String::new())
        }
    }
}

pub fn port_cell_nifs(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: PortCellArgs = leaf_args("port-cell-nifs", rest)?;
    let jobs = job_count(parse_int("'--jobs'", &args.jobs)?);
    let wanted: BTreeSet<String> = args.base_types.iter().map(|t| t.trim().to_uppercase()).collect();
    let wanted_models: BTreeSet<String> = args.model_filters.iter().map(|m| normalize_model_filter(m)).collect();

    let plugin_file = Path::new(&args.plugin_path);
    if !plugin_file.is_file() {
        return Err(CliError::failed(format!("Plugin not found: {}", args.plugin_path)));
    }
    let options = LoadOptions { game: Some(ctx.game.clone()), ..LoadOptions::default() };
    let plugin = Plugin::load(plugin_file, &options).map_err(esp_message)?;
    let own = plugin.name().to_lowercase();
    let cell_object_id = resolve_cell_object_id(&plugin, &args.cell_id)?;
    let children_text = rt::plugin_handle_collect_cell_children_json(plugin.handle(), cell_object_id).map_err(esp_message)?;
    let children: Vec<Value> = serde_json::from_str(&children_text).map_err(esp_message)?;
    let mut base_form_keys: Vec<String> = vec![];
    for child in &children {
        let form_key = child["form_key"].as_str().unwrap_or("");
        let references =
            rt::plugin_handle_get_referenced_form_keys_by_subrecord_native(plugin.handle(), form_key, "NAME").map_err(esp_message)?;
        let Some(base) = references.into_iter().next().filter(|b| !b.is_empty()) else { continue };
        if !args.include_external && base.split(':').next().unwrap_or("").to_lowercase() != own {
            continue;
        }
        if !base_form_keys.contains(&base) {
            base_form_keys.push(base);
        }
    }
    eprintln!(
        "port-cell-nifs: found {} unique placed base FormKeys; collecting NIF assets...",
        base_form_keys.len()
    );
    let fo76_to_fo4 = args.source_game.eq_ignore_ascii_case("fo76") && args.target_game.eq_ignore_ascii_case("fo4");
    let assets = rt::plugin_handle_collect_assets_native(
        vec![plugin.handle()],
        vec![],
        Some(vec!["nif".to_string()]),
        Some(wanted.iter().cloned().collect()),
        Some(base_form_keys),
    )
    .map_err(esp_message)?;
    let mut models: Vec<(String, String, Option<bool>)> = vec![];
    let mut model_indices: HashMap<String, usize> = HashMap::new();
    for asset in assets {
        let (model, owner) = (asset.1, asset.2);
        if model.is_empty() {
            continue;
        }
        let movable = fo76_to_fo4.then(|| rt::fo76_movable_world_model_owner(
            asset.6.iter().map(|claim| (claim.1.as_str(), claim.2.as_str())),
        )).flatten();
        let key = if fo76_to_fo4 { normalize_model_filter(&model) } else { model.clone() };
        let index = *model_indices.entry(key).or_insert(models.len());
        if let Some((_, _, existing_movable)) = models.get_mut(index) {
            *existing_movable = (*existing_movable).max(movable);
        } else {
            models.push((model, owner, movable));
        }
    }
    if !wanted_models.is_empty() {
        models.retain(|(model, _, _)| wanted_models.contains(&normalize_model_filter(model)));
    }
    if fo76_to_fo4 {
        let unresolved: HashSet<_> = models.iter().filter(|(_, _, role)| *role != Some(true))
            .map(|(model, _, _)| normalize_model_filter(model)).collect();
        let movable = rt::plugin_handle_fo76_movable_world_models(plugin.handle(), &unresolved).map_err(esp_message)?;
        for (model, _, role) in &mut models {
            if *role != Some(true) && movable.contains(&normalize_model_filter(model)) {
                *role = Some(true);
            }
        }
    }
    drop(plugin);
    let matched: BTreeSet<String> = models.iter().map(|(m, _, _)| normalize_model_filter(m)).collect();
    let missing_filters: Vec<String> = wanted_models.difference(&matched).cloned().collect();
    eprintln!(
        "port-cell-nifs: converting {} unique NIF(s) with {jobs} job(s){}",
        models.len(),
        if args.strip_collision { " and stripping collision" } else { "" }
    );

    let total = models.len();
    let next = AtomicUsize::new(0);
    let finished = Mutex::new(Vec::<Converted>::with_capacity(total));
    std::thread::scope(|scope| {
        for _ in 0..jobs.min(total.max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some((model, owner, movable)) = models.get(index) else { break };
                    let row = convert_one(model, owner, *movable, &args);
                    let mut rows = finished.lock().unwrap();
                    rows.push(row);
                    let completed = rows.len();
                    if completed == total || completed.is_multiple_of(10) {
                        let converted = rows.iter().filter(|r| r.converted).count();
                        let errors = rows.iter().filter(|r| !r.error.is_empty()).count();
                        eprintln!("port-cell-nifs: completed {completed}/{total} converted={converted} errors={errors}");
                    }
                }
            });
        }
    });
    let mut finished = finished.into_inner().unwrap();
    finished.sort_by(|a, b| a.model.cmp(&b.model));
    let converted = finished.iter().filter(|r| r.converted).count();
    let stripped = finished.iter().filter(|r| r.stripped > 0).count();
    let errors: Vec<Value> = finished
        .iter()
        .filter(|r| !r.error.is_empty())
        .map(|r| json!({"model": r.model, "owner": r.owner, "error": r.error}))
        .collect();
    emit(
        json!({
            "cell": args.cell_id,
            "base_types": wanted,
            "model_filters": wanted_models,
            "missing_model_filters": missing_filters,
            "jobs": jobs,
            "unique_models": total,
            "converted": converted,
            "strip_collision": args.strip_collision,
            "stripped_collision": stripped,
            "error_count": errors.len(),
            "errors": errors.iter().take(25).collect::<Vec<_>>(),
        }),
        ctx,
    )?;
    let mut problems = vec![];
    if !missing_filters.is_empty() {
        problems.push(format!("{} model filter(s) did not match placed NIFs", missing_filters.len()));
    }
    if !errors.is_empty() {
        problems.push(format!("{} NIF conversion(s) failed", errors.len()));
    }
    if problems.is_empty() { Ok(()) } else { Err(CliError::failed(problems.join("; "))) }
}
