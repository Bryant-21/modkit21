use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use tool_window::ToolWindow;
use tool_window::job::BackgroundJob;
use ui_kit::dear_app::imgui::{ChildFlags, SelectableFlags, SortDirection, TableColumnFlags, TableFlags, TableOptions, TableSizingPolicy, Ui, WindowFlags};
use ui_kit::dialogs::{pick_file, pick_folder, pick_save_file};
use ui_kit::widgets::{expandable_section, scaled, semantic_color};

use super::report::{
    FixBatchResult, FixFileResult, FixScope, ReportFilters, SortField, ValidationIssueFile, ValidationReport, bounded_fix_worker_count,
    build_validation_fix_plan, filter_issue_files, resolve_lenient, run_validation_fix_plan, select_fix_issue_files, sort_issue_files,
};
use super::runner::{
    ScanOptions, ScanResult, ValidationCheck, default_validation_check_ids, native_file_report, native_validation_checks, run_validation_scan,
    write_validation_payload,
};
use crate::common::thousands;

type Validator = fn(&Path, Option<&Path>, bool, bool) -> Result<Map<String, Value>, String>;

const CONFIRM_POPUP: &str = "Confirm In-Place NIF Repairs##validation_report";
const SORT_COLUMNS: [SortField; 5] = [SortField::Severity, SortField::Findings, SortField::Game, SortField::Rule, SortField::Path];

fn severity_color(ui: &Ui, severity: &str) -> Option<[f32; 4]> {
    let role = match severity {
        "error" => "error",
        "warning" => "warning",
        "info" => "accent",
        _ => return None,
    };
    Some(semantic_color(ui, role))
}

fn n(value: usize) -> String {
    thousands(value as i64)
}

fn is_repairable(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("nif") || e.eq_ignore_ascii_case("kf"))
}

pub struct NifValidatorTool {
    pub report: Option<ValidationReport>,
    pub report_path: String,
    pub input_path: String,
    pub include_subdirectories: bool,
    pub path_contains: String,
    pub skip_errors: bool,
    pub validation_jobs: i32,
    pub check_catalog: Vec<ValidationCheck>,
    pub enabled_check_ids: BTreeSet<String>,
    check_list_filter: String,
    pub error: String,
    pub filters: ReportFilters,
    sort_field: SortField,
    sort_descending: bool,
    /// Indices into `report.issue_files`.
    pub filtered: Vec<usize>,
    pub selected: Option<usize>,
    pub fix_in_place: bool,
    pub fix_output_folder: String,
    pub fix_jobs: i32,
    pub fix_status: String,
    pub fix_error: String,
    fix_changes: usize,
    fix_file_errors: Vec<FixFileResult>,
    pub pending_in_place: Vec<usize>,
    pub open_in_place_confirmation: bool,
    pub fix_skipped_audit_only: usize,
    pub scan_status: String,
    scan_job: Option<BackgroundJob<Result<ScanResult, String>>>,
    fix_job: Option<BackgroundJob<Result<FixBatchResult, String>>>,
    pub validator: Validator,
    /// The active game's `extracted_dir`, the dialogs' last fallback (refreshed by `sync_settings`).
    pub extracted_dir: String,
}

impl Default for NifValidatorTool {
    fn default() -> Self {
        let check_catalog = native_validation_checks();
        Self {
            report: None,
            report_path: String::new(),
            input_path: String::new(),
            include_subdirectories: true,
            path_contains: String::new(),
            skip_errors: true,
            validation_jobs: bounded_fix_worker_count(0, 16) as i32,
            enabled_check_ids: default_validation_check_ids(&check_catalog),
            check_catalog,
            check_list_filter: String::new(),
            error: String::new(),
            filters: ReportFilters::default(),
            sort_field: SortField::Severity,
            sort_descending: true,
            filtered: Vec::new(),
            selected: None,
            fix_in_place: false,
            fix_output_folder: String::new(),
            fix_jobs: bounded_fix_worker_count(0, 16) as i32,
            fix_status: String::new(),
            fix_error: String::new(),
            fix_changes: 0,
            fix_file_errors: Vec::new(),
            pending_in_place: Vec::new(),
            open_in_place_confirmation: false,
            fix_skipped_audit_only: 0,
            scan_status: String::new(),
            scan_job: None,
            fix_job: None,
            validator: native_file_report,
            extracted_dir: String::new(),
        }
    }
}

impl NifValidatorTool {
    fn busy(&self) -> bool {
        self.scan_job.is_some() || self.fix_job.is_some()
    }

    pub fn load_report(&mut self, path: &Path) -> bool {
        if self.busy() {
            self.error = "Wait for the current validation or repair batch".into();
            return false;
        }
        let report = match ValidationReport::load(path) {
            Ok(report) => report,
            Err(e) => {
                self.error = format!("Could not load validation report: {e}");
                log::error!("Failed to load NIF validation report {}: {e}", path.display());
                return false;
            }
        };
        self.report_path = resolve_lenient(&report.source_path).display().to_string();
        if let Some(input) = ["path", "scan_path"].iter().find_map(|k| report.summary.get(*k).and_then(Value::as_str)).filter(|s| !s.trim().is_empty()) {
            self.input_path = input.to_owned();
        }
        if let Some(Value::Array(checks)) = report.summary.get("checks") {
            let chosen: BTreeSet<String> =
                checks.iter().filter_map(Value::as_str).filter(|id| self.check_catalog.iter().any(|c| c.id == *id)).map(str::to_owned).collect();
            if !chosen.is_empty() {
                self.enabled_check_ids = chosen;
            }
        }
        if self.fix_output_folder.trim().is_empty() {
            self.fix_output_folder = report.source_path.parent().unwrap_or(Path::new("")).join("nif_validation_fixed").display().to_string();
        }
        self.report = Some(report);
        self.error.clear();
        self.selected = None;
        self.requery();
        true
    }

