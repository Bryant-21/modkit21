use std::path::PathBuf;

use mesh_workspace::skeleton::crosshair::draw_crosshair;
use mesh_workspace::skeleton::{CameraMode, SkeletonDisplay};
use renderer::Gpu;
use ui_kit::dear_app::imgui::NumericFormat;
use ui_kit::dear_app::imgui::{TreeNodeFlags, Ui};
use ui_kit::dialogs::pick_file;
use ui_kit::widgets::{field_label, scaled, semantic_color, set_clipboard, value_column};

use crate::app::{AlignerApp, OUTPUT_BONES, euler_xyz_degrees, yaml_text};

fn fmt(format: &str) -> NumericFormat<'_, f32> {
    NumericFormat::new(format).expect("static printf format")
}

const NIF_FILTERS: &[(&str, &str)] = &[("NIF files", "*.nif"), ("All files", "*.*")];

#[derive(Default)]
pub struct SetupPanel {
    pub weapon_path: String,
    pub scope_path: String,
    pub anim_path: String,
    pub connect_points: Vec<String>,
    pub selected_cp: usize,
    pub anim_loaded: bool,
    pub anim_error: String,
    pub scope_nif_id: Option<String>,
}

/// Leaves room after the next input for same-line buttons labelled `buttons`.
fn reserve_buttons(ui: &Ui, buttons: &[&str]) {
    let style = ui.clone_style();
    let (pad, gap) = (style.frame_padding()[0] * 2.0, style.item_spacing()[0]);
    let used: f32 = buttons.iter().map(|b| ui.calc_text_size(b)[0] + pad + gap).sum();
    ui.set_next_item_width(-used);
}

fn browse(target: &mut String, title: &str, filters: &[(&str, &str)]) {
    if let Some(path) = pick_file(title, filters, "") {
        *target = path.to_string_lossy().into_owned();
    }
}

fn existing(path: &str) -> Option<PathBuf> {
    let path = PathBuf::from(path.trim());
    (!path.as_os_str().is_empty() && path.exists()).then_some(path)
}

impl SetupPanel {
    pub fn draw(&mut self, ui: &Ui, app: &mut AlignerApp, gpu: Option<&Gpu>) {
        if app.skeleton_data.is_some() {
            ui.text_colored(semantic_color(ui, "success"), "Skeleton: loaded");
        } else {
            ui.text_colored(semantic_color(ui, "error"), "Skeleton: not loaded");
        }
        ui.separator();
        ui.spacing();

        ui.text("Sighted Animation (HKX)");
        reserve_buttons(ui, &["Browse", "Load Anim"]);
        ui.input_text("##anim_path", &mut self.anim_path).build();
        ui.same_line();
        if ui.button("Browse##anim") {
            browse(
                &mut self.anim_path,
                "Select Sighted Animation HKX",
                &[("HKX files", "*.hkx"), ("All files", "*.*")],
            );
        }
        ui.same_line();
        if ui.button("Load Anim") {
            self.load_anim(app);
        }
        if self.anim_loaded {
            ui.same_line();
            ui.text_colored(semantic_color(ui, "success"), "OK");
        } else if !self.anim_error.is_empty() {
            ui.text_colored(semantic_color(ui, "error"), &self.anim_error);
        }
        ui.spacing();
        ui.separator();
        ui.spacing();

        ui.text("Weapon NIF");
        reserve_buttons(ui, &["Browse", "Load Weapon"]);
        ui.input_text("##weapon_path", &mut self.weapon_path)
            .build();
        ui.same_line();
        if ui.button("Browse##weapon") {
            browse(&mut self.weapon_path, "Select Weapon NIF", NIF_FILTERS);
        }
        ui.same_line();
        if ui.button("Load Weapon") {
            match (existing(&self.weapon_path), gpu) {
                (Some(path), Some(gpu)) => {
                    app.load_weapon(gpu, &path);
                    self.connect_points = app
                        .registry
                        .get_session("main")
                        .map(|s| crate::app::connect_point_names(&s.nif))
                        .unwrap_or_default();
                    self.selected_cp = 0;
                    // The weapon was replaced, so its scope went with it.
                    self.scope_nif_id = None;
                }
                (None, _) => log::warn!("Invalid weapon path: {}", self.weapon_path),
                (_, None) => app.status_text = "Viewport not ready".into(),
            }
        }
        ui.spacing();

        ui.text("Scope NIF");
        reserve_buttons(ui, &["Browse"]);
        ui.input_text("##scope_path", &mut self.scope_path).build();
        ui.same_line();
        if ui.button("Browse##scope") {
            browse(&mut self.scope_path, "Select Scope NIF", NIF_FILTERS);
        }
        ui.spacing();

        if !self.connect_points.is_empty() {
            ui.text("Connect Point");
            ui.combo_simple_string("##cp_select", &mut self.selected_cp, &self.connect_points);
            ui.same_line();
            if ui.button(if self.scope_nif_id.is_some() {
                "Replace Scope"
            } else {
                "Attach Scope"
            }) {
                self.attach_scope(app, gpu);
            }
            if self.scope_nif_id.is_some() {
                ui.same_line();
                ui.text_colored(semantic_color(ui, "success"), "Attached");
            }
        } else if !app.registry.is_empty() {
            ui.text_disabled("No connect points found on weapon");
        }
    }

    fn load_anim(&mut self, app: &mut AlignerApp) {
        let Some(path) = existing(&self.anim_path) else {
            self.anim_error = "File not found".into();
            return;
        };
        self.anim_error.clear();
        self.anim_loaded = false;
        match app.load_sighted_animation(&path) {
            Ok(()) => self.anim_loaded = true,
            Err(err) => {
                log::error!("Failed to load animation {}: {err:#}", path.display());
                self.anim_error = err.to_string().chars().take(60).collect();
            }
        }
    }

