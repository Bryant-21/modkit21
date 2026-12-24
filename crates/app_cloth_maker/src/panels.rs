use std::collections::BTreeMap;

use renderer::lighting::{LightType, ScenePreset};
use serde_json::Value;
use ui_kit::dear_app::imgui::{NumericFormat, SliderFlags, StyleColor, Ui};
use ui_kit::markdown::Markdown;
use ui_kit::widgets::{expandable_section, scaled, semantic_color};

use crate::app::ClothMakerApp;
use crate::edit::{BRUSH_MODES, MATERIAL_PRESETS, PARAM_PRESETS, RegionBrush, TOPOLOGY_PRESETS};

fn short_class(class: &str) -> String {
    class.replace("hcl", "").replace("ConstraintSet", "")
}

fn len(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

fn disabled(ui: &Ui, text: impl AsRef<str>) {
    colored(ui, ui.style_color(StyleColor::TextDisabled), text);
}

fn colored(ui: &Ui, color: [f32; 4], text: impl AsRef<str>) {
    let _color = ui.push_style_color(StyleColor::Text, color);
    ui.text_wrapped(text.as_ref());
}

fn keep_label_visible(ui: &Ui, label: &str) {
    let visible = label.split("##").next().unwrap_or("");
    let reserved = ui.calc_text_size(visible)[0] + ui.clone_style().item_inner_spacing()[0];
    let avail = ui.content_region_avail()[0];
    if ui.window_size()[0] * 0.65 + reserved > avail {
        ui.set_next_item_width((avail - reserved).max(scaled(ui, 60.0)));
    }
}

fn same_line_fit(ui: &Ui, label: &str) {
    ui.same_line();
    let width = ui.calc_text_size(label)[0] + ui.clone_style().frame_padding()[0] * 2.0;
    if ui.content_region_avail()[0] < width {
        ui.new_line();
    }
}

// Ctrl+click typing is clamped too: the native setters get only in-range values.
fn slider(ui: &Ui, label: &str, lo: f32, hi: f32, fmt: &str, v: &mut f32) -> bool {
    keep_label_visible(ui, label);
    ui.slider_config(label, lo, hi)
        .display_format(NumericFormat::new(fmt).expect("static printf format"))
        .flags(SliderFlags::ALWAYS_CLAMP)
        .build(v)
}

fn islider(ui: &Ui, label: &str, lo: i32, hi: i32, v: &mut i32) -> bool {
    keep_label_visible(ui, label);
    ui.slider_config(label, lo, hi).flags(SliderFlags::ALWAYS_CLAMP).build(v)
}

fn leaf(ui: &Ui, label: &str) {
    if let Some(t) = ui.tree_node_config(label).leaf(true).push() {
        t.pop();
    }
}

pub fn draw_cloth_tree(ui: &Ui, app: &mut ClothMakerApp) {
    let scene = &mut app.scene;
    if !scene.loaded() {
        disabled(ui, "No cloth data loaded.");
        return;
    }
    let Some(json) = scene.cloth_json.clone() else {
        ui.text("No cloth JSON available.");
        return;
    };
    let name = json["name"].as_str().unwrap_or("");
    let Some(root) = ui.tree_node_config(format!("ClothData: \"{name}\"")).default_open(true).push() else {
        return;
    };
    for (idx, scd) in json["sim_cloths"].as_array().into_iter().flatten().enumerate() {
        let scd_name = scd["name"].as_str().filter(|s| !s.is_empty()).map_or(format!("sim_cloth_{idx}"), str::to_owned);
        let node = ui
            .tree_node_config(format!("SimClothData[{idx}]: \"{scd_name}\""))
            .default_open(true)
            .selected(idx == scene.selected_sim_cloth_idx)
            .push();
        let Some(node) = node else { continue };
        if ui.is_item_clicked() {
            scene.selected_sim_cloth_idx = idx;
            scene.extract_overlay_data();
        }
        let n = len(&scd["particles"]);
        let fixed = len(&scd["fixed_particle_indices"]);
        if let Some(t) = ui.tree_node(format!("Particles ({n})")) {
            leaf(ui, &format!("Fixed: {fixed}"));
            leaf(ui, &format!("Movable: {}", n as i64 - fixed as i64));
            t.pop();
        }
        let sets = scd["constraint_sets"].as_array().cloned().unwrap_or_default();
        if let Some(t) = ui.tree_node(format!("Constraints ({} sets)", sets.len())) {
            for cs in &sets {
                let cn = short_class(cs["class_name"].as_str().unwrap_or(""));
                leaf(ui, &format!("{cn} ({} links)", cs["link_count"].as_u64().unwrap_or(0)));
            }
            t.pop();
        }
        let cols = scd["collidables"].as_array().cloned().unwrap_or_default();
        if let Some(t) = ui.tree_node(format!("Collidables ({})", cols.len())) {
            for col in &cols {
                let shape = col["shape_class"].as_str().unwrap_or("?").replace("hcl", "").replace("Shape", "");
                leaf(ui, &format!("{shape}: {}", col["name"].as_str().unwrap_or("")));
            }
            t.pop();
        }
        node.pop();
    }
    root.pop();
}

pub fn draw_viewer(ui: &Ui, app: &mut ClothMakerApp) {
    if app.scene.loaded() {
        draw_cloth_info(ui, app);
    }
    let ss = &mut app.scene_settings;
    ui.spacing();
    ui.separator_with_text("Scene");
    let mut bg = [0, 1, 2].map(|i| ss.bg_color.get(i).copied().unwrap_or(0.0) as f32);
    if ui.color_edit3("Background##cm", &mut bg) {
        ss.bg_color = bg.map(f64::from).to_vec();
    }
    ui.checkbox("Show Grid##cm", &mut ss.grid_visible);
    ui.spacing();
    ui.separator_with_text("Mesh");
    ui.set_next_item_width(scaled(ui, 150.0));
    slider(ui, "Mesh Opacity##cm", 0.0, 1.0, "%.2f", &mut app.toggles.mesh_alpha);
    ui.spacing();
    ui.separator_with_text("Textures");
    let t = &mut app.toggles;
    ui.checkbox("Diffuse##cm", &mut t.diffuse);
    ui.checkbox("Normal Map##cm", &mut t.normal);
    ui.checkbox("Specular##cm", &mut t.specular);
    ui.checkbox("Env Map##cm", &mut t.env_map);
    ui.spacing();
    ui.separator_with_text("Lighting");
    let ss = &mut app.scene_settings;
    let presets = ScenePreset::ALL;
    let mut idx = presets.iter().position(|p| p.name() == ss.lighting_preset).unwrap_or(0);
    ui.set_next_item_width(scaled(ui, 150.0));
    if ui.combo_simple_string("Preset##cm", &mut idx, &["Studio", "Dramatic", "Outdoor"]) {
        ss.lighting_preset = presets[idx].name().into();
    }
    let types = LightType::ALL;
    let mut lt = types.iter().position(|t| t.name() == ss.light_type).unwrap_or(0);
    let labels: Vec<&str> = types.iter().map(|t| t.label()).collect();
    ui.set_next_item_width(scaled(ui, 150.0));
    if ui.combo_simple_string("Light Type##cm", &mut lt, &labels) {
        ss.light_type = types[lt].name().into();
    }
    ui.set_next_item_width(scaled(ui, 150.0));
    slider(ui, "Exposure##cm", 0.1, 8.0, "%.2f", &mut app.exposure);
    ui.spacing();
    let keys = ["3dsmax", "blender", "default"];
    let ss = &mut app.scene_settings;
    let mut nav = keys.iter().position(|k| *k == ss.nav_style).unwrap_or(0);
    ui.set_next_item_width(scaled(ui, 150.0));
    if ui.combo_simple_string(
        "Navigation##cm",
        &mut nav,
        &["3ds Max  (Alt+MMB=orbit)", "Blender  (MMB=orbit)", "Default  (Ctrl+LMB=orbit)"],
    ) {
        ss.nav_style = keys[nav].into();
    }
    if app.scene.loaded() {
        ui.spacing();
        ui.separator_with_text("File");
        ui.text_wrapped(&app.scene.nif_path);
    }
}

fn draw_cloth_info(ui: &Ui, app: &mut ClothMakerApp) {
    let scene = &mut app.scene;
    let json = scene.cloth_json.clone().unwrap_or(Value::Null);
    ui.separator_with_text("Cloth Info");
    ui.text(format!("Name: {}", json["name"].as_str().unwrap_or("")));
    ui.text(format!("Sim cloths: {}", len(&json["sim_cloths"])));
    if let Some(scd) = scene.active_sim_cloth().cloned() {
        ui.spacing();
        ui.text(format!("Particles: {}", len(&scd["particles"])));
        ui.text(format!("  Fixed: {}", len(&scd["fixed_particle_indices"])));
        ui.text(format!("Constraints: {}", scene.constraint_links.len()));
        for cs in scd["constraint_sets"].as_array().into_iter().flatten() {
            let count = cs["link_count"].as_u64().unwrap_or(len(&cs["links"]) as u64);
            ui.text(format!("  {}: {count}", short_class(cs["class_name"].as_str().unwrap_or(""))));
        }
        ui.text(format!("Collidables: {}", len(&scd["collidables"])));
        ui.text(format!("  Capsules: {}", scene.capsules.len()));
        ui.text(format!("  Spheres: {}", scene.spheres.len()));
    }
    ui.spacing();
    ui.text(format!("Operators: {}", len(&json["operators"])));
    ui.text(format!("States: {}", len(&json["cloth_states"])));
    ui.spacing();
    ui.separator_with_text("Display");
    ui.checkbox("Particles", &mut scene.show_particles);
    ui.checkbox("Constraints", &mut scene.show_constraints);
    ui.checkbox("Capsules", &mut scene.show_capsules);
    ui.checkbox("Pin markers", &mut scene.show_pins);
}

pub fn draw_params(ui: &Ui, app: &mut ClothMakerApp) {
    if !app.ensure_params() {
        disabled(ui, "No cloth loaded. Import a NIF first.");
        return;
    }
    ui.separator_with_text("Material Presets");
    for (i, preset) in PARAM_PRESETS.iter().enumerate() {
        let _c = (app.params.selected_preset == Some(i)).then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
        if ui.button(format!("{}##{i}", preset.0)) {
            app.apply_param_preset(i);
        }
        if (i + 1) % 4 != 0 {
            ui.same_line();
        }
    }
    let p = &mut app.params;
    ui.spacing();
    ui.separator_with_text("Particles");
    slider(ui, "Mass", 0.001, 0.5, "%.4f", &mut p.mass);
    slider(ui, "Radius", 0.1, 10.0, "%.2f", &mut p.particle_radius);
    slider(ui, "Friction", 0.0, 1.0, "%.3f", &mut p.friction);
    ui.spacing();
    ui.separator_with_text("Constraints");
    slider(ui, "Standard Stiffness", 0.01, 5.0, "%.2fx", &mut p.stiffness_scale);
    slider(ui, "Stretch Stiffness", 0.01, 5.0, "%.2fx", &mut p.stretch_stiffness_scale);
    slider(ui, "Bend Stiffness", 0.01, 5.0, "%.2fx", &mut p.bend_stiffness_scale);
    disabled(ui, "Scale factors relative to current values");
    ui.spacing();
    ui.separator_with_text("Simulation");
    slider(ui, "Gravity Z", -2000.0, 0.0, "%.1f", &mut p.gravity_z);
    slider(ui, "Damping", 0.990, 1.0, "%.6f", &mut p.damping);
    slider(ui, "Collision Tolerance", 0.1, 50.0, "%.2f", &mut p.collision_tolerance);
    islider(ui, "Substeps", 1, 10, &mut p.substeps);
    islider(ui, "Solver Iterations", 1, 10, &mut p.iterations);
    ui.spacing();
    ui.separator_with_text("Capsules");
    let count = p.summary.as_ref().and_then(|s| s["capsule_count"].as_u64()).unwrap_or(0);
    ui.text(format!("Capsules: {count}"));
    slider(ui, "Radius Scale", 0.1, 3.0, "%.2fx", &mut p.capsule_radius_scale);
    disabled(ui, "Scale factor for all capsule radii");
    ui.spacing();
    ui.separator();
    ui.spacing();
    if ui.button_with_size("Apply Changes", [-1.0, scaled(ui, 30.0)]) {
        app.apply_params();
    }
    ui.spacing();
    disabled(ui, "Changes modify the in-memory cloth graph.");
    disabled(ui, "Export NIF to save to disk.");
}

pub fn draw_preview(ui: &Ui, app: &mut ClothMakerApp) {
    if !app.scene.loaded() {
        disabled(ui, "No cloth loaded. Import a NIF first.");
        return;
    }
    ui.separator_with_text("Playback");
    if app.preview.playing {
        if ui.button_with_size("Pause", [scaled(ui, 80.0), 0.0]) {
            app.preview.playing = false;
        }
    } else if ui.button_with_size("Play", [scaled(ui, 80.0), 0.0]) && app.preview.ensure_solver(&app.scene) {
        app.preview.playing = true;
    }
    ui.same_line();
    if ui.button_with_size("Step", [scaled(ui, 80.0), 0.0]) && app.preview.ensure_solver(&app.scene) {
        app.step_preview();
    }
    ui.same_line();
    if ui.button_with_size("Reset", [scaled(ui, 80.0), 0.0]) {
        app.reset_preview();
    }
    ui.same_line();
    if ui.button_with_size("Rebuild", [scaled(ui, 80.0), 0.0]) {
        app.rebuild_preview();
    }
    ui.spacing();
    ui.separator_with_text("Solver");
    let c = &mut app.preview.config;
    islider(ui, "Substeps##preview", 1, 16, &mut c.substeps);
    islider(ui, "Constraint Iterations##preview", 1, 20, &mut c.constraint_iters);
    slider(ui, "Gravity Z##preview", -2000.0, 0.0, "%.1f", &mut c.gravity_z);
    slider(ui, "Damping##preview", 0.9, 1.0, "%.4f", &mut c.damping);
    ui.separator_with_text("Wind");
    for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
        slider(ui, &format!("Wind {axis}##preview"), -500.0, 500.0, "%.1f", &mut c.wind[i]);
    }
    ui.spacing();
    ui.separator_with_text("Display");
    if ui.checkbox("Deform Mesh", &mut app.deform_mesh_enabled) && !app.deform_mesh_enabled {
        app.reset_mesh_deformation();
    }
    ui.checkbox("Show Velocity Arrows", &mut app.preview.show_velocities);
    if app.preview.show_velocities {
        slider(ui, "Arrow Scale", 0.001, 0.5, "%.3f", &mut app.preview.velocity_scale);
    }
    ui.spacing();
    ui.separator_with_text("Statistics");
    let pv = &app.preview;
    if let Some(solver) = &pv.solver {
        ui.text(format!("Particles: {}", solver.num_particles));
        ui.text(format!("Frame: {}", pv.frame_count));
        ui.text(format!("Step time: {:.1} ms", pv.step_ms));
        if !pv.fps_samples.is_empty() {
            let avg = pv.fps_samples.iter().sum::<f64>() / pv.fps_samples.len() as f64;
            if avg > 0.0 {
                let fps = 1000.0 / avg;
                ui.text(format!("Solver FPS: {fps:.0}"));
                ui.same_line();
                let (role, badge) = if fps >= 50.0 {
                    ("success", "[OK]")
                } else if fps >= 30.0 {
                    ("warning", "[SLOW]")
                } else {
                    ("error", "[TOO SLOW]")
                };
                colored(ui, semantic_color(ui, role), badge);
            }
        }
        if solver.positions.iter().flatten().any(|v| v.is_nan()) {
            colored(ui, semantic_color(ui, "error"), "WARNING: NaN detected in positions!");
        }
    } else {
        disabled(ui, "Solver not initialized");
        disabled(ui, "Click Play or Step to start");
    }
    if app.preview.playing {
        app.step_preview();
    }
}

