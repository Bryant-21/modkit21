//! Status filter combos; the choices are `mod_manager::status::OPTIONS`.

use mod_manager::status::OPTIONS;
use ui_kit::dear_app::imgui::Ui;

use crate::ctx::Ctx;
use crate::testing::record;

pub fn draw(ui: &Ui, cx: &mut Ctx<'_>) {
    ui.text("Status");
    for (name, options) in OPTIONS {
        let labels: Vec<&str> = options.iter().map(|(_, label)| *label).collect();
        let current = cx.shared.status_filters.get(name).map(String::as_str).unwrap_or("all");
        let mut index = options.iter().position(|(key, _)| *key == current).unwrap_or(0);
        let id = format!("##status_{name}");
        ui.set_next_item_width(-1.0);
        if ui.combo_simple_string(&id, &mut index, &labels) {
            cx.shared.status_filters.insert(name.into(), options[index].0.into());
        }
        record(ui, &id);
        ui.set_item_tooltip("Loose conflicts need Refresh files. Updates/account states need Nexus refresh in Information. Unknown stays distinct from a measured result; target source overrides can clear file identity.");
    }
}