    fn attach_scope(&mut self, app: &mut AlignerApp, gpu: Option<&Gpu>) {
        let Some(path) = existing(&self.scope_path) else {
            log::warn!("Invalid scope path: {}", self.scope_path);
            return;
        };
        let Some(gpu) = gpu else { return };
        if let Some(old) = self.scope_nif_id.take() {
            app.detach_scope(&old);
        }
        let cp = self.connect_points[self.selected_cp.min(self.connect_points.len() - 1)].clone();
        self.scope_nif_id = app.load_scope(gpu, &path, &cp);
    }

    pub fn restore_paths(&mut self, weapon: &str, scope: &str, anim: &str) {
        (self.weapon_path, self.scope_path, self.anim_path) =
            (weapon.into(), scope.into(), anim.into());
    }
}

pub fn draw_offsets(ui: &Ui, app: &mut AlignerApp) {
    let camera = &mut app.camera;
    let is_scope = camera.mode == CameraMode::ScopeView;
    if ui.button(if is_scope { "Orbit View" } else { "Scope View" }) {
        camera.mode = if is_scope {
            CameraMode::Orbit
        } else {
            CameraMode::ScopeView
        };
    }
    ui.same_line();
    ui.text_colored(
        semantic_color(ui, if is_scope { "success" } else { "muted" }),
        if is_scope { "SCOPE VIEW" } else { "ORBIT" },
    );
    ui.separator();
    ui.spacing();

    let x = value_column(ui);
    ui.text("Camera Offsets");
    ui.slider_config(field_label(ui, "X (left/right)", x), -20.0, 20.0)
        .display_format(fmt("%.2f"))
        .build(&mut camera.offset.x);
    ui.slider_config(field_label(ui, "Y (forward/back)", x), -20.0, 20.0)
        .display_format(fmt("%.2f"))
        .build(&mut camera.offset.y);
    ui.slider_config(field_label(ui, "Z (up/down)", x), -20.0, 20.0)
        .display_format(fmt("%.2f"))
        .build(&mut camera.offset.z);
    ui.spacing();
    ui.text("Field of View");
    ui.slider_config(field_label(ui, "Base FOV", x), 65.0, 105.0)
        .display_format(fmt("%.1f°"))
        .build(&mut camera.fov_deg);
    ui.slider_config(field_label(ui, "FOV Mult", x), 0.1, 10.0)
        .display_format(fmt("%.4f"))
        .build(&mut camera.fov_mult);
    let effective = camera.fov_deg / camera.fov_mult;
    ui.text_disabled(format!(
        "Effective: {effective:.1}° ({:.2}x zoom)",
        camera.fov_mult
    ));
    ui.spacing();
    if ui.button("Reset All") {
        camera.reset_offsets();
    }
}

pub fn draw_output(ui: &Ui, app: &AlignerApp) {
    ui.text("YAML Values");
    ui.separator();
    ui.spacing();
    let mut yaml = yaml_text(&app.camera);
    ui.input_text_multiline("##yaml_output", &mut yaml, [-1.0, scaled(ui, 120.0)])
        .read_only(true)
        .build();
    ui.spacing();
    if ui.button("Copy to Clipboard") {
        set_clipboard(&yaml);
    }
    ui.spacing();
    ui.separator();
    ui.spacing();
    ui.text("Bone World Transforms");
    if let Some(skel) = &app.skeleton_data {
        let (c, w) = (skel.camera_pos, skel.weapon_pos);
        let f = c + app.camera.offset.as_dvec3();
        let d = f - w;
        ui.text(format!(
            "Camera:  X={:9.4}  Y={:9.4}  Z={:9.4}",
            c.x, c.y, c.z
        ));
        ui.text(format!(
            "Weapon:  X={:9.4}  Y={:9.4}  Z={:9.4}",
            w.x, w.y, w.z
        ));
        ui.text(format!(
            "Cam+Ofs: X={:9.4}  Y={:9.4}  Z={:9.4}",
            f.x, f.y, f.z
        ));
        ui.text(format!(
            "Delta:   X={:9.4}  Y={:9.4}  Z={:9.4}",
            d.x, d.y, d.z
        ));
        if let Some(rot) = &skel.weapon_rot {
            let [x, y, z] = euler_xyz_degrees(rot);
            ui.text(format!("Wpn Rot: X={x:7.2}  Y={y:7.2}  Z={z:7.2} deg"));
        }
    } else {
        ui.text_disabled("Load animation to see bone positions");
    }
    if let Some(pose) = &app.world_pose
        && ui.collapsing_header("All Bone Positions", TreeNodeFlags::empty())
    {
        for name in OUTPUT_BONES {
            if let Some(p) = pose.position(name) {
                ui.text(format!("{name:24} ({:9.4}, {:9.4}, {:9.4})", p.x, p.y, p.z));
            }
        }
    }
}

pub fn draw_viewport_overlays(ui: &Ui, app: &AlignerApp, origin: [f32; 2], size: [f32; 2]) {
    if app.skeleton_display.visible {
        let cam = app.camera.render_camera();
        let vp = cam.projection_matrix(size[0] / size[1].max(1.0)) * cam.view_matrix();
        let projected = app.skeleton_display.project_labels(vp, origin, size);
        SkeletonDisplay::draw_labels(ui, &projected, None);
    }
    if app.camera.mode == CameraMode::ScopeView {
        draw_crosshair(ui, origin, size);
    }
}

pub fn pick_body_nif() -> Option<PathBuf> {
    pick_file("Select Body Mesh NIF", NIF_FILTERS, "")
}
