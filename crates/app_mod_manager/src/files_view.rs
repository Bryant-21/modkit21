use std::collections::BTreeSet;
use std::sync::Arc;

use mod_manager::conflicts::{FileEntry, FileIndex, Provider, reveal};
use mod_manager::controller::Controller;
use mod_manager::file_actions::parent_folder;
use mod_manager::text::fold;
use ui_kit::dear_app::imgui::{
    ChildFlags, ListClipper, StyleColor, TableColumnFlags, TableFlags, TableOptions, TableSizingPolicy, TreeNodeFlags, Ui,
};
use ui_kit::widgets::{heading, scaled, set_clipboard, status_indicator};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nav::Dialog;
use crate::testing::record;
use crate::toolbar::button;

const MODES: [(&str, &str); 7] = [
    ("all", "All files"),
    ("conflicts", "Conflicts"),
    ("winning", "Winning"),
    ("losing", "Losing"),
    ("uncontested", "Uncontested"),
    ("inactive", "Inactive only"),
    ("hidden", "Hidden"),
];

/// `(index address, query, mode, provider mod)` the cached matches were filtered for.
type FilterKey = (u64, String, String, String);
/// `(rows address, row count, folded query)` the provider choices were listed for.
type ProviderKey = (u64, usize, String);

pub struct FilesView {
    pub include_disabled: bool,
    pub query: String,
    pub mode: String,
    /// Only files this mod provides; empty for all.
    pub file_mod: String,
    pub provider_query: String,
    pub selected: String,
    matches: Option<(FilterKey, Vec<String>, BTreeSet<String>)>,
    providers: Option<(ProviderKey, Vec<(String, String)>)>,
}

impl Default for FilesView {
    fn default() -> Self {
        Self {
            include_disabled: true,
            query: String::new(),
            mode: "all".into(),
            file_mod: String::new(),
            provider_query: String::new(),
            selected: String::new(),
            matches: None,
            providers: None,
        }
    }
}

/// Runs `f` on the shared loose index. The combined index holds a second reference, so when
/// it does, the index is reached through the combined owner for the call.
fn with_file_index<R>(ctl: &mut Controller, f: impl FnOnce(&mut FileIndex) -> R) -> Option<R> {
    let indexes = &mut ctl.state.indexes;
    if let Some(index) = indexes.file_index.as_mut().and_then(Arc::get_mut) {
        return Some(f(index));
    }
    let shared = indexes.file_index.as_ref()?;
    let combined = indexes.combined_index.as_mut()?;
    if !Arc::ptr_eq(&combined.loose, shared) {
        return None;
    }
    indexes.file_index = None;
    let result = Arc::get_mut(combined).and_then(|c| Arc::get_mut(&mut c.loose)).map(f);
    indexes.file_index = Some(combined.loose.clone());
    result
}

fn row_ui_width(ui: &Ui, label: &str) -> f32 {
    ui.calc_text_size(label)[0] + scaled(ui, 36.0)
}

impl FilesView {
    pub fn inspect_mod(&mut self, cx: &mut Ctx<'_>, mod_id: &str) {
        self.file_mod = mod_id.into();
        cx.nav.dialog = Dialog::Files;
        let include = self.include_disabled;
        cx.act(|c| Ok(c.inspect_files(include)?));
    }

