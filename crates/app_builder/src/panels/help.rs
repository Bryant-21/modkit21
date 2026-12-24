use dear_app::imgui::{Ui, WindowFlags};
use ui_kit::markdown::Markdown;

pub const GUIDE: &str = include_str!("../../resources/help.md");

pub struct HelpPanel {
    doc: Markdown,
}

impl Default for HelpPanel {
    fn default() -> Self {
        Self { doc: Markdown::new(GUIDE) }
    }
}

impl HelpPanel {
    pub fn draw(&self, ui: &Ui) {
        ui.child_window("##help_scroll").flags(WindowFlags::NO_BACKGROUND).build(ui, || {
            self.doc.draw(ui);
        });
    }
}
