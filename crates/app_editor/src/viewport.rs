use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use dear_app::imgui::{MouseButton, Ui};
use dear_app::{GpuApi, wgpu};
use dear_imguizmo::Operation;
use glam::{DVec3, Mat4, Vec2, Vec3};
use mk_core::settings::ToolkitSettings;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::{ref_id, rotation_value, vec3_value};
use nif_core::operations::actions::SnapshotAction;
use nif_core::operations::nif_file_ext::Transform;
use renderer::debug_modes::OutlineStyle;
use renderer::lighting::PointLight;
use renderer::overlay::collision::{CollisionBlockSelection, CollisionShapeSelection};
use renderer::overlay::connect_point::{AttachedNif, ConnectPointDisplay, ConnectPointSource, ProjectedLabel};
use renderer::overlay::lights::{LightDisplay, is_point_light};
use renderer::particles::ParticleDrawBatch;
use renderer::picking::{pick_face, unproject_ray};
use renderer::{FrameInfo, GameId, Gpu, LightingSetup, OrbitCamera, Overlay, SceneNode, SceneRenderer, ShadingTuning, TextureCache};
use ui_kit::gizmo::{GizmoInput, GizmoManager};
use ui_kit::widgets::scaled;
use toolkit_shell_modding::viewport3d::Viewport3d;

use crate::app::actions::CameraView;
use crate::app::attach::cp_world_transform;
use crate::bone_overlay::{BoneDisplay, bone_lines};
use crate::app::keys::GizmoOp;
use crate::app::{EditorApp, MAIN_ID, SceneGpu, session_base_transform, update_session_transforms};
use crate::panels::EditorAction;
use crate::panels::settings::SceneTargets;
use crate::panels::toolbar::ToolbarCommand;
use crate::session::EditorRegistry;

const SF_EXR: &str = "resource/monochrome_studio_02_1k.exr";
const CONTEXT_POPUP: &str = "##viewport_ctx";

/// What a click or the gizmo acts on.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Node { nif_id: String, block_id: usize },
    Light { nif_id: String, block_id: usize },
    ConnectPoint { nif_id: String, block_id: usize, index: usize },
}

impl Target {
    pub fn nif_id(&self) -> &str {
        match self {
            Self::Node { nif_id, .. } | Self::Light { nif_id, .. } | Self::ConnectPoint { nif_id, .. } => nif_id,
        }
    }

    pub fn block_id(&self) -> usize {
        match self {
            Self::Node { block_id, .. } | Self::Light { block_id, .. } | Self::ConnectPoint { block_id, .. } => *block_id,
        }
    }

    fn select_action(&self) -> EditorAction {
        match self {
            Self::ConnectPoint { nif_id, block_id, index } => EditorAction::SelectConnectPoint { nif_id: nif_id.clone(), block_id: *block_id, index: *index },
            _ => EditorAction::Select { nif_id: self.nif_id().to_owned(), block_id: self.block_id() as i64 },
        }
    }
}

/// Lets the renderer draw an overlay the viewport keeps using (rebuild, labels, pick nodes).
struct Shared<T>(Rc<RefCell<T>>);

impl<T: Overlay> Overlay for Shared<T> {
    fn draw(&mut self, gpu: &Gpu, pass: &mut wgpu::RenderPass<'_>, frame: &FrameInfo) {
        self.0.borrow_mut().draw(gpu, pass, frame);
    }
}

#[derive(Default)]
pub struct EditorViewport {
    pub view: Option<Viewport3d>,
    pub gizmo: GizmoManager,
    connect_points: Rc<RefCell<ConnectPointDisplay>>,
    lights: Rc<RefCell<LightDisplay>>,
    bones: Rc<RefCell<BoneDisplay>>,
    last_show_bones: Option<bool>,
    drag: Option<(String, SnapshotAction)>,
    gizmo_was_active: bool,
    context: Option<(Target, String)>,
    last_selection: Option<crate::selection::Selection>,
    last_show_cps: Option<bool>,
    last_show_lights: Option<bool>,
    environment: Option<(u64, String, String)>,
    /// Camera, lighting, grid and background before the GPU exists; moved into the view when it does.
    pending: PendingScene,
    /// Screen position and size of the last drawn viewport image.
    pub last_rect: Option<([f32; 2], [f32; 2])>,
}

struct PendingScene {
    camera: OrbitCamera,
    lighting: LightingSetup,
    grid_visible: bool,
    bg_color: [f32; 3],
}

impl Default for PendingScene {
    fn default() -> Self {
        Self { camera: OrbitCamera::default(), lighting: LightingSetup::default(), grid_visible: true, bg_color: [0.18, 0.18, 0.20] }
    }
}