    fn refresh_matches(&mut self, ctl: &mut Controller) {
        let Some(index) = &ctl.state.indexes.file_index else { return };
        let key = (index.serial, fold(&self.query), self.mode.clone(), self.file_mod.clone());
        if self.matches.as_ref().is_some_and(|(k, ..)| *k == key) {
            return;
        }
        let (query, mode, file_mod) = (self.query.clone(), self.mode.clone(), self.file_mod.clone());
        match index.matching(&query, &mode, &file_mod) {
            Ok(entries) => {
                let paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
                let visible = paths.iter().cloned().collect();
                self.matches = Some((key, paths, visible));
            }
            Err(error) => ctl.state.error = error.to_string(),
        }
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "File providers and conflicts", 22.0);
        ui.text_disabled("Loose-file providers; inspect container members separately in Archives.");
        ui.set_item_tooltip("Game Data, enabled mods and owned runtime overwrite are inventoried on request. Higher priority wins; stable mod identity breaks ties. Disabled and .mohidden files never win.");
        {
            let _disabled = ui.begin_disabled_with_cond(cx.ctl.busy());
            if ui.checkbox("Include disabled sources", &mut self.include_disabled) {
                cx.ctl.state.indexes.file_index = None;
            }
            record(ui, "Include disabled sources");
            ui.same_line();
            if button(ui, "Refresh file inspection", true, !cx.ctl.state.profile_id.is_empty()) {
                let include = self.include_disabled;
                cx.act(|c| Ok(c.inspect_files(include)?));
            }
        }
        if cx.ctl.state.indexes.file_index.is_none() {
            ui.text_wrapped("Refresh inspection to scan available source folders in the background. Organization changes invalidate this view; source files can change externally, so refresh before relying on it.");
            return;
        }
        ui.set_next_item_width(-1.0);
        ui.input_text("##search_files", &mut self.query).hint("Search paths or provider names...").build();
        record(ui, "##search_files");
        let mut position = MODES.iter().position(|(key, _)| *key == self.mode).unwrap_or(0);
        let labels = MODES.map(|(_, label)| label);
        ui.set_next_item_width(scaled(ui, 160.0));
        if ui.combo_simple_string("File view", &mut position, &labels) {
            self.mode = MODES[position].0.into();
        }
        record(ui, "File view");
        if !self.file_mod.is_empty() && !cx.ctl.state.rows_by_id.contains_key(&self.file_mod) {
            self.file_mod.clear();
        }
        if ui.content_region_avail()[0] >= scaled(ui, 360.0) {
            ui.same_line();
        }
        self.provider_combo(ui, cx);
        self.refresh_matches(cx.ctl);
        let Some(index) = cx.ctl.state.indexes.file_index.clone() else { return };
        let Some((_, paths, visible)) = &self.matches else { return };
        ui.text_disabled(format!(
            "{} matches | {} indexed paths | {} unindexed sources",
            thousands(paths.len() as u64),
            thousands(index.files.len() as u64),
            thousands(index.issues.len() as u64)
        ));
        if !index.issues.is_empty() {
            status_indicator(
                ui,
                "Incomplete file inventory: review the unindexed sources before relying on conflict results.",
                "warning",
            );
            if disclosure(ui, "Unindexed source details", TreeNodeFlags::empty()) {
                for issue in index.issues.iter().take(100) {
                    ui.text_wrapped(issue);
                }
            }
        }
        let height = scaled(ui, 180.0).max(ui.content_region_avail()[1] - scaled(ui, 8.0));
        let options = TableOptions::new().flags(TableFlags::RESIZABLE).sizing_policy(TableSizingPolicy::StretchProp);
        let Some(_table) = ui.begin_table_with_flags("file_inspection_split", 2, options) else {
            return;
        };
        ui.table_setup_column_stretch_weight("Paths", TableColumnFlags::NONE, 0.45);
        ui.table_setup_column_stretch_weight("Providers", TableColumnFlags::NONE, 0.55);
        ui.table_next_row();
        ui.table_set_column_index(0);
        let mut chosen = None;
        ui.child_window("file_index_rows").size([0.0, height]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let mut clipper = ListClipper::new(paths.len()).begin(ui);
            while clipper.step() {
                for path in &paths[clipper.display_range()] {
                    let Some(entry) = index.entry(path) else { continue };
                    let id = fold(path);
                    let _id = ui.push_id(&id);
                    let cursor = ui.cursor_screen_pos();
                    if ui.selectable_config("##select_file").selected(*path == self.selected).build() {
                        chosen = Some(path.clone());
                    }
                    record(ui, &format!("##select_file {path}"));
                    let winner = entry.winner().map_or(" | No active provider".into(), |w| format!(" | {}", w.name));
                    let label = format!("{path}{winner}");
                    ui.get_window_draw_list().add_text(cursor, ui.get_color_u32(StyleColor::Text), &label);
                    ui.set_item_tooltip(&label);
                }
            }
        });
        if let Some(path) = chosen {
            self.selected = path;
        }
        ui.table_set_column_index(1);
        let entry = visible.contains(&self.selected).then(|| index.entry(&self.selected)).flatten();
        ui.child_window("file_provider_panel").size([0.0, height]).child_flags(ChildFlags::BORDERS).build(ui, || match entry {
            Some(entry) => self.providers_panel(ui, cx, entry),
            None => ui.text_wrapped("Select a path to inspect its providers and source locations."),
        });
    }

    fn provider_combo(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let width = scaled(ui, 200.0).min(scaled(ui, 100.0).max(ui.content_region_avail()[0] - scaled(ui, 130.0)));
        ui.set_next_item_width(width);
        let state = &cx.ctl.state;
        let preview = state.rows_by_id.get(&self.file_mod).map_or("All providers".into(), |&i| state.rows[i].name.clone());
        let Some(_combo) = ui.begin_combo("Provider mod", &preview) else {
            record(ui, "Provider mod");
            return;
        };
        ui.input_text("##provider_search", &mut self.provider_query).hint("Search provider mods...").build();
        record(ui, "##provider_search");
        if ui.selectable_config("All providers###provider_all").selected(self.file_mod.is_empty()).build() {
            self.file_mod.clear();
        }
        record(ui, "All providers###provider_all");
        let key = (state.rows_revision, state.rows.len(), fold(&self.provider_query));
        if self.providers.as_ref().is_none_or(|(k, _)| *k != key) {
            let rows = state
                .rows
                .iter()
                .filter(|r| matches!(r.kind.as_str(), "owned" | "external") && fold(&r.name).contains(&key.2))
                .map(|r| (r.id.clone(), r.name.clone()))
                .collect();
            self.providers = Some((key, rows));
        }
        let rows = &self.providers.as_ref().expect("filled above").1;
        let mut chosen = None;
        ui.child_window("provider_choices").size([scaled(ui, 320.0), scaled(ui, 200.0)]).build(ui, || {
            let mut clipper = ListClipper::new(rows.len()).begin(ui);
            while clipper.step() {
                for (id, name) in &rows[clipper.display_range()] {
                    let _id = ui.push_id(id);
                    let cursor = ui.cursor_screen_pos();
                    if ui.selectable_config("##choose_provider").selected(*id == self.file_mod).build() {
                        chosen = Some(id.clone());
                        ui.close_current_popup();
                    }
                    record(ui, &format!("##choose_provider {name}"));
                    ui.get_window_draw_list().add_text(cursor, ui.get_color_u32(StyleColor::Text), name);
                }
            }
        });
        if let Some(id) = chosen {
            self.file_mod = id;
        }
    }

    fn providers_panel(&mut self, ui: &Ui, cx: &mut Ctx<'_>, entry: &FileEntry) {
        ui.text_wrapped(&entry.path);
        ui.text_disabled("Highest to lowest priority");
        let _disabled = ui.begin_disabled_with_cond(cx.ctl.busy());
        let winner = entry.winner().cloned();
        ui.child_window("file_provider_details").build(ui, || {
            let width = ui.content_region_avail()[0];
            let (mut used, mut lines) = (0.0, 1);
            for label in ["Select mod", "Copy path", "Reveal"] {
                let button = row_ui_width(ui, label);
                if used > 0.0 && used + button > width {
                    (lines, used) = (lines + 1, 0.0);
                }
                used += button + scaled(ui, 8.0);
            }
            let height = 2.0 * ui.text_line_height_with_spacing() + (3 + lines) as f32 * ui.frame_height_with_spacing();
            let spacing = ui.clone_style().item_spacing()[1];
            let count = entry.providers.len();
            let mut clipper = ListClipper::new(count).items_height(height).begin(ui);
            while clipper.step() {
                for position in clipper.display_range() {
                    let top = ui.cursor_pos()[1];
                    let provider = &entry.providers[count - position - 1];
                    self.provider(ui, cx, provider, winner.as_ref() == Some(provider));
                    ui.set_cursor_pos([ui.cursor_pos()[0], top + height - spacing]);
                    ui.dummy([0.0, 0.0]);
                }
            }
        });
    }

    fn provider(&mut self, ui: &Ui, cx: &mut Ctx<'_>, provider: &Provider, winner: bool) {
        let _mod = ui.push_id(&provider.mod_id);
        let path_id = fold(&provider.path);
        let _path = ui.push_id(&path_id);
        let state = if provider.hidden {
            "Hidden"
        } else if !provider.enabled {
            "Disabled"
        } else if winner {
            "Winner"
        } else {
            "Losing"
        };
        ui.text(format!("{state}: {}", provider.name));
        ui.set_item_tooltip(&provider.name);
        ui.text_disabled(format!("Priority {} | {} bytes", provider.priority, thousands(provider.size)));
        let mut path = provider.path.clone();
        ui.set_next_item_width(-1.0);
        ui.input_text("##provider_path", &mut path).read_only(true).build();
        let (width, mut used) = (ui.content_region_avail()[0], 0.0);
        let known = cx.ctl.state.rows_by_id.contains_key(&provider.mod_id);
        for (label, enabled) in [
            ("Select mod###provider_select", known),
            ("Copy path###provider_copy", true),
            ("Reveal###provider_reveal", true),
        ] {
            let button_width = row_ui_width(ui, label.split("##").next().unwrap_or(label));
            if used > 0.0 && used + button_width <= width {
                ui.same_line();
            } else {
                used = 0.0;
            }
            if button(ui, label, false, enabled) {
                match label.as_bytes()[0] {
                    b'S' => {
                        cx.ctl.state.selected_id = provider.mod_id.clone();
                        cx.nav.dialog = Dialog::None;
                    }
                    b'C' => set_clipboard(&provider.path),
                    _ => {
                        cx.act(|_| Ok(reveal(provider)?));
                    }
                }
            }
            used += button_width + scaled(ui, 8.0);
        }
        let owned = cx.ctl.state.rows_by_id.get(&provider.mod_id).is_some_and(|&i| cx.ctl.state.rows[i].kind == "owned");
        let Some(library) = cx.ctl.library.as_ref().filter(|_| owned) else { return };
        let folder = match parent_folder(library, provider) {
            Ok(folder) => folder,
            Err(error) => {
                ui.text_wrapped(error.to_string());
                return;
            }
        };
        let idle = !cx.ctl.busy() && !cx.ctl.runtime_active();
        let hidden_parent = folder.split('/').any(|part| fold(part).ends_with(".mohidden"));
        let label = if provider.hidden { "Unhide owned file###provider_hidden" } else { "Hide owned file###provider_hidden" };
        if button(ui, label, false, !hidden_parent && idle) {
            let provider = provider.clone();
            cx.act(|c| Ok(c.toggle_owned_hidden(provider, false)?));
        }
        ui.set_item_tooltip("Copies this owned mod through a recoverable replacement and retains its full previous folder. Refresh Files afterward.");
        if !folder.is_empty() {
            let label = if fold(&folder).ends_with(".mohidden") {
                "Unhide parent folder###provider_parent_hidden"
            } else {
                "Hide parent folder###provider_parent_hidden"
            };
            if button(ui, label, false, idle) {
                let provider = provider.clone();
                cx.act(|c| Ok(c.toggle_owned_hidden(provider, true)?));
            }
            ui.set_item_tooltip(format!("Changes {folder} through full backed-up replacement, including nested and empty directories. Existing destination folders block the change."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn combined_index_sharing_still_filters() {
        let mut f = fixtures::seeded();
        f.controller.inspect_files(true).unwrap();
        fixtures::settle(&mut f.controller);
        let loose = f.controller.state.indexes.file_index.clone().expect("loose index");
        let combined = mod_manager::combined_data::Index::empty(loose.clone());
        f.controller.state.indexes.combined_index = Some(Arc::new(combined));
        drop(loose);
        let mut view = FilesView::default();
        view.refresh_matches(&mut f.controller);
        assert!(view.matches.as_ref().is_some_and(|(_, paths, _)| !paths.is_empty()), "{}", f.controller.state.error);
        let indexes = &f.controller.state.indexes;
        let shared = indexes.file_index.as_ref().expect("restored");
        assert!(Arc::ptr_eq(shared, &indexes.combined_index.as_ref().unwrap().loose));
        let held = shared.clone();
        view.query = "x".into();
        view.refresh_matches(&mut f.controller);
        assert!(f.controller.state.error.is_empty(), "{}", f.controller.state.error);
        assert!(view.matches.as_ref().is_some_and(|(key, ..)| key.1 == "x"), "filtered while shared");
        assert!(Arc::ptr_eq(&held, f.controller.state.indexes.file_index.as_ref().unwrap()));
    }

    #[test]
    fn automatic_conflict_scan_leaves_the_files_view_filterable() {
        let mut f = fixtures::seeded();
        f.controller.refresh_conflicts(0.0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while f.controller.state.indexes.file_index.is_none() && std::time::Instant::now() < deadline {
            f.controller.poll().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(f.controller.conflict_index().is_some(), "scan finished: {}", f.controller.state.error);
        assert!(Arc::strong_count(f.controller.state.indexes.file_index.as_ref().unwrap()) > 1, "the scan shares the loose index");
        let mut view = FilesView::default();
        view.refresh_matches(&mut f.controller);
        assert!(view.matches.as_ref().is_some_and(|(_, paths, _)| !paths.is_empty()), "{}", f.controller.state.error);
        assert!(f.controller.state.error.is_empty());
    }
}
