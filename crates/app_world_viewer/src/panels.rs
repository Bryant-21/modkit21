use mk_core::py_json::{float_repr, py_str};
use serde_json::Value;
use ui_kit::dear_app::imgui::Ui;

use crate::app::{GAMES, WorldViewerApp};

const LAYERS: [&str; 8] = [
    "Terrain",
    "Statics",
    "Static Collections",
    "Markers",
    "Water",
    "Lights",
    "Foliage",
    "Disabled Refs",
];
const SELECTION_KEYS: [&str; 9] = [
    "instance_id",
    "form_key",
    "base_form_key",
    "signature",
    "cell",
    "model_path",
    "source_plugin",
    "layer_form_key",
    "static_collection_parent",
];

fn int_field(ui: &Ui, label: &str, value: &mut i32) -> bool {
    ui.input_int(label, value)
}

pub fn world(ui: &Ui, app: &mut WorldViewerApp) {
    let s = &mut app.state;
    let mut idx = GAMES.iter().position(|g| *g == s.game).unwrap_or(0);
    if ui.combo_simple_string("Game##world_viewer_game", &mut idx, &GAMES) {
        s.game = GAMES[idx].into();
    }
    ui.input_text("Worldspace##world_viewer_worldspace", &mut s.worldspace).build();
    let mut plugins = s.plugin_paths.join(";");
    if ui.input_text("Plugins##world_viewer_plugins", &mut plugins).build() {
        s.plugin_paths = plugins.split(';').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect();
    }
    int_field(ui, "Min X##world_viewer_min_x", &mut s.bounds.min_x);
    int_field(ui, "Min Y##world_viewer_min_y", &mut s.bounds.min_y);
    int_field(ui, "Max X##world_viewer_max_x", &mut s.bounds.max_x);
    int_field(ui, "Max Y##world_viewer_max_y", &mut s.bounds.max_y);

    if ui.button("List Worldspaces##world_viewer_list_worldspaces") {
        app.load_worldspaces();
    }
    ui.same_line();
    if ui.button("Load##world_viewer_load_scene") {
        app.load_scene();
    }
    let s = &mut app.state;
    if !s.worldspaces.is_empty() {
        let mut idx = s.worldspaces.iter().position(|w| *w == s.worldspace).unwrap_or(0);
        if ui.combo_simple_string("Known##world_viewer_known_worldspaces", &mut idx, &s.worldspaces) {
            s.worldspace = s.worldspaces[idx].clone();
        }
    }
    if !s.error_message.is_empty() {
        ui.text_wrapped(&s.error_message);
    }
}

pub fn layers(ui: &Ui, app: &mut WorldViewerApp) {
    let r = &mut app.state.settings;
    let flags: [(&str, &mut bool); 8] = [
        ("include_terrain", &mut r.include_terrain),
        ("include_statics", &mut r.include_statics),
        ("include_static_collections", &mut r.include_static_collections),
        ("include_markers", &mut r.include_markers),
        ("include_water", &mut r.include_water),
        ("include_lights", &mut r.include_lights),
        ("include_foliage", &mut r.include_foliage),
        ("include_disabled_refs", &mut r.include_disabled_refs),
    ];
    for (label, (attr, value)) in LAYERS.iter().zip(flags) {
        ui.checkbox(format!("{label}##world_viewer_{attr}"), value);
    }
}

pub fn render(ui: &Ui, app: &mut WorldViewerApp) {
    let s = &mut app.state;
    ui.input_text("Output##world_viewer_render_output", &mut s.render_output_path).build();
    if ui.input_int("Width##world_viewer_render_width", &mut s.render_width) {
        s.render_width = s.render_width.max(1);
    }
    if ui.input_int("Height##world_viewer_render_height", &mut s.render_height) {
        s.render_height = s.render_height.max(1);
    }
    if ui.button("Render Current View##world_viewer_render") {
        app.render_requested = true;
    }
}

pub fn selection(ui: &Ui, app: &mut WorldViewerApp) {
    let mut selected = app.state.selected_instance_id.unwrap_or(0) as i32;
    if ui.input_int("Instance##world_viewer_selected_instance", &mut selected) {
        app.select_instance((selected > 0).then_some(selected as u64));
    }
    let Some(Value::Object(data)) = app.state.selected_report.as_ref().map(|r| &r.data) else { return };
    for key in SELECTION_KEYS {
        match data.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if s.is_empty() => {}
            Some(value) => ui.text(format!("{key}: {}", py_str(value))),
        }
    }
}

pub fn stats(ui: &Ui, app: &WorldViewerApp) {
    let s = &app.state;
    if let Some(report) = s.stats_report.as_ref().or(s.last_report.as_ref()) {
        for (key, value) in &report.counts {
            ui.text(format!("{key}: {value}"));
        }
        for (key, value) in &report.timings_ms {
            ui.text(format!("{key}: {} ms", float_repr(*value)));
        }
    }
    for warning in &s.warnings {
        ui.text_wrapped(format!("{}: {}", warning.code, warning.message));
    }
}

/// The Viewport window without a GPU scene: the visible-batch summary (the preview render runs here too).
pub fn viewport(ui: &Ui, app: &mut WorldViewerApp) {
    if std::mem::take(&mut app.render_requested) {
        app.render_current_view();
    }
    let summary = app.viewport_summary();
    let b = summary.bounds;
    let title = if summary.worldspace.is_empty() { "Unloaded" } else { &summary.worldspace };
    ui.text(format!("{title}  [{}, {}] to [{}, {}]", b.min_x, b.min_y, b.max_x, b.max_y));
    ui.separator();
    for batch in &summary.batches {
        if let Value::Object(batch) = batch {
            let kind = batch.get("kind").map_or("batch".into(), py_str);
            let count = batch.get("instance_count").map_or("0".into(), py_str);
            ui.text(format!("{kind}: {count}"));
        }
    }
    if let Some((_, v)) = summary.counts.iter().find(|(k, _)| k == "visible_instances") {
        ui.text(format!("visible_instances: {v}"));
    }
    if let Some((_, v)) = summary.timings_ms.iter().find(|(k, _)| k == "culling") {
        ui.text(format!("culling: {} ms", float_repr(*v)));
    }
    if !summary.error_message.is_empty() {
        ui.text_wrapped(&summary.error_message);
    }
}