impl EditorViewport {
    /// Call inside the viewport window with zero padding.
    pub fn draw(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>, app: &mut EditorApp) {
        if self.view.is_none() {
            let mut view = Viewport3d::new(gpu);
            let pending = std::mem::take(&mut self.pending);
            (view.camera, view.lighting, view.renderer.grid_visible, view.renderer.bg_color) = (pending.camera, pending.lighting, pending.grid_visible, pending.bg_color);
            view.renderer.overlays.push(Box::new(Shared(self.connect_points.clone())));
            view.renderer.overlays.push(Box::new(Shared(self.lights.clone())));
            view.renderer.overlays.push(Box::new(Shared(self.bones.clone())));
            self.view = Some(view);
        }
        let device = self.view.as_ref().expect("created").gpu().clone();
        hand_over_gpu(app, &device);
        self.sync_environment(&device, app);
        self.apply_requests(app);
        self.sync_overlays(&device, app);

        let pos = ui.cursor_screen_pos();
        let size = ui.content_region_avail();
        self.last_rect = Some((pos, size));
        let mut gizmo_using = false;
        if size[0] > 0.0 && size[1] > 0.0 {
            let view = self.view.as_mut().expect("created");
            let batches = particle_batches(&app.registry);
            view.renderer.particles().update_batches(&device, &batches);
            let (root, ids) = take_roots(&mut app.registry);
            view.renderer.scene_root = Some(root);
            sync_renderer(&mut view.renderer, app, &ids);
            let camera_before = view.camera.clone();
            let drawn = view.draw(ui, gpu, size);
            let (hovered, lmb_clicked, rmb_clicked) = (ui.is_item_hovered(), ui.is_mouse_clicked(MouseButton::Left), ui.is_mouse_clicked(MouseButton::Right));
            if let Some(root) = view.renderer.scene_root.take() {
                restore_roots(&mut app.registry, root, &ids);
            }
            match drawn {
                Ok(origin) => {
                    gizmo_using = self.run_gizmo(ui, app, origin, size);
                    let view = self.view.as_mut().expect("created");
                    let io = ui.io();
                    let light_drag = io.key_alt() && io.mouse_down(MouseButton::Left);
                    if gizmo_using || light_drag {
                        view.camera = camera_before;
                    }
                    if hovered && light_drag && !gizmo_using {
                        let [dx, dy] = io.mouse_delta();
                        view.lighting.update_key_light_drag(dx / size[0].max(1.0), dy / size[1].max(1.0));
                    }
                    self.draw_labels(ui, origin, size);
                    if hovered && !gizmo_using && (lmb_clicked && !io.key_alt() || rmb_clicked) {
                        let mouse = io.mouse_pos();
                        let hit = self.pick_at(app, [mouse[0] - origin[0], mouse[1] - origin[1]], size);
                        app.actions.push(hit.as_ref().map_or(EditorAction::Toolbar(ToolbarCommand::DeselectAll), Target::select_action));
                        if rmb_clicked {
                            self.context = hit.map(|t| {
                                let name = target_name(&app.registry, &t);
                                (t, name)
                            });
                            ui.open_popup(CONTEXT_POPUP);
                        }
                    }
                }
                Err(e) => log::warn!("viewport texture: {e}"),
            }
        }
        self.gizmo_was_active = gizmo_using;
        self.draw_context_menu(ui, app);

        let line = ui.text_line_height_with_spacing();
        ui.set_cursor_pos([ui.cursor_pos()[0], ui.window_size()[1] - line - scaled(ui, 4.0)]);
        ui.text_colored([0.8, 0.8, 0.8, 1.0], &app.status_text);
        if let Some((label, pos, size)) = loading_overlay(app, pos, size) {
            draw_loading_panel(ui, &label, pos, size);
        }
    }

    /// The viewport window without a GPU (screenshot paths): the panels stay usable.
    pub fn draw_placeholder(&mut self, ui: &Ui, app: &mut EditorApp) {
        let pos = ui.cursor_screen_pos();
        let size = ui.content_region_avail();
        self.last_rect = Some((pos, size));
        if let Some((center, radius)) = app.frame_request.take() {
            self.pending.camera.frame_on_bounds(center, radius);
        }
        if let Some(v) = app.viewport_requests.camera_view.take() {
            apply_camera_view(&mut self.pending.camera, v);
        }
        ui.text_disabled("3D viewport needs the GPU");
        ui.text(&app.status_text);
        if let Some((label, pos, size)) = loading_overlay(app, pos, size) {
            draw_loading_panel(ui, &label, pos, size);
        }
    }

    /// What the settings, toolbar and menus edit: the live view, or the pending state before the GPU.
    pub fn scene_targets<'a>(&'a mut self, tuning: &'a mut ShadingTuning) -> SceneTargets<'a> {
        match &mut self.view {
            Some(v) => SceneTargets { lighting: &mut v.lighting, camera: &mut v.camera, grid_visible: &mut v.renderer.grid_visible, bg_color: &mut v.renderer.bg_color, tuning },
            None => {
                let p = &mut self.pending;
                SceneTargets { lighting: &mut p.lighting, camera: &mut p.camera, grid_visible: &mut p.grid_visible, bg_color: &mut p.bg_color, tuning }
            }
        }
    }

    pub fn camera(&self) -> &OrbitCamera {
        self.view.as_ref().map_or(&self.pending.camera, |v| &v.camera)
    }

    pub fn camera_mut(&mut self) -> &mut OrbitCamera {
        match &mut self.view {
            Some(v) => &mut v.camera,
            None => &mut self.pending.camera,
        }
    }

    /// Game shaders, environment map and the Starfield scene follow the main NIF.
    fn sync_environment(&mut self, gpu: &Gpu, app: &EditorApp) {
        let Some(main) = app.registry.get_session(MAIN_ID) else { return };
        let game = main.game_profile.map_or("fo4", |p| p.id).to_owned();
        let key = (app.main_generation, game.clone(), main.file_path.clone());
        if self.environment.as_ref() == Some(&key) {
            return;
        }
        let path = PathBuf::from(&main.file_path);
        let assets = app.assets_for(&game, Some(&path));
        self.environment = Some(key);
        let renderer = &mut self.view.as_mut().expect("created").renderer;
        renderer.ensure_game_backend(gpu, GameId::from_name(&game).unwrap_or(GameId::Fo4));
        renderer.update_default_env(gpu, &assets);
        if game != "starfield" {
            renderer.unload_sf_scene();
        } else if path.is_file() {
            let exr = Path::new(SF_EXR);
            if let Err(e) = renderer.load_sf_scene(gpu, &path, &sf_extracted_dir(app.toolkit_settings.as_ref()), exr.exists().then_some(exr)) {
                log::error!("Failed to build Starfield render engine scene: {e}");
            }
        }
    }

