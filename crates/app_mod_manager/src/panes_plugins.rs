use mod_manager::plugin_priority::{drag_begin, drag_drop};
use mod_manager::plugin_state::{self, Plugin, is_light, is_master};
use mod_manager::status::Badge;
use mod_manager::text::fold;
use std::collections::{BTreeMap, BTreeSet};
use ui_kit::dear_app::imgui::{
    FocusedFlags, Key, MouseButton, SelectableFlags, StyleColor, TableColumnFlags,
    TableFlags, TableOptions, TableRowFlags, TreeNodeFlags, Ui, sys,
};
use ui_kit::widgets::{dense, dense_cells, scaled, semantic_color};

use crate::section::disclosure_warn;
use crate::ctx::Ctx;
use crate::mod_list::{DROP_FLAGS, DropHint, drop_cue, list_checkbox};
use crate::plugin_columns::{header_text, localized, missing_masters, unreadable};
use crate::plugin_file::PluginFileUi;
use crate::plugin_keys::{Plugins, manager};
use crate::plugin_priority::PluginPriorityUi;
use crate::shortcuts_ui::pressed;
use crate::status_icons::draw_badge;
use crate::testing::record;
use crate::toolbar::{button, next_button};

#[derive(Default)]
pub struct PluginsPane {
    pub plugins: Plugins,
    pub priority: PluginPriorityUi,
    pub file: PluginFileUi,
    /// Set by the search shortcut; focuses the filter on the next frame.
    pub focus_filter: bool,
    pub focused: bool,
    /// The context (library, profile, target, rows revision) the catalog was last auto-read for.
    auto: Option<(String, String, String, u64)>,
    /// The hovered drop target's verdict this frame (`Ok(target)` or why it is refused); the
    /// drag preview shows last frame's.
    pub drop_hint: Option<Result<String, String>>,
    last_hint: Option<Result<String, String>>,
    /// The draft (order, activation, locks) last auto-saved, so a refused draft is not retried every frame.
    autosaved: Option<Draft>,
    /// Set when a mod change made the pane re-read the plugins.
    resave: bool,
    /// Name, file and fingerprint of every plugin as of the last save; a re-read that matches
    /// it needs no save.
    saved_identity: Vec<(String, String, Option<(u64, i64)>)>,
}

fn identity(catalog: &plugin_state::Catalog) -> Vec<(String, String, Option<(u64, i64)>)> {
    catalog.plugins.iter().map(|p| (p.name.clone(), p.path.clone(), p.fingerprint)).collect()
}

type Draft = (Vec<String>, BTreeSet<String>, BTreeMap<String, (String, usize)>);

const COLUMNS: [&str; 8] = ["Name", "Flags", "Priority", "Mod Index", "Form", "Hdr", "Author", "Description"];
const FLAG_SLOTS: f32 = 4.0;

fn flag_slot(ui: &Ui) -> f32 {
    ui.text_line_height()
}

/// MO2 flag marks: ESM / light / localized as letters, problems as the shared vector badges.
fn flag_cell(ui: &Ui, plugin: &Plugin, missing: &[String], unreadable: bool) {
    let letter = |ui: &Ui, text: &str, role: &str, tip: &str| {
        ui.text_colored(semantic_color(ui, role), text);
        ui.set_item_tooltip(tip);
        ui.same_line_with_spacing(0.0, scaled(ui, 3.0));
    };
    if is_master(plugin) {
        letter(ui, "M", "accent_text", "Master (ESM): loads before regular plugins.");
    }
    if is_light(plugin) {
        letter(ui, "L", "success", "Light plugin (ESL): shares the FE index space.");
    }
    if localized(plugin) {
        letter(ui, "S", "muted", "Localized: strings are stored in external string tables.");
    }
    let size = flag_slot(ui);
    let badge = |ui: &Ui, label: &str, icon: &str, role: &str, tip: String| {
        let pos = ui.cursor_screen_pos();
        ui.invisible_button(label, [size, size]);
        ui.set_item_tooltip(tip);
        record(ui, label);
        draw_badge(ui, &ui.get_window_draw_list(), &Badge::with_role("", icon, "", role), pos[0], pos[1] + (ui.frame_height() - size) * 0.5, size);
        ui.same_line_with_spacing(0.0, scaled(ui, 3.0));
    };
    if !missing.is_empty() {
        badge(ui, "##flag_missing_masters", "ICON_FA_TRIANGLE_EXCLAMATION", "error", format!("Missing masters (not enabled earlier in the load order): {}", missing.join(", ")));
    }
    if unreadable {
        badge(ui, "##flag_unreadable", "ICON_FA_EYE_SLASH", "warning", "Header could not be read; its masters are unknown.".into());
    }
    if !plugin.install_note.is_empty() {
        badge(ui, "##flag_install", "ICON_FA_TRIANGLE_EXCLAMATION", "warning", plugin.install_note.clone());
    }
    ui.new_line();
}