    fn requery(&mut self) {
        let Some(report) = &self.report else {
            self.filtered.clear();
            return;
        };
        self.filtered = filter_issue_files(&report.issue_files, &self.filters);
        sort_issue_files(&report.issue_files, &mut self.filtered, self.sort_field, self.sort_descending);
        self.selected = self.selected.filter(|s| self.filtered.contains(s));
    }

    fn dialog_dir(&self) -> String {
        let dir = |p: &str| {
            let path = Path::new(p);
            if path.extension().is_some() { path.parent().unwrap_or(path).display().to_string() } else { p.to_owned() }
        };
        if !self.report_path.is_empty() {
            dir(&self.report_path)
        } else if !self.input_path.is_empty() {
            dir(&self.input_path)
        } else {
            self.extracted_dir.clone()
        }
    }

    pub fn start_scan(&mut self) {
        if self.busy() {
            return;
        }
        if self.input_path.trim().is_empty() {
            self.error = "Select an input file or folder".into();
            return;
        }
        if self.enabled_check_ids.is_empty() {
            self.error = "Select at least one validation check".into();
            return;
        }
        self.error.clear();
        self.report = None;
        self.report_path.clear();
        self.filtered.clear();
        self.selected = None;
        self.scan_status = "Collecting matching files...".into();
        let input = PathBuf::from(&self.input_path);
        let checks = self.check_catalog.clone();
        let opts = ScanOptions {
            selected: self.enabled_check_ids.clone(),
            recursive: self.include_subdirectories,
            path_contains: self.path_contains.clone(),
            skip_errors: self.skip_errors,
            max_workers: self.validation_jobs.max(1) as usize,
        };
        let validator = self.validator;
        self.scan_job = Some(BackgroundJob::spawn("Validation", move |ctx| {
            let mut failures = 0usize;
            Ok(run_validation_scan(
                &input,
                &checks,
                &opts,
                &|| ctx.is_cancelled(),
                &mut |total, workers| ctx.report(0, total as u64, &format!("Validating {} file(s) with {workers} worker(s)...", n(total))),
                &mut |done, total, row| {
                    failures += usize::from(row.get("success") != Some(&Value::Bool(true)));
                    let path = row.get("path").and_then(Value::as_str).unwrap_or_default();
                    ctx.report(done as u64, total as u64, &format!("Validated {}/{}; load failures: {}; {path}", n(done), n(total), n(failures)));
                },
                &validator,
            ))
        }));
    }

    pub fn poll_scan(&mut self) {
        let Some(job) = &self.scan_job else { return };
        if job.is_running() {
            self.scan_status = job.progress().message;
            return;
        }
        let outcome = self.scan_job.take().and_then(|mut j| j.take_result());
        match outcome {
            Some(Ok(Ok(result))) => self.adopt_scan(result),
            Some(Ok(Err(e))) | Some(Err(e)) => {
                log::error!("NIF validation scan failed: {e}");
                self.error = format!("Validation failed: {e}");
                self.scan_status = "Validation did not produce results.".into();
            }
            None => {}
        }
    }

    fn adopt_scan(&mut self, result: ScanResult) {
        let summary = &result.report.payload["summary"];
        let status = if summary["stopped_on_error"] == json!(true) {
            "Stopped after load error"
        } else if result.cancelled {
            "Cancelled"
        } else {
            "Finished"
        };
        let totals = &result.report.totals;
        self.scan_status = format!(
            "{status}: {}/{} file(s), {} issue file(s), {} load failure(s).",
            n(result.processed),
            n(result.candidates),
            thousands(totals.files_with_issues),
            thousands(totals.load_failures)
        );
        self.report = Some(result.report);
        self.report_path.clear();
        if self.fix_output_folder.trim().is_empty() {
            let source = resolve_lenient(Path::new(&self.input_path));
            let parent = source.parent().unwrap_or(Path::new(""));
            self.fix_output_folder = if source.is_file() {
                parent.join("nif_validation_fixed")
            } else {
                parent.join(format!("{}_fixed", source.file_name().unwrap_or_default().to_string_lossy()))
            }
            .display()
            .to_string();
        }
        self.requery();
    }

