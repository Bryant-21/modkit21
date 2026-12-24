use ui_kit::dear_app::imgui::Ui;

use crate::app::SwfEditorApp;
use crate::document::Mode;

pub fn draw(ui: &Ui, app: &mut SwfEditorApp) {
    if app.core.document.mode == Mode::Binary {
        super::stage::draw_hierarchy(ui, app);
        return;
    }
    let _disabled = ui.begin_disabled_with_cond(!app.core.visual());
    let core = &mut app.core;
    if ui.button("+##add_layer") {
        core.push_undo("Add Layer");
        core.scene_mut().add_layer(None);
    }
    ui.same_line();
    if ui.button("-##del_layer") && core.scene().layers.len() > 1 {
        core.push_undo("Delete Layer");
        let active = core.scene().active_layer_index;
        core.scene_mut().remove_layer(active);
    }
    ui.separator();

    for i in (0..core.scene().layers.len()).rev() {
        // A context-menu action earlier in this loop can shrink the list.
        let Some(layer) = core.scene().layers.get(i) else { continue };
        let is_active = i == core.scene().active_layer_index;
        let (mut visible, locked, name, mut opacity) = (layer.visible, layer.locked, layer.name.clone(), layer.opacity as f32);

        if ui.checkbox(format!("##vis_{i}"), &mut visible) {
            core.push_undo("Layer visibility");
            core.scene_mut().layers[i].visible = visible;
        }
        ui.same_line();
        if ui.small_button(format!("{}##lock_{i}", if locked { "L" } else { "U" })) {
            core.push_undo("Lock layer");
            core.scene_mut().layers[i].locked = !locked;
        }
        ui.same_line();
        if ui.selectable_config(format!("{name}##layer_{i}")).selected(is_active).build() {
            core.scene_mut().active_layer_index = i;
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("layer_ctx_{i}"))) {
            let len = core.scene().layers.len();
            if ui.menu_item("Duplicate") {
                core.duplicate_layer(i);
            }
            if ui.menu_item("Delete") && len > 1 {
                core.push_undo("Delete Layer");
                core.scene_mut().remove_layer(i);
            }
            if ui.menu_item_enabled_selected("Move up", None::<&str>, false, i + 1 < len) {
                core.move_layer(i, true);
            }
            if ui.menu_item_enabled_selected("Move down", None::<&str>, false, i > 0) {
                core.move_layer(i, false);
            }
        }
        if is_active && ui.slider(format!("Opacity##layer_op_{i}"), 0.0, 1.0, &mut opacity) {
            core.push_undo("Layer opacity");
            if let Some(layer) = core.scene_mut().layers.get_mut(i) {
                layer.opacity = f64::from(opacity);
            }
        }
    }
}
