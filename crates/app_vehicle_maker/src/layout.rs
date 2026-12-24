use ui_kit::dear_app::imgui::{StyleColor, TableColumnFlags, TableOptions, TableSizingPolicy, TreeNodeFlags, Ui};
use ui_kit::widgets::{field_label, scaled, value_column};

fn shown(label: &str) -> &str {
    label.split("##").next().unwrap_or("")
}

pub fn button_width(ui: &Ui, label: &str) -> f32 {
    ui.calc_text_size(shown(label))[0] + 2.0 * ui.clone_style().frame_padding()[0]
}

pub fn check_width(ui: &Ui, label: &str) -> f32 {
    ui.frame_height() + ui.clone_style().item_inner_spacing()[0] + ui.calc_text_size(shown(label))[0]
}

/// Puts the next item, `width` wide, after the last one where the line has room for it (true), else under it.
pub fn flow(ui: &Ui, width: f32) -> bool {
    ui.same_line();
    let fits = ui.content_region_avail()[0] >= width;
    if !fits {
        ui.new_line();
    }
    fits
}

/// Returns the hidden-label ID of the control that fills the rest; a `wide` control (a vector, a path) goes
/// under its label in a narrow panel.
pub fn row(ui: &Ui, label: &str, wide: bool) -> String {
    let x = if wide && ui.content_region_avail()[0] < scaled(ui, 300.0) { 0.0 } else { value_column(ui) };
    field_label(ui, label, x)
}

/// As [`row`], leaving room after the control for a button labelled `button` on its line.
pub fn row_before(ui: &Ui, label: &str, wide: bool, button: &str) -> String {
    let id = row(ui, label, wide);
    ui.set_next_item_width(-(button_width(ui, button) + ui.clone_style().item_spacing()[0]));
    id
}

/// A collapsing header in the frame colours: the accent is left for what is selected.
pub fn header(ui: &Ui, label: &str, flags: TreeNodeFlags) -> bool {
    let colours = [(StyleColor::Header, StyleColor::FrameBg), (StyleColor::HeaderHovered, StyleColor::FrameBgHovered), (StyleColor::HeaderActive, StyleColor::FrameBgActive)]
        .map(|(slot, from)| ui.push_style_color(slot, ui.style_color(from)));
    let open = ui.collapsing_header(label, flags);
    // Style tokens pop last-pushed-first; an array drops front to back.
    colours.into_iter().rev().for_each(drop);
    open
}

/// Each row's item fills the left, its muted note of `note_width` the right (`table_next_column` before each).
pub fn noted_list(ui: &Ui, id: &str, note_width: f32, rows: impl FnOnce()) {
    if let Some(_table) = ui.begin_table_with_flags(id, 2, TableOptions::new().sizing_policy(TableSizingPolicy::FixedFit)) {
        ui.table_setup_column_stretch_weight("Item", TableColumnFlags::NONE, 1.0);
        ui.table_setup_column_fixed_width("Note", TableColumnFlags::NONE, note_width);
        rows();
    }
}
