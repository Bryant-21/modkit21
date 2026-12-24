use std::collections::BTreeMap;

use dear_app::imgui::{ListClipper, StyleColor, Ui};
use esp_authoring_core::editor::ConflictReport;

use crate::nav_tree::{choice, role_color};
use crate::state::EspEditorApp;

pub const ALL_TYPES: &str = "All record types";

pub fn conflict_row_label(report: &ConflictReport) -> String {
    let tag = if report.mergeable { "[merge]" } else { "[copy ]" };
    format!("{tag}  {:08X}  {:<24}  {} plugin(s)", report.form_id, report.editor_id.as_deref().unwrap_or(""), report.chain.len())
}

impl EspEditorApp {
    pub(crate) fn draw_conflicts_tab(&mut self, ui: &Ui) {
        if ui.button("Open overrides overview##conflict_overview") {
            self.p.show_overview = true;
        }
        if ui.button("Scan Conflicts") {
            self.run_conflict_scan();
        }
        ui.same_line();
        let Some(scan) = self.p.conflict_scan.clone() else {
            ui.text_disabled("(no scan run yet)");
            if self.p.auto_deferred {
                ui.text_wrapped("For this large load order, run a full scan when needed. Select a record to inspect its overrides immediately.");
            }
            return;
        };
        let Some(active) = self.active_plugin().cloned() else {
            ui.text_disabled("(no active plugin — select one in the nav tree)");
            return;
        };
        let involved = self.scan_counts().2.get(&active.handle).copied().unwrap_or(0);
        ui.text(format!("{involved} conflict(s) involving {} (of {} total)", active.plugin_name, scan.len()));
        if !self.p.scan_complete {
            ui.text_wrapped("Partial analysis: counts cover completed batches.");
        }
        match self.patch.and_then(|h| self.plugin(h)).map(|p| p.plugin_name.clone()) {
            None => {
                if ui.button("New Patch Plugin...") {
                    self.open_new_patch_popup();
                }
                ui.same_line();
                ui.text_disabled("(no patch target)");
            }
            Some(patch_name) => {
                ui.text_disabled(format!("patch: {patch_name}"));
                ui.same_line();
                let selected = self.p.conflict_selected.len();
                let _disabled = ui.begin_disabled_with_cond(selected == 0);
                if ui.button(format!("Add Winner to Patch ({selected})")) {
                    self.add_selected_to_patch(false);
                }
                ui.same_line();
                if ui.button(format!("Auto-Merge Selected ({selected})")) {
                    self.add_selected_to_patch(true);
                }
            }
        }
        ui.separator();
        ui.set_next_item_width(-1.0);
        ui.input_text("##conflict_text", &mut self.p.conflict_filter_text).hint("Editor ID or file FormID").build();
        let mut signatures: Vec<&str> = scan.reports().iter().map(|r| r.signature.as_str()).collect();
        signatures.sort_unstable();
        signatures.dedup();
        let labels: Vec<(String, String)> = signatures.iter().map(|s| (s.to_string(), format!("{} ({s})", self.record_label(s, None)))).collect();
        let options: Vec<String> = std::iter::once(ALL_TYPES.to_owned()).chain(labels.iter().map(|(_, l)| l.clone())).collect();
        let current = labels.iter().find(|(s, _)| *s == self.p.conflict_filter_signature).map_or(ALL_TYPES, |(_, l)| l.as_str()).to_owned();
        let picked = choice(ui, "Record type", "conflict_record_type", &options, &current);
        self.p.conflict_filter_signature = labels.iter().find(|(_, l)| *l == picked).map_or(String::new(), |(s, _)| s.clone());
        ui.checkbox("Mergeable only##conflict_merge", &mut self.p.conflict_only_mergeable);
        ui.separator();
        if ui.button("Export CSV##conflicts_csv") {
            self.export_conflict_report("csv", None);
        }
        ui.same_line();
        if ui.button("Export JSON##conflicts_json") {
            self.export_conflict_report("json", None);
        }
        ui.separator();
        let mut grouped: BTreeMap<String, Vec<ConflictReport>> = BTreeMap::new();
        for report in self.visible_conflict_reports() {
            grouped.entry(report.signature.clone()).or_default().push(report.clone());
        }
        for (signature, reports) in grouped {
            let title = format!("{} ({})###conf_grp_{signature}", self.record_label(&signature, None), reports.len());
            ui_kit::widgets::expandable_section(ui, &title, "", || {
                let mut clipper = ListClipper::new(reports.len()).begin(ui);
                while clipper.step() {
                    for report in &reports[clipper.display_start()..clipper.display_end()] {
                        self.draw_conflict_row(ui, report);
                    }
                }
            });
        }
    }

    fn draw_conflict_row(&mut self, ui: &Ui, report: &ConflictReport) {
        let winner = report.winner();
        let key = (winner.plugin_handle, winner.form_id);
        let mut selected = self.p.conflict_selected.contains(&key);
        if ui.checkbox(format!("##conf_sel_{}_{}", key.0, key.1), &mut selected) {
            if selected {
                self.p.conflict_selected.insert(key);
            } else {
                self.p.conflict_selected.remove(&key);
            }
        }
        ui.same_line();
        let clicked = {
            let _color = self.conflict_row_role(report).and_then(|r| role_color(ui, r)).map(|c| ui.push_style_color(StyleColor::Text, c));
            ui.selectable(format!("{}###conf_row_{}_{}", conflict_row_label(report), key.0, key.1))
        };
        if ui.is_item_hovered() {
            let chain: Vec<String> = report.chain.iter().map(|e| format!("  {:>2}  {}", e.load_order_index, e.plugin_name)).collect();
            ui.set_tooltip(format!("Override chain in load order; full winner: {}\n{}", winner.plugin_name, chain.join("\n")));
        }
        if clicked && let Some(record) = EspEditorApp::record_at(key.0, key.1) {
            self.select_record(key.0, record);
        }
    }
}
