//! The table-free mod tree. Logic lives in `tree_state`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CStr;

use mod_manager::columns::{self, Column};
use mod_manager::controller::{Controller, Organize};
use mod_manager::library::ModRow;
use mod_manager::nexus_state::State as NexusState;
use mod_manager::status::{self, Accounts, Badge, States, Updates};
use mod_manager::{folder_actions, nexus_links};
use ui_kit::dear_app::imgui::{
    Condition, DragDropTargetFlags, FocusedFlags, Key, MouseButton, MouseCursor, PopupContextFlags, StyleColor, Ui, WindowFlags, sys,
};
use ui_kit::widgets::{dense, heading, scaled, semantic_color};

use crate::status_icons::meaningful;

use crate::columns_ui::current as current_columns;
use crate::ctx::Ctx;
use crate::nav::{Dialog, NavRequest};
use crate::prefs::{columns_input, columns_value};
use crate::shortcuts_ui::pressed;
use crate::status_icons::draw_badge;
use crate::testing::record;
use crate::toolbar::menu_item;
use crate::tree_state::{Row, TreeState, drag_allowed};

const REQUIRED: [&str; 3] = ["enabled", "priority", "name"];
/// Targets see the payload while hovered so they can draw their own cue, and act on delivery.
pub const DROP_FLAGS: DragDropTargetFlags =
    DragDropTargetFlags::BEFORE_DELIVERY.union(DragDropTargetFlags::NO_DRAW_DEFAULT_RECT);

/// Space between a column's edge and its text, in the header and in every row.
const CELL_PAD: f32 = 6.0;

/// What a tree gesture asks another panel to do; the library page routes these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRequest {
    /// Create an empty mod below this row (or at the end).
    NewMod(Option<String>),
    RenameGroup(String),
    /// F2 on the selected (or hovered) mod field: `(mod id, field)`.
    EditField(String, String),
    RenameTitle,
    RemoveOwned,
    RemoveReferences(Vec<String>),
    RelinkSource,
    RefreshSourceMetadata,
    InspectFiles(String),
    ConfigureColumns,
}

/// Where a dragged selection would land; drawn as the drop cue and named in the drag preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropHint {
    Before(String),
    After(String),
    Into(String),
    /// Over one of the dragged mods: dropping changes nothing.
    Blocked(String),
}

#[derive(Default)]
pub struct ModList {
    pub tree: TreeState,
    pub requests: Vec<TreeRequest>,
    /// `(mod id, field)` under the mouse; F2 edits it.
    pub hovered_field: Option<(String, String)>,
    pub hovered_group: String,
    /// Screen rects of every visible field, `[x1, y1, x2, y2]`.
    pub field_rects: BTreeMap<(String, String), [f32; 4]>,
    pub header_rects: BTreeMap<&'static str, [f32; 4]>,
    pub column_drag: Option<&'static str>,
    /// Where the mod drag under the mouse would land this frame (none while not over a target).
    pub drop_hint: Option<DropHint>,
    last_hint: Option<DropHint>,
    /// Height kept free below the tree (status footer).
    pub footer: f32,
    column_widths: BTreeMap<&'static str, f64>,
    states: States,
    states_key: Option<(u64, usize)>,
    overlap_key: Option<(u64, String)>,
    /// Files in the overwrite folder, and how many load instead of a mod's own plugin or archive.
    overwrite_files: Option<(u64, usize)>,
    overwrite_key: Option<(String, String, bool, u64)>,
    overwrite_count: Option<std::sync::mpsc::Receiver<(u64, usize)>>,
    /// Mods the selected mod overwrites / is overwritten by, recomputed when the selection or index changes.
    overwrites: BTreeSet<String>,
    overwritten_by: BTreeSet<String>,
}

pub fn reveal_mod_folder(cx: &mut Ctx<'_>) {
    let (profile, id) = (cx.ctl.state.profile_id.clone(), cx.ctl.state.selected_id.clone());
    cx.act(|c| {
        let library = c.library.as_ref().ok_or_else(|| anyhow::anyhow!("Open a library first."))?;
        Ok(folder_actions::reveal_mod(library, &profile, &id)?)
    });
}

/// Opens the selected mod's (or the profile game's) Nexus page in the browser.
pub fn visit_nexus(cx: &mut Ctx<'_>, of_mod: bool) {
    let (profile, id) = (cx.ctl.state.profile_id.clone(), cx.ctl.state.selected_id.clone());
    cx.act(|c| {
        let library = c.library.as_ref().ok_or_else(|| anyhow::anyhow!("Open a library first."))?;
        Ok(library.db(|db| {
            if of_mod {
                nexus_links::open_mod(db.conn(), &profile, &id, &nexus_links::shell_open)
            } else {
                nexus_links::open_game(db.conn(), &profile, &nexus_links::shell_open)
            }
        })?)
    });
}

fn mod_row(ctl: &Controller, id: &str) -> Option<ModRow> {
    ctl.state.rows_by_id.get(id).map(|&i| ctl.state.rows[i].clone())
}

fn nav_window_name() -> String {
    // SAFETY: inside a frame; reads the current context's nav window name.
    unsafe {
        let context = sys::igGetCurrentContext();
        let window = (*context).NavWindow;
        if window.is_null() { String::new() } else { CStr::from_ptr((*window).Name).to_string_lossy().into_owned() }
    }
}

