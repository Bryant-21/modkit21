use super::{emit, fail, leaf_args, resolve};
use crate::commands::archive::{check_choice, parse_int};
use crate::error::CliError;
use crate::output::Ctx;
use crate::pyjson;
use clap::Parser;
use nif_core_native::processor_catalog::{
    NIF_PROCESSORS, NIF_VALIDATION_CHECKS, NifProcessorDescriptor, processor_command,
};
use nif_core_native::model::NifFile;
use nif_core_native::session_validation::{Issue, Severity, validate_nif};
use nif_core_native::skinning::shape_skin::validate_weights;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct FeaturesArgs {
    #[arg(long)]
    category: Option<String>,
    #[arg(long)]
    parity: Option<String>,
}

pub fn features(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: FeaturesArgs = leaf_args("features", rest)?;
    let category = match &args.category {
        Some(value) => {
            let known = ["NIF", "Report", "Animation", "Collision", "Shader"];
            let Some(found) = known.iter().find(|k| k.eq_ignore_ascii_case(value)) else {
                return Err(CliError::usage(format!(
                    "Invalid value for '--category': '{value}' is not one of {}.",
                    known.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ")
                )));
            };
            Some(*found)
        }
        None => None,
    };
    if let Some(parity) = &args.parity {
        check_choice("'--parity'", parity, &["complete", "partial", "missing"])?;
    }
    let processors: Vec<&NifProcessorDescriptor> = NIF_PROCESSORS
        .iter()
        .filter(|p| category.is_none_or(|c| p.category.eq_ignore_ascii_case(c)))
        .filter(|p| args.parity.as_deref().is_none_or(|v| p.parity == v))
        .collect();
    let count = |state: &str| processors.iter().filter(|p| p.parity == state).count();
    let by_command = |name: &str| processors.iter().filter(|p| processor_command(p.id) == name).count();
    let data = json!({
        "processors": processors.iter().map(|p| json!({
            "id": p.id, "class_name": p.class_name, "title": p.title, "category": p.category,
            "games": p.games, "extensions": p.extensions, "parity": p.parity, "command": processor_command(p.id),
        })).collect::<Vec<_>>(),
        "checks": NIF_VALIDATION_CHECKS.iter().map(|c| json!({
            "id": c.id, "title": c.title, "group": c.group, "extensions": c.extensions, "optional": c.optional,
        })).collect::<Vec<_>>(),
        "summary": {
            "processors": processors.len(),
            "checks": NIF_VALIDATION_CHECKS.len(),
            "parity": {"complete": count("complete"), "missing": count("missing"), "partial": count("partial")},
            "commands": {"process": by_command("process"), "report": by_command("report"), "validate": by_command("validate")},
        },
    });
    emit(data, ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct ValidateArgs {
    path: String,
    #[arg(long)]
    fix: bool,
    #[arg(long = "output", default_value = "")]
    output_path: String,
    #[arg(long, overrides_with = "no_recursive")]
    recursive: bool,
    #[arg(long = "no-recursive", overrides_with = "recursive")]
    no_recursive: bool,
    #[arg(long, default_value = "0", allow_hyphen_values = true)]
    jobs: String,
    #[arg(long = "report", default_value = "")]
    report_path: String,
    #[arg(long = "include-optional")]
    include_optional: bool,
    #[arg(long = "check")]
    checks: Vec<String>,
    #[arg(long = "shape", allow_hyphen_values = true)]
    shape_id: Option<String>,
}

fn validate_one(file: &Path, target: Option<&Path>, fix: bool, include_optional: bool, selected: &[String]) -> Value {
    let outcome = nif_core_native::validation_report::file_report(file, target, fix, include_optional).map(|mut report| {
        if !selected.is_empty() {
            let kept: Vec<Value> = report["findings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| selected.iter().any(|s| f["check"].as_str() == Some(s)))
                .cloned()
                .collect();
            report.insert("findings".into(), Value::Array(kept));
        }
        report
    });
    let mut result = Map::new();
    result.insert("path".into(), json!(file.display().to_string()));
    result.insert("output".into(), json!(target.map(|t| t.display().to_string()).unwrap_or_default()));
    match outcome {
        Ok(report) => {
            result.insert("success".into(), json!(true));
            result.extend(report);
        }
        Err(error) => {
            for (k, v) in [
                ("success", json!(false)),
                ("error", json!(error)),
                ("changed", json!(false)),
                ("changes", json!([])),
                ("warnings", json!([])),
                ("findings", json!([])),
            ] {
                result.insert(k.into(), v);
            }
        }
    }
    Value::Object(result)
}

fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["nif", "kf", "dds"].contains(&e.to_ascii_lowercase().as_str()))
}

fn collect_files(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                collect_files(&path, recursive, out);
            }
        } else if is_supported(&path) {
            out.push(path);
        }
    }
}

