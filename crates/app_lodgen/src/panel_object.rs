use ui_kit::dear_app::imgui::Ui;

use crate::app::LodgenApp;
use crate::panels::common::{checkbox_setting, format_setting, section, size_combo, slider_float_setting, slider_int_setting};

const ATLAS_SIZES: [i64; 4] = [1024, 2048, 4096, 8192];

pub fn draw(ui: &Ui, app: &mut LodgenApp) {
    let obj = section(&mut app.state.settings, "objects");
    checkbox_setting(ui, "Build Atlas##lodgen_obj_ba", obj, "build_atlas", true);
    size_combo(ui, "Atlas Size##lodgen_obj_as", obj, "atlas_size", &ATLAS_SIZES, 4096, 2);
    checkbox_setting(ui, "Native Mip Flooding##lodgen_obj_mip_flood", obj, "atlas_mip_flooding", false);
    slider_float_setting(ui, "UV Range##lodgen_obj_uvr", obj, "uv_range", 1.0, 2.0);
    format_setting(ui, "Diffuse Format##lodgen_obj_df", obj, "diffuse_format", "Bc2");
    format_setting(ui, "Normal Format##lodgen_obj_nf", obj, "normal_format", "Bc1");
    format_setting(ui, "Specular Format##lodgen_obj_sf", obj, "specular_format", "Bc5");
    slider_int_setting(ui, "Max Tile Size##lodgen_obj_mts", obj, "max_tile_size", 1, 4096);
    slider_int_setting(ui, "Alpha Threshold##lodgen_obj_at", obj, "alpha_threshold", 0, 255);
    for (key, label) in [
        ("use_alpha_threshold", "Use Alpha Threshold##lodgen_obj_uat"),
        ("use_backlight", "Use Backlight##lodgen_obj_ubl"),
        ("no_vertex_colors", "No Vertex Colors##lodgen_obj_nvc"),
        ("no_tangents", "No Tangents##lodgen_obj_nt"),
        ("remove_unseen_faces", "Remove Unseen Faces##lodgen_obj_ruf"),
    ] {
        checkbox_setting(ui, label, obj, key, false);
    }
}