    fn apply_requests(&mut self, app: &mut EditorApp) {
        let view = self.view.as_mut().expect("created");
        if let Some((center, radius)) = app.frame_request.take() {
            apply_frame(&mut view.camera, &mut view.renderer, center, radius);
        }
        if let Some(v) = app.viewport_requests.camera_view.take() {
            apply_camera_view(&mut view.camera, v);
        }
        if let Some(op) = app.viewport_requests.gizmo_op.take() {
            self.gizmo.set_operation(match op {
                GizmoOp::Translate => Operation::TRANSLATE,
                GizmoOp::Rotate => Operation::ROTATE,
                GizmoOp::Scale => Operation::SCALE,
            });
        }
        if std::mem::take(&mut app.viewport_requests.escape) {
            if self.gizmo.manipulate_active {
                self.gizmo.deactivate_manipulate();
            } else {
                app.actions.push(EditorAction::Toolbar(ToolbarCommand::DeselectAll));
            }
        }
        if let Some((nif_id, shader_block, value)) = app.viewport_requests.palette_scale.take()
            && let Some(s) = app.registry.get_session_mut(&nif_id)
        {
            set_palette_scale(&mut s.scene_root, &s.nif, shader_block, value);
        }
    }

    fn sync_overlays(&mut self, gpu: &Gpu, app: &mut EditorApp) {
        let mut cps = self.connect_points.borrow_mut();
        let mut lights = self.lights.borrow_mut();
        if self.last_show_cps != Some(app.show_connect_points) {
            cps.set_visible(app.show_connect_points);
        }
        if self.last_show_lights != Some(app.show_lights) {
            lights.set_visible(app.show_lights);
            self.last_show_lights = Some(app.show_lights);
        }
        if self.last_selection.as_ref() != Some(&app.selection) {
            let selected = app.selection.block_id.and_then(|b| usize::try_from(b).ok()).zip(app.selection.nif_id.as_deref());
            let type_name = selected.and_then(|(b, n)| app.registry.get_session(n)?.nif.get_block(b)).map(|b| b.type_name.clone());
            match (app.selection.connect_point, selected) {
                (Some((block, index)), _) => cps.select_connect_point(block, Some(index)),
                (None, Some((block, _))) => cps.on_selection_changed(Some((block, type_name.as_deref()))),
                (None, None) => cps.on_selection_changed(None),
            }
            lights.on_selection_changed(selected.map(|(b, _)| (b, type_name.as_deref().is_some_and(is_point_light))));
            self.last_selection = Some(app.selection.clone());
        }
        app.show_connect_points = cps.visible();
        self.last_show_cps = Some(app.show_connect_points);
        let show_bones = app.panels.skeleton_ops.bones_visible;
        let bones_changed = self.last_show_bones != Some(show_bones);
        self.last_show_bones = Some(show_bones);
        if !(app.overlays_dirty || bones_changed || cps.needs_rebuild() || lights.needs_rebuild()) {
            return;
        }
        {
            let mut bones = self.bones.borrow_mut();
            bones.visible = show_bones;
            let mut batch = BoneDisplay::new_batch();
            if show_bones {
                for s in app.registry.all_sessions() {
                    bone_lines(&s.nif, session_base_transform(&app.registry, &s.nif_id), &mut batch);
                }
            }
            bones.rebuild(gpu, &batch);
        }
        app.overlays_dirty = false;
        rebuild_connect_points(&mut cps, gpu, app);
        let active = app.registry.active_session();
        lights.rebuild(gpu, active.map(|s| &s.nif), active.map_or(MAIN_ID, |s| s.nif_id.as_str()));
        let view = self.view.as_mut().expect("created");
        view.lighting.point_lights = lights
            .point_lights()
            .iter()
            .map(|l| PointLight { position: l.position.into(), color: l.color.into(), radius: l.radius, const_atten: l.const_atten, linear_atten: l.linear_atten, quad_atten: l.quad_atten })
            .collect();
    }

    fn gizmo_target(&self, app: &EditorApp) -> Option<(Target, Mat4)> {
        let nif_id = app.selection.nif_id.clone()?;
        if let Some((block_id, index)) = app.selection.connect_point {
            let cps = self.connect_points.borrow();
            let node = cps.nodes().iter().find(|n| n.cp_block_id == block_id && n.cp_index == index && n.node.nif_id == nif_id)?;
            return Some((Target::ConnectPoint { nif_id, block_id, index }, node.node.world));
        }
        let block_id = usize::try_from(app.selection.block_id?).ok()?;
        if let Some(light) = self.lights.borrow().light_nodes().iter().find(|n| n.nif_id == nif_id && n.block_id == Some(block_id as u32)) {
            return Some((Target::Light { nif_id, block_id }, light.world));
        }
        let node = find_node(&app.registry.get_session(&nif_id)?.scene_root, block_id as u32)?;
        Some((Target::Node { nif_id, block_id }, node.world))
    }