pub fn validate(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: ValidateArgs = leaf_args("validate", rest)?;
    let jobs = parse_int("'--jobs'", &args.jobs)?;
    if let Some(shape) = &args.shape_id {
        parse_int("'--shape'", shape)?;
    }
    let selected = args.checks.clone();
    let mut include_optional = args.include_optional;
    if !selected.is_empty() {
        let mut unknown: Vec<&str> = selected
            .iter()
            .map(String::as_str)
            .filter(|s| !NIF_VALIDATION_CHECKS.iter().any(|c| c.id == *s))
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        if !unknown.is_empty() {
            return fail(format!("Unknown NIF check ID(s): {}", unknown.join(", ")), ctx);
        }
        include_optional |= selected.iter().any(|s| NIF_VALIDATION_CHECKS.iter().any(|c| c.id == s && c.optional));
    }
    let source = resolve(Path::new(&args.path));
    if !source.exists() {
        if args.fix || !args.output_path.is_empty() || !args.report_path.is_empty() {
            return fail(format!("Path not found: {}", source.display()), ctx);
        }
        return match crate::session::SessionStore::default().load(&args.path) {
            Err(_) => fail(format!("Path or session not found: {}", args.path), ctx),
            Ok((state, _)) => session_report(&state, args.shape_id.as_deref(), ctx),
        };
    }
    if !args.output_path.is_empty() && !args.fix {
        return fail("--output requires --fix", ctx);
    }

    let (files, source_root) = if source.is_file() {
        if !is_supported(&source) {
            return fail(format!("Not a NIF, KF, or DDS file: {}", source.display()), ctx);
        }
        (vec![source.clone()], source.parent().map(Path::to_path_buf).unwrap_or_default())
    } else {
        let mut files = vec![];
        collect_files(&source, !args.no_recursive, &mut files);
        files.sort();
        (files, source.clone())
    };
    if files.is_empty() {
        return fail(format!("No NIF, KF, or DDS files found: {}", source.display()), ctx);
    }

    let destination = (!args.output_path.is_empty()).then(|| resolve(Path::new(&args.output_path)));
    let mut results: Vec<Value> = files
        .iter()
        .map(|file| {
            let target = args.fix.then(|| match &destination {
                None => file.clone(),
                Some(dest) if source.is_file() => {
                    if dest.is_dir() { dest.join(file.file_name().unwrap_or_default()) } else { dest.clone() }
                }
                Some(dest) => dest.join(file.strip_prefix(&source_root).unwrap_or(file)),
            });
            validate_one(file, target.as_deref(), args.fix, include_optional, &selected)
        })
        .collect();
    results.sort_by_key(|r| r["path"].as_str().unwrap_or_default().to_lowercase());

    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get() as i64);
    let job_count = if jobs > 0 { jobs } else { 8.min(1.max(cpus - 1)) };

    let mut severities: BTreeMap<String, i64> = BTreeMap::new();
    let mut rules: BTreeMap<String, i64> = BTreeMap::new();
    let mut games: BTreeMap<String, i64> = BTreeMap::new();
    let mut sample = vec![];
    for result in &results {
        for finding in result["findings"].as_array().into_iter().flatten() {
            *severities.entry(finding["severity"].as_str().unwrap_or_default().into()).or_default() += 1;
            *rules.entry(finding["rule"].as_str().unwrap_or_default().into()).or_default() += 1;
            if sample.len() < 100 {
                let mut row = Map::new();
                row.insert("path".into(), result["path"].clone());
                row.extend(finding.as_object().cloned().unwrap_or_default());
                sample.push(Value::Object(row));
            }
        }
        if result["success"] == json!(true) {
            let game = result.get("game").and_then(Value::as_str).unwrap_or("unknown");
            *games.entry(game.into()).or_default() += 1;
        }
    }
    let has_error = |r: &Value| r["findings"].as_array().is_some_and(|f| f.iter().any(|x| x["severity"] == "error"));
    let report_file = (!args.report_path.is_empty()).then(|| resolve(Path::new(&args.report_path)));
    let mut checks_sorted = selected;
    checks_sorted.sort();
    checks_sorted.dedup();
    let mut summary = json!({
        "path": source.display().to_string(),
        "files": results.len(),
        "valid": results.iter().filter(|r| r["success"] == json!(true) && !has_error(r)).count(),
        "files_with_findings": results.iter().filter(|r| r["findings"].as_array().is_some_and(|f| !f.is_empty())).count(),
        "fixed_files": results.iter().filter(|r| r["changed"] == json!(true)).count(),
        "changes": results.iter().map(|r| r["changes"].as_array().map_or(0, Vec::len)).sum::<usize>(),
        "games": games,
        "findings": severities,
        "rules": rules,
        "failures": results.iter().filter(|r| r["success"] != json!(true))
            .map(|r| json!({"path": r["path"], "error": r.get("error").cloned().unwrap_or(json!(""))})).collect::<Vec<_>>(),
        "sample_findings": sample,
        "report": report_file.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
        "jobs": job_count,
        "include_optional": include_optional,
        "checks": checks_sorted,
    });
    if let Some(file) = &report_file {
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(CliError::io)?;
        }
        let document = json!({"summary": summary, "results": results});
        std::fs::write(file, pyjson::dumps(&document, &pyjson::PRETTY)).map_err(CliError::io)?;
    } else if results.len() == 1 {
        summary["result"] = results.remove(0);
    }
    emit(summary, ctx)
}