impl ModList {
    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if cx.ctl.library.is_none() {
            heading(ui, "Your mod library", 20.0);
            ui.text_wrapped("Create a standalone game instance to install and manage mods. MO2 import is available in the Mods menu.");
            return;
        }
        if let Err(error) = self.tree.refresh(cx) {
            cx.ctl.state.error = error.to_string();
            return;
        }
        self.refresh_states(cx.ctl);
        self.refresh_overlaps(cx.ctl);
        self.refresh_overwrite_count(ui, cx.ctl);
        self.draw_tree(ui, cx);
        self.handle_keys(ui, cx);
    }

    fn refresh_states(&mut self, ctl: &Controller) {
        let index = &ctl.state.indexes.file_index;
        let key = (index.as_ref().map_or(0, |i| i.serial), ctl.state.rows.len());
        if self.states_key != Some(key) {
            self.states = status::file_states(ctl.conflict_index());
            self.states_key = Some(key);
        }
    }

    /// Counts the owned overwrite folder's files on a worker, again when the profile or a launch
    /// session changes and every few seconds; the full review stays in the dialog.
    fn refresh_overwrite_count(&mut self, ui: &Ui, ctl: &Controller) {
        if let Some(count) = self.overwrite_count.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.overwrite_files = Some(count);
            self.overwrite_count = None;
        }
        let key = (ctl.state.profile_id.clone(), ctl.state.target_id.clone(), ctl.runtime_active(), (ui.time() / 5.0) as u64);
        if self.overwrite_count.is_some() || self.overwrite_key.as_ref() == Some(&key) {
            return;
        }
        if self.overwrite_key.as_ref().is_some_and(|k| (&k.0, &k.1) != (&key.0, &key.1)) {
            self.overwrite_files = None;
        }
        self.overwrite_key = Some(key);
        let Ok(root) = ctl.overwrite_root() else { return };
        let rows = ctl.state.rows.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.overwrite_count = Some(receiver);
        std::thread::spawn(move || {
            let replaced = mod_manager::overwrite::replaced(&root, &rows).map_or(0, |v| v.len());
            let (mut files, mut pending) = (0u64, vec![root]);
            while let Some(dir) = pending.pop() {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    match entry.file_type() {
                        Ok(t) if t.is_dir() => pending.push(entry.path()),
                        Ok(_) => files += 1,
                        Err(_) => {}
                    }
                }
            }
            let _ = sender.send((files, replaced));
        });
    }

    fn refresh_overlaps(&mut self, ctl: &Controller) {
        let index = ctl.state.indexes.file_index.as_ref();
        let key = (index.map_or(0, |i| i.serial), ctl.state.selected_id.clone());
        if self.overlap_key.as_ref() != Some(&key) {
            (self.overwrites, self.overwritten_by) = index.map(|i| i.overlaps(&key.1)).unwrap_or_default();
            self.overlap_key = Some(key);
        }
    }

    fn draw_tree(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let font = (cx.shared.list_font_size > 0).then(|| ui.push_font_with_size(None, cx.shared.list_font_size as f32));
        let _dense = dense(ui);
        let available = ui.content_region_avail();
        let scrollbar = ui.clone_style().scrollbar_size();
        let input = columns_input(&cx.shared.columns);
        let layout = columns::layout(f64::from((available[0] - scrollbar) / scaled(ui, 1.0)), &cx.shared.metadata_fields, &input);
        let total = layout.iter().map(|c| c.width as f32).sum::<f32>() * scaled(ui, 1.0);
        // SAFETY: inside a frame; applies to the next child window.
        unsafe { sys::igSetNextWindowContentSize(sys::ImVec2 { x: total + scrollbar, y: 0.0 }) };
        let height = (available[1] - self.footer).max(scaled(ui, 100.0));
        ui.child_window("mod_columns").size([0.0, height]).flags(WindowFlags::HORIZONTAL_SCROLLBAR).build(ui, || {
            self.draw_columns(ui, cx, &layout);
        });
        drop(font);
    }

    fn draw_header(&mut self, ui: &Ui, cx: &mut Ctx<'_>, layout: &[Column], start: [f32; 2]) {
        let draw = ui.get_window_draw_list();
        let height = ui.frame_height();
        let right = layout.iter().map(|c| c.offset + c.width).fold(0.0, f64::max) as f32;
        draw.add_rect(start, [start[0] + scaled(ui, right), start[1] + height], ui.get_color_u32(StyleColor::TableHeaderBg)).filled(true).build();
        self.header_rects.clear();
        self.column_widths = layout.iter().map(|c| (c.key, c.width)).collect();
        for column in layout {
            let (key, size) = (column.key, scaled(ui, column.width as f32));
            let offset = start[0] + scaled(ui, column.offset as f32);
            ui.set_cursor_screen_pos([offset, start[1]]);
            let label = if key == "status" && ui.calc_text_size(column.label)[0] + scaled(ui, 8.0) > size { "±" } else { column.label };
            let id = format!("{label}###sort_{key}");
            let sorted = cx.shared.sort_by == key;
            let clicked = ui.selectable_config(format!("###sort_{key}")).size([size - scaled(ui, 5.0), height]).build();
            record(ui, &id);
            draw.add_text([offset + scaled(ui, CELL_PAD), start[1] + (height - ui.text_line_height()) * 0.5], ui.get_color_u32(StyleColor::Text), label);
            if offset > start[0] {
                draw.add_line([offset, start[1]], [offset, start[1] + height], ui.get_color_u32(StyleColor::Border)).build();
            }
            if clicked && self.column_drag.is_none() {
                cx.shared.descending = sorted && !cx.shared.descending;
                cx.shared.sort_by = key.into();
                self.tree.drag = None;
            }
            let what = if key == "status" {
                "Combined measured conflict/update/account status.
Selecting a mod tints other rows: green = it overwrites them, red = they overwrite it"
            } else {
                column.label
            };
            ui.set_item_tooltip(format!("{what}: click to toggle visual sorting. Groups stay together; load priority is unchanged. Drag order requires ascending Priority."));
            if sorted {
                let (x, y, r) = (offset + size - scaled(ui, 7.0), start[1] + height * 0.5, scaled(ui, 3.0));
                let d = if cx.shared.descending { 1.0 } else { -1.0 };
                let color = ui.get_color_u32_from_rgba(semantic_color(ui, "accent_text"));
                draw.add_triangle([x, y + r * d], [x - r, y - r * d], [x + r, y - r * d], color).filled(true).build();
            }
            let rect = [offset, start[1], offset + size, start[1] + height];
            self.header_rects.insert(key, rect);
            let _id = ui.push_id(&format!("column_{key}"));
            self.header_gestures(ui, cx, key, rect);
        }
        ui.set_cursor_screen_pos([start[0], start[1] + height + scaled(ui, 1.0)]);
    }

    fn header_gestures(&mut self, ui: &Ui, cx: &mut Ctx<'_>, key: &'static str, rect: [f32; 4]) {
        if let Some(_source) = ui.drag_drop_source_config("MODBOX_COLUMN").begin() {
            self.column_drag = Some(key);
            ui.text(format!("Move {}", columns::LABELS[columns::ORDER.iter().position(|k| *k == key).unwrap_or(0)]));
        }
        if let Some(target) = ui.drag_drop_target()
            && let Some(payload) = target.accept_payload_empty("MODBOX_COLUMN", DROP_FLAGS)
        {
            let color = ui.get_color_u32_from_rgba(semantic_color(ui, "accent"));
            ui.get_window_draw_list().add_rect([rect[0], rect[1]], [rect[2], rect[3]], color).thickness(scaled(ui, 2.0)).build();
            if payload.delivery
                && let Some(dragged) = self.column_drag.take()
                && let Ok(config) = columns::moved(&current_columns(cx).input(), dragged, key)
            {
                cx.shared.columns = columns_value(&config);
            }
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some("column_actions")) {
            if menu_item(ui, "Configure columns...", "", true) {
                self.requests.push(TreeRequest::ConfigureColumns);
            }
            if menu_item(ui, "Reset column order and widths", "", true) {
                cx.shared.columns = columns_value(&columns::normalize(&columns::Input::default()));
            }
        }
        let grip = scaled(ui, 5.0);
        ui.set_cursor_screen_pos([rect[2] - grip, rect[1]]);
        let id = format!("##resize_column_{key}");
        ui.invisible_button(&id, [grip, rect[3] - rect[1]]);
        record(ui, &id);
        if ui.is_item_hovered() || ui.is_item_active() {
            ui.set_mouse_cursor(Some(MouseCursor::ResizeEW));
            ui.set_item_tooltip(format!("Drag to resize {}", columns::LABELS[columns::ORDER.iter().position(|k| *k == key).unwrap_or(0)]));
        }
        let delta = ui.io().mouse_delta()[0];
        if ui.is_item_active() && delta != 0.0 {
            let width = self.column_widths.get(key).copied().unwrap_or_default() + f64::from(delta / scaled(ui, 1.0));
            if let Ok(config) = columns::resized(&current_columns(cx).input(), key, Some(width)) {
                cx.shared.columns = columns_value(&config);
            }
        }
    }

    fn draw_columns(&mut self, ui: &Ui, cx: &mut Ctx<'_>, layout: &[Column]) {
        self.hovered_field = None;
        self.hovered_group.clear();
        self.field_rects.clear();
        self.last_hint = self.drop_hint.take();
        if ui.drag_drop_payload().is_none() {
            self.tree.drag = None;
            self.column_drag = None;
        }
        let scale = scaled(ui, 1.0);
        let spacing_y = ui.clone_style().item_spacing()[1];
        // The Row height setting is the row pitch, so rows sit as densely as MO2 at small settings.
        let row_height = (cx.shared.row_height as f32).max(ui.frame_height() + spacing_y);
        let pixels: Vec<Column> = layout
            .iter()
            .map(|c| Column { offset: c.offset * f64::from(scale), width: c.width * f64::from(scale), ..c.clone() })
            .collect();
        let header = ui.cursor_screen_pos();
        self.draw_header(ui, cx, layout, header);
        let height = ui.content_region_avail()[1].max(scaled(ui, 100.0));
        ui.child_window("mod_hierarchy").size([0.0, height]).flags(WindowFlags::ALWAYS_VERTICAL_SCROLLBAR).build(ui, || {
            self.draw_rows(ui, cx, &pixels, row_height, spacing_y);
        });
    }

    fn draw_rows(&mut self, ui: &Ui, cx: &mut Ctx<'_>, pixels: &[Column], row_height: f32, spacing_y: f32) {
        let geometry = |key: &str| pixels.iter().find(|c| c.key == key).cloned().expect("required column");
        let (enabled_col, priority_col, name_col) = (geometry("enabled"), geometry("priority"), geometry("name"));
        let fields: Vec<Column> = pixels.iter().filter(|c| !REQUIRED.contains(&c.key)).cloned().collect();
        // Only the name tree node may use the available width: annotations have explicit geometry.
        // SAFETY: inside the child window begun above; restored before it ends.
        let window = unsafe { sys::igGetCurrentWindow() };
        let work_right = unsafe { (*window).WorkRect.Max.x };
        let origin = ui.cursor_screen_pos();
        unsafe {
            (*window).WorkRect.Max.x = work_right.min(origin[0] + (name_col.offset + name_col.width) as f32);
        }
        let draw = ui.get_window_draw_list();
        let icon_size = ui.text_line_height();
        let label_spacing = ui.tree_node_to_label_spacing();
        let text_color = ui.get_color_u32(StyleColor::Text);
        let annotation_color = ui.get_color_u32(StyleColor::TextDisabled);
        let hover_fields = ui.is_window_hovered();
        let view = ui.content_region_avail()[1];
        let selected_id = cx.ctl.state.selected_id.clone();
        if let Some(scroll) = self.tree.take_scroll(&selected_id, row_height, view) {
            ui.set_scroll_y(scroll);
        }
        let profile_id = cx.ctl.state.profile_id.clone();
        let _profile = ui.push_id(profile_id.as_str());
        let count = self.tree.rows.len();
        let width = pixels.iter().map(|c| (c.offset + c.width) as f32).fold(0.0, f32::max);
        let base = ui.cursor_pos();
        let visible = crate::tree_state::clip(count, row_height, ui.scroll_y(), view + row_height);
        let badges: Vec<Option<[Badge; 3]>> = {
            let ctl = &*cx.ctl;
            let (updates, accounts) = nexus_maps(ctl);
            let scan = &ctl.state.indexes.conflict_scan_state;
            self.tree.rows[visible.clone()]
                .iter()
                .map(|node| {
                    let row = &ctl.state.rows[*ctl.state.rows_by_id.get(node.mod_id()?)?];
                    let (a, b, c) = status::badges(row, ctl.conflict_index(), &self.states, &updates, Some(&accounts), scan);
                    Some([a, b, c])
                })
                .collect()
        };
        for (i, badges) in visible.zip(badges) {
            ui.set_cursor_pos([base[0], base[1] + i as f32 * row_height]);
            let node = self.tree.rows[i].clone();
            let row = node.id.as_deref().and_then(|id| mod_row(cx.ctl, id));
            self.draw_row(ui, cx, &node, row.as_ref(), RowGeometry {
                enabled: enabled_col.offset as f32,
                priority: priority_col.offset as f32,
                name: (name_col.offset as f32, name_col.width as f32),
                width,
                stripe: i % 2 == 1,
                row_height,
                spacing_y,
                icon_size,
                label_spacing,
                text_color,
                annotation_color,
                hover_fields,
            }, &fields, &draw, badges.as_ref());
        }
        ui.set_cursor_pos([base[0], base[1] + count as f32 * row_height]);
        let overwrite_top = ui.cursor_screen_pos();
        let geometry = RowGeometry {
            enabled: 0.0, priority: 0.0, name: (name_col.offset as f32, name_col.width as f32), width, stripe: false,
            row_height, spacing_y, icon_size, label_spacing, text_color, annotation_color, hover_fields,
        };
        self.draw_overwrite_row(ui, cx, overwrite_top, &geometry, &draw);
        ui.set_cursor_pos([base[0], base[1] + (count + 1) as f32 * row_height]);
        ui.dummy([0.0, 0.0]);
        if self.tree.pending_select.is_some() && ui.is_mouse_released(MouseButton::Left) {
            let dragging = ui.drag_drop_payload().is_some();
            self.tree.release(cx, dragging);
        }
        drop(_profile);
        if let Some(_popup) =
            ui.begin_popup_context_window_with_flags(Some("library_empty_actions"), PopupContextFlags::NO_OPEN_OVER_ITEMS)
        {
            let allowed = !cx.ctl.busy() && !cx.ctl.runtime_active();
            if menu_item(ui, "Create empty mod...", "", allowed) {
                self.requests.push(TreeRequest::NewMod(None));
            }
            if menu_item(ui, "Install package...", "", allowed) {
                cx.nav.request = Some(NavRequest::Dialog(Dialog::Install));
            }
            if menu_item(ui, "Create group...", "", allowed) {
                cx.nav.request = Some(NavRequest::Dialog(Dialog::NewGroup));
            }
        }
        // SAFETY: the same window as above.
        unsafe { (*window).WorkRect.Max.x = work_right };
    }

    fn conflict_tint(&self, ui: &Ui, row: Option<&ModRow>) -> Option<u32> {
        let id = &row?.id;
        let role = if self.overwrites.contains(id) { "success" } else if self.overwritten_by.contains(id) { "error" } else { return None };
        let [r, g, b, _] = semantic_color(ui, role);
        Some(ui.get_color_u32_from_rgba([r, g, b, 0.22]))
    }

    /// MO2's pinned last row: the manager-owned overwrite, not a mod. Click opens its dialog.
    fn draw_overwrite_row(&mut self, ui: &Ui, cx: &mut Ctx<'_>, top: [f32; 2], g: &RowGeometry, draw: &ui_kit::dear_app::imgui::DrawListMut<'_>) {
        let row_max = [top[0] + g.width, top[1] + g.row_height - g.spacing_y];
        let review = cx.ctl.state.reviews.overwrite_review.as_ref();
        let counts = review.map(|r| (r.files, r.entries.iter().filter(|e| e.replaces_content()).count())).or(self.overwrite_files);
        let hovered = g.hover_fields && ui.is_mouse_hovering_rect(top, row_max);
        let band = if hovered { ui.get_color_u32_with_alpha(StyleColor::HeaderHovered, 0.45) } else { ui.get_color_u32(StyleColor::TableHeaderBg) };
        draw.add_rect(top, row_max, band).filled(true).build();
        let text_y = top[1] + ((row_max[1] - top[1]) - ui.text_line_height()).max(0.0) * 0.5;
        let used = counts.is_some_and(|n| n.0 > 0);
        let color = if used { ui.get_color_u32_from_rgba(semantic_color(ui, "warning")) } else { g.annotation_color };
        let caption = match counts {
            Some((n, replaced)) if n > 0 => {
                let note = if replaced > 0 { format!(", {replaced} replacing a mod's own") } else { String::new() };
                format!("Overwrite ({n} file{}{note})", if n == 1 { "" } else { "s" })
            }
            _ => "Overwrite".to_owned(),
        };
        if used {
            draw.add_circle([top[0] + g.name.0 + 9.0 * scaled(ui, 1.0), text_y + ui.text_line_height() * 0.5], 3.0 * scaled(ui, 1.0), color).filled(true).build();
        }
        draw.add_text([top[0] + g.name.0 + (CELL_PAD + 14.0) * scaled(ui, 1.0), text_y], if used { g.text_color } else { g.annotation_color }, &caption);
        ui.set_cursor_screen_pos(top);
        ui.invisible_button("##overwrite_row", [g.width, g.row_height - g.spacing_y]);
        record(ui, "##overwrite_row");
        ui.set_item_tooltip("Files written while the game or a tool ran. They load before every mod. Click to see and remove them.");
        if ui.is_item_clicked() {
            cx.nav.request = Some(NavRequest::Dialog(Dialog::Overwrite));
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some("overwrite_actions")) {
            if menu_item(ui, "Open in Explorer", "", true) {
                cx.act(|c| Ok(c.open_overwrite()?));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &mut self,
        ui: &Ui,
        cx: &mut Ctx<'_>,
        node: &Row,
        row: Option<&ModRow>,
        g: RowGeometry,
        fields: &[Column],
        draw: &ui_kit::dear_app::imgui::DrawListMut<'_>,
        badges: Option<&[Badge; 3]>,
    ) {
        let group = node.group().map(String::from);
        let _id = ui.push_id(node.id.as_deref().unwrap_or(&node.key));
        let top = ui.cursor_screen_pos();
        let row_max = [top[0] + g.width, top[1] + g.row_height - g.spacing_y];
        let selected = row.is_some_and(|r| r.id == cx.ctl.state.selected_id || cx.shared.selected_mods.contains(&r.id));
        let hovered = g.hover_fields && ui.drag_drop_payload().is_none() && ui.is_mouse_hovering_rect(top, row_max);
        // Full-row backgrounds (MO2-style): group band, selection, hover, then zebra stripes.
        let background = if group.is_some() {
            let [r, g, b, _] = semantic_color(ui, "accent");
            Some(ui.get_color_u32_from_rgba([r, g, b, 0.3]))
        } else if selected {
            Some(ui.get_color_u32(StyleColor::Header))
        } else if hovered {
            Some(ui.get_color_u32_with_alpha(StyleColor::HeaderHovered, 0.45))
        } else if let Some(color) = self.conflict_tint(ui, row) {
            Some(color)
        } else {
            g.stripe.then(|| ui.get_color_u32(StyleColor::TableRowBgAlt))
        };
        if let Some(color) = background {
            draw.add_rect(top, row_max, color).filled(true).build();
        }
        let start = [top[0], top[1] + ((row_max[1] - top[1]) - ui.frame_height()).max(0.0) * 0.5];
        ui.set_cursor_screen_pos(start);
        let busy = cx.ctl.busy() || cx.ctl.runtime_active();
        let allowed = !busy;
        ui.set_cursor_screen_pos([start[0] + g.enabled, start[1]]);
        if let (None, Some(row)) = (&group, row) {
            let _disabled = ui.begin_disabled_with_cond(busy);
            let mut enabled = row.enabled;
            if list_checkbox(ui, "##enabled", &mut enabled) {
                self.tree.toggle(cx, &row.id);
            }
            record(ui, "##enabled");
        }
        if let (Some(row), None) = (row, &group) {
            ui.set_cursor_screen_pos([start[0] + g.priority + scaled(ui, CELL_PAD), start[1]]);
            ui.align_text_to_frame_padding();
            if selected {
                ui.text(row.priority.to_string());
            } else {
                ui.text_disabled(row.priority.to_string());
            }
            let (lo, hi) = (ui.item_rect_min(), ui.item_rect_max());
            self.field_rects.insert((row.id.clone(), "priority".into()), [lo[0], lo[1], hi[0], hi[1]]);
            if ui.is_item_hovered() {
                self.hovered_field = Some((row.id.clone(), "priority".into()));
            }
        }
        let scale = scaled(ui, 1.0);
        ui.set_cursor_screen_pos([start[0] + g.name.0 + 14.0 * scale * node.depth as f32, start[1]]);
        let cursor = ui.cursor_screen_pos();
        let label = if group.is_some() { "##group_node" } else { "##select_mod" };
        let mut builder = ui
            .tree_node_config(label)
            .no_tree_push_on_open(true)
            .span_avail_width(true)
            .open_on_arrow(true)
            .leaf(group.is_none())
            .selected(selected);
        if group.is_some() {
            let closed = self.tree.closed(cx).contains(&node.key);
            builder = builder.opened(self.tree.reveal || !closed, Condition::Always);
        }
        // The row background above already shows selection and hover across every column.
        let opened = {
            let _header = ui.push_style_color(StyleColor::Header, [0.0; 4]);
            let _hovered = ui.push_style_color(StyleColor::HeaderHovered, [0.0; 4]);
            let _active = ui.push_style_color(StyleColor::HeaderActive, [0.0; 4]);
            builder.push().is_some()
        };
        record(ui, label);
        let io = ui.io();
        let (ctrl, shift, alt) = (io.key_ctrl(), io.key_shift(), io.key_alt());
        if let Some(path) = &group
            && ui.is_item_hovered()
        {
            self.hovered_group = path.clone();
        }
        if let (Some(row), None) = (row, &group) {
            if ui.is_item_hovered() {
                self.hovered_field = Some((row.id.clone(), "name".into()));
            }
            if allowed && !io.want_text_input() && ui.is_item_focused() && pressed(ui, cx.keys, "mod_toggle") {
                self.tree.toggle(cx, &row.id);
            }
        }
        if group.is_some() && !self.tree.reveal {
            self.tree.set_closed(cx, &node.key, !opened);
        }
        let clicked = ui.is_item_clicked();
        if let (Some(path), true, true) = (&group, clicked, alt) {
            self.tree.select_group_descendants(cx, path);
        } else if let Some(row) = row
            && ((clicked && !ui.is_item_toggled_open()) || (ui.is_item_focused() && pressed(ui, cx.keys, "mod_activate")))
        {
            self.tree.click(cx, &row.id, ctrl, shift);
        }
        if let (Some(_), None) = (row, &group)
            && ui.is_item_hovered()
            && ui.is_mouse_double_clicked(MouseButton::Left)
        {
            if ctrl {
                reveal_mod_folder(cx);
            } else if shift {
                visit_nexus(cx, true);
            } else {
                cx.shared.right_pane = "Information".into();
            }
        }
        let caption = if group.is_some() { format!("{} ({})", node.name, node.count) } else { node.name.clone() };
        let detail = row.map_or_else(
            || "Organization group".to_owned(),
            |r| format!("{} | {}", r.kind, if r.source.is_empty() { "Unavailable" } else { &r.source }),
        );
        let reveal_note = if self.tree.reveal && group.is_some() { "\nMatching descendants are expanded while filtering." } else { "" };
        ui.set_item_tooltip(format!("{caption}\n{detail}{reveal_note}"));
        let can_drag = drag_allowed(cx) && allowed;
        // Checked before the drag source opens its tooltip window, which would clip the test.
        let over_self = ui.is_mouse_hovering_rect(top, row_max);
        if let (Some(row), None) = (row, &group) {
            if !can_drag && ui.is_item_active() && ui.is_mouse_dragging(MouseButton::Left) {
                ui.set_mouse_cursor(Some(MouseCursor::NotAllowed));
                ui.set_tooltip(if allowed {
                    "Mods can only be dragged in ascending Priority order. Click the Priority header to sort by it."
                } else {
                    "Wait for the current operation to finish before reordering mods."
                });
            } else if can_drag && let Some(_source) = ui.drag_drop_source_config("MODBOX_MOD").begin() {
                self.tree.begin_drag(cx, &row.id);
                self.drag_preview(ui, cx);
                // imgui never makes the source item a drop target, so its own row is marked here.
                if over_self {
                    let hint = DropHint::Blocked(row.id.clone());
                    drop_cue(ui, draw, &hint, top, row_max, g.spacing_y);
                    self.drop_hint = Some(hint);
                }
            }
        }
        if can_drag
            && let Some(target) = ui.drag_drop_target()
            && let Some(payload) = target.accept_payload_empty("MODBOX_MOD", DROP_FLAGS)
            && let Some(drag) = &self.tree.drag
        {
            let after = ui.io().mouse_pos()[1] >= (top[1] + row_max[1]) / 2.0;
            let hint = match (&group, row) {
                (Some(path), _) => Some(DropHint::Into(path.clone())),
                (None, Some(row)) if drag.mod_ids.contains(&row.id) => Some(DropHint::Blocked(row.id.clone())),
                (None, Some(row)) if after => Some(DropHint::After(row.id.clone())),
                (None, Some(row)) => Some(DropHint::Before(row.id.clone())),
                _ => None,
            };
            if let Some(hint) = hint {
                drop_cue(ui, draw, &hint, top, row_max, g.spacing_y);
                if payload.delivery {
                    match &hint {
                        DropHint::Into(path) => self.tree.drop(cx, "", Some(path), false),
                        DropHint::Before(id) => self.tree.drop(cx, id, None, false),
                        DropHint::After(id) => self.tree.drop(cx, id, None, true),
                        DropHint::Blocked(_) => {
                            self.tree.drag = None;
                            cx.ctl.state.status = "Dropped onto the dragged selection; the order is unchanged.".into();
                        }
                    }
                }
                self.drop_hint = Some(hint);
            }
        }
        if let Some(path) = &group {
            self.group_menu(ui, cx, path, row, allowed);
        } else if let Some(row) = row {
            self.mod_menu(ui, cx, row, allowed);
        }
        let text_y = cursor[1] + (ui.frame_height() - ui.text_line_height()) * 0.5;
        if group.is_some() {
            let _clip = draw.push_clip_rect([cursor[0], top[1]], row_max, true);
            draw.add_text([cursor[0] + g.label_spacing, text_y], g.text_color, &caption);
        } else {
            let right = start[0] + g.name.0 + g.name.1;
            let _clip = draw.push_clip_rect([cursor[0], top[1]], [right, row_max[1]], true);
            let color = if row.is_some_and(|r| !r.enabled) && !selected { g.annotation_color } else { g.text_color };
            let x = cursor[0] + CELL_PAD * scale;
            draw.add_text([x, text_y], color, fit(ui, &caption, right - x - 6.0 * scale).as_ref());
        }
        if let (Some(row), None) = (row, &group) {
            for column in fields {
                let (name, size) = (column.key, column.width as f32);
                let offset = start[0] + column.offset as f32;
                let rect = [offset, top[1], offset + size, row_max[1]];
                self.field_rects.insert((row.id.clone(), name.into()), rect);
                let field_hovered = g.hover_fields && ui.is_mouse_hovering_rect([rect[0], rect[1]], [rect[2], rect[3]]);
                if field_hovered {
                    self.hovered_field = Some((row.id.clone(), name.into()));
                }
                let _clip = draw.push_clip_rect([offset, top[1]], [offset + size - 3.0 * scale, row_max[1]], true);
                let mut position = offset + CELL_PAD * scale;
                if name == "status" {
                    for badge in badges.into_iter().flatten().filter(|b| meaningful(b)) {
                        if position + g.icon_size > offset + size {
                            break;
                        }
                        draw_badge(ui, draw, badge, position, text_y, g.icon_size);
                        if g.hover_fields
                            && ui.is_mouse_hovering_rect([position, top[1]], [position + g.icon_size, row_max[1]])
                        {
                            ui.set_tooltip(&badge.description);
                        }
                        position += g.icon_size + 3.0 * scale;
                    }
                } else {
                    let text = match name {
                        "nexus" if row.nexus_mod_id != 0 => row.nexus_mod_id.to_string(),
                        "nexus" => String::new(),
                        "version" => display_version(&row.version).to_owned(),
                        "category" => row.category.clone(),
                        _ => row.notes.clone(),
                    };
                    if !text.is_empty() {
                        let color = if row.enabled || selected { g.text_color } else { g.annotation_color };
                        let shown = fit(ui, &text, offset + size - 3.0 * scale - position);
                        draw.add_text([position, text_y], color, shown.as_ref());
                        if field_hovered && shown != text.as_str() {
                            ui.set_tooltip(&text);
                        }
                    }
                }
            }
        }
        ui.set_cursor_screen_pos([top[0], row_max[1]]);
        ui.dummy([0.0, 0.0]);
    }

    fn drag_preview(&self, ui: &Ui, cx: &Ctx<'_>) {
        let Some(drag) = &self.tree.drag else { return };
        let count = drag.mod_ids.len();
        ui.text(if count == 1 { "Moving 1 mod".to_owned() } else { format!("Moving {} mods", grouped(count)) });
        for id in drag.mod_ids.iter().take(3) {
            ui.bullet_text(mod_row(cx.ctl, id).map_or_else(|| id.clone(), |r| r.name));
        }
        if count > 3 {
            ui.text_disabled(format!("and {} more", grouped(count - 3)));
        }
        let name = |id: &str| mod_row(cx.ctl, id).map_or_else(|| id.to_owned(), |r| r.name);
        let (role, text) = match &self.last_hint {
            Some(DropHint::Before(id)) => ("accent", format!("Drop: above {}", name(id))),
            Some(DropHint::After(id)) => ("accent", format!("Drop: below {}", name(id))),
            Some(DropHint::Into(path)) => ("accent", format!("Drop: into group {path}")),
            Some(DropHint::Blocked(_)) => ("error", "Can't drop onto the dragged selection".to_owned()),
            None => ("muted", "Drop between mods to reorder, or on a group to move into it.".to_owned()),
        };
        ui.text_colored(semantic_color(ui, role), text);
    }

    fn group_menu(&mut self, ui: &Ui, cx: &mut Ctx<'_>, path: &str, row: Option<&ModRow>, allowed: bool) {
        let Some(_popup) = ui.begin_popup_context_item_with_label(Some("group_actions")) else { return };
        if row.is_some() && menu_item(ui, "Create empty mod below...", "", allowed) {
            self.requests.push(TreeRequest::NewMod(row.map(|r| r.id.clone())));
        }
        if menu_item(ui, "Rename local group", cx.keys.label("mod_edit"), allowed) {
            self.requests.push(TreeRequest::RenameGroup(path.into()));
        }
        if menu_item(ui, "Select group descendants", "Alt+click", true) {
            self.tree.select_group_descendants(cx, path);
        }
        if let Some(row) = row.filter(|r| r.kind == "separator")
            && menu_item(ui, "Remove separator from profile", "", allowed)
        {
            self.requests.push(TreeRequest::RemoveReferences(vec![row.id.clone()]));
        }
        if menu_item(ui, "Undo organization", cx.keys.label("mod_undo"), allowed) {
            cx.act(|c| Ok(c.undo_organization()?));
        }
    }

    fn mod_menu(&mut self, ui: &Ui, cx: &mut Ctx<'_>, row: &ModRow, allowed: bool) {
        let Some(_popup) = ui.begin_popup_context_item_with_label(Some("mod_actions")) else { return };
        cx.ctl.state.selected_id = row.id.clone();
        let selected: Vec<String> = if cx.shared.selected_mods.contains(&row.id) {
            cx.shared.selected_mods.iter().cloned().collect()
        } else {
            vec![row.id.clone()]
        };
        ui.text_disabled(format!("{} selected", selected.len()));
        if menu_item(ui, "Create empty mod below...", "", allowed) {
            self.requests.push(TreeRequest::NewMod(Some(row.id.clone())));
        }
        ui.separator();
        if menu_item(ui, "Information", "", true) {
            cx.shared.right_pane = "Information".into();
        }
        if menu_item(ui, "Open mod folder", cx.keys.label("mod_folder"), allowed) {
            reveal_mod_folder(cx);
        }
        if menu_item(ui, "Rename display title", cx.keys.label("mod_edit"), allowed) {
            self.requests.push(TreeRequest::RenameTitle);
        }
        let external = row.kind == "external";
        if menu_item(ui, "Relink source folder...", "", allowed && external) {
            self.requests.push(TreeRequest::RelinkSource);
        }
        let relinked = cx.ctl.state.reviews.reference_undo.contains(&row.id);
        if menu_item(ui, "Undo source relink", "", allowed && relinked) {
            let id = row.id.clone();
            cx.act(|c| Ok(c.undo_source_relink(&id)?));
        }
        if menu_item(ui, "Refresh source metadata...", "", allowed && external) {
            self.requests.push(TreeRequest::RefreshSourceMetadata);
        }
        let refreshed = cx.ctl.state.reviews.source_metadata_undo.contains(&row.id);
        if menu_item(ui, "Undo metadata refresh", "", allowed && refreshed) {
            let id = row.id.clone();
            cx.act(|c| Ok(c.undo_source_metadata(&id)?));
        }
        if menu_item(ui, "Remove owned mod", cx.keys.label("mod_remove"), allowed && row.kind == "owned") {
            self.requests.push(TreeRequest::RemoveOwned);
        }
        let removable = allowed
            && selected.iter().all(|id| mod_row(cx.ctl, id).is_some_and(|r| r.kind == "external" || r.kind == "separator"));
        if menu_item(ui, "Remove references / separators from profile", "", removable) {
            self.requests.push(TreeRequest::RemoveReferences(selected.clone()));
        }
        if menu_item(ui, "Visit on Nexus", "Shift+double-click", allowed && row.nexus_mod_id > 0) {
            visit_nexus(cx, true);
        }
        let toggle = if row.enabled { "Disable" } else { "Enable" };
        if menu_item(ui, toggle, cx.keys.label("mod_toggle"), allowed) {
            let (ids, enabled) = (selected.clone(), !row.enabled);
            cx.act(|c| Ok(c.bulk_organize(ids, Organize { enabled: Some(enabled), ..Organize::default() })?));
        }
        let last = cx.ctl.state.rows.len().saturating_sub(1) as i64;
        for (label, priority) in [("Move to first priority", 0), ("Move to last priority", last)] {
            if menu_item(ui, label, "", allowed) {
                let ids = selected.clone();
                cx.act(|c| Ok(c.bulk_organize(ids, Organize { priority: Some(priority), ..Organize::default() })?));
            }
        }
        if menu_item(ui, "Undo organization", cx.keys.label("mod_undo"), allowed) {
            cx.act(|c| Ok(c.undo_organization()?));
        }
        if menu_item(ui, "Inspect files", "", allowed) {
            self.requests.push(TreeRequest::InspectFiles(row.id.clone()));
        }
    }

    /// Tree keys while the Library window (or a child) has focus (`toolbar_ui.handle_list_keys`).
    pub fn handle_keys(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let io = ui.io();
        let keys = cx.keys;
        let mut focused = ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS);
        if !focused && (pressed(ui, keys, "mod_collapse_group") || pressed(ui, keys, "mod_edit")) {
            // Closing an editor or releasing Alt returns navigation to the Library root.
            focused = nav_window_name() == "Library##mod_manager";
        }
        if !focused || io.want_text_input() || cx.ctl.busy() {
            return;
        }
        let runtime = cx.ctl.runtime_active();
        let selected = mod_row(cx.ctl, &cx.ctl.state.selected_id.clone());
        let group_key = selected.as_ref().filter(|r| !r.group.is_empty()).map(|r| format!("group:{}", r.group));
        if let Some(key) = &group_key
            && pressed(ui, keys, "mod_collapse_group")
        {
            self.tree.set_closed(cx, key, true);
            return;
        }
        let commands = ["mod_folder", "mod_select_all", "mod_undo", "mod_up", "mod_down"];
        if commands.iter().any(|c| pressed(ui, keys, c)) {
            if pressed(ui, keys, "mod_folder") && selected.as_ref().is_some_and(|r| r.kind != "separator") {
                reveal_mod_folder(cx);
            } else if pressed(ui, keys, "mod_select_all") {
                self.tree.select_all(cx);
            } else if pressed(ui, keys, "mod_undo") && !runtime {
                cx.act(|c| Ok(c.undo_organization()?));
            } else if (pressed(ui, keys, "mod_down") || pressed(ui, keys, "mod_up")) && selected.is_some() && !runtime {
                self.tree.move_priority(cx, pressed(ui, keys, "mod_down"));
            }
            return;
        }
        if !runtime && pressed(ui, keys, "mod_edit") {
            if !self.hovered_group.is_empty() {
                self.requests.push(TreeRequest::RenameGroup(self.hovered_group.clone()));
            } else if let Some(row) = &selected {
                let (id, field) = self.hovered_field.clone().unwrap_or((row.id.clone(), "name".into()));
                self.requests.push(TreeRequest::EditField(id, field));
            }
            return;
        }
        if selected.is_some() && !runtime && pressed(ui, keys, "mod_remove") {
            self.requests.push(TreeRequest::RemoveOwned);
            return;
        }
        if io.key_ctrl() || io.key_alt() || io.key_super() {
            return;
        }
        let (down, up) = (ui.is_key_pressed(Key::DownArrow), ui.is_key_pressed(Key::UpArrow));
        if down || up {
            self.tree.step(cx, down);
        } else if let Some(letter) = ('a'..='z').find(|c| {
            // SAFETY: inside a frame.
            unsafe { sys::igIsKeyPressed_Bool((sys::ImGuiKey_A + (*c as i32 - 'a' as i32)) as sys::ImGuiKey, false) }
        }) {
            self.tree.letter(cx, letter);
        }
        if let Some(key) = &group_key {
            if ui.is_key_pressed(Key::LeftArrow) {
                self.tree.set_closed(cx, key, true);
            } else if ui.is_key_pressed(Key::RightArrow) {
                self.tree.set_closed(cx, key, false);
            }
        }
    }
}