    /// The NIF/KF files a fix request would repair; `None` when nothing starts now (an error, or an in-place
    /// request awaiting confirmation).
    pub fn plan_fix(&mut self, scope: FixScope) -> Option<Vec<usize>> {
        let report = self.report.as_ref()?;
        let files = &report.issue_files;
        let candidates: Vec<usize> = if scope == FixScope::All { (0..files.len()).collect() } else { self.filtered.clone() };
        let chosen = select_fix_issue_files(self.selected.map(|i| &files[i]), candidates.iter().map(|i| &files[*i]), scope);
        let index_of = |f: &ValidationIssueFile| files.iter().position(|x| std::ptr::eq(x, f)).expect("issue file comes from this report");
        let repairable: Vec<usize> = chosen.iter().filter(|f| is_repairable(&f.path)).map(|f| index_of(f)).collect();
        self.fix_skipped_audit_only = chosen.len() - repairable.len();
        if repairable.is_empty() {
            self.fix_error = "No repairable NIF or KF issue files are selected".into();
            return None;
        }
        if self.fix_in_place {
            self.pending_in_place = repairable;
            self.open_in_place_confirmation = true;
            return None;
        }
        if self.fix_output_folder.trim().is_empty() {
            self.fix_error = "Select an output folder before starting repairs".into();
            return None;
        }
        Some(repairable)
    }

    fn request_fix(&mut self, scope: FixScope) {
        if let Some(files) = self.plan_fix(scope) {
            self.start_fix(files);
        }
    }

    pub fn start_fix(&mut self, indices: Vec<usize>) {
        if self.busy() {
            return;
        }
        let Some(report) = self.report.clone() else { return };
        let output = (!self.fix_in_place).then(|| self.fix_output_folder.clone());
        let (jobs, validator) = (self.fix_jobs.max(1) as usize, self.validator);
        self.fix_status = "Planning repairs...".into();
        self.fix_error.clear();
        self.fix_changes = 0;
        self.fix_file_errors.clear();
        self.fix_job = Some(BackgroundJob::spawn("Repair batch", move |ctx| {
            let files: Vec<&ValidationIssueFile> = indices.iter().map(|i| &report.issue_files[*i]).collect();
            let plan = match build_validation_fix_plan(&report, &files, output.is_none(), output.as_deref()) {
                Ok(plan) => plan,
                Err(e) => return Ok(Err(e)),
            };
            let status = format!("Repairing {} file(s)...", n(plan.len()));
            ctx.report(0, plan.len() as u64, &status);
            Ok(Ok(run_validation_fix_plan(&plan, report.include_optional(), jobs, &validator, &mut |done, total, _| {
                ctx.report(done as u64, total as u64, &status)
            })))
        }));
    }

    pub fn poll_fix(&mut self) {
        let Some(job) = &self.fix_job else { return };
        if job.is_running() {
            self.fix_status = job.progress().message;
            return;
        }
        let outcome = self.fix_job.take().and_then(|mut j| j.take_result());
        match outcome {
            Some(Ok(Ok(result))) => {
                self.fix_changes = result.files.iter().map(|f| f.changes).sum();
                self.fix_file_errors = result.files.iter().filter(|f| !f.success).cloned().collect();
                self.fix_status = format!(
                    "Finished: {} file(s) changed, {} unchanged, {} failed, {} total changes. {} audit-only file(s) skipped. The JSON report was not modified.",
                    n(result.changed()),
                    n(result.succeeded() - result.changed()),
                    n(result.failed()),
                    n(self.fix_changes),
                    n(self.fix_skipped_audit_only)
                );
            }
            Some(Ok(Err(e))) | Some(Err(e)) => {
                self.fix_error = format!("Repair batch failed during planning: {e}");
                self.fix_status = "No report data was changed.".into();
            }
            None => {}
        }
    }

    fn draw_input_controls(&mut self, ui: &Ui) {
        ui.separator_with_text("Input");
        let _disabled = ui.begin_disabled_with_cond(self.busy());
        let button_width = scaled(ui, 105.0);
        ui.set_next_item_width((ui.content_region_avail()[0] - button_width * 2.0 - scaled(ui, 16.0)).max(scaled(ui, 180.0)));
        ui.input_text("##nif_validation_input", &mut self.input_path).hint("Select one NIF/KF/DDS file or a folder...").build();
        ui.same_line();
        if ui.button_with_size("Select File...", [button_width, 0.0])
            && let Some(p) = pick_file("Select NIF, KF, or DDS file", &[("NIF assets", "*.nif *.kf *.dds"), ("All files", "*.*")], &self.dialog_dir())
        {
            self.input_path = p.display().to_string();
            self.error.clear();
        }
        ui.same_line();
        if ui.button_with_size("Select Folder...", [button_width, 0.0])
            && let Some(p) = pick_folder("Select folder containing NIF assets", &self.dialog_dir())
        {
            self.input_path = p.display().to_string();
            self.error.clear();
        }
        ui.checkbox("Include subdirectories", &mut self.include_subdirectories);
        ui.same_line();
        ui.checkbox("Continue after load errors", &mut self.skip_errors);
        ui.same_line();
        ui.text_disabled("Game rules are detected from each file header");
        ui.set_next_item_width(-1.0);
        ui.input_text("##nif_validation_path_contains", &mut self.path_contains).hint("Optional path filter (folder or file name contains)...").build();
    }

