use dear_app::imgui::Ui;
use mk_core::game_profiles::PROFILES;
use ui_kit::widgets::{begin_form, combo_field, form_row_label, path_row};

use crate::app::ModBuilderApp;
use crate::tabs::deploy::{tooltip, tooltip_disabled};

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    let labels: Vec<&str> = PROFILES.iter().map(|p| p.display_name).collect();
    begin_form(ui, "##migrate_form", 140.0, || {
        if path_row(ui, "Source Dir", &mut app.migrate_src_dir) {
            if let Some(path) = ui_kit::dialogs::pick_folder("Select Mod Folder to Migrate", &app.migrate_src_dir) {
                app.migrate_src_dir = path.display().to_string();
            }
        }
        tooltip(ui, "Full path to the mod folder to migrate, e.g. C:/Mods/B21_PlasmaCaster");
        form_row_label(ui, "Name Override");
        ui.set_next_item_width(-1.0);
        ui.input_text("##Name Override", &mut app.migrate_name_override).build();
        tooltip(ui, "Optional. Defaults to the source folder basename.");
        combo_field(ui, "Game", &labels, &mut app.migrate_game_idx);
        tooltip(ui, "Game the source mod was built for — sets the .game file and serializer");
    });
    ui.separator();
    let prefix = app.mod_prefix();
    ui.checkbox(format!("Add {prefix}_ prefix##migrate_prefix"), &mut app.migrate_add_prefix);
    tooltip(
        ui,
        &format!("Prepend {prefix}_ to the mod name if it doesn't already start with it.\nUncheck if the source folder is already prefixed."),
    );
    ui.same_line();
    ui.checkbox("Create Git repo##migrate", &mut app.migrate_git_repo);
    tooltip(ui, "Initialize a git repo and push to Gitea");
    ui.separator();
    let width = (ui.content_region_avail()[0] - 4.0 * ui.clone_style().item_spacing()[0]) / 5.0;
    let _disabled = ui.begin_disabled_with_cond(app.running || app.migrate_src_dir.trim().is_empty());
    if ui.button_with_size("Migrate Mod##migrate", [width, 0.0]) {
        app.on_migrate();
    }
    tooltip_disabled(ui, "Run migrate_mod.sh on the source directory");
}
