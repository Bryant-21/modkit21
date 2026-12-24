use std::path::Path;

use dear_app::GpuApi;
use dear_app::imgui::{Key, MouseButton, Ui};
use glam::{Mat4, Vec3};
use renderer::debug_modes::Selection;
use renderer::lighting::ScenePreset;
use renderer::picking::unproject_ray;
use renderer::{Gpu, LightingSetup, OrbitCamera, SceneNode, SceneRenderer, read_rgba};
use ui_kit::dear_app;
use toolkit_shell_modding::viewport3d::Viewport3d;
use world_renderer_native::model::{RenderSettings, WorldScene, WorldSession};

use crate::app::WorldViewerApp;
use crate::scene3d::WorldGpuScene;

/// Refs further than this (world units, five cells) are not drawn; terrain and water reach twice as far.
pub const DEFAULT_DRAW_DISTANCE: f32 = 20_480.0;
const NEAR_PLANE: f32 = 8.0;
const LOOK_SENSITIVITY: f32 = 0.2;
const SKY: [f32; 3] = [0.52, 0.62, 0.74];

#[derive(Debug, Clone)]
pub struct WorldCamera {
    pub camera: OrbitCamera,
    pub lighting: LightingSetup,
    pub draw_distance: f32,
    /// World units per second of the WASD fly movement.
    pub fly_speed: f32,
}

impl Default for WorldCamera {
    fn default() -> Self {
        let mut lighting = LightingSetup::default();
        lighting.set_preset(ScenePreset::Outdoor);
        // A mid-afternoon sun rather than the studio's low key.
        lighting.key_pitch = -50.0;
        let mut camera = OrbitCamera::default();
        (camera.near, camera.far, camera.fov) = (NEAR_PLANE, 100_000.0, 60.0);
        Self { camera, lighting, draw_distance: DEFAULT_DRAW_DISTANCE, fly_speed: 2048.0 }
    }
}

impl WorldCamera {
    pub fn frame(&mut self, scene: &WorldGpuScene) {
        let Some((center, radius)) = scene.bounds() else { return };
        let camera = &mut self.camera;
        camera.target = center;
        camera.azimuth = -120.0;
        camera.elevation = 22.0;
        camera.distance = radius * 0.55;
        camera.near = NEAR_PLANE;
        camera.far = camera.far.max(radius * 6.0).max(self.draw_distance * 4.0);
    }

    /// Turns the view around the eye (mouse look), keeping the orbit distance.
    pub fn look(&mut self, dx: f32, dy: f32) {
        let eye = self.camera.eye_position();
        self.camera.azimuth -= dx * LOOK_SENSITIVITY;
        self.camera.elevation = (self.camera.elevation + dy * LOOK_SENSITIVITY).clamp(-89.0, 89.0);
        self.camera.target = eye - (self.camera.eye_position() - self.camera.target);
    }

    /// Moves eye and target together: `forward` along the view, `right` across it, `up` along world Z.
    pub fn fly(&mut self, forward: f32, right: f32, up: f32) {
        let view_dir = (self.camera.target - self.camera.eye_position()).normalize_or_zero();
        let side = view_dir.cross(Vec3::Z).normalize_or_zero();
        self.camera.target += (view_dir * forward + side * right + Vec3::Z * up) * self.fly_speed;
    }

    fn view_proj(&self, aspect: f32) -> Mat4 {
        self.camera.projection_matrix(aspect) * self.camera.view_matrix()
    }
}

pub fn configure_renderer(renderer: &mut SceneRenderer, gpu: &Gpu, scene: &WorldGpuScene) {
    renderer.ensure_game_backend(gpu, scene.game);
    renderer.update_default_env(gpu, &scene.assets);
    renderer.bg_color = SKY;
    renderer.grid_visible = false;
    renderer.toggles.shadows = true;
}

fn selection_for(scene: &WorldGpuScene, instance_id: Option<u64>) -> Option<Selection> {
    let id = instance_id?;
    let index = scene.slots.iter().position(|s| s.instance_id == Some(id))?;
    Some(Selection::new(vec![index]))
}

/// Culls for `camera` and renders `scene` through `renderer` (its targets already sized).
fn render_scene(
    renderer: &mut SceneRenderer,
    gpu: &Gpu,
    scene: &mut WorldGpuScene,
    view: &WorldCamera,
    settings: &RenderSettings,
    (w, h): (u32, u32),
) -> renderer::Result<usize> {
    let shown = scene.cull(view.camera.eye_position(), view.view_proj(w as f32 / h.max(1) as f32), settings, view.draw_distance);
    let root = std::mem::replace(&mut scene.root, SceneNode::new("world", None, "world"));
    renderer.scene_root = Some(root);
    let result = renderer.try_render(gpu, &view.camera, &view.lighting);
    scene.root = renderer.scene_root.take().expect("put back above");
    result.map(|()| shown)
}

pub fn render_image(
    gpu: &Gpu,
    scene: &mut WorldGpuScene,
    view: &WorldCamera,
    settings: &RenderSettings,
    selected: Option<u64>,
    (w, h): (u32, u32),
) -> renderer::Result<image::RgbaImage> {
    let mut renderer = SceneRenderer::new(gpu);
    configure_renderer(&mut renderer, gpu, scene);
    renderer.selection = selection_for(scene, selected);
    renderer.ensure_fbo(gpu, w, h);
    render_scene(&mut renderer, gpu, scene, view, settings, (w, h))?;
    let texture =
        renderer.color_texture().ok_or_else(|| renderer::RenderError::Asset("world render: no target".into()))?;
    read_rgba(gpu, texture)
}

