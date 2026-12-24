use std::cell::RefCell;
use std::rc::Rc;

use glam::Vec3;
use mesh_workspace::lines::{LinesHandle, LinesOverlay, push_brush_ring};
use mesh_workspace::MeshViewport;
use mesh_workspace::viewport::PickMesh;
use nif_core::skinning::SkinData;
use renderer::frame::FrameInfo;
use renderer::overlay::DrawStyle;
use renderer::picking::{MeshPicker, unproject_ray};
use renderer::skinned::{DrawParams, SegmentSubmesh, SkinnedMesh, SkinnedRenderer};
use renderer::{Gpu, Overlay};
use ui_kit::dear_app::imgui::{Condition, Key, MouseButton, Ui, WindowFlags};
use ui_kit::dear_app::{GpuApi, wgpu};
use ui_kit::widgets::scaled;

use crate::app::{
    BrushType, DisplayMode, WeightPainterApp, all_bone_colors, segment_boundary_edges, segment_color,
    segment_submeshes, segment_vertex_colors, wireframe_edges,
};
use crate::panels::BRUSHES;

const WIRE_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.3];
const SEGMENT_EDGE_COLOR: [f32; 4] = [1.0, 0.7, 0.0, 0.85];
const GRADIENT_COLOR: [f32; 4] = [1.0, 0.9, 0.2, 0.9];
const MIRROR_RING_COLOR: [f32; 4] = [0.4, 0.7, 1.0, 0.25];
const REFERENCE_ALPHA: f32 = 0.25;
const SEGMENT_DIM: f32 = 0.25;

pub struct MeshScene {
    pub target: Option<SkinnedMesh>,
    pub reference: Option<SkinnedMesh>,
    pub mode: DisplayMode,
    pub selected_bone: i32,
    pub selected_segment: i32,
    pub show_mask: bool,
}

impl Default for MeshScene {
    fn default() -> Self {
        Self {
            target: None,
            reference: None,
            mode: DisplayMode::Weights,
            selected_bone: -1,
            selected_segment: -1,
            show_mask: false,
        }
    }
}

pub type SceneHandle = Rc<RefCell<MeshScene>>;

struct MeshOverlay {
    scene: SceneHandle,
    renderer: Option<SkinnedRenderer>,
    failed: bool,
}

impl Overlay for MeshOverlay {
    fn draw(&mut self, gpu: &Gpu, pass: &mut wgpu::RenderPass<'_>, frame: &FrameInfo) {
        let scene = self.scene.borrow();
        if self.failed || (scene.target.is_none() && scene.reference.is_none()) {
            return;
        }
        if self.renderer.is_none() {
            match SkinnedRenderer::for_scene_pass(gpu) {
                Ok(r) => self.renderer = Some(r),
                Err(err) => {
                    log::warn!("weight painter renderer unavailable: {err}");
                    self.failed = true;
                    return;
                }
            }
        }
        let renderer = self.renderer.as_ref().expect("set above");
        let base = DrawParams {
            mvp: frame.proj * frame.view,
            ..Default::default()
        };
        if let Some(reference) = &scene.reference {
            let draw = DrawParams {
                alpha: REFERENCE_ALPHA,
                ..base.clone()
            };
            renderer.render(gpu, pass, reference, &draw);
        }
        let Some(mesh) = &scene.target else {
            return;
        };
        let draw = DrawParams {
            weight_mode: scene.mode == DisplayMode::Weights,
            selected_bone_index: scene.selected_bone,
            segment_mode: matches!(scene.mode, DisplayMode::Segments | DisplayMode::AllWeights),
            vertex_color_mode: scene.mode == DisplayMode::VertexColors,
            show_mask: scene.show_mask,
            ..base
        };
        if scene.mode == DisplayMode::Segments && !mesh.segment_submeshes.is_empty() {
            renderer.render_submeshes(gpu, pass, mesh, &draw, scene.selected_segment, SEGMENT_DIM);
        } else {
            renderer.render(gpu, pass, mesh, &draw);
        }
    }
}