pub fn draw_templates(ui: &Ui, app: &mut ClothMakerApp) {
    app.load_template_registry();
    if app.templates.templates.is_empty() {
        disabled(ui, "No cloth templates available.");
        ui.spacing();
        disabled(ui, 
            "Templates will appear here once the template\nlibrary is installed.",
        );
        return;
    }
    ui.separator_with_text("Template Library");
    let mut categories: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, t) in app.templates.templates.iter().enumerate() {
        categories.entry(t.category.clone()).or_default().push(i);
    }
    for (cat, ids) in &categories {
        if let Some(node) = ui.tree_node(format!("{cat} ({})", ids.len())) {
            for &i in ids {
                let t = &app.templates;
                if ui.selectable_config(format!("{}##{i}", t.templates[i].name)).selected(t.selected_idx == Some(i)).build() {
                    let t = &mut app.templates;
                    t.selected_idx = Some(i);
                    t.apply_error.clear();
                    t.apply_success.clear();
                }
            }
            node.pop();
        }
    }
    ui.spacing();
    match app.templates.selected_idx.and_then(|i| app.templates.templates.get(i)) {
        Some(t) => {
            ui.separator_with_text("Details");
            ui.text(format!("Name: {}", t.name));
            ui.text_wrapped(format!("Description: {}", t.description));
            ui.text(format!("Category: {}", t.category));
            ui.text(format!("Particles: {}", t.particle_count));
        }
        None => disabled(ui, "Select a template above"),
    }
    ui.spacing();
    ui.separator_with_text("Parent Bone");
    if !app.scene.loaded() {
        disabled(ui, "Import a NIF first to select parent bone");
    } else {
        app.load_template_bones();
        if app.templates.bone_names.is_empty() {
            disabled(ui, "No bones found in NIF");
        } else {
            let t = &mut app.templates;
            ui.combo_simple_string("Parent Bone##template", &mut t.selected_bone_idx, &t.bone_names);
        }
    }
    ui.spacing();
    ui.separator();
    ui.spacing();
    let can_apply = app.templates.selected_idx.is_some() && app.scene.loaded();
    {
        let _d = ui.begin_disabled_with_cond(!can_apply);
        if ui.button_with_size("Apply Template", [-1.0, scaled(ui, 30.0)]) {
            app.apply_template();
        }
    }
    if !app.templates.apply_error.is_empty() {
        colored(ui, semantic_color(ui, "error"), format!("Error: {}", app.templates.apply_error));
    }
    if !app.templates.apply_success.is_empty() {
        colored(ui, semantic_color(ui, "success"), &app.templates.apply_success);
    }
    ui.spacing();
    disabled(ui, "Applies template to the loaded NIF mesh.");
    disabled(ui, "Export NIF to save the result.");
}

