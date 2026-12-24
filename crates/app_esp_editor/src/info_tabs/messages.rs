use dear_app::imgui::Ui;

use crate::state::EspEditorApp;

const SHOWN: usize = 200;

impl EspEditorApp {
    pub(crate) fn draw_messages_tab(&self, ui: &Ui) {
        if self.messages.is_empty() {
            ui.text_disabled("(no messages)");
            return;
        }
        if let Some(err) = &self.latest_error {
            ui.text_colored(ui_kit::widgets::semantic_color(ui, "error"), format!("Latest error: {err}"));
            ui.separator();
        }
        let start = self.messages.len().saturating_sub(SHOWN);
        for (idx, message) in self.messages[start..].iter().enumerate() {
            ui.text_wrapped(format!("{}. {message}", idx + 1));
        }
    }
}
