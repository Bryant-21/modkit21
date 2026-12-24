use ui_kit::dear_app::imgui::{
    Key, ListClipper, MouseButton, SelectableFlags, SortDirection, StyleColor, TableColumnFlags, TableFlags, TableOptions, Ui,
};

use ui_kit::widgets::{scaled, semantic_color};

use crate::archive_model::{ArchiveDocument, FileFilter, SortColumn, is_audio_member, thousands};

/// The footer line: busy label, else error (red), else result (green), else status.
#[derive(Debug, Default, Clone, Copy)]
pub struct StatusLine<'a> {
    pub busy: Option<&'a str>,
    pub error: &'a str,
    pub result: &'a str,
    pub status: &'a str,
}

pub fn colored_wrapped(ui: &Ui, role: &str, text: &str) {
    let _color = ui.push_style_color(StyleColor::Text, semantic_color(ui, role));
    ui.text_wrapped(text);
}

/// Returns true when a double-clicked audio row asks to toggle playback.
pub fn draw(ui: &Ui, archive: Option<&ArchiveDocument>, filter: &mut FileFilter, status: StatusLine, audio_section: impl FnOnce(&Ui)) -> bool {
    let Some(archive) = archive else {
        ui.text_wrapped("Select an archive from the left panel.");
        return false;
    };
    ui.text(&archive.archive_name);
    ui.same_line();
    ui.text_disabled(&archive.path);

    if filter.focus_requested {
        ui.set_keyboard_focus_here();
        filter.focus_requested = false;
    }
    ui.set_next_item_width(scaled(ui, 320.0));
    if ui.input_text("##search##bsa_viewer", &mut filter.search_text).hint("Search files (Ctrl+F)").build() {
        filter.mark_dirty();
    }
    if ui.is_item_active() {
        if ui.is_key_pressed(Key::Enter) || ui.is_key_pressed(Key::KeypadEnter) {
            filter.advance(Some(archive), 1);
        } else if ui.is_key_pressed(Key::Escape) {
            filter.clear_search();
        }
    }
    let search_active = filter.search_active();
    for (label, tip, delta) in [("<##search_prev", "Previous match (Shift+F3)", -1), (">##search_next", "Next match (F3)", 1)] {
        ui.same_line();
        let _disabled = ui.begin_disabled_with_cond(!search_active);
        if ui.button(label) {
            filter.advance(Some(archive), delta);
        }
        if ui.is_item_hovered() {
            ui.set_tooltip(tip);
        }
    }
    ui.same_line();
    filter.ensure(Some(archive));
    let match_text = match (search_active, filter.filtered().len()) {
        (false, _) => format!("{} files", thousands(archive.file_count)),
        (true, 0) => "0 matches".into(),
        (true, n) => format!("{}/{n} matches", filter.current_match.map_or(0, |m| m + 1)),
    };
    ui.text_disabled(match_text);
    ui.same_line();
    if search_active && ui.button("Clear##search_clear##bsa_viewer") {
        filter.clear_search();
    }

    audio_section(ui);

    ui.separator();
    filter.ensure(Some(archive));
    let mut toggle_audio = false;
    let footer = ui.frame_height_with_spacing() * 2.0;
    let flags = TableFlags::ROW_BG | TableFlags::RESIZABLE | TableFlags::SCROLL_Y | TableFlags::SORTABLE;
    let table = ui.begin_table_with_sizing("files_table##bsa_viewer", 3, TableOptions::new().flags(flags), [0.0, -footer], 0.0);
    if let Some(_table) = table {
        ui.table_setup_scroll_freeze(0, 1);
        ui.table_setup_column_stretch_weight("Path", TableColumnFlags::NONE, 0.70);
        ui.table_setup_column_stretch_weight("Folder", TableColumnFlags::NONE, 0.22);
        ui.table_setup_column_fixed_width("Type", TableColumnFlags::NONE, ui.calc_text_size("flac")[0] * 2.0);
        ui.table_headers_row();
        if let Some(mut specs) = ui.table_get_sort_specs()
            && specs.is_dirty()
        {
            let sort = specs.iter().next().map(|s| {
                let column = [SortColumn::Path, SortColumn::Folder, SortColumn::Type][s.column_index.get().min(2)];
                (column, s.sort_direction == SortDirection::Descending)
            });
            filter.set_sort(sort);
            filter.ensure(Some(archive));
            specs.clear_dirty(ui);
        }

        let rows = filter.filtered().to_vec();
        let mut clipper = ListClipper::new(rows.len()).begin(ui);
        while clipper.step() {
            for row in clipper.display_range() {
                let entry = &archive.files[rows[row]];
                ui.table_next_row();
                ui.table_next_column();
                let clicked = ui
                    .selectable_config(&entry.path)
                    .selected(entry.path == filter.selected)
                    .flags(SelectableFlags::SPAN_ALL_COLUMNS)
                    .build();
                if clicked {
                    filter.selected = entry.path.clone();
                    toggle_audio = ui.is_mouse_double_clicked(MouseButton::Left) && is_audio_member(&entry.path);
                }
                ui.table_next_column();
                ui.text(if entry.folder.is_empty() { "." } else { &entry.folder });
                ui.table_next_column();
                ui.text(if entry.ext.is_empty() { "-" } else { &entry.ext });
            }
        }
    }

    ui.separator();
    match status {
        StatusLine { busy: Some(label), .. } => ui.text_disabled(if label.is_empty() { "Working..." } else { label }),
        StatusLine { error, .. } if !error.is_empty() => colored_wrapped(ui, "error", error),
        StatusLine { result, .. } if !result.is_empty() => colored_wrapped(ui, "success", result),
        _ => ui.text_disabled(status.status),
    }
    toggle_audio
}