pub fn draw_cloth_area(ui: &Ui, app: &mut ClothMakerApp) {
    if app.trishape_infos.is_empty() {
        disabled(ui, "Import a NIF mesh first.");
        return;
    }
    let ids: Vec<(usize, String)> = app
        .trishape_infos
        .iter()
        .map(|i| (i.block_index, format!("{}  ({}v, {}t)", i.name, i.num_vertices, i.num_triangles)))
        .collect();
    for (id, _) in &ids {
        app.cloth_area.selected.entry(*id).or_insert(false);
        app.cloth_area.excluded.entry(*id).or_insert(false);
    }
    disabled(ui, "Pick shapes to include in the cloth area, and shapes to\nexclude from brush painting.");
    ui.spacing();
    ui.separator_with_text("Include in Cloth Area");
    disabled(ui, "Check shapes, then click 'Use as Cloth Area' or 'Add to Cloth Area'.");
    let h = scaled(ui, 120.0).max(ui.content_region_avail()[1] * 0.45);
    ui.child_window("##trishape_include_list").size([0.0, h]).border(true).build(ui, || {
        for (id, label) in &ids {
            ui.checkbox(format!("{label}##inc_{id}"), app.cloth_area.selected.get_mut(id).expect("synced"));
        }
    });
    let any = ids.iter().any(|(id, _)| app.cloth_area.selected[id]);
    {
        let _d = ui.begin_disabled_with_cond(!any);
        let half = (ui.content_region_avail()[0] - ui.clone_style().item_spacing()[0]) / 2.0;
        if ui.button_with_size("Use as Cloth Area", [half, 0.0]) {
            app.apply_cloth_area_include(true);
        }
        ui.set_item_tooltip("Replace current cloth area with the checked shapes");
        ui.same_line();
        if ui.button_with_size("Add to Cloth Area", [half, 0.0]) {
            app.apply_cloth_area_include(false);
        }
        ui.set_item_tooltip("Add the checked shapes to the existing cloth area");
    }
    let set_all = |map: &mut std::collections::HashMap<usize, bool>, v: bool| ids.iter().for_each(|(id, _)| {
        map.insert(*id, v);
    });
    if ui.button("All##inc") {
        set_all(&mut app.cloth_area.selected, true);
    }
    ui.same_line();
    if ui.button("None##inc") {
        set_all(&mut app.cloth_area.selected, false);
    }
    ui.spacing();
    ui.separator();
    ui.spacing();
    ui.separator_with_text("Exclude from Painting");
    disabled(ui, "Checked shapes will NOT be affected by the Region or Pin brush.");
    let h = scaled(ui, 120.0).max(ui.content_region_avail()[1] - scaled(ui, 40.0));
    ui.child_window("##trishape_exclude_list").size([0.0, h]).border(true).build(ui, || {
        for (id, label) in &ids {
            ui.checkbox(format!("{label}##exc_{id}"), app.cloth_area.excluded.get_mut(id).expect("synced"));
        }
    });
    if ui.button("All##exc") {
        set_all(&mut app.cloth_area.excluded, true);
    }
    ui.same_line();
    if ui.button("None##exc") {
        set_all(&mut app.cloth_area.excluded, false);
    }
}