/// A checkbox whose empty box stands out from the row behind it.
pub(crate) fn list_checkbox(ui: &Ui, id: &str, value: &mut bool) -> bool {
    let [r, g, b, _] = semantic_color(ui, "muted");
    let _border = ui.push_style_color(StyleColor::Border, [r, g, b, 0.7]);
    ui.checkbox(id, value)
}

#[derive(Clone, Copy)]
struct RowGeometry {
    enabled: f32,
    priority: f32,
    name: (f32, f32),
    /// Right edge of the last column, relative to the row start.
    width: f32,
    stripe: bool,
    row_height: f32,
    spacing_y: f32,
    icon_size: f32,
    label_spacing: f32,
    text_color: u32,
    annotation_color: u32,
    hover_fields: bool,
}

pub fn drop_cue(ui: &Ui, draw: &ui_kit::dear_app::imgui::DrawListMut<'_>, hint: &DropHint, min: [f32; 2], max: [f32; 2], gap: f32) {
    let line = scaled(ui, 2.0);
    match hint {
        DropHint::Before(_) | DropHint::After(_) => {
            let y = if matches!(hint, DropHint::Before(_)) { min[1] - gap * 0.5 } else { max[1] + gap * 0.5 };
            let color = ui.get_color_u32_from_rgba(semantic_color(ui, "accent"));
            draw.add_line([min[0], y], [max[0], y], color).thickness(line).build();
            draw.add_circle([min[0] + line * 2.0, y], line * 2.0, color).filled(true).build();
        }
        DropHint::Into(_) => {
            let [r, g, b, _] = semantic_color(ui, "accent");
            draw.add_rect(min, max, ui.get_color_u32_from_rgba([r, g, b, 0.18])).filled(true).build();
            draw.add_rect(min, max, ui.get_color_u32_from_rgba([r, g, b, 1.0])).thickness(line).build();
        }
        DropHint::Blocked(_) => {
            ui.set_mouse_cursor(Some(MouseCursor::NotAllowed));
            let [r, g, b, _] = semantic_color(ui, "error");
            draw.add_rect(min, max, ui.get_color_u32_from_rgba([r, g, b, 0.15])).filled(true).build();
        }
    }
}

