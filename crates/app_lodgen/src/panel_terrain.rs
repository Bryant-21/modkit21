use serde_json::{Map, Value, json};
use ui_kit::dear_app::imgui::Ui;

use crate::app::LodgenApp;
use crate::panels::common::{
    checkbox_setting, format_setting, section, size_combo, slider_float_default, slider_float_setting, slider_int_default,
    slider_int_setting,
};

const LEVEL_LABELS: [&str; 4] = ["LOD4", "LOD8", "LOD16", "LOD32"];
const SIZE_VALUES: [i64; 5] = [256, 512, 1024, 2048, 4096];
const OPTIMIZE_OPTIONS: [&str; 3] = ["Off", "On", "Depth"];

pub fn draw(ui: &Ui, app: &mut LodgenApp) {
    let t = section(&mut app.state.settings, "terrain");
    ui.text("Globals");
    slider_int_setting(ui, "Skirts##lodgen_terrain_skirts", t, "skirts", 0, 512);
    for (key, label) in [
        ("protect_cell_borders", "Protect Cell Borders##lodgen_terrain_pcb"),
        ("hide_quads", "Hide Quads##lodgen_terrain_hq"),
        ("underside", "Underside##lodgen_terrain_under"),
        ("heightmaps", "Heightmaps##lodgen_terrain_hm"),
        ("bake_normals", "Bake Normals##lodgen_terrain_bn"),
        ("bake_specular", "Bake Specular##lodgen_terrain_bs"),
    ] {
        checkbox_setting(ui, label, t, key, false);
    }
    slider_float_setting(ui, "Brightness##lodgen_terrain_bright", t, "brightness", -1.0, 1.0);
    slider_float_setting(ui, "Contrast##lodgen_terrain_contrast", t, "contrast", 0.0, 2.0);
    slider_float_setting(ui, "Vertex Color Intensity##lodgen_terrain_vci", t, "vertex_color_intensity", 0.0, 2.0);

    if let Some(Value::Array(gamma)) = t.get_mut("gamma")
        && gamma.len() == 3
    {
        for (i, ch) in ["R", "G", "B"].iter().enumerate() {
            let mut value = gamma[i].as_f64().unwrap_or(1.0) as f32;
            if ui.slider_config(format!("Gamma {ch}##lodgen_terrain_gamma_{i}"), 0.0, 2.0).build(&mut value) {
                gamma[i] = json!(value);
            }
        }
    }
    ui.separator();

    if let Some(_bar) = ui.tab_bar("##lodgen_terrain_levels")
        && let Some(Value::Array(levels)) = t.get_mut("levels")
    {
        for (i, label) in LEVEL_LABELS.iter().enumerate() {
            let Some(Value::Object(level)) = levels.get_mut(i) else { continue };
            if let Some(_tab) = ui.tab_item(format!("{label}##lodgen_terrain_lvl_{i}")) {
                draw_level(ui, i, level);
            }
        }
    }
}

fn draw_level(ui: &Ui, idx: usize, level: &mut Map<String, Value>) {
    let ns = format!("##lodgen_terrain_l{idx}");
    slider_float_default(ui, &format!("Quality{ns}_q"), level, "quality", 1.0, 50.0, 10.0);
    slider_int_default(ui, &format!("Max Vertices{ns}_mv"), level, "max_vertices", 0, 65535, 32767);

    // `optimize_unseen` is "Off" | "On" | {"Depth": d}.
    let (mut label, mut depth) = match level.get("optimize_unseen") {
        Some(Value::Object(o)) => ("Depth".to_string(), o.values().next().and_then(Value::as_f64).unwrap_or(2.0) as f32),
        Some(Value::String(s)) => (s.clone(), 2.0),
        None => ("Off".into(), 2.0),
        Some(other) => (other.to_string(), 2.0),
    };
    let mut opt_idx = OPTIMIZE_OPTIONS.iter().position(|o| *o == label).unwrap_or(0);
    if ui.combo_simple_string(format!("Optimize Unseen{ns}_ou"), &mut opt_idx, &OPTIMIZE_OPTIONS) {
        label = OPTIMIZE_OPTIONS[opt_idx].into();
    }
    if label == "Depth" {
        ui.slider_config(format!("Depth{ns}_oud"), 0.0, 10.0).build(&mut depth);
        level.insert("optimize_unseen".into(), json!({"Depth": depth}));
    } else {
        level.insert("optimize_unseen".into(), Value::String(label));
    }

    size_combo(ui, &format!("Diffuse Size{ns}_ds"), level, "diffuse_size", &SIZE_VALUES, 256, 0);
    format_setting(ui, &format!("Diffuse Format{ns}_df"), level, "diffuse_format", "Bc1");
    checkbox_setting(ui, &format!("Diffuse MipMap{ns}_dm"), level, "diffuse_mipmap", true);
    size_combo(ui, &format!("Normal Size{ns}_ns"), level, "normal_size", &SIZE_VALUES, 256, 0);
    format_setting(ui, &format!("Normal Format{ns}_nf"), level, "normal_format", "Bc1");
    checkbox_setting(ui, &format!("Normal MipMap{ns}_nm"), level, "normal_mipmap", true);
    slider_float_default(ui, &format!("Normal Rise{ns}_nr"), level, "normal_rise", 0.0, 4.0, 1.0);
}
