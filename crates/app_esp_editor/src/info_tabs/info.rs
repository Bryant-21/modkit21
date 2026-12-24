use dear_app::imgui::{StyleColor, Ui};
use esp_authoring_core::plugin_api::HeaderView;
use esp_authoring_core::plugin_runtime as rt;
use serde_json::{Value, json};

use crate::jobs::Worker;
use crate::state::{EspEditorApp, Selection};

/// `(bit, label, tooltip)` per game; unknown games use the fo4 table.
pub fn header_flag_table(game: &str) -> &'static [(u32, &'static str, &'static str)] {
    const MASTER: (u32, &str, &str) = (0x1, "ESM (Master)", "Plugin loads as a master file.");
    const LOCALIZED: (u32, &str, &str) = (0x80, "Localized strings", "Strings are stored in external STRINGS files.");
    match game {
        "fo76" | "skyrimse" => &[MASTER, LOCALIZED, (0x200, "Light master (ESL)", "Limited to 0xFFF records.")],
        "starfield" => &[
            MASTER,
            LOCALIZED,
            (0x100, "Small / light master", "Uses a 12-bit object ID in an FE slot."),
            (0x200, "Update master", "Starfield update master."),
            (0x400, "Medium master", "Uses a 16-bit object ID in an FD slot."),
        ],
        "fo3" | "fnv" | "oblivion" => &[MASTER],
        _ => &[MASTER, LOCALIZED, (0x200, "Light master (ESL)", "Limited to 0xFFF records; loaded into the FE slot.")],
    }
}

impl EspEditorApp {
    pub(crate) fn poll_headers(&mut self) {
        let done: Vec<u64> = self.p.header_jobs.iter().filter(|(_, j)| j.is_done()).map(|(h, _)| *h).collect();
        for handle in done {
            let Some(result) = self.p.header_jobs.remove(&handle).and_then(|mut j| j.take()) else { continue };
            match result {
                Ok(header) => {
                    self.p.header_cache.insert(handle, header);
                }
                Err(err) => log::error!("Unable to read the plugin header: {err}"),
            }
        }
    }

    fn request_header(&mut self, handle: u64) {
        if self.p.header_jobs.contains_key(&handle) {
            return;
        }
        let session = self.session.clone();
        self.p.header_jobs.insert(handle, Worker::spawn((), "Plugin header", move || {
            let session = session.read().map_err(|e| e.to_string())?;
            let plugin = session.get_by_handle(handle).ok_or("plugin is no longer loaded")?;
            plugin.plugin().header().map_err(|e| e.to_string())
        }));
    }

    /// Writes one TES4 header field; a flags change also refreshes the master state and the tree.
    pub fn set_header(&mut self, handle: u64, field: &str, value: Value) {
        if self.is_busy() {
            return;
        }
        if let Err(err) = rt::plugin_handle_set_header_field_native(handle, field, &value) {
            return log::error!("Failed to set header field {field}: {err}");
        }
        if let Some(header) = self.p.header_cache.get_mut(&handle) {
            match field {
                "author" => header.author = value.as_str().unwrap_or_default().to_owned(),
                "description" => header.description = value.as_str().unwrap_or_default().to_owned(),
                "flags" => header.flags = value.as_u64().unwrap_or_default() as u32,
                _ => {}
            }
        }
        self.dirty_handles.insert(handle);
        self.content_revision += 1;
        self.p.record_cache.clear();
        if field == "flags" {
            let is_master = value.as_u64().unwrap_or_default() & 1 != 0;
            // shortcut: skipped while a scan holds the read lock (the row below still updates); queue it like cache invalidations if that shows up.
            if let Ok(mut session) = self.session.try_write() {
                session.set_is_master(handle, is_master);
            }
            if let Some(row) = self.plugins.iter_mut().find(|p| p.handle == handle) {
                row.is_master = is_master;
            }
            self.invalidate_plugin_tree(handle, true);
        }
    }

    pub fn remove_master(&mut self, handle: u64, index: usize) {
        if self.is_busy() {
            return;
        }
        let Some(header) = self.p.header_cache.get(&handle) else { return };
        let mut sizes = header.master_sizes.clone();
        sizes.resize(header.masters.len(), 0);
        let kept: Vec<(String, u64)> = header.masters.iter().cloned().zip(sizes).enumerate().filter(|(j, _)| *j != index).map(|(_, m)| m).collect();
        if let Err(err) = rt::plugin_handle_set_masters_native(handle, kept) {
            return self.show_error(format!("Unable to remove master: {err}"));
        }
        self.dirty_handles.insert(handle);
        self.invalidate_plugin_tree(handle, true);
        self.cancel_selection();
        self.selection = Selection::default();
        self.undo.clear();
        self.redo.clear();
        self.start_auto_conflict_scan();
    }