    /// Gizmo with undo snapshots on drag start / end and the write-back; returns whether it is in use.
    fn run_gizmo(&mut self, ui: &Ui, app: &mut EditorApp, origin: [f32; 2], size: [f32; 2]) -> bool {
        let target = self.gizmo_target(app);
        let view = self.view.as_mut().expect("created");
        let camera = &view.camera;
        let input = GizmoInput {
            view: camera.view_matrix(),
            projection: camera.projection_matrix(size[0] / size[1].max(1.0)),
            viewport: [origin[0], origin[1], size[0], size[1]],
            selected_world: target.as_ref().map(|t| t.1),
            eye_from_target: camera.eye_position() - camera.target,
            distance: camera.distance,
        };
        let out = self.gizmo.draw(ui, &input);
        if let Some(orbit) = out.cube_orbit {
            view.camera.azimuth = orbit.azimuth_deg;
            view.camera.elevation = orbit.elevation_deg;
        }
        if out.using && !self.gizmo_was_active {
            if let Some((t, _)) = &target
                && let Some(s) = app.registry.get_session(t.nif_id())
            {
                let mut snapshot = SnapshotAction::new(format!("Move {}", target_name(&app.registry, t)));
                snapshot.capture_before(&s.nif);
                self.drag = Some((t.nif_id().to_owned(), snapshot));
            }
        } else if !out.using
            && self.gizmo_was_active
            && let Some((nif_id, mut snapshot)) = self.drag.take()
            && let Some(s) = app.registry.get_session(&nif_id)
        {
            snapshot.capture_after(&s.nif);
            app.undo.push(&mut app.registry, &nif_id, Box::new(snapshot));
        }
        if let (Some(world), Some((t, _))) = (out.manipulated, target) {
            apply_gizmo(app, &t, world);
        }
        out.using
    }

    fn pick_at(&self, app: &EditorApp, local: [f32; 2], size: [f32; 2]) -> Option<Target> {
        let camera = &self.view.as_ref()?.camera;
        let (origin, direction) = unproject_ray(local[0], local[1], size[0], size[1], &camera.view_matrix(), &camera.projection_matrix(size[0] / size[1].max(1.0)));
        let mut extras: Vec<(Target, Vec3, f32)> = Vec::new();
        for n in self.lights.borrow().light_nodes() {
            extras.push((Target::Light { nif_id: n.nif_id.clone(), block_id: n.block_id.unwrap_or(0) as usize }, n.bound_center, n.bound_radius));
        }
        for n in self.connect_points.borrow().nodes() {
            extras.push((Target::ConnectPoint { nif_id: n.node.nif_id.clone(), block_id: n.cp_block_id, index: n.cp_index }, n.node.bound_center, n.node.bound_radius));
        }
        pick(&app.registry, &extras, origin, direction)
    }

    fn draw_labels(&self, ui: &Ui, origin: [f32; 2], size: [f32; 2]) {
        let Some(view) = &self.view else { return };
        let vp = view.camera.projection_matrix(size[0] / size[1].max(1.0)) * view.camera.view_matrix();
        let (pos, size) = (Vec2::from(origin), Vec2::from(size));
        let mut labels: Vec<ProjectedLabel> = self.connect_points.borrow().projected_labels(vp, pos, size);
        labels.extend(self.lights.borrow().projected_labels(vp, pos, size));
        let draw_list = ui.get_window_draw_list();
        for label in labels {
            let width = ui.calc_text_size(&label.text)[0];
            draw_list.add_text([label.position.x - width * 0.5, label.position.y], label.color, &label.text);
        }
    }

    fn draw_context_menu(&mut self, ui: &Ui, app: &mut EditorApp) {
        let Some(_popup) = ui.begin_popup(CONTEXT_POPUP) else { return };
        match &self.context {
            Some((target, name)) => {
                let (nif_id, block_id) = (target.nif_id().to_owned(), target.block_id());
                let hidden = app.registry.get_session(&nif_id).is_some_and(|s| s.hidden_block_ids.contains(&(block_id as u32)));
                if ui.menu_item(if hidden { "Show" } else { "Hide" }) {
                    app.toggle_visibility(&nif_id, block_id);
                }
                ui.separator();
                ui.text_disabled(format!("[{block_id}] {name}"));
            }
            None => ui.text_disabled("(no mesh under cursor)"),
        }
        let active = app.registry.active_id.clone();
        if app.registry.get_session(&active).is_some_and(|s| !s.hidden_block_ids.is_empty()) {
            ui.separator();
            if ui.menu_item("Unhide All") {
                app.unhide_all(&active);
            }
        }
    }
}

pub fn rebuild_connect_points(cps: &mut ConnectPointDisplay, gpu: &Gpu, app: &EditorApp) {
    let sessions = app.registry.all_sessions();
    let attached: Vec<Vec<AttachedNif>> = sessions
        .iter()
        .map(|s| {
            let children = app.registry.get_children(&s.nif_id);
            children.iter().map(|c| AttachedNif { attachment_point: c.attachment_point.clone().unwrap_or_default(), file_path: c.file_path.clone() }).collect()
        })
        .collect();
    let sources: Vec<ConnectPointSource> = sessions.iter().zip(&attached).map(|(s, a)| ConnectPointSource { nif_id: &s.nif_id, nif: &s.nif, attached: a }).collect();
    cps.rebuild(gpu, &sources, app.scene_radius);
}

fn hand_over_gpu(app: &mut EditorApp, gpu: &Gpu) {
    if app.scene_gpu.is_some() {
        return;
    }
    app.scene_gpu = Some(SceneGpu { gpu: gpu.clone(), textures: TextureCache::default() });
    let ids: Vec<String> = app.registry.all_sessions().iter().map(|s| s.nif_id.clone()).collect();
    for id in ids {
        app.rebuild_scene(Some(&id));
    }
    app.frame_all();
}

fn sf_extracted_dir(settings: Option<&ToolkitSettings>) -> PathBuf {
    settings
        .and_then(|s| s.get_game_paths("starfield").get("extracted_dir").and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| Path::new("extracted").join("starfield"))
}

pub fn apply_frame(camera: &mut OrbitCamera, renderer: &mut SceneRenderer, center: Vec3, radius: f32) {
    camera.frame_on_bounds(center, radius);
    renderer.init_grid(radius);
}

pub fn apply_camera_view(camera: &mut OrbitCamera, view: CameraView) {
    match view {
        CameraView::Front => camera.set_front(),
        CameraView::Back => camera.set_back(),
        CameraView::Side => camera.set_side(),
        CameraView::Left => camera.set_left(),
        CameraView::Top => camera.set_top(),
    }
}