pub fn build_target_mesh(gpu: &Gpu, sd: &SkinData) -> Option<SkinnedMesh> {
    let (sorted, runs) = segment_submeshes(sd);
    let gpu_skin = SkinData {
        triangles: sorted,
        ..sd.clone()
    };
    let mut mesh = SkinnedMesh::from_skin_data(gpu, &gpu_skin, None)?;
    mesh.segment_submeshes = runs
        .into_iter()
        .map(|(segment_id, start_index, tri_count)| SegmentSubmesh {
            segment_id,
            start_index,
            tri_count,
            color: segment_color(segment_id),
        })
        .collect();
    if let Some(colors) = sd.vertex_colors.as_ref().filter(|c| c.len() == sd.num_vertices()) {
        mesh.set_vertex_colors(gpu, colors);
    }
    Some(mesh)
}

fn segment_colors_for(app: &WeightPainterApp, sd: &SkinData) -> Vec<[f32; 3]> {
    if app.display_mode == DisplayMode::AllWeights {
        all_bone_colors(sd)
    } else {
        segment_vertex_colors(sd, app.selected_segment_id)
    }
}

fn push_edges(lines: &LinesHandle, vertices: &[[f32; 3]], edges: &[[u32; 2]], color: [f32; 4]) {
    let mut lines = lines.borrow_mut();
    lines.batch.clear();
    for [a, b] in edges {
        if let (Some(a), Some(b)) = (vertices.get(*a as usize), vertices.get(*b as usize)) {
            lines.batch.push(*a, *b, color);
        }
    }
}

fn face_normal(sd: &SkinData, tri: usize) -> Vec3 {
    let Some(t) = sd.triangles.get(tri) else {
        return Vec3::Z;
    };
    let [a, b, c] = t.map(|v| Vec3::from(sd.vertices[v as usize]));
    let n = (b - a).cross(c - a);
    if n.length() > 1e-6 { n.normalize() } else { Vec3::Z }
}

#[derive(Default)]
pub struct WeightViewport {
    pub view: MeshViewport,
    scene: SceneHandle,
    wire: Option<LinesHandle>,
    edges: Option<LinesHandle>,
    cursor_lines: Option<LinesHandle>,
    picker: Option<MeshPicker>,
    /// Shown flags the line batches were last built for.
    built_flags: Option<(bool, bool)>,
    pub painting: bool,
    pub hover_vertex: Option<usize>,
    cursor: Option<(Vec3, Vec3)>,
    shift_held: bool,
    pre_shift_brush: Option<BrushType>,
}

impl WeightViewport {
    pub fn gpu(&self) -> Option<Gpu> {
        self.view.view.as_ref().map(|v| v.gpu().clone())
    }

    pub fn sync(&mut self, gpu: &Gpu, app: &mut WeightPainterApp) {
        let dirty = std::mem::take(&mut app.dirty);
        let mut scene = self.scene.borrow_mut();
        let mut geometry = dirty.mesh;
        match app.skin_data.as_ref() {
            Some(sd) if dirty.mesh || scene.target.is_none() => {
                scene.target = build_target_mesh(gpu, sd);
                self.picker = Some(MeshPicker::new(&sd.vertices, &sd.triangles));
                if let Some(mesh) = &scene.target {
                    mesh.set_segment_colors(gpu, &segment_colors_for(app, sd));
                    mesh.set_mask(gpu, app.mask.as_deref().unwrap_or(&vec![0.0; sd.num_vertices()]));
                }
                geometry = true;
            }
            Some(sd) => {
                if let Some(mesh) = &scene.target {
                    if dirty.weights {
                        if let Err(err) = mesh.set_weights(gpu, &sd.weights, &sd.bone_indices) {
                            log::error!("{err}");
                        }
                    }
                    if dirty.segments || (dirty.weights && app.display_mode == DisplayMode::AllWeights) {
                        mesh.set_segment_colors(gpu, &segment_colors_for(app, sd));
                    }
                    if dirty.mask {
                        mesh.set_mask(gpu, app.mask.as_deref().unwrap_or(&vec![0.0; sd.num_vertices()]));
                    }
                }
                geometry |= dirty.segments;
            }
            None if scene.target.is_some() => {
                scene.target = None;
                self.picker = None;
                geometry = true;
            }
            None => {}
        }
        if dirty.reference || (scene.reference.is_none() != app.reference_skin.is_none()) {
            scene.reference = app
                .reference_skin
                .as_ref()
                .and_then(|r| SkinnedMesh::from_skin_data(gpu, r, None));
        }
        scene.mode = app.display_mode;
        scene.selected_bone = app.selected_bone_idx;
        scene.selected_segment = app.selected_segment_id;
        scene.show_mask = app.show_mask;
        drop(scene);

        let flags = (app.show_wireframe, app.show_segment_edges);
        if geometry || self.built_flags != Some(flags) {
            self.built_flags = Some(flags);
            let sd = app.skin_data.as_ref();
            let vertices = sd.map_or(&[][..], |sd| sd.vertices.as_slice());
            if let Some(wire) = &self.wire {
                let edges = sd.filter(|_| app.show_wireframe).map(wireframe_edges).unwrap_or_default();
                push_edges(wire, vertices, &edges, WIRE_COLOR);
            }
            if let Some(lines) = &self.edges {
                let edges = sd
                    .filter(|_| app.show_segment_edges)
                    .map(segment_boundary_edges)
                    .unwrap_or_default();
                push_edges(lines, vertices, &edges, SEGMENT_EDGE_COLOR);
            }
        }
    }