fn nexus_maps(ctl: &Controller) -> (Updates, Accounts<&NexusState>) {
    let updates = ctl.updates.updates.iter().map(|((game, id), v)| ((game.clone(), *id as i64), v.clone())).collect();
    let accounts = ctl.updates.states.iter().map(|((game, id), s)| ((game.clone(), *id as i64), s)).collect();
    (updates, accounts)
}

fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(c);
    }
    text
}

/// `text` shortened to `width` pixels with a trailing "...", so a clipped cell reads as cut.
pub(crate) fn fit<'a>(ui: &Ui, text: &'a str, width: f32) -> std::borrow::Cow<'a, str> {
    if ui.calc_text_size(text)[0] <= width {
        return text.into();
    }
    let room = width - ui.calc_text_size("...")[0];
    let end = text.char_indices().map(|(i, _)| i).take_while(|&i| ui.calc_text_size(&text[..i])[0] <= room).last().unwrap_or(0);
    format!("{}...", &text[..end]).into()
}

/// MO2 stores the version scheme as a prefix (d = date, f = decimal mark, n = numbers and
/// letters) and shows the version without it.
fn display_version(version: &str) -> &str {
    match version.as_bytes() {
        [b'd' | b'f' | b'n', digit, ..] if digit.is_ascii_digit() => &version[1..],
        _ => version,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_drop_the_mo2_scheme_prefix() {
        assert_eq!(display_version("d2025.7.6.0"), "2025.7.6.0");
        assert_eq!(display_version("f1.05b"), "1.05b");
        assert_eq!(display_version("1.0.0f"), "1.0.0f");
        assert_eq!(display_version("Beta1b"), "Beta1b");
    }
    use crate::fixtures::{self, Parts, settle};
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Key as ImKey;

    fn library(ui: &Ui, list: &mut ModList, p: &mut Parts, ctl: &mut Controller) {
        ui.window("Library##mod_manager")
            .position([0.0, 0.0], Condition::Always)
            .size([1024.0, 720.0], Condition::Always)
            .build(|| list.draw(ui, &mut p.cx(ctl)));
    }

    fn rows(h: &Headless) -> Vec<crate::testing::Item> {
        h.all("##select_mod").into_iter().cloned().collect()
    }

    #[test]
    fn rows_click_select_shift_range_and_space_toggles() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut list = ModList::default();
        let mut h = Headless::new([1024.0, 720.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| library(ui, &mut list, &mut p, &mut f.controller)
            };
        }
        h.warm(draw!());
        let shown = rows(&h);
        assert_eq!(shown.len(), 3, "{:?}", h.items);
        assert!(!h.all("##group_node").is_empty());
        assert!(h.all("Priority###sort_priority").len() == 1);
        h.click(&shown[0], draw!());
        let first = f.controller.state.selected_id.clone();
        assert!(!first.is_empty());
        let last = rows(&h)[2].clone();
        h.click_mods(&[ImKey::ModShift], &last, draw!());
        assert_eq!(p.shared.selected_mods.len(), 3);
        let middle = rows(&h)[1].clone();
        h.click_mods(&[ImKey::ModCtrl], &middle, draw!());
        assert_eq!(p.shared.selected_mods.len(), 2);
        h.click(&rows(&h)[0], draw!());
        h.key(ImKey::DownArrow, draw!());
        assert_ne!(f.controller.state.selected_id, first);
        h.click(&rows(&h)[0], draw!());
        let id = f.controller.state.selected_id.clone();
        let enabled = f.controller.state.rows[f.controller.state.rows_by_id[&id]].enabled;
        h.key(ImKey::Space, draw!());
        settle(&mut f.controller);
        assert_eq!(f.controller.state.rows[f.controller.state.rows_by_id[&id]].enabled, !enabled);
    }

    #[test]
    fn header_click_sorts_and_resize_grip_widens_a_column() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut list = ModList::default();
        let mut h = Headless::new([1024.0, 720.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| library(ui, &mut list, &mut p, &mut f.controller)
            };
        }
        h.warm(draw!());
        h.click(&h.find("Mod name###sort_name"), draw!());
        assert_eq!((p.shared.sort_by.as_str(), p.shared.descending), ("name", false));
        h.click(&h.find("Mod name###sort_name"), draw!());
        assert!(p.shared.descending);
        h.click(&h.find("Priority###sort_priority"), draw!());
        assert_eq!((p.shared.sort_by.as_str(), p.shared.descending), ("priority", false));
        let grip = list.header_rects["priority"];
        let start = [grip[2] - 1.0, (grip[1] + grip[3]) / 2.0];
        h.mouse(start, Some(true), draw!());
        h.mouse([start[0] + 40.0, start[1]], Some(true), draw!());
        h.mouse([start[0] + 40.0, start[1]], Some(false), draw!());
        assert!(p.shared.columns["widths"]["priority"].as_f64().unwrap() > 76.0, "{}", p.shared.columns);
    }

    #[test]
    fn dropping_a_row_on_itself_is_blocked_and_changes_nothing() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut list = ModList::default();
        let mut h = Headless::new([1024.0, 720.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| library(ui, &mut list, &mut p, &mut f.controller)
            };
        }
        h.warm(draw!());
        let before: Vec<(String, i64)> = f.controller.state.rows.iter().map(|r| (r.id.clone(), r.priority)).collect();
        let source = rows(&h)[1].clone();
        let nudged = [source.center()[0] + 30.0, source.center()[1]];
        h.mouse(source.center(), Some(true), draw!());
        h.mouse(nudged, Some(true), draw!());
        h.mouse(nudged, Some(true), draw!());
        assert!(matches!(list.drop_hint, Some(DropHint::Blocked(_))), "{:?}", list.drop_hint);
        h.mouse(nudged, Some(false), draw!());
        settle(&mut f.controller);
        let after: Vec<(String, i64)> = f.controller.state.rows.iter().map(|r| (r.id.clone(), r.priority)).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn selected_mod_marks_the_mods_it_overwrites_and_those_overwriting_it() {
        use mod_manager::conflicts::{FileEntry, FileIndex, Provider};
        let mut f = fixtures::seeded();
        let ids: Vec<String> = f.controller.state.rows.iter().map(|r| r.id.clone()).collect();
        let provider = |id: &String, priority| Provider {
            mod_id: id.clone(), name: id.clone(), priority, enabled: true, hidden: false, path: String::new(), size: 0, modified: 0,
        };
        let files = vec![FileEntry { path: "a.nif".into(), providers: vec![provider(&ids[0], 1), provider(&ids[1], 2), provider(&ids[2], 3)] }];
        f.controller.state.indexes.file_index = Some(std::sync::Arc::new(FileIndex::new("p".into(), "p".into(), files, vec![], vec![], vec![], None)));
        f.controller.state.selected_id = ids[1].clone();
        let mut p = Parts::new(&mut f.controller);
        let mut list = ModList::default();
        let mut h = Headless::new([1024.0, 720.0]);
        h.warm(|ui| library(ui, &mut list, &mut p, &mut f.controller));
        assert_eq!(list.overwrites.iter().collect::<Vec<_>>(), [&ids[0]]);
        assert_eq!(list.overwritten_by.iter().collect::<Vec<_>>(), [&ids[2]]);
    }
}
