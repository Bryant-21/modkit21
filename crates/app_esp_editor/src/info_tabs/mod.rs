pub mod messages;
pub mod validation;
pub mod referenced_by;
pub mod info;
pub mod conflicts;

use dear_app::imgui::Ui;

use crate::state::EspEditorApp;

impl EspEditorApp {
    pub fn draw_info_tabs(&mut self, ui: &Ui) {
        let Some(_tabs) = ui.tab_bar("info_tabs") else { return };
        if let Some(_tab) = ui.tab_item("Info") {
            self.draw_info_tab(ui);
        }
        if let Some(_tab) = ui.tab_item("Conflicts") {
            self.draw_conflicts_tab(ui);
        }
        if let Some(_tab) = ui.tab_item("Validation") {
            self.draw_validation_tab(ui);
        }
        if let Some(_tab) = ui.tab_item("ReferencedBy") {
            self.draw_referenced_by_tab(ui);
        }
        if let Some(_tab) = ui.tab_item("Messages") {
            self.draw_messages_tab(ui);
        }
    }
}