/// `(label, top-left, size)` of the busy panel over the viewport while a NIF loads or attaches.
pub fn loading_overlay(app: &EditorApp, pos: [f32; 2], size: [f32; 2]) -> Option<(String, [f32; 2], [f32; 2])> {
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return None;
    }
    app.busy_label().map(|label| (format!("{label}\u{2026}"), pos, size))
}

fn draw_loading_panel(ui: &Ui, label: &str, pos: [f32; 2], size: [f32; 2]) {
    let draw_list = ui.get_window_draw_list();
    draw_list.add_rect(pos, [pos[0] + size[0], pos[1] + size[1]], [0.0, 0.0, 0.0, 0.45]).filled(true).build();
    let center = [pos[0] + size[0] * 0.5, pos[1] + size[1] * 0.5];
    for (i, (text, color)) in [("Working", [1.0, 1.0, 1.0, 1.0]), (label, [0.8, 0.8, 0.8, 1.0])].into_iter().enumerate() {
        let w = ui.calc_text_size(text)[0];
        draw_list.add_text([center[0] - w * 0.5, center[1] - ui.text_line_height() + i as f32 * ui.text_line_height_with_spacing()], color, text);
    }
}

/// Moves every session's scene root under one root, main first, so one render shows them all; the
/// selection outline path starts with the session index. [`restore_roots`] puts them back.
pub fn take_roots(registry: &mut EditorRegistry) -> (SceneNode, Vec<String>) {
    let ids: Vec<String> = registry.all_sessions().iter().map(|s| s.nif_id.clone()).collect();
    let mut root = SceneNode::new("scene", None, "");
    for id in &ids {
        let s = registry.get_session_mut(id).expect("listed");
        root.children.push(std::mem::replace(&mut s.scene_root, SceneNode::new("nif_root", None, id.as_str())));
    }
    (root, ids)
}

pub fn restore_roots(registry: &mut EditorRegistry, root: SceneNode, ids: &[String]) {
    for (id, node) in ids.iter().zip(root.children) {
        if let Some(s) = registry.get_session_mut(id) {
            s.scene_root = node;
        }
    }
}

/// Mode, toggles, lighting tuning, collision and the selection outline for this frame; the renderer's
/// `scene_root` must be the composite of [`take_roots`].
pub fn sync_renderer(renderer: &mut SceneRenderer, app: &EditorApp, ids: &[String]) {
    renderer.mode = app.render_modes.mode();
    renderer.toggles = app.toggles;
    renderer.toggles.shading = app.lighting_tuning;
    renderer.collision.visible = app.show_collision;
    renderer.collision.shape = app.selection.collision_shape.as_ref().map(|s| CollisionShapeSelection {
        nif_id: s.nif_id.clone(),
        block_id: s.block_id,
        body_id: usize::try_from(s.body_id).ok(),
        shape_index: s.shape_index,
    });
    renderer.selection = None;
    renderer.collision.block = None;
    let selected = app.selection.nif_id.as_deref().zip(app.selection.block_id.and_then(|b| u32::try_from(b).ok()));
    let Some((nif_id, block)) = selected.filter(|_| app.selection.connect_point.is_none()) else { return };
    let path = ids.iter().position(|i| i == nif_id).and_then(|i| {
        let mut path = vec![i];
        let root = renderer.scene_root.as_ref()?.children.get(i)?;
        node_path(root, block, &mut path).then_some(path)
    });
    match path {
        Some(path) => {
            let settings = &app.panels.settings;
            let style = match settings.outline_style() {
                "wireframe" => OutlineStyle::Wireframe,
                "none" => OutlineStyle::None,
                _ => OutlineStyle::Glow,
            };
            renderer.selection = Some(renderer::Selection { path, style, color: settings.outline_color });
        }
        None => renderer.collision.block = Some(CollisionBlockSelection { nif_id: Some(nif_id.to_owned()), block_id: block as usize }),
    }
}

fn node_path(node: &SceneNode, block_id: u32, path: &mut Vec<usize>) -> bool {
    if node.block_id == Some(block_id) {
        return true;
    }
    for (i, child) in node.children.iter().enumerate() {
        path.push(i);
        if node_path(child, block_id, path) {
            return true;
        }
        path.pop();
    }
    false
}

pub fn find_node(node: &SceneNode, block_id: u32) -> Option<&SceneNode> {
    if node.block_id == Some(block_id) {
        return Some(node);
    }
    node.children.iter().find_map(|c| find_node(c, block_id))
}

fn find_node_mut(node: &mut SceneNode, block_id: u32) -> Option<&mut SceneNode> {
    if node.block_id == Some(block_id) {
        return Some(node);
    }
    node.children.iter_mut().find_map(|c| find_node_mut(c, block_id))
}

/// Every session's live particles in world space: at the emitter object, else the system node, else
/// the session root.
pub fn particle_batches(registry: &EditorRegistry) -> Vec<ParticleDrawBatch> {
    let mut out = Vec::new();
    for s in registry.all_sessions() {
        let Some(runtime) = s.extra.particles() else { continue };
        for b in runtime.build_draw_batches() {
            let node = b.emitter_object_block_id.and_then(|id| find_node(&s.scene_root, id as u32)).or_else(|| find_node(&s.scene_root, b.batch.system_block_id as u32));
            out.push(b.batch.transformed(node.unwrap_or(&s.scene_root).world));
        }
    }
    out
}

fn set_palette_scale(node: &mut SceneNode, nif: &NifFile, shader_block: usize, value: f32) {
    let uses_shader = node.block_id.and_then(|b| nif.get_block(b as usize)).and_then(|b| b.get_field("Shader Property")).is_some_and(|r| ref_id(r) == shader_block as i32);
    if uses_shader {
        for mesh in &mut node.meshes {
            mesh.material.palette_scale = value;
        }
    }
    for child in &mut node.children {
        set_palette_scale(child, nif, shader_block, value);
    }
}