/// Notices of the form "<message>: <plugin>" merged per message, in first-seen order; a notice
/// without a plugin keeps its text as the message.
fn grouped_notices(issues: &[String]) -> Vec<(&str, Vec<&str>)> {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for issue in issues {
        let (message, subject) = issue.split_once(": ").map_or((issue.as_str(), None), |(m, s)| (m, Some(s)));
        match groups.iter_mut().find(|(m, _)| *m == message) {
            Some((_, subjects)) => subjects.extend(subject),
            None => groups.push((message, subject.into_iter().collect())),
        }
    }
    groups
}

impl PluginsPane {
    fn open_priority(&mut self, cx: &mut Ctx<'_>, name: &str) {
        let result = self.priority.open(cx, &self.plugins, name);
        cx.act(|_| Ok(result?));
    }

    pub fn save(&mut self, cx: &mut Ctx<'_>) {
        let Some(catalog) = self.plugins.panes.catalog.clone() else { return };
        self.saved_identity = identity(&catalog);
        let panes = &self.plugins.panes;
        let active: Vec<String> = panes.active.iter().cloned().collect();
        let locks: Vec<(String, usize)> = panes.locked.values().cloned().collect();
        cx.act(|c| Ok(c.apply_plugins(plugin_state::review(&catalog, Some(&panes.order), Some(&active), Some(&locks))?)?));
    }

    pub fn draw_priority(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.priority.draw(ui, cx, &mut self.plugins);
    }

