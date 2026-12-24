use dear_app::imgui::{ChildFlags, StyleColor, TableColumnFlags, TableFlags, Ui};

use ui_kit::widgets::{scaled, semantic_color};

use crate::addon_registry::{AddonNodeRegistry, Info};
use crate::app::ModBuilderApp;
use crate::tabs::deploy::button_row;

fn field(info: &Info, key: &str, empty: &str) -> String {
    let value = info.get(key).map(mk_core::py_json::py_str).unwrap_or_default();
    match value.trim() {
        "" => empty.to_string(),
        value => value.to_string(),
    }
}

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    if app.addon_registry_needs_refresh {
        app.refresh_addon_registry_view();
    }
    let stale: Vec<bool> = app.addon_registry_entries.iter().map(|(_, info)| AddonNodeRegistry::is_stale(&app.mods_dir, info)).collect();
    let stale_count = stale.iter().filter(|s| **s).count();
    ui.text_disabled("Registry file: mods/.addon_registry.json");
    if app.addon_registry_status.starts_with("Failed") {
        ui.text_colored(semantic_color(ui, "error"), &app.addon_registry_status);
    } else {
        ui.text_disabled(&app.addon_registry_status);
    }
    let labels = ["Refresh Registry##addon_registry", "Remove Selected##addon_registry", "Remove Stale##addon_registry"];
    let enabled = [!app.running, !app.running && app.addon_registry_selected.is_some(), !app.running && stale_count > 0];
    match button_row(ui, &labels, &enabled, &["", "", "Remove allocations whose mod folder no longer exists."]) {
        Some(0) => app.refresh_addon_registry_view(),
        Some(1) => app.on_addon_registry_remove_selected(),
        Some(2) => app.on_addon_registry_prune_stale(),
        _ => {}
    }
    ui.spacing();
    let height = (ui.content_region_avail()[1] - scaled(ui, 120.0)).max(scaled(ui, 260.0));
    let mut clicked = None;
    ui.child_window("##addon_registry_scroll").size([0.0, height]).child_flags(ChildFlags::BORDERS).build(ui, || {
        if app.addon_registry_entries.is_empty() {
            ui.text_disabled("No addon allocations found.");
            return;
        }
        let flags = TableFlags::BORDERS_INNER | TableFlags::ROW_BG | TableFlags::RESIZABLE;
        let Some(_table) = ui.begin_table_with_flags("##addon_registry_table", 5, flags) else { return };
        ui.table_setup_column_fixed_width("Index", TableColumnFlags::NONE, scaled(ui, 70.0));
        ui.table_setup_column_stretch_weight("Mod", TableColumnFlags::NONE, 1.0);
        ui.table_setup_column_stretch_weight("EditorID", TableColumnFlags::NONE, 1.0);
        ui.table_setup_column_fixed_width("Game", TableColumnFlags::NONE, scaled(ui, 90.0));
        ui.table_setup_column_fixed_width("Status", TableColumnFlags::NONE, scaled(ui, 90.0));
        ui.table_headers_row();
        for ((idx, info), is_stale) in app.addon_registry_entries.iter().zip(&stale) {
            let mod_name = field(info, "mod", "<missing>");
            let editor_id = field(info, "editor_id", "-");
            let game = field(info, "game", "-");
            ui.table_next_row();
            let _color = is_stale.then(|| ui.push_style_color(StyleColor::Text, semantic_color(ui, "warning")));
            ui.table_set_column_index(0);
            if ui.selectable_config(format!("{idx}##addon_registry_{idx}")).selected(Some(*idx) == app.addon_registry_selected).build() {
                clicked = Some(*idx);
            }
            if ui.is_item_hovered() {
                let path = if mod_name == "<missing>" { mod_name.clone() } else { app.mods_dir.join(&mod_name).display().to_string() };
                let mut tip = format!("Mod: {mod_name}\nEditorID: {editor_id}\nGame: {game}\nPath: {path}");
                if *is_stale {
                    tip.push_str("\nStatus: stale (mod folder missing)");
                }
                ui.set_tooltip(tip);
            }
            let status = if *is_stale { "Stale" } else { "OK" };
            for (column, text) in [(1, mod_name.as_str()), (2, editor_id.as_str()), (3, game.as_str()), (4, status)] {
                ui.table_set_column_index(column);
                ui.text(text);
            }
        }
    });
    if clicked.is_some() {
        app.addon_registry_selected = clicked;
    }
}
