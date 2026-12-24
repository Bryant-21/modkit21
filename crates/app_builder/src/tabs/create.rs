use dear_app::imgui::Ui;
use ui_kit::widgets::{begin_form, combo_field, form_row_label};

use crate::app::ModBuilderApp;
use crate::mod_info::PLUGIN_TYPES;

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    let _disabled = ui.begin_disabled_with_cond(app.running);
    begin_form(ui, "##create_form", 140.0, || {
        form_row_label(ui, "Mod name");
        let prefix = app.mod_prefix();
        if !prefix.is_empty() {
            ui.align_text_to_frame_padding();
            ui.text(format!("{prefix}_"));
            ui.same_line_with_spacing(0.0, 0.0);
        }
        ui.set_next_item_width(-1.0);
        ui.input_text("##new_mod_name", &mut app.new_mod_name).build();
        combo_field(ui, "Plugin Type", &PLUGIN_TYPES, &mut app.create_plugin_type_idx);
        if ui.is_item_hovered() {
            ui.set_tooltip("Choose the plugin type for the new mod (esp / esm / esl).");
        }
    });
    ui.separator();
    ui.checkbox("Create Git repo##create", &mut app.create_git_repo);
    if ui.is_item_hovered() {
        ui.set_tooltip("Initialize a git repo and push to Gitea");
    }
    ui.separator();
    let width = (ui.content_region_avail()[0] - 4.0 * ui.clone_style().item_spacing()[0]) / 5.0;
    if ui.button_with_size("Create Mod##create", [width, 0.0]) {
        app.on_setup();
    }
}