pub fn build_scene(gpu: &Gpu, scene: &WorldScene, session: &WorldSession, view: &mut WorldCamera) -> WorldGpuScene {
    let gpu_scene = WorldGpuScene::build(gpu, scene, session);
    view.frame(&gpu_scene);
    gpu_scene
}

#[derive(Default)]
pub struct WorldViewport {
    pub view: Option<Viewport3d>,
    pub gpu_scene: Option<WorldGpuScene>,
    pub camera: WorldCamera,
    /// `WorldViewerApp::scene_serial` the GPU scene was built from.
    built_serial: u64,
    pub visible_slots: usize,
}

impl WorldViewport {
    pub fn draw(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>, app: &mut WorldViewerApp) {
        let device = self.view.get_or_insert_with(|| Viewport3d::new(gpu)).gpu().clone();
        if self.built_serial != app.scene_serial {
            self.built_serial = app.scene_serial;
            self.gpu_scene = match (&app.scene, &app.session) {
                (Some(scene), Some(session)) => {
                    let built = build_scene(&device, scene, session, &mut self.camera);
                    app.state.warnings.extend(built.warnings.iter().cloned());
                    configure_renderer(&mut self.view.as_mut().expect("created above").renderer, &device, &built);
                    Some(built)
                }
                _ => None,
            };
        }
        if app.render_requested {
            app.render_requested = false;
            self.render_to_file(&device, app);
        }
        let Some(scene) = self.gpu_scene.as_mut() else {
            crate::panels::viewport(ui, app);
            return;
        };
        let pos = ui.cursor_screen_pos();
        let size = ui.content_region_avail();
        if size[0] <= 1.0 || size[1] <= 1.0 {
            return;
        }
        let view = self.view.as_mut().expect("created above");
        let fbo = (size[0] as u32, size[1] as u32);
        view.renderer.ensure_fbo(&device, fbo.0, fbo.1);
        view.renderer.selection = selection_for(scene, app.state.selected_instance_id);
        // The orbit input Viewport3d applies (wheel zoom, MMB pan, Alt+MMB orbit) runs on our camera.
        view.camera = self.camera.camera.clone();
        self.visible_slots = scene.cull(
            self.camera.camera.eye_position(),
            self.camera.view_proj(size[0] / size[1]),
            &app.state.settings,
            self.camera.draw_distance,
        );
        let root = std::mem::replace(&mut scene.root, SceneNode::new("world", None, "world"));
        view.renderer.scene_root = Some(root);
        view.lighting = self.camera.lighting.clone();
        let drawn = view.draw(ui, gpu, size);
        scene.root = view.renderer.scene_root.take().expect("put back above");
        self.camera.camera = view.camera.clone();
        if let Err(err) = drawn {
            app.state.error_message = format!("viewport texture: {err}");
            return;
        }
        if ui.is_item_hovered() {
            navigate(ui, &mut self.camera);
            if ui.is_mouse_clicked(MouseButton::Left) && !ui.io().key_alt() {
                let mouse = ui.io().mouse_pos();
                let aspect = size[0] / size[1];
                let (origin, dir) = unproject_ray(
                    mouse[0] - pos[0],
                    mouse[1] - pos[1],
                    size[0],
                    size[1],
                    &self.camera.camera.view_matrix(),
                    &self.camera.camera.projection_matrix(aspect),
                );
                app.select_instance(scene.pick(origin, dir));
            }
        }
        ui.set_cursor_screen_pos([pos[0] + 8.0, pos[1] + 8.0]);
        ui.text(format!(
            "{}  {} shown / {} slots  RMB look, WASD/QE fly, Shift fast, wheel zoom, MMB pan, LMB select",
            app.state.worldspace,
            self.visible_slots,
            scene.slots.len()
        ));
    }

    fn render_to_file(&mut self, gpu: &Gpu, app: &mut WorldViewerApp) {
        let Some(scene) = self.gpu_scene.as_mut() else {
            app.render_current_view();
            return;
        };
        let s = &app.state;
        let size = (s.render_width.max(1) as u32, s.render_height.max(1) as u32);
        let result = render_image(gpu, scene, &self.camera, &s.settings, s.selected_instance_id, size)
            .map_err(|e| e.to_string())
            .and_then(|image| save_png(&image, Path::new(&s.render_output_path)));
        match result {
            Ok(()) => app.state.error_message.clear(),
            Err(err) => app.state.error_message = format!("render failed: {err}"),
        }
    }
}

fn navigate(ui: &Ui, camera: &mut WorldCamera) {
    let io = ui.io();
    if io.mouse_down(MouseButton::Right) && !io.key_alt() {
        let [dx, dy] = io.mouse_delta();
        camera.look(dx, dy);
    }
    if io.want_text_input() {
        return;
    }
    let axis = |plus: Key, minus: Key| f32::from(u8::from(ui.is_key_down(plus))) - f32::from(u8::from(ui.is_key_down(minus)));
    let step = io.delta_time() * if io.key_shift() { 4.0 } else { 1.0 };
    let (forward, right, up) = (axis(Key::W, Key::S), axis(Key::D, Key::A), axis(Key::E, Key::Q));
    if forward != 0.0 || right != 0.0 || up != 0.0 {
        camera.fly(forward * step, right * step, up * step);
    }
}

pub fn save_png(image: &image::RgbaImage, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    image.save(path).map_err(|e| format!("{}: {e}", path.display()))
}
