use ui_kit::dear_app::imgui::Ui;

use crate::app::LodgenApp;
use crate::panels::common::{checkbox_setting, section, size_combo, slider_float_default};

const BILLBOARD_SIZES: [i64; 4] = [512, 1024, 2048, 4096];

pub fn draw(ui: &Ui, app: &mut LodgenApp) {
    let trees = section(&mut app.state.settings, "trees");
    checkbox_setting(ui, "Trees 3D##lodgen_tree_3d", trees, "trees_3d", true);
    checkbox_setting(ui, "Generate Billboards##lodgen_tree_gb", trees, "generate_billboards", false);
    size_combo(ui, "Billboard Atlas Size##lodgen_tree_bas", trees, "billboard_atlas_size", &BILLBOARD_SIZES, 2048, 2);
    slider_float_default(ui, "Billboard Brightness##lodgen_tree_bb", trees, "billboard_brightness", 0.0, 2.0, 1.0);
}