pub fn draw_region(ui: &Ui, app: &mut ClothMakerApp) {
    if app.nif_file.is_none() {
        disabled(ui, "Import a NIF mesh first.");
        ui.spacing();
        disabled(ui, "Use File > Import NIF to load a mesh,\nthen paint cloth regions here.");
        return;
    }
    disabled(ui, "Use the Cloth Area panel to pick or exclude mesh parts.");
    ui.spacing();
    ui.separator_with_text("Cloth Target Shape");
    if app.trishape_infos.is_empty() {
        disabled(ui, "No BSTriShape in NIF");
    } else {
        let labels: Vec<String> = app.trishape_infos.iter().map(|i| format!("{} ({}v)", i.name, i.num_vertices)).collect();
        let mut cur = app
            .trishape_infos
            .iter()
            .position(|i| Some(i.block_index) == app.cloth_target_shape_id)
            .unwrap_or(0);
        if ui.combo_simple_string("Shape##cloth_target", &mut cur, &labels) {
            app.cloth_target_shape_id = Some(app.trishape_infos[cur].block_index);
        }
        disabled(ui, "On Export, this shape is skinned to cluster bones\nand promoted to BSSubIndexTriShape.");
    }
    ui.spacing();
    draw_region_brush(ui, app);
    ui.spacing();
    let r = &mut app.region;
    ui.separator_with_text("Cloth Area Status");
    let (tris, pins) = (r.triangles.len(), r.pins.len());
    if tris > 0 {
        ui.text(format!("Cloth triangles: {tris}"));
    } else {
        colored(ui, semantic_color(ui, "warning"), "No cloth area set — select shapes above or paint with brush");
    }
    if pins > 0 {
        ui.text(format!("Pin vertices: {pins}"));
    } else {
        disabled(ui, "No pins painted (optional — auto-detected from top edge)");
    }
    if tris > 0 {
        disabled(ui, format!("Estimated particles: ~{}", 3.max(tris / 2)));
    }
    ui.spacing();
    ui.separator_with_text("Topology");
    let names: Vec<&str> = TOPOLOGY_PRESETS.iter().map(|t| t.0).collect();
    ui.combo_simple_string("Preset##topology", &mut r.topology_idx, &names);
    if let Some((_, desc)) = TOPOLOGY_PRESETS.get(r.topology_idx) {
        disabled(ui, desc);
    }
    ui.spacing();
    ui.separator_with_text("Material");
    ui.combo_simple_string("Preset##material", &mut r.material_idx, &MATERIAL_PRESETS);
    ui.spacing();
    ui.separator();
    ui.spacing();
    {
        let _d = ui.begin_disabled_with_cond(r.triangles.is_empty());
        if ui.button_with_size("Generate Cloth", [-1.0, scaled(ui, 30.0)]) {
            app.generate_cloth();
        }
    }
    let r = &app.region;
    if !r.generate_error.is_empty() {
        ui.spacing();
        colored(ui, semantic_color(ui, "error"), format!("Error: {}", r.generate_error));
    }
    if !r.generate_success.is_empty() {
        ui.spacing();
        colored(ui, semantic_color(ui, "success"), &r.generate_success);
    }
    ui.spacing();
    disabled(ui, "Generates constraints, bones, capsules,");
    disabled(ui, "and skin weights from the painted region.");
}

