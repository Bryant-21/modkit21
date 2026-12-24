use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use nif_core_native::processor_catalog::NIF_VALIDATION_CHECKS;
pub use nif_core_native::validation_report::file_report as native_file_report;
use serde_json::{Map, Value, json};

use super::report::{FileValidator, ValidationReport, bounded_fix_worker_count, norm_key, resolve_lenient};
use crate::common::run_pool;

#[derive(Clone, Debug, PartialEq)]
pub struct ValidationCheck {
    pub id: String,
    pub title: String,
    pub group: String,
    pub extensions: Vec<String>,
    pub optional: bool,
}

impl ValidationCheck {
    pub fn new(id: &str, title: &str, group: &str, extensions: &[&str], optional: bool) -> Self {
        Self {
            id: id.into(),
            title: if title.is_empty() { id.into() } else { title.into() },
            group: if group.is_empty() { "Other".into() } else { group.into() },
            extensions: extensions.iter().filter(|e| !e.is_empty()).map(|e| e.to_lowercase().trim_start_matches('.').to_owned()).collect(),
            optional,
        }
    }
}

/// The native check catalog (`nif features` `checks`).
pub fn native_validation_checks() -> Vec<ValidationCheck> {
    NIF_VALIDATION_CHECKS.iter().filter(|c| !c.id.is_empty()).map(|c| ValidationCheck::new(c.id, c.title, c.group, c.extensions, c.optional)).collect()
}

pub fn default_validation_check_ids(checks: &[ValidationCheck]) -> BTreeSet<String> {
    checks.iter().filter(|c| !c.optional).map(|c| c.id.clone()).collect()
}

/// Files whose extension a selected check covers, sorted by normalized path.
pub fn collect_validation_files(
    source: &Path,
    checks: &[ValidationCheck],
    selected: &BTreeSet<String>,
    recursive: bool,
    path_contains: &str,
) -> Result<Vec<PathBuf>, String> {
    let source = resolve_lenient(source);
    if !source.exists() {
        return Err(format!("Input path not found: {}", source.display()));
    }
    if selected.is_empty() {
        return Err("Select at least one validation check".into());
    }
    let extensions: BTreeSet<&str> = checks.iter().filter(|c| selected.contains(&c.id)).flat_map(|c| c.extensions.iter().map(String::as_str)).collect();
    if extensions.is_empty() {
        return Err("The selected checks do not support any file types".into());
    }
    let needle = path_contains.trim().to_lowercase();
    let accepted = |path: &Path, display: &str| {
        path.extension().is_some_and(|e| extensions.contains(e.to_string_lossy().to_lowercase().as_str()))
            && (needle.is_empty() || display.to_lowercase().contains(&needle))
    };
    if source.is_file() {
        let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
        return Ok(if accepted(&source, &name) { vec![source] } else { Vec::new() });
    }
    fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_file() {
                out.push(path);
            } else if recursive && path.is_dir() {
                walk(&path, recursive, out);
            }
        }
    }
    let mut all = Vec::new();
    walk(&source, recursive, &mut all);
    let mut files: Vec<PathBuf> = all.into_iter().filter(|p| accepted(p, &p.strip_prefix(&source).unwrap_or(p).to_string_lossy())).collect();
    files.sort_by_key(|p| norm_key(p));
    Ok(files)
}

/// `(done, total, per-file row)`.
pub type ScanProgress<'a> = dyn FnMut(usize, usize, &Map<String, Value>) + 'a;

pub struct ScanOptions {
    pub selected: BTreeSet<String>,
    pub recursive: bool,
    pub path_contains: String,
    pub skip_errors: bool,
    pub max_workers: usize,
}

pub struct ScanResult {
    pub report: ValidationReport,
    pub cancelled: bool,
    pub candidates: usize,
    pub processed: usize,
}

