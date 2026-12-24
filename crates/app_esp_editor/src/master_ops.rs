//! Master, cleanup and FormID operations. `run_apply_script` is not ported (always disabled).

use std::collections::BTreeSet;
use std::sync::Arc;

use dear_app::imgui::{Ui, WindowFlags};
use esp_authoring_core::editor::header_flags::{self, FLAG_LIGHT, FLAG_MASTER, FLAG_MEDIUM};
use esp_authoring_core::editor::{EditorSession, cleanup, formid_ops, masters_ops, reachable, reference_info};
use esp_authoring_core::error::EspResult;

use crate::state::EspEditorApp;

pub const CHANGE_FID_ID: &str = "Change FormID##change_fid_modal";
pub const RENUMBER_ID: &str = "Renumber FormIDs from##renumber_modal";
pub const INJECT_ID: &str = "Inject into master##inject_modal";
pub const ADD_MASTERS_ID: &str = "Add Masters##add_masters_modal";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderFlag {
    Light,
    Medium,
    Master,
}

impl HeaderFlag {
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Medium => "Medium",
            Self::Master => "Master",
        }
    }

    pub fn bit(self) -> u32 {
        match self {
            Self::Light => FLAG_LIGHT,
            Self::Medium => FLAG_MEDIUM,
            Self::Master => FLAG_MASTER,
        }
    }
}

/// Hex with an optional `0x`. Text without `0x` is read as hex, since the prompt
/// says hex and is prefilled with hex digits.
pub fn parse_hex(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    u32::from_str_radix(digits, 16).ok()
}