fn draw_region_brush(ui: &Ui, app: &mut ClothMakerApp) {
    ui.separator_with_text("Brush");
    if ui.checkbox("Enable Brush##region_brush", &mut app.region.brush_active) && app.region.brush_active {
        app.authoring.brush_active = false;
    }
    ui.set_item_tooltip("Toggle viewport brush painting (LMB to paint)");
    let r = &mut app.region;
    if !r.brush_active {
        disabled(ui, "Enable brush to paint on the mesh.");
        return;
    }
    for (mode, label, color, tip) in [
        (RegionBrush::Region, "Region Brush", [0.2, 0.5, 0.7, 1.0], "Paint triangles as cloth region (LMB to add, Shift+LMB to erase)"),
        (RegionBrush::Pin, "Pin Brush", [0.7, 0.5, 0.2, 1.0], "Paint vertices as fixed/pinned (attach points)"),
    ] {
        if mode == RegionBrush::Pin {
            ui.same_line();
        }
        {
            let _c = (r.brush_mode == mode).then(|| ui.push_style_color(StyleColor::Button, color));
            if ui.button_with_size(label, [scaled(ui, 120.0), 0.0]) {
                r.brush_mode = mode;
            }
        }
        ui.set_item_tooltip(tip);
    }
    disabled(ui, "Shift+LMB to erase");
    slider(ui, "Radius##region_brush", 1.0, 50.0, "%.1f", &mut r.brush_radius);
    slider(ui, "Strength##region_brush", 0.1, 1.0, "%.2f", &mut r.brush_strength);
    if ui.button("Clear Cloth Area") {
        app.push_undo("Clear cloth area");
        let r = &mut app.region;
        r.triangles.clear();
        r.generate_error.clear();
        r.generate_success.clear();
    }
    same_line_fit(ui, "Clear Pins");
    if ui.button("Clear Pins") {
        app.push_undo("Clear pins");
        app.region.pins.clear();
    }
    same_line_fit(ui, "Select All");
    if ui.button("Select All") {
        app.select_all_triangles();
    }
}

