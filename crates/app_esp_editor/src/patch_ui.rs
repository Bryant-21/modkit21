//! New Patch popup, Add Selected Winners and Auto-Merge.

use std::collections::BTreeSet;

use dear_app::imgui::{Ui, WindowFlags};
use esp_authoring_core::editor::ConflictReport;
use esp_authoring_core::editor::patch::{add_winners_to_patch, automerge_to_patch, create_patch_plugin};

use crate::state::EspEditorApp;

pub const PATCH_ID: &str = "New Patch Plugin##esp_patch_modal";
pub const DEFAULT_PATCH_NAME: &str = "B21_Patch.esp";

pub fn patch_file_name(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let lower = name.to_lowercase();
    Some(if [".esp", ".esm", ".esl"].iter().any(|ext| lower.ends_with(ext)) { name.to_owned() } else { format!("{name}.esp") })
}

impl EspEditorApp {
    pub fn open_new_patch_popup(&mut self) {
        self.request_popup(PATCH_ID);
    }

    /// Creates the patch plugin, makes it the patch target and active plugin, then runs a copy that
    /// was waiting for it.
    pub fn create_patch(&mut self, name: &str) {
        let Some(name) = patch_file_name(name) else { return };
        let label = name.clone();
        self.run_session_op("Creating patch plugin...", "Create patch", move |s| create_patch_plugin(s, &name, None, true), move |app, handle| {
            app.active = Some(handle);
            app.plugin_changed(handle);
            log::info!("Created patch plugin {label} (handle={handle})");
            if let Some((source, form_id, as_new, deep)) = app.p.pending_copy.take() {
                app.do_copy(source, form_id, handle, as_new, deep);
            }
        });
    }

    /// Dismissing the New Patch popup also drops the copy that was waiting for the new plugin.
    pub fn cancel_new_patch(&mut self) {
        self.p.pending_copy = None;
    }

    pub fn add_selected_to_patch(&mut self, automerge: bool) {
        if self.is_busy() || self.p.conflict_selected.is_empty() {
            return;
        }
        let Some(scan) = self.p.conflict_scan.clone() else { return };
        let Some(patch) = self.patch else {
            return self.open_new_patch_popup();
        };
        let reports: Vec<ConflictReport> = scan
            .reports()
            .into_iter()
            .filter(|r| self.p.conflict_selected.contains(&(r.winner().plugin_handle, r.winner().form_id)))
            .cloned()
            .collect();
        if reports.is_empty() {
            return;
        }
        let form_ids: BTreeSet<u32> = reports.iter().map(|r| r.form_id).collect();
        let verb = if automerge { "Auto-merging" } else { "Copying" };
        self.run_session_op(
            format!("{verb} {} record(s)...", reports.len()),
            "Patch update",
            move |s| {
                if !automerge {
                    return Ok(add_winners_to_patch(s, patch, &reports));
                }
                let mut merged = 0;
                for report in &reports {
                    merged += usize::from(automerge_to_patch(s, patch, report)?);
                }
                Ok(merged)
            },
            move |app, count| {
                app.plugin_changed(patch);
                for form_id in form_ids {
                    app.invalidate_session(Some(form_id));
                }
                app.p.conflict_selected.clear();
                log::info!("{} {count} record(s) into patch", if automerge { "Auto-merged" } else { "Copied" });
            },
        );
    }

    pub(crate) fn draw_new_patch_popup(&mut self, ui: &Ui) {
        self.open_requested_popup(ui, PATCH_ID);
        let Some(_popup) = ui.begin_modal_popup_config(PATCH_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        ui.text("Patch plugin filename:");
        ui.input_text("##patch_name", &mut self.p.patch_popup_name).build();
        ui.separator();
        if ui.button_with_size("Create", [ui_kit::widgets::scaled(ui, 100.0), 0.0]) {
            let name = self.p.patch_popup_name.clone();
            self.create_patch(&name);
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [ui_kit::widgets::scaled(ui, 80.0), 0.0]) {
            self.cancel_new_patch();
            ui.close_current_popup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FixtureSession, wait_idle};

    #[test]
    fn patch_names_default_to_esp() {
        assert_eq!(patch_file_name(" B21_Patch "), Some("B21_Patch.esp".into()));
        assert_eq!(patch_file_name("X.ESM"), Some("X.ESM".into()));
        assert_eq!(patch_file_name("  "), None);
    }

    #[test]
    fn adding_winners_without_a_patch_asks_for_one_then_copies() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        app.run_conflict_scan();
        wait_idle(&mut app);
        let scan = app.p.conflict_scan.clone().unwrap();
        app.p.conflict_selected = scan.reports().iter().map(|r| (r.winner().plugin_handle, r.winner().form_id)).collect();
        app.add_selected_to_patch(false);
        assert_eq!(app.p.popup_request, Some(PATCH_ID));
        app.create_patch("B21_TestPatch");
        wait_idle(&mut app);
        let patch = app.patch.expect("patch target set");
        assert_eq!(app.plugin(patch).unwrap().plugin_name, "B21_TestPatch.esp");
        assert_eq!(app.active, Some(patch));
        app.p.conflict_scan = Some(scan.clone());
        app.add_selected_to_patch(false);
        wait_idle(&mut app);
        assert!(app.latest_error().is_none(), "{:?}", app.latest_error());
        assert!(app.p.conflict_selected.is_empty());
        assert!(app.dirty_handles().contains(&patch));
        assert!(!app.cached_groups[&patch].is_empty(), "winners landed in the patch");
    }
}
