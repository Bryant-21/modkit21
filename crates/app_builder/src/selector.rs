use dear_app::imgui::{ChildFlags, SelectableFlags, StyleColor, Ui};
use ui_kit::widgets::scaled;

use crate::app::ModBuilderApp;
use crate::mod_info::{DEFAULT_MOD_COLOR, XSE_COLOR, mod_list_label, read_ignored_mods, set_mod_ignored};

impl ModBuilderApp {
    /// Indices of the rows matching the filter: extender plugins first, then mods, each by lowercased name.
    pub fn filtered_mods(&self) -> Vec<usize> {
        let filter = self.mod_filter_text.trim().to_lowercase();
        let mut rows: Vec<usize> =
            (0..self.mods.len()).filter(|&i| filter.is_empty() || self.mods[i].name.to_lowercase().contains(&filter)).collect();
        rows.sort_by_key(|&i| (!self.mods[i].kind.has_xse(), self.mods[i].name.to_lowercase()));
        rows
    }

    pub fn set_selected_ignored(&mut self, ignored: bool) {
        let name = self.selected_mod().to_string();
        if let Err(error) = set_mod_ignored(&self.mods_dir, &name, ignored) {
            log::warn!("Could not read mods/.ignore, leaving it unchanged: {error}");
        }
        self.mod_ignored = read_ignored_mods(&self.mods_dir);
    }

    pub fn open_delete_popup(&mut self) {
        self.delete_also_gitea = false;
        self.delete_addon_count = None;
        self.delete_addon_count_mod.clear();
        self.delete_popup_open = true;
    }

    fn select(&mut self, idx: usize) {
        if idx != self.selected {
            self.selected = idx;
            self.on_mod_changed();
        }
    }
}

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    ui.text("Mods & Plugins");
    ui.same_line();
    ui.text_disabled(format!("({})", app.mods.len()));

    let clear_width = scaled(ui, 68.0);
    let spacing = ui.clone_style().item_spacing()[0];
    ui.set_next_item_width((ui.content_region_avail()[0] - clear_width - spacing).max(scaled(ui, 140.0)));
    ui.input_text("##mod_filter", &mut app.mod_filter_text).hint("Filter mods...").build();
    ui.same_line();
    if ui.button("Clear") {
        app.mod_filter_text.clear();
    }
    ui.spacing();
    ui.separator();

    let rows = app.filtered_mods();
    let height = (ui.content_region_avail()[1] - scaled(ui, 120.0)).max(scaled(ui, 180.0));
    let mut clicked = None;
    ui.child_window("##mod_list").size([0.0, height]).child_flags(ChildFlags::BORDERS).build(ui, || {
        if app.mods.is_empty() {
            ui.text_disabled("No mods found in mods/");
            return;
        }
        if rows.is_empty() {
            ui.text_disabled("No matches");
            return;
        }
        let mut drawn_group = None;
        for &idx in &rows {
            let entry = &app.mods[idx];
            let group = entry.kind.has_xse();
            if drawn_group != Some(group) {
                ui.separator_with_text(if group { "Script Extender Plugins" } else { "Mods" });
                drawn_group = Some(group);
            }
            let ignored = app.mod_ignored.contains(&entry.name);
            let (label, color) = app.mod_display.get(&entry.name).cloned().unwrap_or_else(|| {
                ("N/A".to_string(), if entry.kind.has_xse() { XSE_COLOR } else { DEFAULT_MOD_COLOR })
            });
            let text = mod_list_label(&entry.name, &label, entry.deployed, ignored);
            let color_token = ui.push_style_color(StyleColor::Text, color);
            let pressed = ui
                .selectable_config(format!("{text}##mod_{idx}"))
                .selected(idx == app.selected)
                .flags(SelectableFlags::SPAN_ALL_COLUMNS)
                .build();
            color_token.pop();
            if pressed {
                clicked = Some(idx);
            }
            if ui.is_item_hovered() {
                let mut status = if entry.deployed { "Deployed" } else { "Not deployed" }.to_string();
                if ignored {
                    status.push_str(", ignored by search (mods/.ignore)");
                }
                let dir = app.mods_dir.join(&entry.name);
                ui.set_tooltip(format!("{}\nPlugin: {label}\nStatus: {status}", dir.display()));
            }
        }
    });
    if let Some(idx) = clicked {
        app.select(idx);
    }

    ui.spacing();
    let no_mod = app.mods.is_empty();
    {
        let _disabled = ui.begin_disabled_with_cond(no_mod || app.running);
        if ui.button("Refresh") {
            app.refresh_mods();
        }
        ui.same_line();
        if ui.button("Delete...") {
            app.open_delete_popup();
        }
    }
    if !no_mod {
        let name = app.selected_mod().to_string();
        let mut ignored = app.mod_ignored.contains(&name);
        ui.same_line();
        let changed = ui.checkbox("Ignore", &mut ignored);
        if ui.is_item_hovered() {
            ui.set_tooltip(format!(
                "List {name}/ in mods/.ignore so ripgrep, fd and Grep/Glob skip it\n\
                 when searching mods/. Searching mods/<name> directly still works."
            ));
        }
        if changed {
            app.set_selected_ignored(ignored);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{ModBuilderApp, ModEntry};
    use crate::mod_info::ModKind;
    use std::fs;

    fn entry(name: &str, kind: ModKind) -> ModEntry {
        ModEntry { name: name.into(), kind, deployed: false }
    }

    #[test]
    fn groups_plugins_before_mods_alphabetically() {
        let mut app = ModBuilderApp::blank(Default::default(), None);
        app.mods = vec![
            entry("B21_Zebra", ModKind::Mod),
            entry("B21_Alpha", ModKind::Mod),
            entry("B21_Combined", ModKind::Combined),
            entry("B21_Plugin", ModKind::Xse),
        ];
        let names = |app: &ModBuilderApp| app.filtered_mods().into_iter().map(|i| app.mods[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&app), ["B21_Combined", "B21_Plugin", "B21_Alpha", "B21_Zebra"]);
        app.mod_filter_text = "b21_a".into();
        assert_eq!(names(&app), ["B21_Alpha"]);
    }

    #[test]
    fn display_metadata_is_cached_at_refresh() {
        let tmp = tempfile::tempdir().unwrap();
        let mod_dir = tmp.path().join("mods").join("B21_Test");
        fs::create_dir_all(mod_dir.join("yaml")).unwrap();
        fs::write(mod_dir.join("yaml").join("plugin.yaml"), "plugin: B21_Test.esp\nheader:\n  flags: [LightPlugin]\n").unwrap();
        let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
        let cached = app.mod_display["B21_Test"].clone();
        // Drawing reads only the cache: deleting the source must not change what the selector shows.
        fs::remove_dir_all(mod_dir.join("yaml")).unwrap();
        assert_eq!(app.mod_display["B21_Test"], cached);
        app.refresh_mod_display(false);
        assert_ne!(app.mod_display["B21_Test"], cached);
    }
}