    fn draw_check_controls(&mut self, ui: &Ui) {
        let header = format!("Validation checks ({}/{} selected)", self.enabled_check_ids.len(), self.check_catalog.len());
        let busy = self.busy();
        expandable_section(ui, &header, "", || {
            let _disabled = ui.begin_disabled_with_cond(busy);
            ui.set_next_item_width((ui.content_region_avail()[0] - scaled(ui, 330.0)).max(scaled(ui, 180.0)));
            ui.input_text("##nif_validation_check_filter", &mut self.check_list_filter).hint("Filter checks...").build();
            ui.same_line();
            if ui.small_button("All") {
                self.enabled_check_ids = self.check_catalog.iter().map(|c| c.id.clone()).collect();
            }
            ui.same_line();
            if ui.small_button("Recommended") {
                self.enabled_check_ids = default_validation_check_ids(&self.check_catalog);
            }
            ui.same_line();
            if ui.small_button("None") {
                self.enabled_check_ids.clear();
            }
            ui.child_window("##nif_validation_checks").size([0.0, scaled(ui, 170.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
                let needle = self.check_list_filter.trim().to_lowercase();
                let mut group = "";
                for check in &self.check_catalog {
                    let searchable = format!("{} {} {} {}", check.title, check.id, check.group, check.extensions.join(" ")).to_lowercase();
                    if !needle.is_empty() && !searchable.contains(&needle) {
                        continue;
                    }
                    if check.group != group {
                        group = &check.group;
                        ui.separator_with_text(group);
                    }
                    let mut checked = self.enabled_check_ids.contains(&check.id);
                    if ui.checkbox(format!("{}##validation_check_{}", check.title, check.id), &mut checked) {
                        if checked {
                            self.enabled_check_ids.insert(check.id.clone());
                        } else {
                            self.enabled_check_ids.remove(&check.id);
                        }
                    }
                    ui.same_line();
                    let extensions: Vec<String> = check.extensions.iter().map(|e| format!(".{e}")).collect();
                    let optional = if check.optional { " | optional" } else { "" };
                    ui.text_disabled(format!("{}{optional} | {}", extensions.join(", "), check.id));
                }
            });
        });
    }

    fn draw_run_controls(&mut self, ui: &Ui) {
        let busy = self.busy();
        ui.set_next_item_width(scaled(ui, 230.0));
        {
            let _disabled = ui.begin_disabled_with_cond(busy);
            ui.slider_config("Parallel workers##nif_validation_jobs", 1, 16).build(&mut self.validation_jobs);
        }
        ui.same_line();
        let can_run = !self.input_path.trim().is_empty() && !self.enabled_check_ids.is_empty();
        let clicked = {
            let _disabled = ui.begin_disabled_with_cond(!can_run || busy);
            ui.button_with_size("Run Validation", [scaled(ui, 150.0), 0.0])
        };
        if clicked {
            self.start_scan();
        }
        if let Some(job) = &self.scan_job {
            ui.same_line();
            if ui.button("Cancel Validation") {
                job.cancel();
            }
            ui.progress_bar(job.progress().fraction).size([-1.0, 0.0]).build();
        }
        if !self.scan_status.is_empty() {
            ui.text_wrapped(&self.scan_status);
        }
    }

    fn draw_report_controls(&mut self, ui: &Ui) {
        ui.separator_with_text("Results");
        let _disabled = ui.begin_disabled_with_cond(self.busy());
        if ui.button("Open Report...")
            && let Some(p) = pick_file("Open NIF Validation Report", &[("JSON reports", "*.json"), ("All files", "*.*")], &self.dialog_dir())
        {
            self.load_report(&p);
        }
        ui.same_line();
        let save = {
            let _disabled = ui.begin_disabled_with_cond(self.report.is_none());
            ui.button("Save Report...")
        };
        if save {
            self.save_report_dialog();
        }
        ui.same_line();
        let can_reload = !self.report_path.is_empty() && Path::new(&self.report_path).is_file();
        let reload = {
            let _disabled = ui.begin_disabled_with_cond(!can_reload);
            ui.button("Reload Report")
        };
        if reload && can_reload {
            let path = PathBuf::from(&self.report_path);
            self.load_report(&path);
        }
        if !self.report_path.is_empty() {
            ui.same_line();
            ui.text_disabled(&self.report_path);
            if ui.is_item_hovered() {
                ui.tooltip_text(&self.report_path);
            }
        }
    }

    fn save_report_dialog(&mut self) {
        let Some(report) = &self.report else {
            self.error = "Run validation or open a report before saving".into();
            return;
        };
        let Some(path) =
            pick_save_file("Save NIF validation report", &[("JSON reports", "*.json"), ("All files", "*.*")], ".json", "NIF_VALIDATION_REPORT.json", &self.dialog_dir())
        else {
            return;
        };
        match write_validation_payload(&report.payload, &path) {
            Ok(destination) => {
                self.report_path = destination.display().to_string();
                self.error.clear();
                self.scan_status = format!("Saved report: {}", destination.display());
            }
            Err(e) => self.error = format!("Could not save validation report: {e}"),
        }
    }

    fn draw_summary(&self, ui: &Ui, report: &ValidationReport) {
        let t = &report.totals;
        let metrics = [
            ("Scanned", t.files_scanned, None),
            ("Issue files", t.files_with_issues, None),
            ("Load failures", t.load_failures, severity_color(ui, "error")),
            ("Errors", t.errors, severity_color(ui, "error")),
            ("Warnings", t.warnings, severity_color(ui, "warning")),
            ("Info", t.info, severity_color(ui, "info")),
        ];
        let flags = TableOptions::new().flags(TableFlags::BORDERS_INNER_V).sizing_policy(TableSizingPolicy::StretchSame);
        if let Some(_table) = ui.begin_table_with_flags("##report_summary", metrics.len(), flags) {
            for (label, value, color) in metrics {
                ui.table_next_column();
                ui.text_disabled(label);
                match color {
                    Some(c) => ui.text_colored(c, thousands(value)),
                    None => ui.text(thousands(value)),
                }
            }
        }
        ui.separator();
    }

    fn combo(ui: &Ui, label: &str, current: &mut String, options: &[(&str, &str)], empty_label: Option<&str>, width: f32) -> bool {
        let preview = options.iter().find(|(v, _)| *v == current.as_str()).map_or(current.as_str(), |(_, l)| *l);
        let preview = if current.is_empty() { empty_label.unwrap_or("") } else { preview };
        let mut changed = false;
        ui.set_next_item_width(width);
        if let Some(_combo) = ui.begin_combo(label, preview) {
            if let Some(empty) = empty_label
                && ui.selectable_config(empty).selected(current.is_empty()).build()
            {
                current.clear();
                changed = true;
            }
            for (value, shown) in options {
                if ui.selectable_config(*shown).selected(current == value).build() {
                    *current = (*value).to_owned();
                    changed = true;
                }
            }
        }
        changed
    }

    fn draw_filters(&mut self, ui: &Ui) {
        let Some(report) = &self.report else { return };
        let (rules, checks) = (report.rules.clone(), report.checks.clone());
        let total = report.issue_files.len();
        let mut changed = false;
        ui.set_next_item_width(-1.0);
        changed |= ui.input_text("##report_text_filter", &mut self.filters.text).hint("Filter path, rule, check, block type, or message...").build();
        let width = (ui.content_region_avail()[0] / 5.0 - scaled(ui, 12.0)).max(scaled(ui, 135.0));
        let rule_options: Vec<(&str, &str)> = rules.iter().map(|s| (s.as_str(), s.as_str())).collect();
        let check_options: Vec<(&str, &str)> = checks.iter().map(|s| (s.as_str(), s.as_str())).collect();
        let f = &mut self.filters;
        changed |= Self::combo(ui, "Severity##report_severity", &mut f.severity, &[("error", "error"), ("warning", "warning"), ("info", "info")], Some("All severities"), width);
        ui.same_line();
        changed |= Self::combo(ui, "Rule##report_rule", &mut f.rule, &rule_options, Some("All rules"), width);
        ui.same_line();
        changed |= Self::combo(ui, "Check##report_check", &mut f.check, &check_options, Some("All checks"), width);
        ui.same_line();
        changed |= Self::combo(ui, "Loads##report_loads", &mut f.load_failures, &[("all", "All files"), ("only", "Load failures"), ("exclude", "Loaded files")], None, width);
        ui.same_line();
        if ui.button("Clear") {
            self.filters = ReportFilters::default();
            changed = true;
        }
        if changed {
            self.requery();
        }
        ui.text_disabled(format!("Showing {} of {} issue files", n(self.filtered.len()), n(total)));
    }

    fn draw_fix_controls(&mut self, ui: &Ui) {
        let Some(report) = &self.report else { return };
        let (issue_count, optional_known, include_optional) = (report.issue_files.len(), report.summary.contains_key("include_optional"), report.include_optional());
        ui.separator_with_text("Repair");
        ui.text_disabled("Repair applies all safe native fixes for the chosen NIF/KF files; DDS checks are audit-only.");
        let running = self.busy();
        {
            let _disabled = ui.begin_disabled_with_cond(running);
            if ui.radio_button_bool("Write to output folder", !self.fix_in_place) {
                self.fix_in_place = false;
            }
            ui.same_line();
            if ui.radio_button_bool("Replace originals", self.fix_in_place) {
                self.fix_in_place = true;
            }
            if !self.fix_in_place {
                let browse_width = scaled(ui, 95.0);
                ui.set_next_item_width((ui.content_region_avail()[0] - browse_width - scaled(ui, 8.0)).max(scaled(ui, 180.0)));
                ui.input_text("##validation_fix_output", &mut self.fix_output_folder).hint("Select an empty or separate output folder...").build();
                ui.same_line();
                if ui.button("Browse...##validation_fix_output")
                    && let Some(p) = pick_folder("Select NIF repair output folder", if self.fix_output_folder.is_empty() { "" } else { &self.fix_output_folder })
                {
                    self.fix_output_folder = p.display().to_string();
                    self.fix_error.clear();
                }
            } else {
                ui.text_colored(semantic_color(ui, "warning"), "Original files will be overwritten only after confirmation.");
            }
            ui.set_next_item_width(scaled(ui, 220.0));
            ui.slider_config("Parallel repair workers##validation_fix_jobs", 1, 16).build(&mut self.fix_jobs);
            if optional_known {
                ui.same_line();
                ui.text_disabled(format!("Optional checks from report: {}", if include_optional { "enabled" } else { "disabled" }));
            }
            let mut scope = None;
            {
                let _d = ui.begin_disabled_with_cond(self.selected.is_none());
                if ui.button("Fix Selected File") {
                    scope = Some(FixScope::Selected);
                }
            }
            ui.same_line();
            {
                let _d = ui.begin_disabled_with_cond(self.filtered.is_empty());
                if ui.button(format!("Fix Filtered Files ({})", n(self.filtered.len()))) {
                    scope = Some(FixScope::Filtered);
                }
            }
            ui.same_line();
            {
                let _d = ui.begin_disabled_with_cond(issue_count == 0);
                if ui.button(format!("Fix All Issue Files ({})", n(issue_count))) {
                    scope = Some(FixScope::All);
                }
            }
            if let Some(scope) = scope {
                self.request_fix(scope);
            }
        }
        if let Some(job) = &self.fix_job {
            ui.progress_bar(job.progress().fraction).size([-1.0, 0.0]).build();
        }
        if !self.fix_status.is_empty() {
            ui.text_wrapped(&self.fix_status);
        }
        if !self.fix_error.is_empty() {
            ui.text_colored(semantic_color(ui, "error"), &self.fix_error);
        }
        if !self.fix_file_errors.is_empty()
            && let Some(_node) = ui.tree_node(format!("File errors ({})##validation_fix_errors", n(self.fix_file_errors.len())))
        {
            let flags = TableOptions::new().flags(TableFlags::BORDERS_INNER_H | TableFlags::ROW_BG | TableFlags::SCROLL_Y | TableFlags::RESIZABLE);
            if let Some(_table) = ui.begin_table_with_sizing("##validation_fix_file_errors", 2, flags, [0.0, scaled(ui, 130.0)], 0.0) {
                ui.table_setup_column_stretch_weight("File", TableColumnFlags::NONE, 0.55);
                ui.table_setup_column_stretch_weight("Error", TableColumnFlags::NONE, 0.45);
                ui.table_headers_row();
                for result in &self.fix_file_errors {
                    ui.table_next_row();
                    ui.table_next_column();
                    ui.text(result.source.display().to_string());
                    ui.table_next_column();
                    ui.text_wrapped(&result.error);
                }
            }
        }
    }

    fn draw_in_place_confirmation(&mut self, ui: &Ui) {
        if self.open_in_place_confirmation {
            ui.open_popup(CONFIRM_POPUP);
            self.open_in_place_confirmation = false;
        }
        let Some(_popup) = ui.begin_modal_popup_config(CONFIRM_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        ui.text_wrapped(format!("Replace {} original NIF file(s)?", n(self.pending_in_place.len())));
        ui.text_colored(semantic_color(ui, "warning"), "This writes fixes directly into the source files and cannot be undone here.");
        if ui.button("Replace Originals") {
            let files = std::mem::take(&mut self.pending_in_place);
            ui.close_current_popup();
            self.start_fix(files);
        }
        ui.same_line();
        if ui.button("Cancel") {
            self.pending_in_place.clear();
            ui.close_current_popup();
        }
    }

    fn draw_issue_table(&mut self, ui: &Ui) {
        let detail_height = scaled(ui, if self.selected.is_some() { 205.0 } else { 35.0 });
        let height = (ui.content_region_avail()[1] - detail_height).max(scaled(ui, 130.0));
        let flags = TableOptions::new()
            .flags(TableFlags::BORDERS_INNER_H | TableFlags::ROW_BG | TableFlags::SCROLL_Y | TableFlags::RESIZABLE | TableFlags::SORTABLE)
            .sizing_policy(TableSizingPolicy::StretchProp);
        let Some(_table) = ui.begin_table_with_sizing("##validation_report_files", 5, flags, [0.0, height], 0.0) else { return };
        ui.table_setup_column_fixed_width("Severity", TableColumnFlags::DEFAULT_SORT | TableColumnFlags::PREFER_SORT_DESCENDING, scaled(ui, 95.0));
        ui.table_setup_column_fixed_width("Findings", TableColumnFlags::NONE, scaled(ui, 75.0));
        ui.table_setup_column_fixed_width("Game", TableColumnFlags::NONE, scaled(ui, 75.0));
        ui.table_setup_column_stretch_weight("Rules", TableColumnFlags::NONE, 0.30);
        ui.table_setup_column_stretch_weight("Path", TableColumnFlags::NONE, 0.70);
        ui.table_setup_scroll_freeze(0, 1);
        ui.table_headers_row();
        if let Some(mut specs) = ui.table_get_sort_specs() {
            if specs.is_dirty()
                && let Some(spec) = specs.iter().next()
                && let Some(field) = SORT_COLUMNS.get(spec.column_index.get())
            {
                let descending = spec.sort_direction == SortDirection::Descending;
                if *field != self.sort_field || descending != self.sort_descending {
                    (self.sort_field, self.sort_descending) = (*field, descending);
                    self.requery();
                }
            }
            specs.clear_dirty(ui);
        }
        let Some(report) = &self.report else { return };
        let mut picked = None;
        let mut clipper = ui_kit::dear_app::imgui::ListClipper::new(self.filtered.len()).begin(ui);
        while clipper.step() {
            for row in clipper.display_range() {
                let index = self.filtered[row];
                let file = &report.issue_files[index];
                ui.table_next_row();
                ui.table_next_column();
                let severity = if file.success { file.highest_severity() } else { "load failed" };
                let clicked = {
                    let _color = severity_color(ui, file.highest_severity()).map(|c| ui.push_style_color(ui_kit::dear_app::imgui::StyleColor::Text, c));
                    ui.selectable_config(format!("{}##report_row_{row}", severity.to_uppercase()))
                        .selected(self.selected == Some(index))
                        .flags(SelectableFlags::SPAN_ALL_COLUMNS)
                        .build()
                };
                if clicked {
                    picked = Some(index);
                }
                ui.table_next_column();
                ui.text(file.findings.len().to_string());
                ui.table_next_column();
                ui.text(&file.game);
                ui.table_next_column();
                let rules = file.rules().join(", ");
                ui.text(&rules);
                if ui.is_item_hovered() && !rules.is_empty() {
                    ui.tooltip_text(&rules);
                }
                ui.table_next_column();
                ui.text(&file.path);
                if ui.is_item_hovered() {
                    ui.tooltip_text(&file.path);
                }
            }
        }
        if picked.is_some() {
            self.selected = picked;
        }
    }

    fn draw_selected_details(&self, ui: &Ui) {
        let (Some(report), Some(index)) = (&self.report, self.selected) else { return };
        let file = &report.issue_files[index];
        ui.separator_with_text("Selected file");
        ui.text_wrapped(&file.path);
        if !file.load_error.is_empty() {
            ui.text_colored(semantic_color(ui, "error"), &file.load_error);
        }
        let flags = TableOptions::new()
            .flags(TableFlags::BORDERS_INNER_H | TableFlags::ROW_BG | TableFlags::SCROLL_Y | TableFlags::RESIZABLE)
            .sizing_policy(TableSizingPolicy::StretchProp);
        let Some(_table) = ui.begin_table_with_sizing("##validation_report_details", 4, flags, [0.0, scaled(ui, 145.0)], 0.0) else { return };
        ui.table_setup_column_fixed_width("Severity", TableColumnFlags::NONE, scaled(ui, 75.0));
        ui.table_setup_column_stretch_weight("Rule / Check", TableColumnFlags::NONE, 0.24);
        ui.table_setup_column_stretch_weight("Location", TableColumnFlags::NONE, 0.18);
        ui.table_setup_column_stretch_weight("Message", TableColumnFlags::NONE, 0.58);
        ui.table_setup_scroll_freeze(0, 1);
        ui.table_headers_row();
        for finding in &file.findings {
            ui.table_next_row();
            ui.table_next_column();
            match severity_color(ui, &finding.severity) {
                Some(c) => ui.text_colored(c, finding.severity.to_uppercase()),
                None => ui.text(finding.severity.to_uppercase()),
            }
            ui.table_next_column();
            let check = if finding.check.is_empty() { String::new() } else { format!(" / {}", finding.check) };
            ui.text(format!("{}{check}", finding.rule));
            ui.table_next_column();
            let mut location = Vec::new();
            if let Some(id) = finding.block_id {
                location.push(format!("Block {id}"));
            }
            location.extend([&finding.block_type, &finding.field].into_iter().filter(|s| !s.is_empty()).cloned());
            ui.text(location.join(" | "));
            ui.table_next_column();
            ui.text_wrapped(&finding.message);
        }
    }
}

impl ToolWindow for NifValidatorTool {
    fn id(&self) -> &'static str {
        "nif_validation_report"
    }
    fn title(&self) -> &str {
        "NIF Validator"
    }
    fn description(&self) -> &str {
        "Select, validate, review, and repair NIF, KF, and DDS assets"
    }
    fn default_size(&self) -> [f32; 2] {
        [1000.0, 760.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.poll_scan();
        self.poll_fix();
        self.draw_input_controls(ui);
        self.draw_check_controls(ui);
        self.draw_run_controls(ui);
        self.draw_report_controls(ui);
        if !self.error.is_empty() {
            let _c = ui.push_style_color(ui_kit::dear_app::imgui::StyleColor::Text, semantic_color(ui, "error"));
            ui.text_wrapped(&self.error);
        }
        let Some(report) = self.report.take() else {
            ui.spacing();
            ui.text_disabled("Select an input file or folder, choose checks, then run validation.");
            return;
        };
        self.draw_summary(ui, &report);
        self.report = Some(report);
        self.draw_filters(ui);
        self.draw_fix_controls(ui);
        self.draw_issue_table(ui);
        self.draw_selected_details(ui);
        self.draw_in_place_confirmation(ui);
    }
    fn settings(&self) -> Value {
        json!({
            "input_path": self.input_path,
            "include_subdirectories": self.include_subdirectories,
            "path_contains": self.path_contains,
            "skip_errors": self.skip_errors,
            "validation_jobs": self.validation_jobs,
            "enabled_check_ids": self.enabled_check_ids,
            "report_path": self.report_path,
            "fix_mode": if self.fix_in_place { "in_place" } else { "output" },
            "fix_output_folder": self.fix_output_folder,
            "fix_jobs": self.fix_jobs,
        })
    }
    fn default_settings(&self) -> Value {
        let jobs = bounded_fix_worker_count(0, 16);
        json!({
            "input_path": "", "include_subdirectories": true, "path_contains": "", "skip_errors": true, "validation_jobs": jobs,
            "report_path": "", "fix_mode": "output", "fix_output_folder": "", "fix_jobs": jobs,
        })
    }
    fn apply_settings(&mut self, saved: &Value) {
        let text = |k: &str, current: &str| saved.get(k).and_then(Value::as_str).unwrap_or(current).to_owned();
        let flag = |k: &str, current: bool| saved.get(k).and_then(Value::as_bool).unwrap_or(current);
        let jobs = |k: &str, current: i32| saved.get(k).and_then(Value::as_i64).map_or(current, |j| j.clamp(1, 16) as i32);
        self.input_path = text("input_path", &self.input_path);
        self.include_subdirectories = flag("include_subdirectories", self.include_subdirectories);
        self.path_contains = text("path_contains", &self.path_contains);
        self.skip_errors = flag("skip_errors", self.skip_errors);
        self.validation_jobs = jobs("validation_jobs", self.validation_jobs);
        if let Some(Value::Array(ids)) = saved.get("enabled_check_ids") {
            self.enabled_check_ids =
                ids.iter().filter_map(Value::as_str).filter(|id| self.check_catalog.iter().any(|c| c.id == *id)).map(str::to_owned).collect();
        }
        self.report_path = text("report_path", &self.report_path);
        self.fix_in_place = saved.get("fix_mode").and_then(Value::as_str).map_or(self.fix_in_place, |m| m == "in_place");
        self.fix_output_folder = text("fix_output_folder", &self.fix_output_folder);
        self.fix_jobs = jobs("fix_jobs", self.fix_jobs);
        if !self.report_path.is_empty() && Path::new(&self.report_path).is_file() {
            let path = PathBuf::from(&self.report_path);
            self.load_report(&path);
        }
    }
    fn sync_settings(&mut self, settings: &mut mk_core::settings::ToolkitSettings) -> bool {
        let game = settings.get_active_game().to_owned();
        self.extracted_dir = settings.get_game_paths(&game).get("extracted_dir").and_then(Value::as_str).unwrap_or_default().to_owned();
        false
    }
    fn cleanup(&mut self) {
        // Dropping a BackgroundJob cancels and joins it.
        self.scan_job = None;
        self.fix_job = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_validator::report::tests::issue_report;
    use crate::nif_validator::runner::tests::{checks, set};

    fn tool_with(report: ValidationReport) -> NifValidatorTool {
        let mut tool = NifValidatorTool { filtered: (0..report.issue_files.len()).collect(), report: Some(report), ..Default::default() };
        tool.selected = Some(0);
        tool
    }

    #[test]
    fn in_place_request_waits_for_explicit_confirmation() {
        let mut tool = tool_with(issue_report(Path::new("report.json"), Path::new("Meshes"), &[PathBuf::from("alien.nif")]));
        tool.fix_in_place = true;
        assert_eq!(tool.plan_fix(FixScope::Selected), None);
        assert_eq!(tool.pending_in_place, [0]);
        assert!(tool.open_in_place_confirmation);
        assert!(tool.fix_job.is_none());
    }

    #[test]
    fn batch_repair_skips_audit_only_dds_files() {
        let mut tool = tool_with(issue_report(Path::new("report.json"), Path::new("assets"), &[PathBuf::from("mesh.nif"), PathBuf::from("texture.dds")]));
        tool.fix_output_folder = "fixed".into();
        let files = tool.plan_fix(FixScope::All).unwrap();
        let report = tool.report.as_ref().unwrap();
        assert_eq!(files.iter().map(|i| report.issue_files[*i].path.as_str()).collect::<Vec<_>>(), ["mesh.nif"]);
        assert_eq!(tool.fix_skipped_audit_only, 1);
    }

    fn fake_validator(_: &Path, _: Option<&Path>, _: bool, _: bool) -> Result<Map<String, Value>, String> {
        Ok(json!({"game": "fo4", "changed": false, "changes": [], "warnings": [],
            "findings": [{"severity": "warning", "rule": "duplicate-vertices", "check": "geometry", "message": "duplicate"}]})
        .as_object()
        .unwrap()
        .clone())
    }

    #[test]
    fn standalone_tool_runs_scan_and_adopts_results() {
        let tmp = tempfile::tempdir().unwrap();
        let root = resolve_lenient(tmp.path());
        let nif = root.join("mesh.nif");
        std::fs::write(&nif, b"nif").unwrap();
        let mut tool = NifValidatorTool {
            input_path: nif.display().to_string(),
            check_catalog: checks(),
            enabled_check_ids: set(&["geometry"]),
            validator: fake_validator,
            ..Default::default()
        };
        tool.start_scan();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while tool.scan_job.is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
            tool.poll_scan();
        }
        let report = tool.report.as_ref().expect("scan adopted");
        assert_eq!(report.issue_files[tool.filtered[0]].path, nif.display().to_string());
        assert!(tool.scan_status.contains("Finished"), "{}", tool.scan_status);
        assert_eq!(tool.fix_output_folder, root.join("nif_validation_fixed").display().to_string());
        tool.cleanup();
    }

    #[test]
    fn defaults_to_recommended_checks_and_persists_user_choice() {
        let tool = NifValidatorTool { check_catalog: checks(), enabled_check_ids: default_validation_check_ids(&checks()), ..Default::default() };
        assert_eq!(tool.enabled_check_ids, set(&["geometry", "animation", "dds"]));
        let mut restored = NifValidatorTool { check_catalog: checks(), ..Default::default() };
        restored.apply_settings(&json!({"enabled_check_ids": ["uvs", "gone"]}));
        assert_eq!(restored.enabled_check_ids, set(&["uvs"]));
        assert_eq!(restored.settings()["enabled_check_ids"], json!(["uvs"]));
    }
}
