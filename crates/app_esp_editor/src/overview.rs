use std::sync::Arc;

use dear_app::imgui::{ListClipper, TableColumnFlags, TableFlags, Ui};
use esp_authoring_core::editor::{ConflictReport, ConflictScan, ConflictStatus, OverrideEntry};
use esp_authoring_core::plugin_api::RecordSummary;
use esp_authoring_core::plugin_runtime as rt;

use crate::jobs::Worker;
use crate::nav_tree::{choice, role_color};
use crate::state::EspEditorApp;

pub const STATUS_OPTIONS: [&str; 6] = ["All overrides", "Conflicts", "Identical overrides", "Active wins", "Active loses", "Partial forms"];
/// Scans this large filter on a worker.
pub const WORKER_OVERVIEW_MIN: usize = 4096;

/// `(scan identity, active, active only, status, query, sort, descending)`.
pub type OverviewStamp = (usize, Option<u64>, bool, String, String, String, bool);
/// Visible report positions in `scan.reports()` plus `(chains, conflicts)` totals.
pub type OverviewResult = (Vec<usize>, (usize, usize));

fn scan_id(scan: Option<&Arc<ConflictScan>>) -> usize {
    scan.map_or(0, |s| Arc::as_ptr(s) as usize)
}

pub fn build_overview(scan: Option<&ConflictScan>, stamp: &OverviewStamp, totals: Option<(usize, usize)>) -> OverviewResult {
    let (_, active, scope_active, status, query, order, descending) = stamp;
    let query = query.strip_prefix("0x").unwrap_or(query);
    let all: Vec<&ConflictReport> = scan.map(ConflictScan::reports).unwrap_or_default();
    let totals = totals.unwrap_or_else(|| (all.len(), all.iter().filter(|r| r.status == ConflictStatus::Conflict).count()));
    let mut visible: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            let involved = active.is_some_and(|a| r.chain.iter().any(|e| e.plugin_handle == a));
            let active_wins = active.is_some_and(|a| r.winner().plugin_handle == a);
            let keep = match status.as_str() {
                "Conflicts" => r.status == ConflictStatus::Conflict,
                "Identical overrides" => r.status == ConflictStatus::Override,
                "Active wins" => involved && active_wins,
                "Active loses" => involved && !active_wins,
                "Partial forms" => r.chain.iter().any(|e| e.is_partial),
                _ => true,
            };
            let names: Vec<&str> = r.chain.iter().map(|e| e.plugin_name.as_str()).collect();
            let text = format!("{} {:08X} {} {}", r.editor_id.as_deref().unwrap_or(""), r.form_id, r.signature, names.join(" ")).to_lowercase();
            (!scope_active || involved) && keep && (query.is_empty() || text.contains(query))
        })
        .map(|(i, _)| i)
        .collect();
    let key = |i: &usize| {
        let r = all[*i];
        let stable = (r.signature.clone(), r.winner().form_id, r.master_entry().plugin_name.to_lowercase(), r.winner().plugin_name.to_lowercase());
        let lead = match order.as_str() {
            "Editor ID" => (r.editor_id.as_deref().unwrap_or("").to_lowercase(), 0),
            "Record type" => (String::new(), 0),
            _ => (String::new(), r.form_id & 0xFF_FFFF),
        };
        (lead, stable)
    };
    if *descending {
        visible.sort_by_cached_key(|i| std::cmp::Reverse(key(i)));
    } else {
        visible.sort_by_cached_key(key);
    }
    (visible, totals)
}

impl EspEditorApp {
    fn overview_stamp(&self) -> OverviewStamp {
        (
            scan_id(self.p.conflict_scan.as_ref()),
            self.active,
            self.p.overview_scope_active,
            self.p.overview_status.clone(),
            self.p.overview_query.trim().to_lowercase(),
            self.p.record_sort.clone(),
            self.p.sort_descending,
        )
    }