    fn rebuild_cursor_lines(&self, app: &WeightPainterApp) {
        let Some(lines) = &self.cursor_lines else {
            return;
        };
        let mut lines = lines.borrow_mut();
        lines.batch.clear();
        let Some((point, normal)) = self.cursor else {
            return;
        };
        if app.brush_type == BrushType::Gradient
            && app.gradient_pending
            && let Some(start) = app.gradient_start
        {
            lines.batch.push(start, point.to_array(), GRADIENT_COLOR);
        }
        let alpha = if self.painting { 0.95 } else { 0.8 };
        let color = match app.brush_type {
            BrushType::Segment if app.selected_segment_id >= 0 => {
                let [r, g, b] = segment_color(app.selected_segment_id);
                [r, g, b, alpha]
            }
            BrushType::Mask => [0.3, 0.3, 0.3, alpha],
            BrushType::Unmask => [0.9, 0.9, 0.3, alpha],
            _ if self.painting => [1.0, 0.4, 0.2, 0.95],
            _ => [1.0, 1.0, 1.0, 0.8],
        };
        let radius = app.brush_radius as f32;
        push_brush_ring(&mut lines.batch, point, normal, radius, color);
        if app.mirror_x {
            let flip = Vec3::new(-1.0, 1.0, 1.0);
            push_brush_ring(&mut lines.batch, point * flip, normal * flip, radius, MIRROR_RING_COLOR);
        }
    }

    pub fn draw(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>, app: &mut WeightPainterApp) {
        let (wire, edges, cursor_lines, scene) = (
            &mut self.wire,
            &mut self.edges,
            &mut self.cursor_lines,
            self.scene.clone(),
        );
        let view = self.view.ensure(gpu, |view| {
            view.renderer.init_grid(0.0);
            view.renderer.grid_visible = true;
            view.renderer.overlays.push(Box::new(MeshOverlay {
                scene,
                renderer: None,
                failed: false,
            }));
            for (slot, depth_test) in [(wire, true), (edges, false), (cursor_lines, false)] {
                let (overlay, handle) = LinesOverlay::new(1.0, DrawStyle { depth_test, blend: true });
                view.renderer.overlays.push(overlay);
                *slot = Some(handle);
            }
        });
        view.camera = app.camera.clone();
        let gpu_handle = view.gpu().clone();
        self.sync(&gpu_handle, app);
        self.rebuild_cursor_lines(app);

        let io = ui.io();
        let camera_input = io.key_alt()
            || io.mouse_down(MouseButton::Middle)
            || io.mouse_down(MouseButton::Right)
            || io.mouse_wheel() != 0.0;
        let pick = match (&self.picker, &app.skin_data) {
            (Some(picker), Some(sd)) => Some(PickMesh {
                picker,
                vertices: &sd.vertices,
                triangles: &sd.triangles,
            }),
            _ => None,
        };
        self.view.draw(ui, gpu, None, pick);
        let hovered = self.view.hovered;
        if hovered
            && camera_input
            && let Some(view) = &self.view.view
        {
            app.camera = view.camera.clone();
        }
        if hovered {
            self.handle_mouse(ui, app, camera_input);
        } else {
            self.cursor = None;
        }
        if ui.is_window_focused() || hovered {
            self.handle_keys(ui, app);
        }
        self.draw_vertex_info(ui, app);

        let y = ui.window_size()[1] - ui.text_line_height_with_spacing() - scaled(ui, 4.0);
        ui.set_cursor_pos([ui.cursor_pos()[0], y]);
        ui.text(&app.status_text);
    }