pub fn run_validation_scan(
    source: &Path,
    checks: &[ValidationCheck],
    opts: &ScanOptions,
    cancel: &(dyn Fn() -> bool + Sync),
    on_discovered: &mut dyn FnMut(usize, usize),
    on_progress: &mut ScanProgress<'_>,
    validator: &FileValidator<'_>,
) -> Result<ScanResult, String> {
    let unknown: Vec<&str> = opts.selected.iter().filter(|id| !checks.iter().any(|c| &c.id == *id)).map(String::as_str).collect();
    if !unknown.is_empty() {
        return Err(format!("Unknown validation check(s): {}", unknown.join(", ")));
    }
    let source = resolve_lenient(source);
    let files = collect_validation_files(&source, checks, &opts.selected, opts.recursive, &opts.path_contains)?;
    if files.is_empty() {
        return Err(format!("No files match the selected checks: {}", source.display()));
    }
    let workers = bounded_fix_worker_count(opts.max_workers, files.len());
    let include_optional = checks.iter().any(|c| c.optional && opts.selected.contains(&c.id));
    on_discovered(files.len(), workers);

    let stopped_on_error = AtomicBool::new(false);
    let validate_one = |file: &PathBuf| {
        let mut row = Map::new();
        row.insert("path".into(), json!(file.display().to_string()));
        row.insert("output".into(), json!(""));
        match validator(file, None, false, include_optional) {
            Ok(mut report) => {
                if let Some(Value::Array(findings)) = report.get_mut("findings") {
                    findings.retain(|f| {
                        let f = f.as_object();
                        let check = f.and_then(|f| f.get("check").or_else(|| f.get("rule"))).and_then(Value::as_str);
                        check.is_some_and(|c| opts.selected.contains(c))
                    });
                }
                row.insert("success".into(), json!(true));
                row.extend(report);
            }
            Err(error) => {
                for (k, v) in [("success", json!(false)), ("error", json!(error)), ("changed", json!(false)), ("changes", json!([])), ("warnings", json!([])), ("findings", json!([]))] {
                    row.insert(k.into(), v);
                }
                if !opts.skip_errors {
                    stopped_on_error.store(true, Ordering::SeqCst);
                }
            }
        }
        row
    };
    let mut results: Vec<Map<String, Value>> = Vec::with_capacity(files.len());
    let stop = || cancel() || stopped_on_error.load(Ordering::SeqCst);
    run_pool(&files, workers, &stop, &validate_one, &mut |row| {
        results.push(row);
        on_progress(results.len(), files.len(), results.last().expect("just pushed"));
    });
    results.sort_by_key(|r| norm_key(Path::new(r["path"].as_str().unwrap_or_default())));

    let cancelled = cancel();
    let processed = results.len();
    let payload = build_scan_payload(&source, results, files.len(), workers, include_optional, opts, cancelled, stopped_on_error.into_inner());
    let marker = if source.is_file() { source.parent().unwrap_or(&source).to_path_buf() } else { source.clone() }.join("NIF_VALIDATION_REPORT.json");
    let report = ValidationReport::from_value(payload, &marker)?;
    Ok(ScanResult { report, cancelled, candidates: files.len(), processed })
}

#[allow(clippy::too_many_arguments)]
fn build_scan_payload(
    source: &Path,
    results: Vec<Map<String, Value>>,
    candidates: usize,
    jobs: usize,
    include_optional: bool,
    opts: &ScanOptions,
    cancelled: bool,
    stopped_on_error: bool,
) -> Value {
    let (mut severities, mut rules, mut games) = (BTreeMap::<String, u64>::new(), BTreeMap::<String, u64>::new(), BTreeMap::<String, u64>::new());
    let success = |r: &Map<String, Value>| r.get("success") == Some(&Value::Bool(true));
    let findings = |r: &Map<String, Value>| r.get("findings").and_then(Value::as_array).cloned().unwrap_or_default();
    for result in &results {
        if success(result) {
            *games.entry(result.get("game").and_then(Value::as_str).unwrap_or("unknown").to_owned()).or_default() += 1;
        }
        for finding in findings(result) {
            *severities.entry(finding.get("severity").and_then(Value::as_str).unwrap_or("warning").to_owned()).or_default() += 1;
            *rules.entry(finding.get("rule").and_then(Value::as_str).unwrap_or("unknown").to_owned()).or_default() += 1;
        }
    }
    let valid = results.iter().filter(|r| success(r) && !findings(r).iter().any(|f| f.get("severity").and_then(Value::as_str) == Some("error"))).count();
    let failures: Vec<Value> = results.iter().filter(|r| !success(r)).map(|r| json!({"path": r["path"], "error": r.get("error").cloned().unwrap_or(json!(""))})).collect();
    let summary = json!({
        "path": source.display().to_string(),
        "files": results.len(),
        "candidate_files": candidates,
        "valid": valid,
        "files_with_findings": results.iter().filter(|r| !findings(r).is_empty()).count(),
        "fixed_files": 0,
        "changes": 0,
        "games": games,
        "findings": severities,
        "rules": rules,
        "failures": failures,
        "jobs": jobs,
        "include_optional": include_optional,
        "checks": opts.selected,
        "cancelled": cancelled,
        "stopped_on_error": stopped_on_error,
        "recursive": opts.recursive,
        "path_contains": opts.path_contains,
    });
    json!({"summary": summary, "results": results})
}