pub fn draw_authoring(ui: &Ui, app: &mut ClothMakerApp) {
    if !app.scene.loaded() {
        disabled(ui, "No cloth loaded. Import a NIF first.");
        ui.spacing();
        disabled(ui, "Power-user authoring tools will appear here.");
        return;
    }
    draw_cloth_graph(ui, app);
    ui.spacing();
    draw_selection(ui, app);
    ui.spacing();
    draw_capsule_tool(ui, app);
    ui.spacing();
    draw_vertex_brush(ui, app);
    ui.spacing();
    ui.separator();
    ui.spacing();
    if ui.button_with_size("Validate Bake (in-memory)##auth", [-1.0, scaled(ui, 30.0)]) {
        app.bake();
    }
    ui.set_item_tooltip(
        "Sanity-check: re-serialize the current cloth graph to HKX bytes\nin memory. Does NOT modify any file.\n\nTo write cloth into the NIF on disk, use File > Export NIF.",
    );
    let a = &app.authoring;
    if !a.bake_error.is_empty() {
        ui.spacing();
        colored(ui, semantic_color(ui, "error"), format!("Bake error: {}", a.bake_error));
    }
    if !a.bake_success.is_empty() {
        ui.spacing();
        colored(ui, semantic_color(ui, "success"), &a.bake_success);
    }
}

