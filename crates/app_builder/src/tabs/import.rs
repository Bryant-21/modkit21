use dear_app::imgui::Ui;
use ui_kit::widgets::{begin_form, combo_field};

use crate::app::ModBuilderApp;
use crate::mod_info::{ModKind, xse_name_for};
use crate::tabs::deploy::{tooltip, tooltip_disabled};

pub const ESP_SOURCES: [&str; 2] = ["Deployed (Game Data)", "Local (mod folder)"];

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    if app.selected_kind() == ModKind::Xse {
        let xse = xse_name_for(&app.mods_dir.join(app.selected_mod()));
        ui.text_disabled(format!("Not applicable for {xse}-only plugin entries."));
        ui.text_disabled(format!("Select the combined [{xse}+ESP] entry or a standard mod."));
        return;
    }
    begin_form(ui, "##import_form", 140.0, || {
        combo_field(ui, "ESP Source", &ESP_SOURCES, &mut app.import_src_idx);
        tooltip(ui, "Where to read the plugin from:\n  Deployed - the copy in game Data (after CK save)\n  Local - the plugin in mods/<mod>/");
    });
    ui.separator();
    let width = (ui.content_region_avail()[0] - 4.0 * ui.clone_style().item_spacing()[0]) / 5.0;
    let _disabled = ui.begin_disabled_with_cond(app.running || app.mods.is_empty());
    if ui.button_with_size("Import CK Changes##import", [width, 0.0]) {
        app.on_import();
    }
    tooltip_disabled(ui, "Serialize .esp back to source YAML");
    ui.same_line();
    if ui.button_with_size("Import Loose Assets##import", [width, 0.0]) {
        app.on_import_loose();
    }
    tooltip_disabled(
        ui,
        "Pull changes from loose-deployed assets back into the\nmod folder. Updates files that changed and detects new\n\
         files the CK added inside mod-owned directories (e.g. a\nnew texture under Textures/<mod>/).",
    );
}
