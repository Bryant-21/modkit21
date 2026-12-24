use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};

use crate::common::run_pool;

/// `(path, output, fix, include_optional) -> per-file report` (the CLI `file_report` shape).
pub type FileValidator<'a> = dyn Fn(&Path, Option<&Path>, bool, bool) -> Result<Map<String, Value>, String> + Sync + 'a;

fn severity_rank(severity: &str) -> u8 {
    match severity {
        "info" => 1,
        "warning" => 2,
        "error" => 3,
        _ => 0,
    }
}

pub(crate) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// The value as text; `default` when missing or null.
fn text(v: Option<&Value>, default: &str) -> String {
    match v {
        None | Some(Value::Null) => default.to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// The value as text, empty when falsy.
fn text_or_empty(v: Option<&Value>) -> String {
    if truthy(v) { text(v, "") } else { String::new() }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidationFinding {
    pub severity: String,
    pub rule: String,
    pub check: String,
    pub message: String,
    pub block_id: Option<i64>,
    pub block_type: String,
    pub field: String,
}

impl ValidationFinding {
    fn from_value(v: &Map<String, Value>) -> Self {
        Self {
            severity: text(v.get("severity"), "warning").to_lowercase(),
            rule: text(v.get("rule"), "unknown"),
            check: text(v.get("check"), ""),
            message: text(v.get("message"), ""),
            block_id: v.get("block_id").and_then(Value::as_i64),
            block_type: text_or_empty(v.get("block_type")),
            field: text_or_empty(v.get("field")),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidationIssueFile {
    pub path: String,
    pub game: String,
    pub findings: Vec<ValidationFinding>,
    pub success: bool,
    pub load_error: String,
}

impl ValidationIssueFile {
    pub fn highest_severity(&self) -> &str {
        if !self.success {
            return "error";
        }
        // Keeps the first of equal ranks.
        self.findings.iter().map(|f| f.severity.as_str()).fold(None, |best: Option<&str>, s| match best {
            Some(b) if severity_rank(b) >= severity_rank(s) => Some(b),
            _ => Some(s),
        })
        .unwrap_or("info")
    }

    pub fn rules(&self) -> Vec<String> {
        self.findings.iter().map(|f| f.rule.clone()).collect::<BTreeSet<_>>().into_iter().collect()
    }

    fn parse(value: &Map<String, Value>) -> Self {
        let mut findings: Vec<ValidationFinding> = match value.get("findings") {
            Some(Value::Array(items)) => items.iter().filter_map(Value::as_object).map(ValidationFinding::from_value).collect(),
            _ => Vec::new(),
        };
        if let Some(Value::Array(warnings)) = value.get("warnings") {
            findings.extend(warnings.iter().filter(|w| truthy(Some(w))).map(|w| ValidationFinding {
                severity: "warning".into(),
                rule: "runtime-warning".into(),
                check: "runtime-warning".into(),
                message: text(Some(w), ""),
                block_id: None,
                block_type: String::new(),
                field: String::new(),
            }));
        }
        let load_error = text_or_empty(value.get("error"));
        let success = match value.get("success") {
            Some(v) => truthy(Some(v)),
            None => load_error.is_empty(),
        };
        Self { path: text(value.get("path"), ""), game: text(value.get("game"), "unknown"), findings, success, load_error }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReportTotals {
    pub files_scanned: i64,
    pub files_with_issues: i64,
    pub load_failures: i64,
    pub errors: i64,
    pub warnings: i64,
    pub info: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReportFilters {
    pub text: String,
    pub severity: String,
    pub rule: String,
    pub check: String,
    /// "all", "only" or "exclude".
    pub load_failures: String,
}

impl Default for ReportFilters {
    fn default() -> Self {
        Self { text: String::new(), severity: String::new(), rule: String::new(), check: String::new(), load_failures: "all".into() }
    }
}

#[derive(Clone, Debug)]
pub struct ValidationReport {
    pub source_path: PathBuf,
    pub summary: Map<String, Value>,
    pub issue_files: Vec<ValidationIssueFile>,
    pub totals: ReportTotals,
    pub rules: Vec<String>,
    pub checks: Vec<String>,
    pub payload: Value,
}

fn summary_count(summary: &Map<String, Value>, names: &[&str], fallback: i64) -> i64 {
    names.iter().find_map(|n| summary.get(*n).and_then(Value::as_i64)).unwrap_or(fallback)
}

impl ValidationReport {
    pub fn include_optional(&self) -> bool {
        self.summary.get("include_optional") == Some(&Value::Bool(true))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let data: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Self::from_value(data, path)
    }

    pub fn from_value(data: Value, source_path: &Path) -> Result<Self, String> {
        let root = data.as_object().ok_or("Validation report root must be a JSON object")?;
        let summary = match root.get("summary") {
            None => Map::new(),
            Some(Value::Object(s)) => s.clone(),
            Some(_) => return Err("Validation report 'summary' must be a JSON object".into()),
        };
        let raw_files = root
            .get("issues")
            .or_else(|| root.get("results"))
            .ok_or("Expected an issue-only 'issues' list or CLI 'results' list")?
            .as_array()
            .ok_or("Validation report file entries must be a JSON list")?;
        let issue_files: Vec<ValidationIssueFile> = raw_files
            .iter()
            .filter_map(Value::as_object)
            .map(ValidationIssueFile::parse)
            .filter(|f| !f.findings.is_empty() || !f.success)
            .collect();
        let severity_total = |severity: &str| {
            ["findings_by_severity", "findings"]
                .iter()
                .find_map(|k| summary.get(*k).and_then(Value::as_object).and_then(|c| c.get(severity)).and_then(Value::as_i64))
                .unwrap_or_else(|| issue_files.iter().flat_map(|f| &f.findings).filter(|f| f.severity == severity).count() as i64)
        };
        let load_failures = summary.get("load_failures").and_then(Value::as_i64).unwrap_or_else(|| match summary.get("failures") {
            Some(Value::Array(f)) => f.len() as i64,
            _ => issue_files.iter().filter(|f| !f.success).count() as i64,
        });
        let issues = issue_files.len() as i64;
        let totals = ReportTotals {
            files_scanned: summary_count(&summary, &["files_scanned", "files"], raw_files.len() as i64),
            files_with_issues: summary_count(&summary, &["files_with_issues", "files_with_findings"], issues).max(issues),
            load_failures,
            errors: severity_total("error"),
            warnings: severity_total("warning"),
            info: severity_total("info"),
        };
        let findings = || issue_files.iter().flat_map(|f| &f.findings);
        let rules = findings().map(|f| f.rule.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        let checks = findings().filter(|f| !f.check.is_empty()).map(|f| f.check.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        Ok(Self { source_path: source_path.to_path_buf(), summary, issue_files, totals, rules, checks, payload: data })
    }
}

fn file_contains_text(f: &ValidationIssueFile, text: &str) -> bool {
    [&f.path, &f.game, &f.load_error].iter().any(|s| s.to_lowercase().contains(text))
        || f.findings.iter().any(|x| [&x.rule, &x.check, &x.block_type, &x.field, &x.message].map(|s| s.as_str()).join(" ").to_lowercase().contains(text))
}

pub fn filter_issue_files(files: &[ValidationIssueFile], filters: &ReportFilters) -> Vec<usize> {
    let text = filters.text.trim().to_lowercase();
    let severity = filters.severity.trim().to_lowercase();
    let keep = |f: &ValidationIssueFile| {
        if (filters.load_failures == "only" && f.success) || (filters.load_failures == "exclude" && !f.success) {
            return false;
        }
        if !text.is_empty() && !file_contains_text(f, &text) {
            return false;
        }
        if severity.is_empty() && filters.rule.is_empty() && filters.check.is_empty() {
            return true;
        }
        let finding_match = f.findings.iter().any(|x| {
            (severity.is_empty() || x.severity == severity)
                && (filters.rule.is_empty() || x.rule == filters.rule)
                && (filters.check.is_empty() || x.check == filters.check)
        });
        let failure_matches_error = !f.success && (severity.is_empty() || severity == "error") && filters.rule.is_empty() && filters.check.is_empty();
        finding_match || failure_matches_error
    };
    files.iter().enumerate().filter(|(_, f)| keep(f)).map(|(i, _)| i).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortField {
    Severity,
    Findings,
    Game,
    Rule,
    Path,
}

/// Stable sort of `indices`; descending keeps equal keys in their original order.
pub fn sort_issue_files(files: &[ValidationIssueFile], indices: &mut [usize], field: SortField, descending: bool) {
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    enum Key {
        Num(usize),
        Text(String),
    }
    let key = |i: usize| {
        let f = &files[i];
        match field {
            SortField::Path => Key::Text(f.path.to_lowercase()),
            SortField::Severity => Key::Num(if f.success { severity_rank(f.highest_severity()) as usize } else { 4 }),
            SortField::Findings => Key::Num(f.findings.len()),
            SortField::Game => Key::Text(f.game.to_lowercase()),
            SortField::Rule => Key::Text(f.rules().join(", ").to_lowercase()),
        }
    };
    if descending {
        indices.sort_by_key(|i| std::cmp::Reverse(key(*i)));
    } else {
        indices.sort_by_key(|i| key(*i));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixScope {
    Selected,
    Filtered,
    All,
}

/// The selected file, or the candidates deduplicated by case-folded path.
pub fn select_fix_issue_files<'a>(
    selected: Option<&'a ValidationIssueFile>,
    candidates: impl IntoIterator<Item = &'a ValidationIssueFile>,
    scope: FixScope,
) -> Vec<&'a ValidationIssueFile> {
    if scope == FixScope::Selected {
        return selected.into_iter().collect();
    }
    let mut seen = BTreeSet::new();
    candidates.into_iter().filter(|f| seen.insert(f.path.to_lowercase())).collect()
}

/// Absolute path with `.`/`..` folded, without touching the filesystem.
pub(crate) fn resolve_lenient(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Comparison key: lower-case with backslashes on Windows.
pub(crate) fn norm_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.replace('/', "\\").to_lowercase() } else { text.into_owned() }
}

fn safe_relative_path(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() || path.has_root() || path.components().any(|c| c == Component::ParentDir) {
        return Err(format!("Unsafe relative report path: {}", path.display()));
    }
    let parts: PathBuf = path.components().filter(|c| matches!(c, Component::Normal(_))).collect();
    if parts.as_os_str().is_empty() {
        return Err("Validation report contains an empty file path".into());
    }
    Ok(parts)
}

fn join_with_path_overlap(root: &Path, relative: &Path) -> PathBuf {
    let fold = |c: Component| c.as_os_str().to_string_lossy().to_lowercase();
    let root_parts: Vec<String> = root.components().map(fold).collect();
    let rel_parts: Vec<String> = relative.components().map(fold).collect();
    let overlap = (1..=root_parts.len().min(rel_parts.len())).filter(|&n| root_parts[root_parts.len() - n..] == rel_parts[..n]).max().unwrap_or(0);
    resolve_lenient(&root.join(relative.components().skip(overlap).collect::<PathBuf>()))
}

fn report_roots(report: &ValidationReport) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for key in ["scan_path", "path"] {
        let Some(value) = report.summary.get(key).and_then(Value::as_str).filter(|v| !v.trim().is_empty()) else { continue };
        let mut root = resolve_lenient(Path::new(value));
        if root.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif") || e.eq_ignore_ascii_case("kf")) {
            root.pop();
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

pub fn resolve_issue_source(report: &ValidationReport, issue: &ValidationIssueFile) -> Result<PathBuf, String> {
    let raw = Path::new(&issue.path);
    if raw.is_absolute() {
        return Ok(resolve_lenient(raw));
    }
    let relative = safe_relative_path(raw)?;
    let report_candidate = resolve_lenient(&report.source_path.parent().unwrap_or(Path::new("")).join(&relative));
    let mut candidates = vec![report_candidate.clone()];
    for root in report_roots(report) {
        candidates.push(join_with_path_overlap(&root, &relative));
        candidates.push(resolve_lenient(&root.join(&relative)));
    }
    Ok(candidates.into_iter().find(|c| c.is_file()).unwrap_or(report_candidate))
}

fn issue_output_path(report: &ValidationReport, issue: &ValidationIssueFile, source: &Path) -> Result<PathBuf, String> {
    let raw = Path::new(&issue.path);
    if !raw.is_absolute() {
        return safe_relative_path(raw);
    }
    if let Some(rel) = report_roots(report).iter().find_map(|root| source.strip_prefix(root).ok()) {
        return Ok(rel.to_path_buf());
    }
    let mut anchor = String::new();
    let mut rest = PathBuf::new();
    for component in source.components() {
        match component {
            Component::Prefix(p) => anchor = p.as_os_str().to_string_lossy().trim_end_matches([':', '\\', '/']).to_owned(),
            Component::RootDir => {}
            other => rest.push(other),
        }
    }
    let anchor = if anchor.is_empty() { "root".to_owned() } else { anchor };
    safe_relative_path(&Path::new(&anchor).join(rest))
}

#[derive(Clone, Debug, PartialEq)]
pub struct FixPlanItem {
    pub source: PathBuf,
    pub target: PathBuf,
}

pub fn build_validation_fix_plan(
    report: &ValidationReport,
    issue_files: &[&ValidationIssueFile],
    in_place: bool,
    output_root: Option<&str>,
) -> Result<Vec<FixPlanItem>, String> {
    let destination = output_root.filter(|o| !o.trim().is_empty()).map(|o| resolve_lenient(Path::new(o)));
    if !in_place && destination.is_none() {
        return Err("Select an output folder before starting repairs".into());
    }
    let mut plan = Vec::new();
    let mut seen = BTreeSet::new();
    for issue in issue_files {
        let source = resolve_issue_source(report, issue)?;
        let key = norm_key(&source);
        if !seen.insert(key.clone()) {
            continue;
        }
        let target = match &destination {
            Some(dest) if !in_place => {
                let target = resolve_lenient(&dest.join(issue_output_path(report, issue, &source)?));
                if norm_key(&target) == key {
                    return Err(format!("Output folder would overwrite the source file: {}", source.display()));
                }
                target
            }
            _ => source.clone(),
        };
        plan.push(FixPlanItem { source, target });
    }
    Ok(plan)
}

#[derive(Clone, Debug, PartialEq)]
pub struct FixFileResult {
    pub source: PathBuf,
    pub target: PathBuf,
    pub success: bool,
    pub changed: bool,
    pub changes: usize,
    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FixBatchResult {
    pub files: Vec<FixFileResult>,
}

impl FixBatchResult {
    pub fn succeeded(&self) -> usize {
        self.files.iter().filter(|f| f.success).count()
    }
    pub fn failed(&self) -> usize {
        self.files.len() - self.succeeded()
    }
    pub fn changed(&self) -> usize {
        self.files.iter().filter(|f| f.success && f.changed).count()
    }
}

/// `max(1, min(requested or min(8, cpus - 1), file_count, 16))`.
pub fn bounded_fix_worker_count(requested: usize, file_count: usize) -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let automatic = (cpus.saturating_sub(1)).clamp(1, 8);
    (if requested > 0 { requested } else { automatic }).min(file_count).clamp(1, 16)
}

pub fn run_validation_fix_plan(
    plan: &[FixPlanItem],
    include_optional: bool,
    max_workers: usize,
    fixer: &FileValidator<'_>,
    on_progress: &mut dyn FnMut(usize, usize, &FixFileResult),
) -> FixBatchResult {
    if plan.is_empty() {
        return FixBatchResult::default();
    }
    let run_one = |item: &FixPlanItem| {
        let attempt = || -> Result<Map<String, Value>, String> {
            if !item.source.is_file() {
                return Err(format!("Source file not found: {}", item.source.display()));
            }
            if item.target != item.source
                && let Some(parent) = item.target.parent()
            {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fixer(&item.source, Some(&item.target), true, include_optional)
        };
        let base = FixFileResult { source: item.source.clone(), target: item.target.clone(), success: false, changed: false, changes: 0, error: String::new() };
        match attempt() {
            Ok(report) => {
                let changes = report.get("changes").and_then(Value::as_array).map_or(0, Vec::len);
                let changed = report.get("changed").map_or(changes > 0, |v| truthy(Some(v)));
                FixFileResult { success: true, changed, changes, ..base }
            }
            Err(error) => FixFileResult { error, ..base },
        }
    };
    let mut files = Vec::with_capacity(plan.len());
    run_pool(plan, bounded_fix_worker_count(max_workers, plan.len()), &|| false, &run_one, &mut |result| {
        files.push(result);
        on_progress(files.len(), plan.len(), files.last().expect("just pushed"));
    });
    files.sort_by_key(|f| norm_key(&f.source));
    FixBatchResult { files }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    pub(crate) fn finding(severity: &str, rule: &str, check: &str, message: &str) -> Value {
        json!({"severity": severity, "rule": rule, "check": check, "block_id": 4, "block_type": "BSTriShape", "field": "Vertex Data", "message": message})
    }

    fn paths(files: &[ValidationIssueFile], idx: &[usize]) -> Vec<String> {
        idx.iter().map(|i| files[*i].path.clone()).collect()
    }

    pub(crate) fn issue_report(source: &Path, scan: &Path, issues: &[PathBuf]) -> ValidationReport {
        let issues: Vec<Value> = issues
            .iter()
            .map(|p| json!({"path": p.display().to_string(), "game": "fo4", "findings": [finding("warning", "duplicate-vertices", "invalid-geometry", "Duplicate vertices")]}))
            .collect();
        ValidationReport::from_value(json!({"summary": {"scan_path": scan.display().to_string(), "include_optional": false}, "issues": issues}), source).unwrap()
    }

    #[test]
    fn parses_issue_only_report_and_summary_counts() {
        let report = ValidationReport::from_value(
            json!({
                "summary": {"files_scanned": 10, "files_with_issues": 2, "load_failures": 0, "findings_by_severity": {"error": 1, "warning": 2, "info": 3}},
                "issues": [{"path": "data\\Meshes\\actors\\mesh.nif", "game": "fo4",
                    "findings": [finding("warning", "duplicate-vertices", "invalid-geometry", "Duplicate vertices")]}]
            }),
            Path::new(""),
        )
        .unwrap();
        let t = &report.totals;
        assert_eq!((t.files_scanned, t.files_with_issues, t.errors, t.warnings, t.info), (10, 2, 1, 2, 3));
        assert_eq!(report.rules, ["duplicate-vertices"]);
        assert_eq!(report.checks, ["invalid-geometry"]);
        assert_eq!(report.issue_files[0].highest_severity(), "warning");
    }

    #[test]
    fn parses_full_cli_report_omits_clean_files_and_keeps_failures() {
        let report = ValidationReport::from_value(
            json!({
                "summary": {"files": 3, "files_with_findings": 1, "findings": {"warning": 1}, "failures": [{"path": "broken.nif", "error": "bad header"}]},
                "results": [
                    {"path": "clean.nif", "success": true, "game": "fo4", "findings": [], "warnings": []},
                    {"path": "warning.nif", "success": true, "game": "fo4", "findings": [], "warnings": ["Non-fatal parser warning"]},
                    {"path": "broken.nif", "success": false, "error": "bad header", "findings": [], "warnings": []}
                ]
            }),
            Path::new(""),
        )
        .unwrap();
        assert_eq!(report.totals.files_scanned, 3);
        assert_eq!(report.totals.load_failures, 1);
        assert_eq!(report.issue_files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["warning.nif", "broken.nif"]);
        assert_eq!(report.issue_files[0].findings[0].rule, "runtime-warning");
        assert_eq!(report.issue_files[1].load_error, "bad header");
    }

    #[test]
    fn filters_text_severity_rule_check_and_load_failures() {
        let report = ValidationReport::from_value(
            json!({"summary": {}, "issues": [
                {"path": "actors\\alien.nif", "game": "fo4", "findings": [
                    finding("warning", "duplicate-vertices", "invalid-geometry", "Duplicate vertices"),
                    finding("error", "asset-path", "texture-set-slots", "Absolute texture path")]},
                {"path": "props\\crate.nif", "game": "fo4", "findings": [finding("info", "unused-block", "unused-blocks", "Unused node")]},
                {"path": "broken\\mesh.nif", "success": false, "error": "Unsupported header", "findings": []}
            ]}),
            Path::new(""),
        )
        .unwrap();
        let files = &report.issue_files;
        let run = |f: ReportFilters| paths(files, &filter_issue_files(files, &f));
        assert_eq!(run(ReportFilters { text: "absolute texture".into(), ..Default::default() }), ["actors\\alien.nif"]);
        assert_eq!(
            run(ReportFilters { severity: "warning".into(), rule: "duplicate-vertices".into(), check: "invalid-geometry".into(), ..Default::default() }),
            ["actors\\alien.nif"]
        );
        assert_eq!(run(ReportFilters { load_failures: "only".into(), ..Default::default() }), ["broken\\mesh.nif"]);
        assert_eq!(run(ReportFilters { severity: "error".into(), load_failures: "only".into(), ..Default::default() }), ["broken\\mesh.nif"]);
    }

    #[test]
    fn sorts_issue_files_by_table_fields() {
        let report = ValidationReport::from_value(
            json!({"summary": {}, "issues": [
                {"path": "z.nif", "game": "fo4", "findings": [finding("warning", "rule-b", "check-b", "one"), finding("info", "rule-a", "check-a", "two")]},
                {"path": "a.nif", "game": "fo76", "findings": [finding("error", "rule-c", "check-c", "three")]}
            ]}),
            Path::new(""),
        )
        .unwrap();
        let files = &report.issue_files;
        let sorted = |field, desc| {
            let mut idx = vec![0, 1];
            sort_issue_files(files, &mut idx, field, desc);
            paths(files, &idx)
        };
        assert_eq!(sorted(SortField::Path, false), ["a.nif", "z.nif"]);
        assert_eq!(sorted(SortField::Severity, true), ["a.nif", "z.nif"]);
        assert_eq!(sorted(SortField::Findings, true), ["z.nif", "a.nif"]);
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn resolves_issue_only_relative_and_full_cli_absolute_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let tmp = resolve_lenient(tmp.path());
        let mod_root = tmp.join("SeventySix");
        let scan_root = mod_root.join("data").join("Meshes");
        let relative_source = scan_root.join("actors").join("alien.nif");
        write(&relative_source, b"nif");
        let report = issue_report(&mod_root.join("NIF_ISSUES_REPORT.json"), &scan_root, &[PathBuf::from("data/Meshes/actors/alien.nif")]);
        assert_eq!(resolve_issue_source(&report, &report.issue_files[0]).unwrap(), relative_source);

        let absolute_source = scan_root.join("props").join("crate.nif");
        write(&absolute_source, b"nif");
        let full = ValidationReport::from_value(
            json!({"summary": {"path": scan_root.display().to_string()}, "results": [{"path": absolute_source.display().to_string(), "game": "fo4",
                "success": true, "findings": [finding("warning", "asset-path", "texture-set-slots", "Path")]}]}),
            &tmp.join("full.json"),
        )
        .unwrap();
        assert_eq!(resolve_issue_source(&full, &full.issue_files[0]).unwrap(), absolute_source);
        let files: Vec<_> = full.issue_files.iter().collect();
        let plan = build_validation_fix_plan(&full, &files, false, Some(&tmp.join("fixed").display().to_string())).unwrap();
        assert_eq!(plan[0].target, tmp.join("fixed").join("props").join("crate.nif"));
    }

    #[test]
    fn mirrored_fix_creates_parents_without_changing_source() {
        let tmp = tempfile::tempdir().unwrap();
        let tmp = resolve_lenient(tmp.path());
        let scan_root = tmp.join("SeventySix").join("data").join("Meshes");
        let source = scan_root.join("actors").join("alien.nif");
        write(&source, b"original");
        let report = issue_report(&tmp.join("SeventySix").join("report.json"), &scan_root, &[PathBuf::from("data/Meshes/actors/alien.nif")]);
        let files: Vec<_> = report.issue_files.iter().collect();
        let plan = build_validation_fix_plan(&report, &files, false, Some(&tmp.join("fixed").display().to_string())).unwrap();
        let fixer = |path: &Path, output: Option<&Path>, fix: bool, optional: bool| {
            assert_eq!((fix, optional), (true, false));
            let mut bytes = std::fs::read(path).unwrap();
            bytes.extend_from_slice(b" fixed");
            std::fs::write(output.unwrap(), bytes).unwrap();
            Ok(json!({"changed": true, "changes": ["fixed"]}).as_object().unwrap().clone())
        };
        assert_eq!(plan[0].target, tmp.join("fixed").join("data").join("Meshes").join("actors").join("alien.nif"));
        let result = run_validation_fix_plan(&plan, false, 1, &fixer, &mut |_, _, _| {});
        assert_eq!(result.changed(), 1);
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
        assert_eq!(std::fs::read(&plan[0].target).unwrap(), b"original fixed");
    }

    #[test]
    fn fix_failures_do_not_stop_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        let tmp = resolve_lenient(tmp.path());
        let scan_root = tmp.join("Meshes");
        let paths: Vec<PathBuf> = ["good-a", "bad", "good-b"].iter().map(|n| scan_root.join(format!("{n}.nif"))).collect();
        paths.iter().for_each(|p| write(p, b"nif"));
        let report = issue_report(&tmp.join("report.json"), &scan_root, &paths);
        let files: Vec<_> = report.issue_files.iter().collect();
        let plan = build_validation_fix_plan(&report, &files, true, None).unwrap();
        let calls = Mutex::new(Vec::new());
        let fixer = |path: &Path, output: Option<&Path>, fix: bool, optional: bool| {
            calls.lock().unwrap().push((path.to_path_buf(), output.map(Path::to_path_buf), fix, optional));
            if path.file_stem().unwrap() == "bad" {
                return Err("cannot repair".to_string());
            }
            Ok(json!({"changed": true, "changes": ["fixed"]}).as_object().unwrap().clone())
        };
        let result = run_validation_fix_plan(&plan, true, 2, &fixer, &mut |_, _, _| {});
        let calls = calls.into_inner().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!((result.succeeded(), result.changed(), result.failed()), (2, 2, 1));
        assert_eq!(result.files.iter().filter(|f| !f.success).map(|f| f.error.as_str()).collect::<Vec<_>>(), ["cannot repair"]);
        assert!(calls.iter().all(|c| c.1.as_deref() == Some(c.0.as_path()) && c.2 && c.3));
    }
}