pub fn write_validation_payload(payload: &Value, path: &Path) -> Result<PathBuf, String> {
    let destination = resolve_lenient(path);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    crate::common::write_text_py(&destination, &mk_core::py_json::dumps_indent2(payload)).map_err(|e| e.to_string())?;
    Ok(destination)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    pub(crate) fn checks() -> Vec<ValidationCheck> {
        vec![
            ValidationCheck::new("geometry", "Geometry", "Meshes", &["nif"], false),
            ValidationCheck::new("animation", "Animation", "Meshes", &["nif", "kf"], false),
            ValidationCheck::new("uvs", "UVs", "Meshes", &["nif"], true),
            ValidationCheck::new("dds", "Textures", "Textures", &["dds"], false),
        ]
    }

    pub(crate) fn set(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn opts(selected: &[&str], skip_errors: bool, max_workers: usize) -> ScanOptions {
        ScanOptions { selected: set(selected), recursive: true, path_contains: String::new(), skip_errors, max_workers }
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn collects_selected_file_types_recursively_with_path_filter() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lenient(tmp.path());
        let wanted = root.join("actors").join("alien.nif");
        for p in [&wanted, &root.join("props").join("crate.nif"), &root.join("actors").join("alien.dds")] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"data").unwrap();
        }
        assert_eq!(collect_validation_files(&root, &checks(), &set(&["geometry"]), true, "actors").unwrap(), [wanted]);
    }

    #[test]
    fn scan_routes_file_types_filters_checks_and_builds_viewable_report() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lenient(tmp.path());
        for name in ["mesh.nif", "anim.kf", "texture.dds"] {
            std::fs::write(root.join(name), b"data").unwrap();
        }
        let calls = Mutex::new(Vec::new());
        let validator = |path: &Path, output: Option<&Path>, fix: bool, optional: bool| {
            calls.lock().unwrap().push((path.file_name().unwrap().to_string_lossy().into_owned(), output.is_none(), fix, optional));
            Ok(if path.extension().unwrap() == "dds" {
                obj(json!({"game": "dds", "changed": false, "changes": [], "warnings": [],
                    "findings": [{"severity": "error", "rule": "bad-dds", "check": "dds", "message": "bad"}]}))
            } else {
                obj(json!({"game": "fo4", "changed": false, "changes": [], "warnings": [], "findings": [
                    {"severity": "warning", "rule": "duplicate-vertices", "check": "geometry", "message": "duplicate"},
                    {"severity": "info", "rule": "clamped", "check": "uvs", "message": "optional"}]}))
            })
        };
        let mut progress = Vec::new();
        let result = run_validation_scan(
            &root,
            &checks(),
            &opts(&["geometry", "animation", "dds"], true, 3),
            &|| false,
            &mut |_, _| {},
            &mut |current, total, item| progress.push((current, total, item["path"].clone())),
            &validator,
        )
        .unwrap();
        let mut calls = calls.into_inner().unwrap();
        calls.sort();
        let names: Vec<&str> = calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["anim.kf", "mesh.nif", "texture.dds"]);
        assert!(calls.iter().all(|c| c.1 && !c.2 && !c.3));
        assert_eq!(progress.len(), 3);
        let t = &result.report.totals;
        assert_eq!((t.files_scanned, t.files_with_issues, t.errors, t.warnings), (3, 3, 1, 2));
        assert_eq!(result.report.checks, ["dds", "geometry"]);
        assert_eq!(result.report.payload["summary"]["checks"], json!(["animation", "dds", "geometry"]));
    }

    #[test]
    fn scan_can_stop_after_first_load_error() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lenient(tmp.path());
        for name in ["a.nif", "b.nif", "c.nif"] {
            std::fs::write(root.join(name), b"data").unwrap();
        }
        let calls = Mutex::new(Vec::new());
        let validator = |path: &Path, _: Option<&Path>, _: bool, _: bool| {
            calls.lock().unwrap().push(path.file_name().unwrap().to_string_lossy().into_owned());
            Err("broken".to_string())
        };
        let result = run_validation_scan(&root, &checks(), &opts(&["geometry"], false, 1), &|| false, &mut |_, _| {}, &mut |_, _, _| {}, &validator).unwrap();
        assert_eq!(calls.into_inner().unwrap(), ["a.nif"]);
        assert_eq!(result.processed, 1);
        assert_eq!(result.report.payload["summary"]["stopped_on_error"], json!(true));
        assert_eq!(result.report.totals.load_failures, 1);
    }

    #[test]
    fn saved_report_matches_baseline_bytes() {
        // MK_PARITY_DIR = data/parity; a1/tools/nif_validator holds the recorded validation payloads.
        let Some(dir) = std::env::var_os("MK_PARITY_DIR") else { return };
        let dir = Path::new(&dir).join("a1/tools/nif_validator");
        let payload: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("payload_input.json")).unwrap()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let written = write_validation_payload(&payload, &tmp.path().join("report.json")).unwrap();
        assert_eq!(std::fs::read(written).unwrap(), std::fs::read(dir.join("saved_report.json")).unwrap());
    }

    #[test]
    fn writes_complete_scan_payload() {
        let tmp = tempfile::tempdir().unwrap();
        let payload = json!({"summary": {"files": 0}, "results": []});
        let destination = write_validation_payload(&payload, &tmp.path().join("reports").join("nifs.json")).unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(destination).unwrap()).unwrap();
        assert_eq!(back, payload);
    }
}