fn target_name(registry: &EditorRegistry, target: &Target) -> String {
    let nif = registry.get_session(target.nif_id()).map(|s| &s.nif);
    let block = nif.and_then(|n| n.get_block(target.block_id()));
    let name = block.and_then(|b| match b.get_field("Name") {
        Some(NifValue::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    });
    name.or_else(|| block.map(|b| b.type_name.clone())).unwrap_or_default()
}

fn ray_sphere_t(origin: DVec3, dir: DVec3, center: Vec3, radius: f32) -> Option<f64> {
    if radius <= 0.0 {
        return None;
    }
    let oc = origin - center.as_dvec3();
    let b = oc.dot(dir);
    let disc = b * b - (oc.length_squared() - f64::from(radius).powi(2));
    if disc < 0.0 {
        return None;
    }
    let s = disc.sqrt();
    [-b - s, -b + s].into_iter().find(|t| *t >= 0.0)
}

/// Exact hit distance on a node's triangles, or `None` without triangle data or a hit.
fn ray_triangles_t(node: &SceneNode, origin: DVec3, dir: DVec3) -> Option<Option<f64>> {
    let (verts, tris) = (node.local_verts.as_ref()?, node.local_tris.as_ref()?);
    if tris.is_empty() {
        return None;
    }
    let inv = node.world.as_dmat4().inverse();
    let (o, d) = (inv.transform_point3(origin), inv.transform_vector3(dir));
    Some(pick_face(o, d, verts, tris).map(|(tri, bary)| {
        let [a, b, c] = tris[tri].map(|i| Vec3::from(verts[i as usize]).as_dvec3());
        let hit = node.world.as_dmat4().transform_point3(a * bary.x + b * bary.y + c * bary.z);
        (hit - origin).dot(dir)
    }))
}

fn mesh_nodes<'a>(node: &'a SceneNode, out: &mut Vec<&'a SceneNode>) {
    if node.bound_radius > 0.0 && (!node.meshes.is_empty() || node.local_tris.is_some()) && node.block_id.is_some() {
        out.push(node);
    }
    for child in &node.children {
        mesh_nodes(child, out);
    }
}

/// Closest hit: sphere broad phase, then triangles where a node has them.
/// `extras` are sphere-only pick nodes (lights, connect points).
pub fn pick(registry: &EditorRegistry, extras: &[(Target, Vec3, f32)], origin: DVec3, dir: DVec3) -> Option<Target> {
    let mut best: Option<(f64, Target)> = None;
    let mut consider = |t: f64, target: Target| {
        if best.as_ref().is_none_or(|(b, _)| t < *b) {
            best = Some((t, target));
        }
    };
    for s in registry.all_sessions() {
        let mut nodes = Vec::new();
        mesh_nodes(&s.scene_root, &mut nodes);
        for node in nodes {
            let Some(sphere_t) = ray_sphere_t(origin, dir, node.bound_center, node.bound_radius) else { continue };
            let t = match ray_triangles_t(node, origin, dir) {
                Some(exact) => exact,
                None => Some(sphere_t),
            };
            if let (Some(t), Some(block)) = (t, node.block_id) {
                consider(t, Target::Node { nif_id: s.nif_id.clone(), block_id: block as usize });
            }
        }
    }
    for (target, center, radius) in extras {
        if let Some(t) = ray_sphere_t(origin, dir, *center, *radius) {
            consider(t, target.clone());
        }
    }
    best.map(|(_, t)| t)
}

fn vec3_like(existing: Option<&NifValue>, v: [f64; 3]) -> NifValue {
    match existing {
        Some(NifValue::Vec3(_)) => NifValue::Vec3(v.map(|c| c as f32)),
        _ => vec3_value(v),
    }
}

fn rotation_like(existing: Option<&NifValue>, rows: [[f64; 3]; 3]) -> NifValue {
    match existing {
        Some(NifValue::Matrix33(_)) => NifValue::Matrix33(std::array::from_fn(|c| std::array::from_fn(|r| rows[r][c] as f32))),
        _ => rotation_value(rows),
    }
}

fn transform_to_mat4(t: &Transform) -> Mat4 {
    let r = &t.rotation;
    let col = |j: usize| glam::DVec4::new(r[0][j], r[1][j], r[2][j], 0.0) * t.scale;
    glam::DMat4::from_cols(col(0), col(1), col(2), glam::DVec4::new(t.translation[0], t.translation[1], t.translation[2], 1.0)).as_mat4()
}

/// Writes a node's local matrix to its Translation / Scale / Rotation.
pub fn write_node_local(nif: &mut NifFile, block_id: usize, local: Mat4) {
    let Some(block) = nif.blocks.get_mut(block_id) else { return };
    let t = local.w_axis.truncate().as_dvec3().to_array();
    block.set_field("Translation", vec3_like(block.get_field("Translation"), t));
    let scale = local.x_axis.truncate().length();
    if scale > 0.001 {
        block.set_field("Scale", NifValue::Float(f64::from(scale)));
    }
    if block.get_field("Rotation").is_some() {
        let inv = 1.0 / scale.max(0.001);
        let rows = [0, 1, 2].map(|i| (local.col(i).truncate() * inv).as_dvec3().to_array());
        block.set_field("Rotation", rotation_like(block.get_field("Rotation"), rows));
    }
}

