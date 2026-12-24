//! Copy as override / new record.

use dear_app::imgui::{Ui, WindowFlags};
use esp_authoring_core::editor::override_ops::{copy_as_new, copy_as_override};

use crate::state::{EspEditorApp, PluginRow};

pub const COPY_ID: &str = "Copy as override##esp_copy";

impl EspEditorApp {
    /// Plugins that can receive a copy from `source`: same game, not a master, and for an override
    /// loading after the source (a master can't load later than its dependent).
    pub fn copy_targets(&self, source: u64, as_new: bool) -> Vec<PluginRow> {
        let Some(src) = self.plugin(source) else { return Vec::new() };
        self.plugins
            .iter()
            .filter(|p| p.handle != source && p.game == src.game && !p.is_master && (as_new || p.load_order_index > src.load_order_index))
            .cloned()
            .collect()
    }

    pub fn do_copy(&mut self, source: u64, form_id: u32, target: u64, as_new: bool, deep: bool) {
        let mut name = if as_new { "Copy as new record" } else { "Copy as override" }.to_owned();
        if deep {
            name = format!("Deep {}", name.to_lowercase());
        }
        let label = name.clone();
        self.run_session_op(
            format!("{name}..."),
            name,
            move |s| if as_new { copy_as_new(s, form_id, deep, Some(target), Some(source)) } else { copy_as_override(s, form_id, deep, Some(target), Some(source)) },
            move |app, copied| {
                if copied.is_empty() {
                    return app.show_error(format!("{label}: no records copied. Check the destination's master order."));
                }
                app.plugin_changed(target);
                app.invalidate_session(Some(form_id));
                for id in &copied {
                    app.invalidate_session(Some(*id));
                }
                let target_name = app.plugin(target).map_or("?".to_owned(), |p| p.plugin_name.clone());
                log::info!("{label}: {} record(s) -> {target_name}", copied.len());
            },
        );
    }

    pub(crate) fn draw_copy_submenu(&mut self, ui: &Ui, label: &str, source: u64, form_id: u32, as_new: bool, deep: bool) {
        let Some(_menu) = ui.begin_menu(label) else { return };
        let targets = self.copy_targets(source, as_new);
        if targets.is_empty() {
            ui.text_disabled("(no eligible plugins — load one or create a new patch)");
        }
        for plugin in targets {
            let tags: Vec<&str> = [(self.active == Some(plugin.handle), "active"), (self.patch == Some(plugin.handle), "patch")]
                .into_iter()
                .filter_map(|(on, tag)| on.then_some(tag))
                .collect();
            let suffix = if tags.is_empty() { String::new() } else { format!("  [{}]", tags.join(", ")) };
            if ui.menu_item(format!("{}{suffix}##copy_{}", plugin.plugin_name, plugin.handle)) {
                self.do_copy(source, form_id, plugin.handle, as_new, deep);
            }
        }
        ui.separator();
        if ui.menu_item("New plugin...") {
            self.p.pending_copy = Some((source, form_id, as_new, deep));
            self.open_new_patch_popup();
        }
    }

    pub fn open_copy_popup(&mut self) {
        if !self.is_busy() && self.selection.record.is_some() {
            self.request_popup(COPY_ID);
        }
    }

    pub(crate) fn draw_copy_popup(&mut self, ui: &Ui) {
        self.open_requested_popup(ui, COPY_ID);
        let Some(_popup) = ui.begin_modal_popup_config(COPY_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let (Some(source), Some(record)) = (self.selection.plugin_handle, self.selection.record.clone()) else {
            ui.close_current_popup();
            return;
        };
        ui_kit::widgets::heading(ui, "Choose a destination plugin", 17.0);
        ui.text_wrapped("The source record stays unchanged. The destination receives an override.");
        for plugin in self.copy_targets(source, false) {
            if ui.button(format!("{}##copy_target_{}", plugin.plugin_name, plugin.handle)) {
                self.do_copy(source, record.form_id, plugin.handle, false, false);
                ui.close_current_popup();
            }
        }
        if ui.button("New patch plugin...") {
            self.p.pending_copy = Some((source, record.form_id, false, false));
            ui.close_current_popup();
            self.open_new_patch_popup();
        }
        ui.same_line();
        if ui.button("Cancel") {
            ui.close_current_popup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FixtureSession, wait_idle};
    use esp_authoring_core::plugin_api::RecordSummary;

    fn names(rows: Vec<PluginRow>) -> Vec<String> {
        rows.into_iter().map(|p| p.plugin_name).collect()
    }

    #[test]
    fn targets_follow_load_order_for_overrides_only() {
        let fx = FixtureSession::new();
        let app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        let third = fx.handle(&app, "E1Third.esp");
        assert_eq!(names(app.copy_targets(base, false)), ["E1Patch.esp", "E1Third.esp", "E1Loc.esp"]);
        assert_eq!(names(app.copy_targets(third, false)), ["E1Loc.esp"]);
        assert_eq!(names(app.copy_targets(third, true)), ["E1Patch.esp", "E1Loc.esp"]);
    }

    #[test]
    fn copy_override_lands_in_the_target_and_marks_it_dirty() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        let loc = fx.handle(&app, "E1Loc.esp");
        app.do_copy(base, 0x801, loc, false, false);
        wait_idle(&mut app);
        assert!(app.latest_error().is_none(), "{:?}", app.latest_error());
        assert!(app.dirty_handles().contains(&loc));
        assert!(app.plugin_masters[&loc].iter().any(|m| m == "E1Base.esm"));
    }

    #[test]
    fn copy_popup_needs_a_selected_record_and_pending_copy_waits_for_the_patch() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        app.open_copy_popup();
        assert_eq!(app.p.popup_request, None);
        let base = fx.handle(&app, "E1Base.esm");
        app.selection.plugin_handle = Some(base);
        app.selection.record = Some(RecordSummary { form_id: 0x801, signature: "MISC".into(), editor_id: None });
        app.open_copy_popup();
        assert_eq!(app.p.popup_request, Some(COPY_ID));
        app.p.pending_copy = Some((base, 0x801, true, false));
        app.create_patch("B21_CopyPatch.esp");
        wait_idle(&mut app);
        wait_idle(&mut app);
        let patch = app.patch.unwrap();
        assert!(app.p.pending_copy.is_none());
        assert!(app.latest_error().is_none(), "{:?}", app.latest_error());
        assert!(app.dirty_handles().contains(&patch));
        assert!(!app.cached_groups[&patch].is_empty(), "copied record is in the new patch");
    }
}