    fn current_totals(&self) -> Option<(usize, usize)> {
        self.p.overview_totals.filter(|(id, _)| *id == scan_id(self.p.conflict_scan.as_ref())).map(|(_, t)| t)
    }

    /// Visible report positions; `None` while a worker builds them.
    pub fn overview_reports(&mut self) -> Option<Vec<usize>> {
        let stamp = self.overview_stamp();
        if let Some((s, visible)) = &self.p.overview_cache
            && *s == stamp
        {
            return Some(visible.clone());
        }
        if self.p.overview_error.as_ref().is_some_and(|(s, _)| *s == stamp) {
            return Some(Vec::new());
        }
        if self.p.overview_job.as_ref().is_some_and(|j| j.stamp == stamp) {
            return None;
        }
        let scan = self.p.conflict_scan.clone();
        let totals = self.current_totals();
        if scan.as_ref().is_some_and(|s| s.len() >= WORKER_OVERVIEW_MIN) {
            let job_stamp = stamp.clone();
            self.p.overview_job = Some(Worker::spawn(stamp, "Override overview", move || Ok(build_overview(scan.as_deref(), &job_stamp, totals))));
            return None;
        }
        let (visible, totals) = build_overview(scan.as_deref(), &stamp, totals);
        self.p.overview_totals = Some((stamp.0, totals));
        self.p.overview_cache = Some((stamp, visible.clone()));
        Some(visible)
    }

    pub(crate) fn poll_overview(&mut self) {
        let Some(result) = self.p.overview_job.as_mut().and_then(Worker::take) else { return };
        let stamp = self.p.overview_job.take().expect("taken above").stamp.clone();
        if stamp != self.overview_stamp() {
            return;
        }
        match result {
            Ok((visible, totals)) => {
                self.p.overview_totals = Some((stamp.0, totals));
                self.p.overview_cache = Some((stamp, visible));
            }
            Err(err) => {
                self.show_error(format!("Override overview failed: {err}"));
                self.p.overview_error = Some((stamp, err));
            }
        }
    }