fn draw_cloth_graph(ui: &Ui, app: &ClothMakerApp) {
    ui.separator_with_text("Cloth Graph");
    let Some(json) = &app.scene.cloth_json else { return };
    let ops = json["operators"].as_array().cloned().unwrap_or_default();
    if let Some(t) = ui.tree_node_config(format!("Operators ({})##auth", ops.len())).default_open(true).push() {
        for (i, op) in ops.iter().enumerate() {
            leaf(ui, &format!("{i}: {}##auth_op_{i}", op["class_name"].as_str().unwrap_or("").replace("hcl", "")));
        }
        t.pop();
    }
    let Some(scd) = app.scene.active_sim_cloth() else { return };
    let sets = scd["constraint_sets"].as_array().cloned().unwrap_or_default();
    if let Some(t) = ui.tree_node(format!("Constraints ({})##auth", sets.len())) {
        for (i, cs) in sets.iter().enumerate() {
            let count = cs["link_count"].as_u64().unwrap_or(len(&cs["links"]) as u64);
            leaf(ui, &format!("{} ({count} links)##auth_cs_{i}", short_class(cs["class_name"].as_str().unwrap_or(""))));
        }
        t.pop();
    }
    let cols = scd["collidables"].as_array().cloned().unwrap_or_default();
    if let Some(t) = ui.tree_node(format!("Collidables ({})##auth", cols.len())) {
        for (i, col) in cols.iter().enumerate() {
            let label = col["name"].as_str().filter(|s| !s.is_empty()).map_or(format!("collidable_{i}"), str::to_owned);
            leaf(ui, &format!("{label}##auth_col_{i}"));
        }
        t.pop();
    }
}

fn draw_selection(ui: &Ui, app: &mut ClothMakerApp) {
    ui.separator_with_text("Selection");
    let sel = &app.authoring.selection;
    if sel.is_empty() {
        disabled(ui, "Click particles in viewport to select.\nShift+click to multi-select.");
        return;
    }
    ui.text(format!("Selected: {} particles", sel.len()));
    let mut ids = sel.iter().take(20).map(usize::to_string).collect::<Vec<_>>().join(", ");
    if sel.len() > 20 {
        ids.push_str("...");
    }
    disabled(ui, ids);
    if let Some(pd) = &app.scene.particle_data {
        let valid: Vec<usize> = sel.iter().copied().filter(|&i| i < pd.masses.len()).collect();
        if !valid.is_empty() {
            let masses = valid.iter().map(|&i| pd.masses[i]);
            let (lo, hi) = masses.fold((f32::MAX, f32::MIN), |(l, h), m| (l.min(m), h.max(m)));
            ui.text(format!("Mass: {lo:.4} - {hi:.4}"));
            let fixed = valid.iter().filter(|&&i| pd.is_fixed[i]).count();
            if fixed > 0 {
                ui.text(format!("Fixed: {fixed}/{}", valid.len()));
            }
        }
    }
    if ui.button("Clear Selection##auth") {
        app.authoring.selection.clear();
    }
}