pub fn write_cp_translation(nif: &mut NifFile, block_id: usize, index: usize, owner_id: usize, world: [f64; 3]) -> bool {
    let owner = nif.world_transform(owner_id);
    let offset = [0, 1, 2].map(|i| world[i] - owner.translation[i]);
    let local = [0, 1, 2].map(|j| (0..3).map(|i| owner.rotation[i][j] * offset[i]).sum::<f64>());
    let Some(block) = nif.blocks.get_mut(block_id) else { return false };
    let Some(NifValue::Array(mut points)) = block.get_field("Connect Points").cloned() else { return false };
    let Some(NifValue::Struct(cp)) = points.get_mut(index) else { return false };
    let value = vec3_like(cp.get("Translation"), local);
    cp.insert("Translation".into(), value);
    block.set_field("Connect Points", NifValue::Array(points));
    true
}

fn apply_gizmo(app: &mut EditorApp, target: &Target, world: Mat4) {
    let nif_id = target.nif_id().to_owned();
    match target {
        Target::Node { block_id, .. } => {
            let parent_world = {
                let Some(s) = app.registry.get_session(&nif_id) else { return };
                let parent = s.nif.parent_map().get(block_id).copied();
                parent.and_then(|p| find_node(&s.scene_root, p as u32)).map_or_else(|| session_base_transform(&app.registry, &nif_id), |n| n.world)
            };
            let local = parent_world.inverse() * world;
            let Some(s) = app.registry.get_session_mut(&nif_id) else { return };
            write_node_local(&mut s.nif, *block_id, local);
            if let Some(node) = find_node_mut(&mut s.scene_root, *block_id as u32) {
                node.transform = local;
            }
            update_session_transforms(&mut app.registry);
        }
        Target::Light { block_id, .. } => {
            let Some(s) = app.registry.get_session_mut(&nif_id) else { return };
            let parent_world = s.nif.parent_map().get(block_id).map_or(Mat4::IDENTITY, |p| transform_to_mat4(&s.nif.world_transform(*p)));
            let local = (parent_world.inverse() * world).w_axis.truncate().as_dvec3().to_array();
            if let Some(block) = s.nif.blocks.get_mut(*block_id) {
                block.set_field("Translation", vec3_like(block.get_field("Translation"), local));
            }
            app.overlays_dirty = true;
        }
        Target::ConnectPoint { block_id, index, .. } => {
            let (owner_id, name) = {
                let cps = app_cp_owner(app, &nif_id, *block_id, *index);
                let Some(found) = cps else { return };
                found
            };
            let Some(s) = app.registry.get_session_mut(&nif_id) else { return };
            if !write_cp_translation(&mut s.nif, *block_id, *index, owner_id, world.w_axis.truncate().as_dvec3().to_array()) {
                return;
            }
            let cp_world = cp_world_transform(&s.nif, &name);
            let children: Vec<String> = app.registry.get_children(&nif_id).iter().filter(|c| c.attachment_point.as_deref() == Some(name.as_str())).map(|c| c.nif_id.clone()).collect();
            for child in children {
                if let Some(node) = app.registry.get_session_mut(&child).and_then(|c| c.attachment_node.as_mut()) {
                    node.node.transform = cp_world;
                }
            }
            update_session_transforms(&mut app.registry);
            app.overlays_dirty = true;
        }
    }
}