    pub fn draw_file(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.file.draw(ui, cx);
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.file.poll();
        self.last_hint = self.drop_hint.take();
        if ui.drag_drop_payload().is_none() {
            self.plugins.drag = None;
        }
        self.focused = ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS);
        let ctl = &cx.ctl;
        let idle = !ctl.busy() && !ctl.runtime_active();
        let context = (
            ctl.library.as_ref().map(|l| l.id().to_owned()).unwrap_or_default(),
            ctl.state.profile_id.clone(),
            ctl.state.target_id.clone(),
            // Every library refresh drops the catalog; re-read it once per refresh, not once per profile.
            ctl.state.rows_revision,
        );
        if cx.shared.right_pane == "Plugins" && self.auto.as_ref() != Some(&context) && !context.1.is_empty() && idle {
            self.auto = Some(context);
            if cx.ctl.state.indexes.plugin_catalog.is_none() {
                cx.act(|c| Ok(c.inspect_plugins(true)?));
                self.resave = true;
            }
        }
        let has_profile = !cx.ctl.state.profile_id.is_empty();
        if button(ui, "Refresh plugins", false, has_profile && idle) {
            cx.act(|c| Ok(c.inspect_plugins(true)?));
            // Saves the new masters of a plugin rebuilt on disk.
            self.resave = true;
        }
        ui.same_line();
        if button(ui, "Library order", false, cx.ctl.state.indexes.plugin_catalog.is_some() && idle)
            && let Some(catalog) = &self.plugins.panes.catalog
        {
            let mut locked = (**catalog).clone();
            locked.locked = self.plugins.panes.locked.values().cloned().collect();
            if let Some(order) = cx.act(|_| Ok(plugin_state::default_order(&locked)?)) {
                self.plugins.panes.order = order;
                self.plugins.panes.plan = None;
            }
        }
        ui.set_item_tooltip("Start with library priority, then put required masters before their dependents.");
        crate::loot_panel::draw(ui, cx, &mut self.plugins);
        if self.file.can_undo(cx.ctl) {
            next_button(ui, "Undo last owned plugin file action");
            if button(ui, "Undo last owned plugin file action", false, idle) {
                cx.act(|c| Ok(self.file.undo(c)?));
            }
        }
        self.plugins.sync(cx.ctl);
        let Some(catalog) = self.plugins.panes.catalog.clone() else {
            ui.text_wrapped(if cx.busy() {
                "Reading plugins and dependencies..."
            } else {
                "Refresh plugins to see this profile's load order."
            });
            return;
        };
        // Re-checked: this frame may already have started a re-read, and the draft must match a live catalog.
        let idle = !cx.ctl.busy() && !cx.ctl.runtime_active() && cx.ctl.state.indexes.plugin_catalog.is_some();
        let by_forced = |name: &str| catalog.plugins.iter().find(|p| fold(&p.name) == fold(name)).is_some_and(|p| p.forced);
        // Always drawn (disabled with no selection) so selecting a plugin never shifts the table.
        {
            let position = self.plugins.panes.order.iter().position(|n| *n == self.plugins.selected);
            let index = position.unwrap_or(0);
            for (label, step) in [("Up", -1isize), ("Down", 1)] {
                next_button(ui, label);
                let target = index as isize + step;
                let ok = position.is_some() && target >= 0 && (target as usize) < self.plugins.panes.order.len() && idle;
                if button(ui, label, false, ok) {
                    let name = std::collections::BTreeSet::from([self.plugins.selected.clone()]);
                    let result = self.plugins.move_plugins(&name, target as usize);
                    cx.act(|_| Ok(result?));
                }
            }
            let locked = self.plugins.panes.locked.contains_key(&fold(&self.plugins.selected));
            let label = if locked { "Unlock priority" } else { "Lock priority" };
            next_button(ui, label);
            if button(ui, label, false, position.is_some() && !by_forced(&self.plugins.selected) && idle) {
                let selected = self.plugins.selected.clone();
                self.plugins.toggle_lock(&selected);
            }
        }
        if !self.plugins.panes.locked.is_empty() {
            next_button(ui, "Clear draft locks");
            if button(ui, "Clear draft locks", false, idle) {
                self.plugins.panes.locked.clear();
                self.plugins.panes.plan = None;
            }
        }
        let active: Vec<String> = self.plugins.panes.active.iter().cloned().collect();
        let indices = plugin_state::indices(&catalog, &self.plugins.panes.order, &active).unwrap_or_default();
        let dirty = self.plugins.dirty();
        // A mod change re-read the plugins: save the order against the new providers at once, so
        // the launch never asks for a load-order review.
        if self.resave && idle {
            self.resave = false;
            if !dirty && cx.ctl.state.error.is_empty() && identity(&catalog) != self.saved_identity {
                self.save(cx);
            }
        }
        if dirty && idle {
            let panes = &self.plugins.panes;
            let draft: Draft = (panes.order.clone(), panes.active.clone(), panes.locked.clone());
            if self.autosaved.as_ref() != Some(&draft) {
                self.autosaved = Some(draft);
                self.save(cx);
            }
        }
        if dirty && !cx.busy() {
            // Only a draft the dependency check refused stays unsaved.
            ui.text_colored(semantic_color(ui, "warning"), "\u{2022} Load order not saved; see the error.");
            ui.same_line();
            if button(ui, "Revert", false, true) {
                self.plugins.revert();
            }
        }
        ui.set_next_item_width(-1.0);
        if std::mem::take(&mut self.focus_filter) {
            ui.set_keyboard_focus_here();
        }
        ui.input_text("##plugin_filter", &mut self.plugins.query).hint("Search plugins...").build();
        record(ui, "##plugin_filter");
        if !catalog.issues.is_empty()
            && disclosure_warn(ui, format!("Plugin notices ({})", catalog.issues.len()), TreeNodeFlags::empty(), false)
        {
            for (message, subjects) in grouped_notices(&catalog.issues) {
                match subjects.as_slice() {
                    [] => ui.text_disabled(message),
                    [only] => ui.text_disabled(format!("{message}: {only}")),
                    many => {
                        ui.text_disabled(format!("{message} ({})", many.len()));
                        ui.set_item_tooltip(many.join("\n"));
                    }
                }
            }
        }
        let visible = self.plugins.visible();
        let height = (ui.content_region_avail()[1] - ui.text_line_height_with_spacing() * 2.0).max(scaled(ui, 100.0));
        let mut hovered_priority = String::new();
        ui.child_window("plugin_list").size([0.0, height]).build(ui, || {
            let _dense = dense(ui);
            let handled = self.handle_keys(ui, cx, &visible);
            self.table(ui, cx, &visible, &indices, height, handled, &mut hovered_priority);
            let io = ui.io();
            if !hovered_priority.is_empty()
                && ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS)
                && !io.want_text_input()
                && !cx.busy()
                && !cx.ctl.runtime_active()
                && pressed(ui, cx.keys, "plugin_edit")
            {
                self.open_priority(cx, &hovered_priority.clone());
            }
        });
        let selected = catalog.plugins.iter().find(|p| fold(&p.name) == fold(&self.plugins.selected));
        if let Some(plugin) = selected {
            let lock = if self.plugins.panes.locked.contains_key(&fold(&plugin.name)) { "  [locked]" } else { "" };
            ui.text(format!("{}{lock}", plugin.name));
            let requires = match &plugin.masters {
                None => "Not inspected".to_owned(),
                Some(m) if m.is_empty() => "No masters".to_owned(),
                Some(m) => m.join(", "),
            };
            ui.text_disabled(format!("Requires: {requires}"));
            let description = plugin.header.as_ref().and_then(|h| h["description"].as_str()).unwrap_or_default();
            ui.set_item_tooltip(format!("Provider: {}\n{description}", plugin.provider));
        } else {
            let thousands = crate::download_jobs::thousands;
            ui.text_disabled(format!(
                "{} active / {} plugins. Drag to reorder; right-click for actions.",
                thousands(self.plugins.panes.active.len() as u64),
                thousands(self.plugins.panes.order.len() as u64)
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn table(
        &mut self,
        ui: &Ui,
        cx: &mut Ctx<'_>,
        visible: &[String],
        indices: &std::collections::BTreeMap<String, String>,
        height: f32,
        handled: bool,
        hovered_priority: &mut String,
    ) {
        let _dense = dense_cells(ui);
        // Same pitch as the mod list: the Row height setting, never less than a frame plus item spacing.
        let row_height = (cx.shared.row_height as f32).max(ui.frame_height() + ui.clone_style().item_spacing()[1]);
        let flags = TableFlags::RESIZABLE
            | TableFlags::REORDERABLE
            | TableFlags::HIDEABLE
            | TableFlags::ROW_BG
            | TableFlags::SCROLL_Y
            | TableFlags::BORDERS_INNER_V;
        let Some(_table) = ui.begin_table_with_flags("plugin_table", 8, TableOptions::new().flags(flags)) else { return };
        let pad = scaled(ui, 6.0);
        let fixed = |ui: &Ui, label: &str, sample: &str| {
            ui.table_setup_column_fixed_width(label, TableColumnFlags::NONE, ui.calc_text_size(sample)[0].max(ui.calc_text_size(label)[0]) + pad);
        };
        ui.table_setup_column_stretch_weight("Name", TableColumnFlags::NONE, 6.0);
        ui.table_setup_column_fixed_width("Flags", TableColumnFlags::NONE, FLAG_SLOTS * flag_slot(ui) + pad);
        fixed(ui, "Priority", "0000");
        fixed(ui, "Mod Index", "FE:000");
        fixed(ui, "Form", "000");
        fixed(ui, "Hdr", "0.00");
        ui.table_setup_column_stretch_weight("Author", TableColumnFlags::NONE, 1.0);
        ui.table_setup_column_stretch_weight("Description", TableColumnFlags::NONE, 2.0);
        ui.table_setup_scroll_freeze(0, 1);
        ui.table_next_row_with_flags(TableRowFlags::HEADERS, row_height);
        for (column, label) in COLUMNS.iter().enumerate() {
            ui.table_set_column_index(column);
            ui.set_cursor_pos_y(ui.cursor_pos()[1] + (row_height - ui.text_line_height()) * 0.5);
            ui.table_header(label);
            record(ui, label);
            ui.set_item_tooltip("Drag to reorder columns; drag a divider to resize. Right-click to choose visible columns.");
        }
        if let Some(name) = self.plugins.panes.scroll_plugin.take()
            && let Some(index) = visible.iter().position(|v| *v == name)
        {
            ui.set_scroll_y((index as f32 * row_height - height * 0.4).max(0.0));
        }
        // Revert drops the draft catalog mid-frame; this frame still draws the catalog it started with.
        let Some(catalog) = self.plugins.panes.catalog.clone().or_else(|| self.plugins.current.clone()) else { return };
        let positions: std::collections::BTreeMap<&str, usize> =
            self.plugins.panes.order.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
        let positions: std::collections::BTreeMap<String, usize> = positions.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        let mut clipper = ui_kit::dear_app::imgui::ListClipper::new(visible.len()).items_height(row_height).begin(ui);
        while clipper.step() {
            for index in clipper.display_range() {
                let name = &visible[index];
                let Some(plugin) = catalog.plugins.iter().find(|p| fold(&p.name) == fold(name)) else { continue };
                self.row(ui, cx, name, plugin, visible, positions[name], indices, &catalog.issues, row_height, handled, hovered_priority);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        ui: &Ui,
        cx: &mut Ctx<'_>,
        name: &str,
        plugin: &Plugin,
        visible: &[String],
        position: usize,
        indices: &std::collections::BTreeMap<String, String>,
        issues: &[String],
        row_height: f32,
        handled: bool,
        hovered_priority: &mut String,
    ) {
        let key = fold(name);
        let _id = ui.push_id(key.as_str());
        let idle = !cx.busy() && !cx.ctl.runtime_active();
        ui.table_next_row_with_flags(TableRowFlags::NONE, row_height);
        if self.plugins.panes.selected_plugins.contains(name) {
            ui.table_set_row_bg0_color_u32(ui.get_color_u32(StyleColor::Header));
        }
        ui.table_set_column_index(2);
        let cursor = ui.cursor_screen_pos();
        let text_y = cursor[1] + (ui.frame_height() - ui.text_line_height()) * 0.5;
        let priority_id = format!("##plugin_priority_{key}");
        let clicked = ui.selectable_config(&priority_id).size([0.0, ui.frame_height()]).build();
        record(ui, &priority_id);
        if clicked && !handled {
            self.plugins.select(name, visible, false, false);
        }
        ui.get_window_draw_list().add_text([cursor[0], text_y], ui.get_color_u32(StyleColor::Text), position.to_string());
        if ui.is_item_hovered() {
            *hovered_priority = name.into();
            if ui.is_mouse_double_clicked(MouseButton::Left) && !plugin.forced && idle {
                self.open_priority(cx, name);
            }
        }
        ui.set_item_tooltip("Double-click to set a priority. Drag a plugin or use Up / Down to move it.");
        ui.table_set_column_index(0);
        {
            let _disabled = ui.begin_disabled_with_cond(plugin.forced || !idle);
            let mut enabled = self.plugins.panes.active.contains(&key);
            if list_checkbox(ui, "##plugin_enabled", &mut enabled) && !handled {
                if enabled {
                    self.plugins.panes.active.insert(key.clone());
                } else {
                    self.plugins.panes.active.remove(&key);
                }
                self.plugins.panes.plan = None;
            }
            record(ui, "##plugin_enabled");
        }
        ui.same_line();
        let chosen = self.plugins.panes.selected_plugins.contains(name);
        let clicked = ui
            .selectable_config("##plugin_selection")
            .selected(chosen)
            .flags(SelectableFlags::ALLOW_DOUBLE_CLICK)
            .size([0.0, ui.frame_height()])
            .build();
        record(ui, "##plugin_selection");
        if clicked && !handled {
            let io = ui.io();
            let (ctrl, shift) = (io.key_ctrl(), io.key_shift());
            self.plugins.select(name, visible, ctrl, shift);
            if ui.is_mouse_double_clicked(MouseButton::Left) && (ctrl || shift) {
                let result = self.plugins.provider_action(cx.ctl, shift);
                cx.act(|_| Ok(result?));
            }
        }
        let active = self.plugins.panes.active.contains(&key);
        // The Flags column already marks masters and light plugins; coloured names were hard to read.
        let color = ui.get_color_u32(if active || chosen { StyleColor::Text } else { StyleColor::TextDisabled });
        let shown = crate::mod_list::fit(ui, name, ui.item_rect_size()[0]);
        ui.get_window_draw_list().add_text([ui.item_rect_min()[0], text_y], color, shown.as_ref());
        let index = indices.get(&key).cloned().unwrap_or_default();
        let note = if plugin.forced { "Required game master" } else { "Drag to reorder; changes require review." };
        let path = if plugin.path.is_empty() { "Unavailable" } else { &plugin.path };
        ui.set_item_tooltip(format!(
            "{name}\n{}\n{path}\nLoad index: {index} (requires known active headers)\n{note}",
            plugin.provider
        ));
        if idle && let Some(_source) = ui.drag_drop_source_config("MODBOX_PLUGIN").begin() {
            if self.plugins.drag.is_none() {
                let gesture = drag_begin(&self.plugins.panes, &manager(cx.ctl, self.plugins.current.as_ref()), name);
                self.plugins.drag = cx.act(|_| Ok(gesture?));
            }
            if let Some(drag) = &self.plugins.drag {
                let count = drag.selected.len();
                ui.text(if count == 1 { "Moving 1 plugin".to_owned() } else { format!("Moving {count} plugins") });
                for plugin in drag.selected.iter().take(3) {
                    ui.bullet_text(plugin);
                }
                if count > 3 {
                    ui.text_disabled(format!("and {} more", count - 3));
                }
                let (role, text) = match &self.last_hint {
                    Some(Ok(target)) => ("accent_text", format!("Drop: above {target}")),
                    Some(Err(reason)) => ("error", reason.clone()),
                    None => ("muted", "Drop on a plugin to place the selection above it.".to_owned()),
                };
                ui.text_colored(semantic_color(ui, role), text);
            }
        }
        if idle
            && let Some(target) = ui.drag_drop_target()
            && let Some(payload) = target.accept_payload_empty("MODBOX_PLUGIN", DROP_FLAGS)
            && let Some(drag) = &self.plugins.drag
        {
            // The move is a pure draft computation, so the target can show its verdict before the drop.
            let result = drag_drop(&self.plugins.panes, &manager(cx.ctl, self.plugins.current.as_ref()), drag, name);
            let (window, size, cell) = (ui.window_pos(), ui.window_size(), ui.item_rect_min());
            let (min, max) = ([window[0], cell[1]], [window[0] + size[0], cell[1] + ui.frame_height()]);
            let draw = ui.get_window_draw_list();
            // Table cells clip to their column; the cue spans the whole row.
            let _clip = draw.push_clip_rect(window, [window[0] + size[0], window[1] + size[1]], false);
            let hint = match &result {
                Ok(Some(_)) => Ok(name.to_owned()),
                Ok(None) => Err("Can't drop onto the dragged selection".to_owned()),
                Err(error) => Err(error.to_string()),
            };
            match &hint {
                Ok(_) => drop_cue(ui, &draw, &DropHint::Before(name.into()), min, max, 0.0),
                Err(_) => drop_cue(ui, &draw, &DropHint::Blocked(name.into()), min, max, 0.0),
            }
            self.drop_hint = Some(hint);
            if payload.delivery {
                self.plugins.drag = None;
                if let Some(Some(request)) = cx.act(|_| Ok(result?)) {
                    let count = request.selected.len();
                    let selected = request.selected.into_iter().collect();
                    let moved = self.plugins.move_plugins(&selected, request.slot);
                    if cx.act(|_| Ok(moved?)).is_some() {
                        cx.ctl.state.status = format!("Moved {count} plugin(s) above {name}.");
                    }
                }
            }
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some("plugin_actions")) {
            if self.plugins.selected != name {
                self.plugins.select(name, visible, false, false);
            }
            let provider = idle && cx.ctl.state.rows_by_id.contains_key(&plugin.mod_id);
            let locked = self.plugins.panes.locked.contains_key(&key);
            let edit = format!("{} over priority", cx.keys.label("plugin_edit"));
            if ui.menu_item_enabled_selected_with_shortcut("Edit draft priority", edit, false, !plugin.forced && !locked && idle) {
                self.open_priority(cx, name);
            }
            if ui.menu_item_enabled_selected_with_shortcut("Open provider folder", cx.keys.label("plugin_folder"), false, provider) {
                let result = self.plugins.provider_action(cx.ctl, false);
                cx.act(|_| Ok(result?));
            }
            if ui.menu_item_enabled_selected_with_shortcut("Visit provider on Nexus", "Shift+double-click", false, provider) {
                let result = self.plugins.provider_action(cx.ctl, true);
                cx.act(|_| Ok(result?));
            }
            let available = cx.ctl.library.as_ref().is_some_and(|library| {
                mod_manager::plugin_files::unavailable(library, &self.plugins.panes.catalog.clone().unwrap_or_default(), Some(plugin))
                    .is_ok_and(|reason| reason.is_empty())
            });
            if ui.menu_item_enabled_selected_no_shortcut("Owned plugin file actions...", false, idle && available) {
                let result = self.file.open(cx, name);
                cx.act(|_| Ok(result?));
            }
            let lock = if locked { "Unlock priority" } else { "Lock priority" };
            if ui.menu_item_enabled_selected_no_shortcut(lock, false, !plugin.forced && idle) {
                self.plugins.toggle_lock(name);
            }
        }
        ui.table_set_column_index(1);
        ui.align_text_to_frame_padding();
        let missing = missing_masters(plugin, &self.plugins.panes.order, &self.plugins.panes.active);
        flag_cell(ui, plugin, &missing, unreadable(plugin, issues));
        ui.table_set_column_index(3);
        ui.align_text_to_frame_padding();
        ui.text(&index);
        let dim = |ui: &Ui, text: &str, tip: &str| {
            let shown = crate::mod_list::fit(ui, text, ui.content_region_avail()[0]);
            ui.align_text_to_frame_padding();
            if active || chosen {
                ui.text(shown.as_ref());
            } else {
                ui.text_disabled(shown.as_ref());
            }
            if !tip.is_empty() && shown != text {
                ui.set_item_tooltip(tip);
            }
        };
        ui.table_set_column_index(4);
        dim(ui, &header_text(plugin, "form_version"), "");
        ui.table_set_column_index(5);
        dim(ui, &header_text(plugin, "version"), "");
        ui.table_set_column_index(6);
        let author = header_text(plugin, "author");
        dim(ui, &author, &author);
        ui.table_set_column_index(7);
        let description = header_text(plugin, "description");
        let single_line = description.split_whitespace().collect::<Vec<_>>().join(" ");
        dim(ui, &single_line, &description);
    }

    /// Plugin keys while the list has focus (`plugin_keys.handle`); true when a key was used.
    fn handle_keys(&mut self, ui: &Ui, cx: &mut Ctx<'_>, visible: &[String]) -> bool {
        let io = ui.io();
        if !ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS)
            || io.want_text_input()
            || cx.busy()
            || cx.ctl.runtime_active()
        {
            return false;
        }
        let keys = cx.keys;
        if ["plugin_select_all", "plugin_folder", "plugin_up", "plugin_down"].iter().any(|c| pressed(ui, keys, c)) {
            if pressed(ui, keys, "plugin_select_all") {
                self.plugins.select_all(visible);
                return true;
            }
            if pressed(ui, keys, "plugin_folder") {
                let result = self.plugins.provider_action(cx.ctl, false);
                cx.act(|_| Ok(result?));
                return true;
            }
            if self.plugins.panes.order.contains(&self.plugins.selected) {
                let result = self.plugins.move_selected(pressed(ui, keys, "plugin_down"));
                cx.act(|_| Ok(result?));
                return true;
            }
            return false;
        }
        if pressed(ui, keys, "plugin_toggle") {
            self.plugins.toggle();
            return true;
        }
        if io.key_ctrl() || io.key_alt() || io.key_super() {
            return false;
        }
        let (down, up) = (ui.is_key_pressed_with_repeat(Key::DownArrow, false), ui.is_key_pressed_with_repeat(Key::UpArrow, false));
        if down || up {
            self.plugins.step(visible, down, io.key_shift());
            return true;
        }
        if !io.key_shift()
            && let Some(letter) = ('a'..='z').find(|c| {
                // SAFETY: inside a frame.
                unsafe { sys::igIsKeyPressed_Bool((sys::ImGuiKey_A + (*c as i32 - 'a' as i32)) as sys::ImGuiKey, false) }
            })
        {
            self.plugins.letter(visible, letter);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};
    use crate::plugin_keys::tests::catalog;
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::{Condition, Key as ImKey};

    #[test]
    fn table_selects_toggles_and_keyboard_moves_the_draft() {
        let mut f = fixtures::seeded();
        f.controller.state.indexes.plugin_catalog = Some(catalog());
        let mut p = Parts::new(&mut f.controller);
        let mut pane = PluginsPane::default();
        let mut h = Headless::new([1024.0, 720.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager").position([0.0, 0.0], Condition::Always).size([1000.0, 700.0], Condition::Always).build(|| {
                        pane.draw(ui, &mut p.cx(&mut f.controller))
                    });
                }
            };
        }
        h.warm(draw!());
        assert_eq!(h.all("##plugin_selection").len(), 5);
        let rows: Vec<_> = h.all("##plugin_selection").into_iter().cloned().collect();
        h.click(&rows[4], draw!());
        assert_eq!(pane.plugins.selected, "Omega.esp");
        h.chord(&[ImKey::ModCtrl], ImKey::UpArrow, draw!());
        assert_eq!(pane.plugins.panes.order[3], "Omega.esp", "{}", f.controller.state.error);
        assert!(pane.autosaved.as_ref().is_some_and(|(order, _, _)| order[3] == "Omega.esp"), "the move was saved without a button");
        fixtures::settle(&mut f.controller);
        h.frame(draw!());
        h.key(ImKey::Space, draw!());
        assert!(!pane.plugins.panes.active.contains("omega.esp"));
        h.frame(draw!());
        fixtures::settle(&mut f.controller);
        h.key(ImKey::H, draw!());
        assert_eq!(pane.plugins.selected, "Hidden.esp");
        h.click(&h.find("Lock priority"), draw!());
        assert!(pane.plugins.panes.locked.contains_key("hidden.esp"));
        let text = h.find("##plugin_filter");
        h.text(&text, "be", draw!());
        assert_eq!(h.all("##plugin_selection").len(), 1);
    }

    #[test]
    fn dragging_a_plugin_shows_its_target_and_reports_the_move() {
        let mut f = fixtures::seeded();
        f.controller.state.indexes.plugin_catalog = Some(catalog());
        let mut p = Parts::new(&mut f.controller);
        let mut pane = PluginsPane::default();
        let mut h = Headless::new([1024.0, 720.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager").position([0.0, 0.0], Condition::Always).size([1000.0, 700.0], Condition::Always).build(|| {
                        pane.draw(ui, &mut p.cx(&mut f.controller))
                    });
                }
            };
        }
        h.warm(draw!());
        let rows: Vec<_> = h.all("##plugin_selection").into_iter().cloned().collect();
        let (source, target) = (rows[4].center(), rows[2].center());
        h.mouse(source, Some(true), draw!());
        h.mouse(target, Some(true), draw!());
        h.mouse(target, Some(true), draw!());
        assert_eq!(pane.drop_hint, Some(Ok(pane.plugins.panes.order[2].clone())));
        h.mouse(target, Some(false), draw!());
        assert_eq!(pane.plugins.panes.order[2], "Omega.esp", "{}", f.controller.state.error);
        assert!(f.controller.state.status.starts_with("Moved 1 plugin(s) above"), "{}", f.controller.state.status);
    }

    #[test]
    fn notices_merge_per_message() {
        let issues: Vec<String> =
            ["CC entry is unavailable: a.esl", "CC entry is unavailable: b.esl", "Plugin provider unavailable"].map(String::from).into();
        assert_eq!(
            grouped_notices(&issues),
            vec![("CC entry is unavailable", vec!["a.esl", "b.esl"]), ("Plugin provider unavailable", vec![])]
        );
    }
}