    fn handle_mouse(&mut self, ui: &Ui, app: &mut WeightPainterApp, camera_input: bool) {
        let io = ui.io();
        let lmb = io.mouse_down(MouseButton::Left);
        if !lmb {
            self.painting = false;
        }
        if io.key_alt() || io.mouse_down(MouseButton::Middle) || io.mouse_down(MouseButton::Right) {
            self.cursor = None;
            return;
        }
        let Some(sd) = app.skin_data.as_ref() else {
            self.cursor = None;
            self.hover_vertex = None;
            return;
        };
        self.cursor = self
            .view
            .hover
            .as_ref()
            .map(|h| (h.point, face_normal(sd, h.triangle)));
        let can_paint = app.selected_bone_idx >= 0
            || matches!(app.brush_type, BrushType::Segment | BrushType::Mask | BrushType::Unmask);
        if lmb && can_paint && !camera_input {
            let Some(hit) = self.view.hover else {
                return;
            };
            self.paint(app, hit.point.to_array(), hit.triangle);
            return;
        }
        self.hover_vertex = self.pick_hover_vertex(ui);
    }

    fn pick_hover_vertex(&self, ui: &Ui) -> Option<usize> {
        let (picker, view) = (self.picker.as_ref()?, self.view.view.as_ref()?);
        let [mx, my] = ui.io().mouse_pos();
        let [w, h] = self.view.size;
        let (x, y) = (mx - self.view.origin[0], my - self.view.origin[1]);
        if x < 0.0 || y < 0.0 || x > w || y > h {
            return None;
        }
        let aspect = w / h.max(1.0);
        let (origin, dir) = unproject_ray(
            x,
            y,
            w,
            h,
            &view.camera.view_matrix(),
            &view.camera.projection_matrix(aspect),
        );
        picker.pick_vertex(origin, dir, 2.0)
    }

    fn paint(&mut self, app: &mut WeightPainterApp, point: [f32; 3], tri: usize) {
        if app.brush_type == BrushType::Gradient {
            if !self.painting {
                self.painting = true;
                match app.gradient_start.filter(|_| app.gradient_pending) {
                    None => {
                        app.gradient_start = Some(point);
                        app.gradient_pending = true;
                        app.status_text = "Gradient: click endpoint".into();
                    }
                    Some(start) => {
                        app.push_undo("Brush: gradient");
                        app.apply_gradient(start, point);
                        app.gradient_pending = false;
                        app.gradient_start = None;
                        app.status_text = "Gradient applied".into();
                    }
                }
            }
            return;
        }
        if !self.painting {
            app.push_undo(&format!("Brush: {}", brush_id(app.brush_type)));
            self.painting = true;
        }
        match app.brush_type {
            BrushType::Segment => app.apply_segment_brush(point, tri),
            BrushType::Mask | BrushType::Unmask => {
                app.apply_mask_brush(point, app.brush_type == BrushType::Unmask, Some(tri));
            }
            _ => app.apply_brush(point, Some(tri)),
        }
        let p = Vec3::from(point);
        self.hover_vertex = app.skin_data.as_ref().and_then(|sd| {
            sd.vertices
                .iter()
                .map(|v| Vec3::from(*v).distance(p))
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        });
    }

    fn handle_keys(&mut self, ui: &Ui, app: &mut WeightPainterApp) {
        let io = ui.io();
        if io.key_shift() && !self.shift_held {
            self.shift_held = true;
            if app.brush_type != BrushType::Smooth {
                self.pre_shift_brush = Some(app.brush_type);
                app.brush_type = BrushType::Smooth;
            }
        } else if !io.key_shift() && self.shift_held {
            self.shift_held = false;
            if let Some(brush) = self.pre_shift_brush.take() {
                app.brush_type = brush;
            }
        }
        if io.want_text_input() {
            return;
        }
        handle_hotkeys(app, io.key_ctrl(), |k| ui.is_key_pressed_with_repeat(k, true));
    }