/// Owner block and point name of a parent connect point, from the NIF (the display's nodes are not
/// reachable from the app).
fn app_cp_owner(app: &EditorApp, nif_id: &str, block_id: usize, index: usize) -> Option<(usize, String)> {
    let nif = &app.registry.get_session(nif_id)?.nif;
    let display = ConnectPointDisplay::new();
    let geometry = display.collect(nif, nif_id, &[]);
    geometry.nodes.into_iter().find(|n| n.cp_block_id == block_id && n.cp_index == index).map(|n| (n.owner_id, n.node.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{test_app, write_nif};

    #[test]
    fn zoom_out_keeps_far_plane_ahead_of_framed_scene() {
        let mut camera = OrbitCamera::default();
        camera.frame_on_bounds(Vec3::ZERO, 5203.5);
        assert!(camera.far > camera.distance + 5203.5);
        for _ in 0..5 {
            camera.zoom(-1.0);
        }
        assert!(camera.distance > 20814.0);
        assert!(camera.far > camera.distance + 5203.5);
    }

    fn triangle_node(nif_id: &str, block: u32, z: f32) -> SceneNode {
        let mut node = SceneNode::new("tri", Some(block), nif_id);
        node.transform = Mat4::from_translation(Vec3::new(0.0, 0.0, z));
        node.local_verts = Some(std::sync::Arc::new(vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]]));
        node.local_tris = Some(std::sync::Arc::new(vec![[0, 1, 2]]));
        node.bound_radius = 1.0;
        node
    }

    #[test]
    fn pick_prefers_the_nearest_triangle_and_composes_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.load_nif(&write_nif(dir.path(), "a.nif"));
        app.wait_for_background();
        let root = &mut app.registry.get_session_mut(MAIN_ID).unwrap().scene_root;
        root.children = vec![triangle_node(MAIN_ID, 1, 0.0), triangle_node(MAIN_ID, 2, 5.0)];
        update_session_transforms(&mut app.registry);
        let root = &mut app.registry.get_session_mut(MAIN_ID).unwrap().scene_root;
        for c in &mut root.children {
            c.bound_center = c.world.transform_point3(Vec3::ZERO);
        }
        let down = (DVec3::new(0.0, 0.0, 10.0), DVec3::new(0.0, 0.0, -1.0));
        assert_eq!(pick(&app.registry, &[], down.0, down.1), Some(Target::Node { nif_id: MAIN_ID.into(), block_id: 2 }));
        // Sphere hit but triangle miss: nothing.
        assert_eq!(pick(&app.registry, &[], DVec3::new(0.9, 0.9, 10.0), down.1), None);
        let light = (Target::Light { nif_id: MAIN_ID.into(), block_id: 7 }, Vec3::new(0.0, 0.0, 8.0), 0.5);
        assert_eq!(pick(&app.registry, std::slice::from_ref(&light), down.0, down.1), Some(light.0));

        let (root, ids) = take_roots(&mut app.registry);
        assert_eq!((ids.as_slice(), root.children.len()), ([MAIN_ID.to_owned()].as_slice(), 1));
        let mut path = vec![0];
        assert!(node_path(&root.children[0], 2, &mut path));
        assert_eq!(path, [0, 1]);
        restore_roots(&mut app.registry, root, &ids);
        assert_eq!(app.registry.get_session(MAIN_ID).unwrap().scene_root.children.len(), 2);
    }

    #[test]
    fn node_write_back_round_trips_through_the_block() {
        let mut nif = NifFile::new("fo4");
        crate::app::force_root_ninode(&mut nif);
        let id = nif.add_block("NiNode", None);
        nif.blocks[id].set_field("Rotation", rotation_value([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
        let local = Mat4::from_scale_rotation_translation(Vec3::splat(2.0), glam::Quat::from_rotation_z(0.5), Vec3::new(1.0, 2.0, 3.0));
        write_node_local(&mut nif, id, local);
        let back = transform_to_mat4(&Transform::from_block(&nif.blocks[id]));
        assert!(back.abs_diff_eq(local, 1e-5), "{back:?} vs {local:?}");
    }

    /// The composite render (main session, connect-point overlay, selection outline) against a stored
    /// baseline; the first run on a machine without one writes it, and `MK_BLESS=1` re-captures it.
    #[test]
    fn composite_render_matches_golden() {
        let Some(parity) = std::env::var_os("MK_PARITY_DIR").map(std::path::PathBuf::from) else {
            eprintln!("skipped composite_render_matches_golden: MK_PARITY_DIR is not set");
            return;
        };
        let pistol = parity.join("u2/fixture/fo4/meshes/weapons/10mmpistol/10mmpistol.nif");
        if !pistol.is_file() {
            eprintln!("skipping: no fixture {}", pistol.display());
            return;
        }
        let gpu = match Gpu::headless() {
            Ok(gpu) => gpu,
            Err(e) => return eprintln!("skipping GPU test: {e}"),
        };
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.scene_gpu = Some(SceneGpu { gpu: gpu.clone(), textures: TextureCache::default() });
        app.load_nif(&pistol);
        app.wait_for_background();
        let mut renderer = SceneRenderer::new(&gpu);
        renderer.ensure_game_backend(&gpu, GameId::Fo4);
        let cps = Rc::new(RefCell::new(ConnectPointDisplay::new()));
        renderer.overlays.push(Box::new(Shared(cps.clone())));
        cps.borrow_mut().set_visible(true);
        rebuild_connect_points(&mut cps.borrow_mut(), &gpu, &app);
        assert!(!cps.borrow().nodes().is_empty(), "10mm pistol has parent connect points");
        let mut nodes = Vec::new();
        mesh_nodes(&app.registry.get_session(MAIN_ID).unwrap().scene_root, &mut nodes);
        let block = nodes.first().and_then(|n| n.block_id).expect("a mesh node");
        app.selection.select(MAIN_ID, i64::from(block));

        let mut camera = OrbitCamera::default();
        let (center, radius) = crate::app::aggregate_bounds(&app.registry.get_session(MAIN_ID).unwrap().scene_root);
        apply_frame(&mut camera, &mut renderer, center, radius);
        let (root, ids) = take_roots(&mut app.registry);
        renderer.scene_root = Some(root);
        sync_renderer(&mut renderer, &app, &ids);
        assert_eq!(renderer.selection.as_ref().map(|s| s.path[0]), Some(0));
        renderer.ensure_fbo(&gpu, 320, 240);
        renderer.try_render(&gpu, &camera, &renderer::LightingSetup::default()).unwrap();
        let image = renderer::read_rgba(&gpu, renderer.color_texture().unwrap()).unwrap();
        restore_roots(&mut app.registry, renderer.scene_root.take().unwrap(), &ids);
        assert!(image.pixels().any(|p| *p != image.pixels().next().copied().unwrap()), "render is blank");

        let golden_path = parity.join("a1/editor/viewport/10mmpistol_composite.png");
        let golden = golden_path.as_path();
        if !golden.is_file() || std::env::var_os("MK_BLESS").is_some() {
            std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
            image.save(golden).unwrap();
            eprintln!("wrote baseline {}", golden.display());
            return;
        }
        let actual = dir.path().join("actual.png");
        image.save(&actual).unwrap();
        let diff = parity::diff_png(golden, &actual, 8).unwrap();
        assert!(diff.differing_pixels <= 32, "{} pixels differ (max delta {})", diff.differing_pixels, diff.max_channel_delta);
    }

    #[test]
    fn connect_point_write_back_is_in_owner_space() {
        let mut nif = NifFile::new("fo4");
        crate::app::force_root_ninode(&mut nif);
        nif.blocks[0].set_field("Translation", vec3_value([10.0, 0.0, 0.0]));
        let cps = nif.add_block("BSConnectPoint::Parents", None);
        let point = NifValue::Struct([("Parent".to_owned(), NifValue::String(String::new())), ("Translation".to_owned(), vec3_value([0.0; 3]))].into_iter().collect());
        nif.blocks[cps].set_field("Connect Points", NifValue::Array(vec![point]));
        assert!(write_cp_translation(&mut nif, cps, 0, 0, [12.0, 1.0, 0.0]));
        let Some(NifValue::Array(points)) = nif.blocks[cps].get_field("Connect Points") else { panic!() };
        let Some(NifValue::Struct(p)) = points.first() else { panic!() };
        assert_eq!(p.get("Translation"), Some(&vec3_value([2.0, 1.0, 0.0])));
    }
}
