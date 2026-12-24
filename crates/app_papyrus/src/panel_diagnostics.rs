use ui_kit::dear_app::imgui::{SelectableFlags, TableColumnFlags, TableFlags, Ui};

use ui_kit::widgets::{scaled, semantic_color};

use crate::editor_app::PapyrusEditorApp;
use crate::lsp_service::Severity;

pub fn draw(ui: &Ui, app: &mut PapyrusEditorApp) {
    let Some(buf) = app.active_mut() else {
        ui.text_disabled("No file open.");
        return;
    };
    if buf.diagnostics.is_empty() {
        ui.text_disabled("No errors or warnings.");
        return;
    }
    let flags = TableFlags::BORDERS_INNER_V | TableFlags::ROW_BG | TableFlags::SCROLL_Y;
    let Some(_table) = ui.begin_table_with_flags("##diags", 3, flags) else { return };
    ui.table_setup_column_fixed_width("Level", TableColumnFlags::empty(), scaled(ui, 70.0));
    ui.table_setup_column_fixed_width("Line", TableColumnFlags::empty(), scaled(ui, 50.0));
    ui.table_setup_column_stretch_weight("Message", TableColumnFlags::empty(), 1.0);
    ui.table_headers_row();
    let mut goto = None;
    for (i, d) in buf.diagnostics.iter().enumerate() {
        ui.table_next_row();
        ui.table_set_column_index(0);
        let row = ui
            .selectable_config(format!("##diag_{}_{i}", d.line))
            .flags(SelectableFlags::SPAN_ALL_COLUMNS | SelectableFlags::ALLOW_OVERLAP)
            .build();
        if row {
            goto = Some(d.line);
        }
        ui.same_line();
        match d.severity {
            Severity::Error => ui.text_colored(semantic_color(ui, "error"), "ERROR"),
            Severity::Warning => ui.text_colored(semantic_color(ui, "warning"), "WARN"),
        }
        ui.table_set_column_index(1);
        ui.text((d.line + 1).to_string());
        ui.table_set_column_index(2);
        ui.text(&d.message);
    }
    if let Some(line) = goto {
        buf.goto_line(line);
    }
}