fn draw_capsule_tool(ui: &Ui, app: &mut ClothMakerApp) {
    ui.separator_with_text("Capsule Editor");
    let caps = &app.scene.capsules;
    if caps.is_empty() {
        disabled(ui, "No capsules in cloth data.");
    } else {
        let labels: Vec<String> = caps.iter().enumerate().map(|(i, c)| format!("{i}: {} (r={:.1})", c.bone_name, c.radius)).collect();
        let a = &mut app.authoring;
        let old = a.capsule_idx;
        ui.combo_simple_string("Capsule##capsule_tool", &mut a.capsule_idx, &labels);
        if a.capsule_idx >= caps.len() {
            a.capsule_idx = 0;
        }
        if a.capsule_idx != old || !a.capsule_tool_active {
            let c = &caps[a.capsule_idx];
            a.capsule_radius = c.radius;
            a.capsule_length = (glam::Vec3::from(c.end) - glam::Vec3::from(c.start)).length();
            a.capsule_tool_active = true;
        }
        slider(ui, "Radius##capsule_tool", 0.5, 30.0, "%.1f", &mut a.capsule_radius);
        slider(ui, "Length##capsule_tool", 1.0, 100.0, "%.1f", &mut a.capsule_length);
        let remove_width = ui.calc_text_size("Remove")[0] + ui.clone_style().frame_padding()[0] * 2.0;
        let apply_width = ui.content_region_avail()[0] - remove_width - ui.clone_style().item_spacing()[0];
        if ui.button_with_size("Apply Capsule Changes##auth", [apply_width, 0.0]) {
            app.apply_capsule_changes();
        }
        ui.same_line();
        if ui.button("Remove##capsule_tool") {
            app.remove_capsule();
        }
        disabled(ui, "Viewport: click capsule to select, W=move, E=rotate, Esc=hide.");
    }
    ui.spacing();
    let mut add = false;
    expandable_section(ui, "Add Capsule##auth", "", || {
        let a = &mut app.authoring;
        ui.input_text("Bone Name##add_cap", &mut a.add_bone).build();
        slider(ui, "Radius##add_cap", 0.5, 30.0, "%.1f", &mut a.add_radius);
        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
            slider(ui, &format!("Start {axis}##add_cap"), -200.0, 200.0, "%.1f", &mut a.add_start[i]);
        }
        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
            slider(ui, &format!("End {axis}##add_cap"), -200.0, 200.0, "%.1f", &mut a.add_end[i]);
        }
        add = ui.button_with_size("Add Capsule##auth_add", [-1.0, 0.0]);
    });
    if add {
        app.add_capsule();
    }
}

fn draw_vertex_brush(ui: &Ui, app: &mut ClothMakerApp) {
    ui.separator_with_text("Vertex Painting");
    if ui.checkbox("Brush Active##auth_brush", &mut app.authoring.brush_active) && app.authoring.brush_active {
        app.region.brush_active = false;
    }
    let a = &mut app.authoring;
    if !a.brush_active {
        disabled(ui, "Enable brush to paint per-vertex properties.");
        return;
    }
    let names: Vec<&str> = BRUSH_MODES.iter().map(|m| m.1).collect();
    ui.combo_simple_string("Property##auth_brush", &mut a.brush_mode_idx, &names);
    let (key, _, lo, hi, fmt) = BRUSH_MODES[a.brush_mode_idx];
    if key == "bend" || key == "stretch" {
        colored(ui, semantic_color(ui, "warning"), "Not yet available — per-particle stiffness requires HKX extension");
        return;
    }
    slider(ui, "Radius##auth_brush", 1.0, 50.0, "%.1f", &mut a.brush_radius);
    if key == "fixed" {
        disabled(ui, "LMB: pin particles, Shift+LMB: unpin particles");
    } else {
        slider(ui, "Value##auth_brush", lo, hi, fmt, &mut a.brush_value);
        disabled(ui, "LMB: paint value, Shift+LMB: erase (set to default)");
    }
    if a.last_affected_count > 0 {
        ui.text(format!("Last stroke: {} particles", a.last_affected_count));
    }
}

pub const USER_GUIDE_MARKDOWN: &str = include_str!("user_guide.md");

#[derive(Default)]
pub struct HelpPanel {
    markdown: Option<Markdown>,
}

impl HelpPanel {
    pub fn draw(&mut self, ui: &Ui) {
        let md = self.markdown.get_or_insert_with(|| Markdown::new(USER_GUIDE_MARKDOWN));
        ui.child_window("##help_scroll").build(ui, || {
            md.draw(ui);
        });
    }
}
