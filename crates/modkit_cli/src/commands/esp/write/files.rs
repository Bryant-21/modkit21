use super::args::{Pos, Spec};
use super::io::*;
use crate::commands::GroupArgs;
use crate::commands::archive::check_choice;
use crate::error::CliError;
use crate::output::{Ctx, format_json};
use esp_authoring_core::export::{ExportOptions, TextFormat, export_plugin_to_dir};
use esp_authoring_core::import::{ImportOptions, import_dir_to_plugin, import_plugin_text};
use esp_authoring_core::mod_authoring::{NewPluginOptions, new_plugin_file};
use esp_authoring_core::plugin_runtime as rt;
use serde_json::Value;
use std::path::Path;

/// `_detect_text_format`: explicit choice, else yaml for `.yaml`/`.yml`, else json.
fn detect_text_format(source: &str, explicit: Option<&str>) -> String {
    if let Some(format) = explicit {
        return format.to_string();
    }
    let lower = source.to_lowercase();
    if lower.ends_with(".yaml") || lower.ends_with(".yml") { "yaml".into() } else { "json".into() }
}

pub fn export(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")]).val("--mode").val("--encoding").val("--output").loader();
    let Some(run) = begin(args, ctx, &["export"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let mode = p.val("mode").unwrap_or("lossless");
    check_choice("'--mode'", mode, &["lossless", "semantic", "authoring"])?;
    if let Some(encoding) = p.val("encoding") {
        check_choice("'--encoding'", encoding, &["json", "yaml"])?;
    }
    let destination = p.val("output").unwrap_or("-");
    let output_path = (destination != "-").then_some(destination);
    let format = detect_text_format(output_path.unwrap_or(p.pos("plugin_path")), p.val("encoding"));
    let plugin = load_plugin(&plugin_file, &run.game, p)?;
    let raw = rt::plugin_handle_export_plugin_text_native(plugin.handle(), mode, &format).map_err(esp_err)?;
    let text = if format == "yaml" {
        raw
    } else {
        let value: Value = serde_json::from_str(&raw).map_err(|e| fail(e.to_string()))?;
        format_json(&value, if ctx.fmt == "pretty" { "pretty" } else { "json" })
    };
    match output_path {
        None => {
            println!("{text}");
        }
        Some(path) => {
            let file = Path::new(path);
            if let Some(parent) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).map_err(CliError::io)?;
            }
            // Python write_text on Windows translates newlines
            std::fs::write(file, text.replace('\n', "\r\n")).map_err(CliError::io)?;
            println!("Exported {} to {}", plugin.name(), py_path(path));
        }
    }
    Ok(())
}

pub fn export_authoring(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("plugin_path")]).req("--output-dir").val("--jobs").val("--format").loader();
    let Some(run) = begin(args, ctx, &["export-authoring"], spec)? else { return Ok(()) };
    let p = &run.p;
    let plugin_file = require_plugin(p.pos("plugin_path"))?;
    let format = p.val("format").unwrap_or("json");
    check_choice("'--format'", format, &["json", "yaml"])?;
    let jobs = match p.val("jobs") {
        Some(text) => Some(crate::commands::archive::parse_int("'--jobs'", text)?.max(0) as usize),
        None => None,
    };
    let output_dir = p.val("output_dir").unwrap_or_default();
    let plugin = load_plugin(&plugin_file, &run.game, p)?;
    let options = ExportOptions {
        game: Some(run.game.clone()),
        format: if format == "yaml" { TextFormat::Yaml } else { TextFormat::Json },
        jobs,
        skip_signatures: vec![],
    };
    export_plugin_to_dir(&plugin_file, Path::new(output_dir), &options).map_err(esp_err)?;
    println!("Exported {} to {}", plugin.name(), py_path(output_dir));
    Ok(())
}

fn convert_text(args: &GroupArgs, ctx: &Ctx, leaf: &str, saved: &str) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("source_path")]).val("--format").req("--output").val("--game").val("--backend");
    let Some(run) = begin(args, ctx, &[leaf], spec)? else { return Ok(()) };
    let p = &run.p;
    let source_text = p.pos("source_path");
    if !Path::new(source_text).is_file() {
        return Err(fail(format!("Export file not found: {}", py_path(source_text))));
    }
    if let Some(format) = p.val("format") {
        check_choice("'--format'", format, &["json", "yaml"])?;
    }
    let format = detect_text_format(source_text, p.val("format"));
    let output_text = p.val("output").unwrap_or_default();
    let target = Path::new(output_text);
    if let Some(parent) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    import_plugin_text(source_text, output_text, p.val("game"), Some(&format)).map_err(esp_err)?;
    println!("{saved} {}", py_path(output_text));
    Ok(())
}

pub fn import(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    convert_text(args, ctx, "import", "Saved plugin to")
}

pub fn build(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    convert_text(args, ctx, "build", "Built plugin to")
}

pub fn build_authoring(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("source_dir")]).req("--output").val("--game");
    let Some(run) = begin(args, ctx, &["build-authoring"], spec)? else { return Ok(()) };
    let p = &run.p;
    let source_text = p.pos("source_dir");
    if !Path::new(source_text).is_dir() {
        return Err(fail(format!("Authoring directory not found: {}", py_path(source_text))));
    }
    let output_text = p.val("output").unwrap_or_default();
    let target = Path::new(output_text);
    if let Some(parent) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    let options = ImportOptions { game: p.val("game").map(String::from), ..ImportOptions::default() };
    import_dir_to_plugin(Path::new(source_text), target, &options).map_err(esp_err)?;
    println!("Built plugin to {}", py_path(output_text));
    Ok(())
}

pub fn new(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("output_path")])
        .toggle("--esm", "--no-esm")
        .toggle("--light", "--no-light")
        .flag("--esl")
        .flag("--medium")
        .flag("--update")
        .flag("--localized")
        .multi("--master")
        .flag("--no-masters")
        .flag("--force")
        .val("--backend");
    let Some(run) = begin(args, ctx, &["new"], spec)? else { return Ok(()) };
    let p = &run.p;
    let output_text = p.pos("output_path");
    let out = Path::new(output_text);
    let suffix = out.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let extension = suffix.trim_start_matches('.').to_lowercase();
    if !matches!(extension.as_str(), "esp" | "esm" | "esl") {
        let shown = if suffix.is_empty() { "none".to_string() } else { suffix.clone() };
        return Err(fail(format!("Output extension must be .esp, .esm, or .esl (got '{shown}').")));
    }
    let options = NewPluginOptions {
        extension,
        masters: p.multi("master").to_vec(),
        include_base_master: !p.flag("no_masters"),
        set_master: p.toggle("esm"),
        set_light: if p.flag("esl") { Some(true) } else { p.toggle("light") },
        set_medium: p.flag("medium"),
        set_update: p.flag("update"),
        set_localized: p.flag("localized"),
        force: p.flag("force"),
    };
    let summary = new_plugin_file(out, &run.game, &options).map_err(esp_err)?;
    let mut value = serde_json::to_value(summary).map_err(|e| fail(e.to_string()))?;
    value["output"] = Value::String(py_path(output_text));
    value["plugin"] = Value::String(out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    emit(value, ctx)
}