    /// Role of a conflict row from the active plugin's point of view.
    pub fn conflict_row_role(&self, report: &ConflictReport) -> Option<&'static str> {
        let active = self.active?;
        if !report.chain.iter().any(|e| e.plugin_handle == active) {
            return None;
        }
        if report.chain.iter().any(|e| e.plugin_handle == active && e.is_partial) {
            return Some("partial");
        }
        match report.status {
            ConflictStatus::Conflict if report.winner().plugin_handle == active => Some("winner"),
            ConflictStatus::Conflict => Some("loser"),
            ConflictStatus::Override => Some("override"),
            _ => None,
        }
    }

    /// The record of `(handle, form_id)` in that plugin, if it still exists.
    pub fn record_at(handle: u64, form_id: u32) -> Option<RecordSummary> {
        rt::plugin_handle_record_summary_no_py(handle, form_id).ok().flatten().map(|(form_id, signature, editor_id)| RecordSummary { form_id, signature, editor_id })
    }

    pub fn navigate_entry(&mut self, entry: &OverrideEntry) {
        if let Some(record) = Self::record_at(entry.plugin_handle, entry.form_id).filter(|r| r.form_id == entry.form_id) {
            self.p.show_overview = false;
            self.select_record(entry.plugin_handle, record);
        }
    }

    pub fn draw_override_overview(&mut self, ui: &Ui) {
        ui_kit::widgets::heading(ui, "Overrides overview", 20.0);
        if ui.button("Back to selected record##overview_back") {
            self.p.show_overview = false;
            return;
        }
        ui.same_line();
        {
            let _disabled = ui.begin_disabled_with_cond(self.is_busy() || self.analysis_running());
            if ui.button("Analyze load order##overview_analyze") {
                self.start_override_analysis();
            }
        }
        if self.analysis_running() {
            ui.same_line();
            if ui.button("Cancel analysis##overview_cancel") {
                self.cancel_override_analysis();
            }
            let total = if self.p.analysis_total == 0 { "?".to_owned() } else { self.p.analysis_total.to_string() };
            ui.text_wrapped(format!("{} | {}/{total} batches", self.p.analysis_label, self.p.analysis_completed));
            if self.p.analysis_total > 0 {
                ui.progress_bar(self.p.analysis_completed as f32 / self.p.analysis_total as f32).size([-1.0, 0.0]).build();
            }
        } else if !self.p.analysis_label.is_empty() {
            ui.text_wrapped(&self.p.analysis_label);
        }
        let Some(scan) = self.p.conflict_scan.clone() else {
            ui.text_wrapped("Analyze the load order to see all override chains and conflict winners. Gold [O?] rows are known overrides whose payloads have not been compared.");
            return;
        };
        let coverage = if self.p.scan_complete { "Complete" } else { "Partial analysis" };
        match self.current_totals() {
            Some((count, conflicts)) => ui.text_wrapped(format!("{count} override chains | {conflicts} conflicts | {} identical | {coverage}", count - conflicts)),
            None => ui.text_wrapped(format!("{} override chains | Counting conflicts... | {coverage}", scan.len())),
        }
        ui.checkbox("Active plugin only##overview_scope", &mut self.p.overview_scope_active);
        let options: Vec<String> = STATUS_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
        self.p.overview_status = choice(ui, "Show", "overview_status", &options, &self.p.overview_status);
        ui.set_next_item_width(-1.0);
        ui.input_text("##overview_query", &mut self.p.overview_query).hint("Search Editor ID, file FormID, type or plugin").build();
        let direction = if self.p.sort_descending { "descending" } else { "ascending" };
        ui.text_disabled(format!("Display order: {}, {direction} | plugin priority follows session load order", self.p.record_sort));
        let visible = self.overview_reports();
        let Some(visible) = visible else {
            ui.text_disabled("Filtering and sorting override chains...");
            return;
        };
        if let Some((s, err)) = self.p.overview_error.clone()
            && s == self.overview_stamp()
        {
            ui.text_wrapped(format!("Overview failed: {err}"));
            if ui.small_button("Retry overview") {
                self.p.overview_error = None;
            }
            return;
        }
        if visible.is_empty() {
            ui.text_disabled("No matching override chains.");
            return;
        }
        let reports = scan.reports();
        let flags = TableFlags::ROW_BG | TableFlags::BORDERS_INNER_H | TableFlags::SCROLL_Y | TableFlags::RESIZABLE;
        let Some(_table) = ui.begin_table_with_sizing("##overview_rows", 7, flags, [-1.0, -1.0], 0.0) else { return };
        for name in ["Status", "Type", "Editor ID", "Session FormID", "Winner", "Versions"] {
            ui.table_setup_column(name, TableColumnFlags::NONE, None);
        }
        ui.table_setup_column_fixed_width("Inspect", TableColumnFlags::NONE, ui.calc_text_size("Winner Source")[0] + ui_kit::widgets::scaled(ui, 64.0));
        ui.table_setup_scroll_freeze(0, 1);
        ui.table_headers_row();
        let mut navigate = None;
        let mut clipper = ListClipper::new(visible.len()).begin(ui);
        while clipper.step() {
            for &index in &visible[clipper.display_start()..clipper.display_end()] {
                let report = reports[index];
                let winner = report.winner();
                let key = format!("{}_{}", winner.plugin_handle, winner.form_id);
                let identity = self.record_identity_of(winner.plugin_handle, winner.form_id);
                ui.table_next_row();
                ui.table_set_column_index(0);
                let status = if report.status == ConflictStatus::Conflict { "Conflict" } else { "Identical" };
                ui.text_colored(role_color(ui, self.conflict_row_role(report).unwrap_or("override")).unwrap_or_default(), status);
                ui.set_item_tooltip("Native payload comparison. Open the record's Overrides tab to inspect values; partial forms do not replace a full winner.");
                ui.table_set_column_index(1);
                ui.text(&report.signature);
                ui.table_set_column_index(2);
                ui.text(report.editor_id.as_deref().unwrap_or("<no Editor ID>"));
                ui.table_set_column_index(3);
                ui.text(identity.as_ref().and_then(|i| i.session_id.clone()).unwrap_or_else(|| "unresolved".into()));
                if let Some(id) = &identity {
                    ui.set_item_tooltip(format!("Winner file FormID: {}\nOriginal owner: {}", id.file_id, id.owner.as_deref().unwrap_or("None")));
                }
                ui.table_set_column_index(4);
                ui.text(&winner.plugin_name);
                ui.table_set_column_index(5);
                ui.text(report.chain.len().to_string());
                let chain: Vec<String> = report
                    .chain
                    .iter()
                    .map(|e| {
                        let tag = if e.is_partial { "(partial)" } else if std::ptr::eq(e, winner) { "(winner)" } else { "" };
                        format!("{} {tag}", e.plugin_name)
                    })
                    .collect();
                ui.set_item_tooltip(chain.join("\n"));
                ui.table_set_column_index(6);
                if ui.small_button(format!("Winner###overview_winner_{key}")) {
                    navigate = Some(winner.clone());
                }
                ui.same_line();
                if ui.small_button(format!("Source###overview_source_{key}")) {
                    navigate = Some(report.master_entry().clone());
                }
            }
        }
        drop(clipper);
        if let Some(entry) = navigate {
            self.navigate_entry(&entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FixtureSession;

    fn scanned() -> (FixtureSession, EspEditorApp) {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let scan = esp_authoring_core::editor::ConflictScanner.scan(&app.session().read().unwrap(), None, None).unwrap();
        app.p.conflict_scan = Some(Arc::new(scan));
        (fx, app)
    }

    #[test]
    fn status_scope_and_query_filters() {
        let (fx, mut app) = scanned();
        let all = app.overview_reports().unwrap();
        assert!(!all.is_empty());
        app.p.overview_status = "Partial forms".into();
        let partial = app.overview_reports().unwrap();
        let scan = app.p.conflict_scan.clone().unwrap();
        assert!(!partial.is_empty() && partial.iter().all(|&i| scan.reports()[i].chain.iter().any(|e| e.is_partial)));
        app.p.overview_status = "All overrides".into();
        app.p.overview_query = "0x000810".into();
        let hits = app.overview_reports().unwrap();
        assert!(hits.iter().all(|&i| scan.reports()[i].form_id & 0xFF_FFFF == 0x810));
        app.p.overview_query.clear();
        app.active = Some(fx.handle(&app, "E1Loc.esp"));
        app.p.overview_scope_active = true;
        assert!(app.overview_reports().unwrap().is_empty(), "E1Loc overrides nothing");
        let (_, totals) = app.p.overview_totals.unwrap();
        assert_eq!(totals.0, all.len());
    }

    #[test]
    fn winner_navigation_selects_the_winning_version() {
        let (fx, mut app) = scanned();
        let patch = fx.handle(&app, "E1Patch.esp");
        let scan = app.p.conflict_scan.clone().unwrap();
        let report = scan.report_for(patch, 0x800).unwrap().clone();
        app.p.show_overview = true;
        app.navigate_entry(report.winner());
        assert!(!app.p.show_overview);
        assert_eq!(app.selection.plugin_handle, Some(patch));
        assert_eq!(app.active, Some(patch));
        assert_eq!(app.conflict_row_role(&report), Some("winner"));
        app.active = Some(fx.handle(&app, "E1Loc.esp"));
        assert_eq!(app.conflict_row_role(&report), None, "active plugin not in the chain");
    }
}