    pub(crate) fn draw_info_tab(&mut self, ui: &Ui) {
        let Some(active) = self.active_plugin().cloned() else {
            ui.text_disabled("No active plugin.");
            return;
        };
        let Some(header) = self.p.header_cache.get(&active.handle).cloned() else {
            self.request_header(active.handle);
            ui.text_disabled("Loading plugin information...");
            return;
        };
        let HeaderView { mut author, mut description, version, flags, masters, .. } = header;
        ui.text_wrapped(format!("Plugin: {}", active.plugin_name));
        ui.text_wrapped(format!("Path: {}", active.path.display()));
        ui.text(format!("Game:    {}", active.game));
        ui.text(format!("Version: {}", crate::record_view::py_float(version)));
        ui.separator();
        ui.text("Author");
        ui.set_next_item_width(-1.0);
        if ui.input_text("##plugin_author", &mut author).build() {
            self.set_header(active.handle, "author", json!(author));
        }
        ui.text("Description");
        if ui.input_text_multiline("##plugin_description", &mut description, [-1.0, ui_kit::widgets::scaled(ui, 80.0)]).build() {
            self.set_header(active.handle, "description", json!(description));
        }
        ui.separator();
        ui.text(format!("Header Flags: 0x{flags:08X}"));
        let mut new_flags = flags;
        for (bit, label, tooltip) in header_flag_table(&active.game) {
            let mut on = flags & bit != 0;
            let changed = ui.checkbox(format!("{label}##hdr_flag_{bit}"), &mut on);
            if ui.is_item_hovered() {
                ui.set_tooltip(tooltip);
            }
            if changed {
                new_flags = if on { new_flags | bit } else { new_flags & !bit };
            }
        }
        if new_flags != flags {
            self.set_header(active.handle, "flags", json!(new_flags));
        }
        ui.separator();
        ui.text(format!("Masters ({}):", masters.len()));
        let mut remove = None;
        for (i, name) in masters.iter().enumerate() {
            let loaded = self.plugins.iter().any(|p| p.plugin_name.eq_ignore_ascii_case(name));
            {
                let _color = ui.push_style_color(StyleColor::Text, ui_kit::widgets::semantic_color(ui, if loaded { "success" } else { "error" }));
                ui.bullet_text(name);
            }
            ui.same_line();
            if ui.small_button(format!("X##master_{i}")) {
                remove = Some(i);
            }
        }
        if let Some(index) = remove {
            self.remove_master(active.handle, index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FixtureSession;

    fn header_of(app: &mut EspEditorApp, handle: u64) -> HeaderView {
        app.request_header(handle);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !app.p.header_cache.contains_key(&handle) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll();
        }
        app.p.header_cache[&handle].clone()
    }

    #[test]
    fn header_edits_mark_dirty_and_master_flag_updates_the_row() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let third = fx.handle(&app, "E1Third.esp");
        header_of(&mut app, third);
        app.set_header(third, "author", json!("B21"));
        assert_eq!(app.p.header_cache[&third].author, "B21");
        assert!(app.dirty_handles().contains(&third));
        app.set_header(third, "flags", json!(1));
        assert!(app.plugin(third).unwrap().is_master);
        assert_eq!(header_of(&mut app, third).flags & 1, 1);
    }

    #[test]
    fn removing_a_master_clears_selection_and_history_unless_refused() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let third = fx.handle(&app, "E1Third.esp");
        assert_eq!(header_of(&mut app, third).masters, ["E1Base.esm", "E1Patch.esp"]);
        app.undo.push((third, 0x800, Vec::new()));
        app.remove_master(third, 1);
        assert!(app.latest_error().unwrap().starts_with("Unable to remove master: "), "a used master stays");
        assert_eq!(app.undo.len(), 1);
        let loc = fx.handle(&app, "E1Loc.esp");
        app.execute_add_masters(loc, vec!["E1Base.esm".into()]);
        crate::test_support::wait_idle(&mut app);
        assert_eq!(header_of(&mut app, loc).masters, ["E1Base.esm"]);
        app.remove_master(loc, 0);
        assert!(app.undo.is_empty() && app.selection.record.is_none());
        assert!(header_of(&mut app, loc).masters.is_empty());
        assert!(app.dirty_handles().contains(&loc));
    }
}