    fn draw_vertex_info(&self, ui: &Ui, app: &WeightPainterApp) {
        let (Some(vi), Some(sd)) = (self.hover_vertex, app.skin_data.as_ref()) else {
            return;
        };
        if vi >= sd.num_vertices() {
            return;
        }
        let weights = sd.get_vertex_weights(vi);
        if weights.is_empty() {
            return;
        }
        let [mx, my] = ui.io().mouse_pos();
        ui.window(format!("##vertex_info_{vi}"))
            .position([mx + scaled(ui, 16.0), my + scaled(ui, 16.0)], Condition::Always)
            .bg_alpha(0.75)
            .flags(
                WindowFlags::NO_DECORATION
                    | WindowFlags::ALWAYS_AUTO_RESIZE
                    | WindowFlags::NO_SAVED_SETTINGS
                    | WindowFlags::NO_FOCUS_ON_APPEARING
                    | WindowFlags::NO_NAV
                    | WindowFlags::NO_MOVE
                    | WindowFlags::NO_INPUTS,
            )
            .build(|| {
                ui.text(format!("Vertex {vi}"));
                ui.separator();
                for (bone, w) in &weights {
                    ui.text_colored(weight_color(*w), format!("  {bone}: {w:.3}"));
                }
            });
    }
}

/// Blue (0) to green (0.5) to red (1), as in the tooltip.
pub fn weight_color(w: f32) -> [f32; 4] {
    let r = (w * 2.0).min(1.0);
    let g = if w > 0.5 { ((1.0 - w) * 2.0).min(1.0) } else { (w * 2.0).min(1.0) };
    let b = (1.0 - w * 2.0).max(0.0);
    [r, g, b, 1.0]
}

pub fn brush_id(brush: BrushType) -> String {
    BRUSHES
        .iter()
        .find(|(_, b)| *b == brush)
        .map_or_else(String::new, |(label, _)| label.to_lowercase())
}

/// Workspace-wide Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z. These also run in the viewport,
/// stepping twice per press there.
pub fn handle_undo_keys(app: &mut WeightPainterApp, ctrl: bool, shift: bool, pressed: impl Fn(Key) -> bool) {
    if !ctrl {
        return;
    }
    if pressed(Key::Z) && !shift {
        app.undo();
    }
    if pressed(Key::Y) || (shift && pressed(Key::Z)) {
        app.redo();
    }
}

/// `_handle_keyboard_shortcuts` minus Shift and undo; `pressed` reports a key press this frame.
pub fn handle_hotkeys(app: &mut WeightPainterApp, ctrl: bool, pressed: impl Fn(Key) -> bool) {
    if pressed(Key::LeftBracket) {
        app.brush_radius = (app.brush_radius * 0.9).max(0.1);
    }
    if pressed(Key::RightBracket) {
        app.brush_radius = (app.brush_radius * 1.1).min(50.0);
    }
    if ctrl {
        return;
    }
    let keys = [Key::Key1, Key::Key2, Key::Key3, Key::Key4, Key::Key5, Key::Key6, Key::Key7];
    for (key, (_, brush)) in keys.into_iter().zip(BRUSHES) {
        if pressed(key) {
            app.brush_type = brush;
            if brush == BrushType::Segment {
                app.set_display_mode(DisplayMode::Segments);
            }
        }
    }
    let toggle = |app: &mut WeightPainterApp, mode: DisplayMode, other: DisplayMode| {
        app.set_display_mode(if app.display_mode == mode { other } else { mode });
    };
    if pressed(Key::P) {
        toggle(app, DisplayMode::Segments, DisplayMode::Weights);
    }
    if pressed(Key::W) {
        let next = if app.display_mode == DisplayMode::Weights { DisplayMode::Shaded } else { DisplayMode::Weights };
        app.set_display_mode(next);
    }
    if pressed(Key::A) {
        toggle(app, DisplayMode::AllWeights, DisplayMode::Weights);
    }
    if pressed(Key::V) && app.skin_data.as_ref().is_some_and(|sd| sd.vertex_colors.is_some()) {
        toggle(app, DisplayMode::VertexColors, DisplayMode::Weights);
    }
    if pressed(Key::X) {
        app.mirror_x = !app.mirror_x;
    }
    if pressed(Key::N) {
        app.auto_normalize = !app.auto_normalize;
    }
    if pressed(Key::F) {
        app.show_wireframe = !app.show_wireframe;
    }
    if pressed(Key::B) {
        app.show_segment_edges = !app.show_segment_edges;
    }
    if pressed(Key::M) {
        app.show_mask = !app.show_mask;
        app.dirty.mask = true;
    }
}