impl EspEditorApp {
    /// Runs `op` under the session write lock behind the busy overlay; errors read "`<name>` failed: ...".
    pub(crate) fn run_session_op<T: Send + 'static>(
        &mut self,
        message: impl Into<String>,
        name: impl Into<String>,
        op: impl FnOnce(&mut EditorSession) -> EspResult<T> + Send + 'static,
        on_ok: impl FnOnce(&mut EspEditorApp, T) + 'static,
    ) -> bool {
        let (session, name) = (self.session.clone(), name.into());
        self.start_background(
            message,
            move || op(&mut *session.write().map_err(|e| e.to_string())?).map_err(|e| e.to_string()),
            move |app, result| match result {
                Err(err) => app.show_error(format!("{name} failed: {err}")),
                Ok(value) => on_ok(app, value),
            },
        )
    }

    pub(crate) fn plugin_changed(&mut self, handle: u64) {
        self.dirty_handles.insert(handle);
        self.invalidate_plugin_tree(handle, true);
    }

    pub(crate) fn request_popup(&mut self, id: &'static str) {
        self.p.popup_request = Some(id);
    }

    /// Opens `id` if it was requested; popups open here so they share the ID stack of their modal.
    pub(crate) fn open_requested_popup(&mut self, ui: &Ui, id: &'static str) {
        if self.p.popup_request == Some(id) {
            self.p.popup_request = None;
            ui.open_popup(id);
        }
    }

    pub fn run_sort_masters(&mut self, handle: u64) {
        self.run_session_op("Sort Masters...", "Sort Masters", move |s| masters_ops::sort_masters(s, handle).map(|()| Vec::new()), move |app, dropped| app.after_master_op(handle, "Sort Masters", &dropped));
    }

    pub fn run_clean_masters(&mut self, handle: u64) {
        self.run_session_op("Clean Masters...", "Clean Masters", move |s| masters_ops::clean_masters(s, handle), move |app, dropped| app.after_master_op(handle, "Clean Masters", &dropped));
    }

    fn after_master_op(&mut self, handle: u64, name: &str, dropped: &[String]) {
        self.plugin_changed(handle);
        if dropped.is_empty() {
            log::info!("{name} done");
        } else {
            log::info!("{name}: dropped {} master(s): {}", dropped.len(), dropped.join(", "));
        }
    }

    pub fn run_remove_itm(&mut self, handle: u64) {
        self.run_cleanup_op(handle, "Remove ITM", cleanup::remove_itm_records);
    }

    pub fn run_undelete_and_disable(&mut self, handle: u64) {
        self.run_cleanup_op(handle, "Undelete & Disable", cleanup::undelete_and_disable_refs);
    }

    fn run_cleanup_op(&mut self, handle: u64, name: &'static str, op: fn(&mut EditorSession, Option<&[u64]>) -> EspResult<Vec<u32>>) {
        self.run_session_op(format!("{name}..."), name, move |s| op(s, Some(&[handle])), move |app, touched| {
            if !touched.is_empty() {
                app.plugin_changed(handle);
            }
            log::info!("{name}: touched {} record(s)", touched.len());
        });
    }

    pub fn open_change_form_id_popup(&mut self, handle: u64, form_id: u32) {
        self.p.change_fid_source = Some((handle, form_id));
        self.p.change_fid_text = format!("{form_id:08X}");
        self.request_popup(CHANGE_FID_ID);
    }

    pub fn execute_change_form_id(&mut self, old: u32, text: &str) {
        let Some(new) = parse_hex(text) else {
            return self.show_error(format!("Invalid FormID: {text:?}"));
        };
        self.run_session_op(
            "Change FormID...",
            "Change FormID",
            move |s| {
                let count = formid_ops::change_form_id(s, old, new)?;
                Ok((count, s.resolve_form_id(new, None)?.map(|(h, _)| h)))
            },
            move |app, (count, owner)| {
                if let Some(handle) = owner {
                    app.plugin_changed(handle);
                }
                log::info!("Change FormID 0x{old:08X} -> 0x{new:08X}: {count} record(s)");
            },
        );
    }

    pub fn run_compact_for_esl(&mut self, handle: u64) {
        self.run_session_op("Compact FormIDs for ESL...", "Compact FormIDs for ESL", move |s| formid_ops::compact_for_esl(s, handle), move |app, count| {
            app.plugin_changed(handle);
            log::info!("Compact FormIDs for ESL: rewrote {count} record(s)");
        });
    }

    pub fn open_renumber_popup(&mut self, handle: u64) {
        self.p.renumber_target = Some(handle);
        self.p.renumber_text = "00000800".into();
        self.request_popup(RENUMBER_ID);
    }

    pub fn execute_renumber(&mut self, handle: u64, text: &str) {
        let Some(base) = parse_hex(text) else {
            return self.show_error(format!("Invalid base object_id: {text:?}"));
        };
        self.run_session_op(format!("Renumber FormIDs from {base:08X}..."), "Renumber FormIDs", move |s| formid_ops::renumber_form_ids_from(s, handle, base), move |app, count| {
            app.plugin_changed(handle);
            log::info!("Renumber FormIDs from 0x{base:X}: rewrote {count} record(s)");
        });
    }

    pub fn open_inject_popup(&mut self, handle: u64) {
        self.p.inject_source = Some(handle);
        self.p.inject_target = None;
        self.request_popup(INJECT_ID);
    }

    pub fn execute_inject(&mut self, source: u64, target: u64) {
        self.run_session_op("Inject into master...", "Inject into master", move |s| formid_ops::inject_into_master(s, source, target), move |app, count| {
            app.plugin_changed(source);
            app.plugin_changed(target);
            log::info!("Inject into master: rewrote {count} record(s)");
        });
    }

    /// Reachable FormIDs from the engine entry points, plus the active plugin's orphans.
    pub fn run_build_reachable(&mut self) {
        if self.is_busy() || self.plugins.is_empty() {
            return;
        }
        let target = self.active;
        self.run_session_op(
            "Building reachable info...",
            "Build Reachable Info",
            move |s| Ok((reachable::build_reachable_set(s, None), target.map_or_else(Vec::new, |t| reachable::find_orphan_records(s, Some(t))))),
            |app, (set, orphans)| {
                log::info!("Build Reachable Info: {} reachable, {} orphan(s) in active plugin", set.len(), orphans.len());
                app.p.reachable_set = Some(Arc::new(set));
                app.p.orphan_form_ids = orphans.into_iter().collect();
            },
        );
    }

    pub fn run_build_ref_info(&mut self) {
        if self.is_busy() || self.plugins.is_empty() {
            return;
        }
        self.run_session_op("Building reference info...", "Build Reference Info", |s| Ok(reference_info::build_reference_index(s, None)), |_, count| {
            log::info!("Build Reference Info: {count} record(s) indexed");
        });
    }

    /// Flag state from the warm-up cache (refreshed after every change).
    pub fn header_flag(&self, handle: u64, flag: HeaderFlag) -> bool {
        self.plugin_flags.get(&handle).is_some_and(|f| f & flag.bit() != 0)
    }

    pub fn toggle_flag(&mut self, handle: u64, flag: HeaderFlag, on: bool) {
        if self.is_busy() {
            return;
        }
        let result = {
            let session = self.session.read().unwrap_or_else(|e| e.into_inner());
            match session.get_by_handle(handle) {
                None => Err(format!("plugin handle {handle} is not loaded")),
                Some(p) => match flag {
                    HeaderFlag::Light => header_flags::set_light(p.plugin(), on),
                    HeaderFlag::Medium => header_flags::set_medium(p.plugin(), on),
                    HeaderFlag::Master => header_flags::set_master(p.plugin(), on),
                }
                .map_err(|e| e.to_string()),
            }
        };
        if let Err(err) = result {
            return self.show_error(format!("Toggle {} failed: {err}", flag.label()));
        }
        self.plugin_changed(handle);
        log::info!("{} flag set to {on}", flag.label());
    }

    pub fn open_add_masters_popup(&mut self, handle: u64) {
        self.p.add_masters_target = Some(handle);
        self.p.add_masters_selected.clear();
        self.request_popup(ADD_MASTERS_ID);
    }

    /// Plugins that load before `handle` and are not already its masters.
    pub fn add_master_candidates(&self, handle: u64) -> Vec<String> {
        let Some(target) = self.plugin(handle) else { return Vec::new() };
        let existing: BTreeSet<String> = self.plugin_masters.get(&handle).into_iter().flatten().map(|m| m.to_lowercase()).collect();
        self.plugins
            .iter()
            .filter(|p| p.handle != handle && p.load_order_index < target.load_order_index && !existing.contains(&p.plugin_name.to_lowercase()))
            .map(|p| p.plugin_name.clone())
            .collect()
    }

    pub fn execute_add_masters(&mut self, handle: u64, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        self.run_session_op("Adding masters...", "Add Masters", move |s| masters_ops::add_masters(s, handle, &names.iter().map(String::as_str).collect::<Vec<_>>()), move |app, added| {
            if !added.is_empty() {
                app.plugin_changed(handle);
                log::info!("Add Masters: added {} ({})", added.len(), added.join(", "));
            }
        });
    }

    pub(crate) fn draw_master_popups(&mut self, ui: &Ui) {
        self.draw_change_form_id_popup(ui);
        self.draw_renumber_popup(ui);
        self.draw_inject_popup(ui);
        self.draw_add_masters_popup(ui);
    }

    fn draw_change_form_id_popup(&mut self, ui: &Ui) {
        self.open_requested_popup(ui, CHANGE_FID_ID);
        let Some(_popup) = ui.begin_modal_popup_config(CHANGE_FID_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let Some((_, old)) = self.p.change_fid_source else {
            ui.text_disabled("No source record.");
            if ui.button("Close") {
                ui.close_current_popup();
            }
            return;
        };
        ui.text(format!("Old file FormID: {old:08X}"));
        ui.text("New FormID (hex):");
        ui.input_text("##change_fid_new", &mut self.p.change_fid_text).build();
        ui.separator();
        if ui.button_with_size("Change", [ui_kit::widgets::scaled(ui, 120.0), 0.0]) {
            let text = self.p.change_fid_text.clone();
            self.execute_change_form_id(old, &text);
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [ui_kit::widgets::scaled(ui, 80.0), 0.0]) {
            ui.close_current_popup();
        }
    }

    fn draw_renumber_popup(&mut self, ui: &Ui) {
        self.open_requested_popup(ui, RENUMBER_ID);
        let Some(_popup) = ui.begin_modal_popup_config(RENUMBER_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let Some(target) = self.p.renumber_target.and_then(|h| self.plugin(h)).cloned() else {
            ui.text_disabled("No target plugin.");
            if ui.button("Close") {
                ui.close_current_popup();
            }
            return;
        };
        ui.text(format!("Renumber records of {}", target.plugin_name));
        ui.text("Base object_id (hex):");
        ui.input_text("##renumber_base", &mut self.p.renumber_text).build();
        ui.separator();
        if ui.button_with_size("Renumber", [ui_kit::widgets::scaled(ui, 120.0), 0.0]) {
            let text = self.p.renumber_text.clone();
            self.execute_renumber(target.handle, &text);
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [ui_kit::widgets::scaled(ui, 80.0), 0.0]) {
            ui.close_current_popup();
        }
    }

    fn draw_inject_popup(&mut self, ui: &Ui) {
        self.open_requested_popup(ui, INJECT_ID);
        let Some(_popup) = ui.begin_modal_popup_config(INJECT_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let Some(source) = self.p.inject_source.and_then(|h| self.plugin(h)).cloned() else {
            ui.text_disabled("No source plugin.");
            if ui.button("Close") {
                ui.close_current_popup();
            }
            return;
        };
        ui.text(format!("Inject records from {} into:", source.plugin_name));
        ui.separator();
        // The target must load before the source.
        for plugin in self.plugins.iter().filter(|p| p.load_order_index < source.load_order_index) {
            if ui.radio_button(format!("{}##inj_{}", plugin.plugin_name, plugin.handle), self.p.inject_target == Some(plugin.handle)) {
                self.p.inject_target = Some(plugin.handle);
            }
        }
        ui.separator();
        let target = self.p.inject_target;
        {
            let _disabled = ui.begin_disabled_with_cond(target.is_none());
            if ui.button_with_size("Inject", [ui_kit::widgets::scaled(ui, 120.0), 0.0])
                && let Some(target) = target
            {
                self.execute_inject(source.handle, target);
                ui.close_current_popup();
            }
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [ui_kit::widgets::scaled(ui, 80.0), 0.0]) {
            ui.close_current_popup();
        }
    }

    fn draw_add_masters_popup(&mut self, ui: &Ui) {
        self.open_requested_popup(ui, ADD_MASTERS_ID);
        let Some(_popup) = ui.begin_modal_popup_config(ADD_MASTERS_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let Some(target) = self.p.add_masters_target.and_then(|h| self.plugin(h)).cloned() else {
            ui.text_disabled("No target plugin.");
            if ui.button("Close") {
                ui.close_current_popup();
            }
            return;
        };
        ui.text(format!("Add masters to: {}", target.plugin_name));
        ui.separator();
        let candidates = self.add_master_candidates(target.handle);
        for name in &candidates {
            let mut checked = self.p.add_masters_selected.contains(name);
            if ui.checkbox(format!("{name}##amaster_{name}"), &mut checked) {
                if checked {
                    self.p.add_masters_selected.insert(name.clone());
                } else {
                    self.p.add_masters_selected.remove(name);
                }
            }
        }
        if candidates.is_empty() {
            ui.text_disabled("(no eligible plugins — all loaded plugins are already masters or load after this one)");
        }
        ui.separator();
        if ui.button_with_size("Add", [ui_kit::widgets::scaled(ui, 100.0), 0.0]) {
            let names = self.p.add_masters_selected.iter().cloned().collect();
            self.execute_add_masters(target.handle, names);
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [ui_kit::widgets::scaled(ui, 80.0), 0.0]) {
            ui.close_current_popup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FixtureSession, wait_idle};

    #[test]
    fn hex_parsing_accepts_optional_prefix() {
        assert_eq!(parse_hex("00000800"), Some(0x800));
        assert_eq!(parse_hex(" 0x0000080A "), Some(0x80A));
        assert_eq!(parse_hex("zz"), None);
    }

    #[test]
    fn invalid_input_reports_without_a_job() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        app.execute_change_form_id(0x800, "nope");
        assert_eq!(app.latest_error(), Some("Invalid FormID: \"nope\""));
        app.execute_renumber(1, "g");
        assert_eq!(app.latest_error(), Some("Invalid base object_id: \"g\""));
        assert!(!app.is_busy());
    }

    #[test]
    fn add_masters_offers_only_earlier_non_masters_and_adds() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let third = fx.handle(&app, "E1Third.esp");
        assert!(app.add_master_candidates(third).is_empty(), "every earlier plugin is already a master");
        let loc = fx.handle(&app, "E1Loc.esp");
        let candidates = app.add_master_candidates(loc);
        assert_eq!(candidates, ["E1Base.esm", "E1Patch.esp", "E1Third.esp"]);
        app.execute_add_masters(loc, vec!["E1Base.esm".into()]);
        wait_idle(&mut app);
        assert_eq!(app.plugin_masters[&loc], ["E1Base.esm"]);
        assert!(app.dirty_handles().contains(&loc));
    }

    #[test]
    fn change_form_id_and_renumber_run_as_busy_jobs() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let third = fx.handle(&app, "E1Third.esp");
        app.execute_renumber(third, "0x900");
        assert!(app.is_busy());
        wait_idle(&mut app);
        assert!(app.latest_error().is_none(), "{:?}", app.latest_error());
        assert!(app.dirty_handles().contains(&third));
        app.run_build_ref_info();
        wait_idle(&mut app);
        app.run_build_reachable();
        wait_idle(&mut app);
        assert!(app.p.reachable_set.is_some());
    }
}