fn issue_json(issue: &Issue) -> Value {
    let mut row = json!({"severity": issue.severity.lowercase(), "block": issue.block_id, "message": issue.message});
    if !issue.field.is_empty() {
        row["field"] = json!(issue.field);
    }
    row
}

fn session_report(state: &Path, shape_id: Option<&str>, ctx: &Ctx) -> Result<(), CliError> {
    let nif = match NifFile::load(state) {
        Ok(nif) => nif,
        Err(error) => return fail(error.to_string(), ctx),
    };
    if let Some(shape) = shape_id {
        let id = parse_int("'--shape'", shape)?;
        return match validate_weights(&nif, id) {
            Ok(report) => emit(report, ctx),
            Err(message) => fail(message, ctx),
        };
    }
    let report = validate_nif(&nif);
    let by_severity = |severity: Severity| -> Vec<Value> {
        report.issues.iter().filter(|i| i.severity == severity).map(issue_json).collect()
    };
    let (errors, warnings, infos) = (by_severity(Severity::Error), by_severity(Severity::Warning), by_severity(Severity::Info));
    emit(
        json!({
            "valid": errors.is_empty(),
            "block_count": report.block_count,
            "root_blocks": report.root_blocks,
            "error_count": errors.len(),
            "warning_count": warnings.len(),
            "info_count": infos.len(),
            "errors": errors,
            "warnings": warnings,
            "infos": infos,
            "issues": report.issues.iter().map(issue_json).collect::<Vec<_>>(),
        }),
        ctx,
    )
}
