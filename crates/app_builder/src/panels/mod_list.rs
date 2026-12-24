use dear_app::imgui::Ui;

use crate::app::ModBuilderApp;

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    crate::selector::draw(app, ui);
}
