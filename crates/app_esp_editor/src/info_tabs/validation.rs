use dear_app::imgui::{StyleColor, TableColumnFlags, TableFlags, Ui};
use esp_authoring_core::editor::validate::Severity;
use ui_kit::widgets::semantic_color;

use crate::state::EspEditorApp;

pub fn severity_color(ui: &Ui, severity: Severity) -> [f32; 4] {
    let role = match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "accent",
    };
    semantic_color(ui, role)
}

impl EspEditorApp {
    pub fn go_to_form_id(&mut self, form_id: u32) {
        let session = self.session.clone();
        let located = match session.try_write() {
            Ok(mut session) => session.resolve_form_id(form_id, None).ok().flatten(),
            Err(_) => return self.show_error("The session is busy; try again when the current job finishes."),
        };
        if let Some((handle, record)) = located {
            self.select_record(handle, record);
        }
    }

    pub(crate) fn draw_validation_tab(&mut self, ui: &Ui) {
        if self.active.is_none() {
            ui.text_disabled("No active plugin.");
            return;
        }
        if ui.button("Check Active Plugin for Errors") {
            self.run_validation(None);
        }
        ui.same_line();
        ui.text_disabled(&self.p.validation_summary);
        let Some(report) = self.p.validation_report.clone() else {
            ui.text_disabled("(no check run yet)");
            return;
        };
        if let Some(target) = self.p.validation_target_handle.and_then(|h| self.plugin(h)) {
            ui.text(format!("Plugin: {}", target.plugin_name));
        }
        ui.separator();
        if ui.button("Export CSV##validation_csv") {
            self.export_validation_report("csv", None);
        }
        ui.same_line();
        if ui.button("Export JSON##validation_json") {
            self.export_validation_report("json", None);
        }
        ui.separator();
        if report.len() == 0 {
            ui.text_disabled("(no issues found)");
            return;
        }
        let flags = TableFlags::BORDERS | TableFlags::ROW_BG;
        let Some(_table) = ui.begin_table_with_sizing("validation_issues", 5, flags, [0.0, 0.0], 0.0) else { return };
        for (name, width) in [("Severity", 80.0), ("Category", 150.0), ("Plugin", 140.0), ("FormID", 90.0)] {
            ui.table_setup_column_fixed_width(name, TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, width));
        }
        ui.table_setup_column("Message", TableColumnFlags::NONE, None);
        ui.table_headers_row();
        let mut go_to = None;
        for (idx, issue) in report.issues.iter().enumerate() {
            ui.table_next_row();
            ui.table_set_column_index(0);
            {
                let _color = ui.push_style_color(StyleColor::Text, severity_color(ui, issue.severity));
                ui.text(issue.severity.as_str());
            }
            ui.table_set_column_index(1);
            ui.text(issue.category.as_str());
            ui.table_set_column_index(2);
            ui.text(&issue.plugin_name);
            ui.table_set_column_index(3);
            match issue.form_id {
                None => ui.text_disabled("-"),
                Some(form_id) => {
                    if ui.selectable(format!("{form_id:08X}###validation_{idx}")) {
                        go_to = Some(form_id);
                    }
                }
            }
            ui.table_set_column_index(4);
            ui.text_wrapped(&issue.message);
        }
        if let Some(form_id) = go_to {
            self.go_to_form_id(form_id);
        }
    }
}
