use std::collections::HashMap;

use swf_native::shapes::ShapeDef;
use ui_kit::dear_app::imgui::{MouseButton, Ui};

use crate::core::Core;
use crate::scene::{AffineTransform, SwfScene};
use crate::tess::{Mesh, tessellate};
use crate::tools::{ToolId, Tools, View};

const BACKGROUND: [f32; 4] = [0.12, 0.12, 0.14, 1.0];
const GRID: [f32; 4] = [0.6, 0.6, 0.6, 0.18];
const GHOST_ALPHA: f64 = 0.18;

/// Per-shape tessellation, redone only when the shape changes.
#[derive(Default)]
pub struct MeshCache(HashMap<u16, (ShapeDef, Mesh)>);

impl MeshCache {
    pub fn get(&mut self, shape: &ShapeDef) -> &Mesh {
        let entry = self.0.entry(shape.shape_id).or_insert_with(|| (shape.clone(), tessellate(shape)));
        if entry.0 != *shape {
            *entry = (shape.clone(), tessellate(shape));
        }
        &entry.1
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// One canvas-space triangle with straight (non-premultiplied) RGBA.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tri {
    pub points: [[f64; 2]; 3],
    pub color: [f32; 4],
}

fn push_mesh(out: &mut Vec<Tri>, mesh: &Mesh, transform: &AffineTransform, opacity: f64) {
    let m = transform.to_matrix();
    let place = |p: [f32; 2]| {
        let (x, y) = (p[0] as f64, p[1] as f64);
        [m.scale_x * x + m.rotate_skew_1 * y + transform.x, m.rotate_skew_0 * x + m.scale_y * y + transform.y]
    };
    for t in mesh.indices.chunks_exact(3) {
        let c = mesh.colors[t[0] as usize];
        out.push(Tri {
            points: [place(mesh.positions[t[0] as usize]), place(mesh.positions[t[1] as usize]), place(mesh.positions[t[2] as usize])],
            color: [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, c[3] as f32 / 255.0 * opacity as f32],
        });
    }
}

/// Everything the canvas shows for the current frame; onion-skin ghosts first at 18 % opacity.
pub fn scene_triangles(scene: &SwfScene, onion_range: Option<usize>, cache: &mut MeshCache) -> Vec<Tri> {
    let mut out = Vec::new();
    if let Some(range) = onion_range {
        let mut ghost = scene.clone();
        let current = scene.current_frame;
        for frame in current.saturating_sub(range)..scene.total_frames().min(current + range + 1) {
            if frame == current {
                continue;
            }
            ghost.current_frame = frame;
            for e in ghost.render_entries() {
                push_mesh(&mut out, cache.get(e.shape), &e.transform, e.opacity * GHOST_ALPHA);
            }
        }
    }
    for e in scene.render_entries() {
        push_mesh(&mut out, cache.get(e.shape), &e.transform, e.opacity);
    }
    out
}

pub struct Canvas {
    pub cache: MeshCache,
    pub captured: Option<ToolId>,
    pub fit_on_next_viewport: bool,
    pub onion_skin: bool,
    pub onion_range: usize,
}

impl Default for Canvas {
    fn default() -> Self {
        Self { cache: MeshCache::default(), captured: None, fit_on_next_viewport: true, onion_skin: false, onion_range: 2 }
    }
}

impl Canvas {
    pub fn draw(&mut self, ui: &Ui, core: &mut Core, tools: &mut Tools, active: ToolId) {
        let size = ui.content_region_avail();
        let (w, h) = (size[0].max(1.0), size[1].max(1.0));
        core.camera.viewport_width = w as f64;
        core.camera.viewport_height = h as f64;
        core.camera.canvas_width = core.scene().canvas_width as f64;
        core.camera.canvas_height = core.scene().canvas_height as f64;
        if self.fit_on_next_viewport && w >= 40.0 && h >= 40.0 {
            core.camera.fit_canvas();
            self.fit_on_next_viewport = false;
        }
        let origin = ui.cursor_screen_pos();
        ui.invisible_button("##swf_canvas", [w, h]);
        let hovered = ui.is_item_hovered();
        let triangles = scene_triangles(core.scene(), self.onion_skin.then_some(self.onion_range), &mut self.cache);
        {
            let dl = ui.get_window_draw_list();
            let view = View { camera: &core.camera, origin, size: [w, h] };
            dl.with_clip_rect(origin, [origin[0] + w, origin[1] + h], || {
                dl.add_rect(origin, [origin[0] + w, origin[1] + h], BACKGROUND).filled(true).build();
                let s = core.scene();
                let bg = s.background;
                let (cw, ch) = (s.canvas_width as f64, s.canvas_height as f64);
                dl.add_rect(view.to_screen(0.0, 0.0), view.to_screen(cw, ch), [bg.r as f32 / 255.0, bg.g as f32 / 255.0, bg.b as f32 / 255.0, 1.0])
                    .filled(true)
                    .build();
                for t in &triangles {
                    let [a, b, c] = t.points.map(|p| view.to_screen(p[0], p[1]));
                    dl.add_triangle(a, b, c, t.color).filled(true).build();
                }
                let grid = GRID;
                for x in (0..=s.canvas_width.max(0)).step_by(20) {
                    dl.add_line(view.to_screen(x as f64, 0.0), view.to_screen(x as f64, ch), grid).build();
                }
                for y in (0..=s.canvas_height.max(0)).step_by(20) {
                    dl.add_line(view.to_screen(0.0, y as f64), view.to_screen(cw, y as f64), grid).build();
                }
                tools.draw_overlay(active, core, &dl, &view);
            });
        }
        if !(hovered || self.captured.is_some()) {
            return;
        }
        let io = ui.io();
        let mouse = io.mouse_pos();
        let (mx, my) = ((mouse[0] - origin[0]) as f64, (mouse[1] - origin[1]) as f64);
        let delta = io.mouse_delta();
        let wheel = io.mouse_wheel();
        if wheel != 0.0 {
            core.camera.do_zoom(wheel as f64, mx, my);
        }
        if ui.is_mouse_down(MouseButton::Middle) {
            core.camera.do_pan(delta[0] as f64, delta[1] as f64);
        }
        match active {
            ToolId::Hand => {
                if ui.is_mouse_down(MouseButton::Left) {
                    core.camera.do_pan(delta[0] as f64, delta[1] as f64);
                }
            }
            ToolId::Zoom => {
                if ui.is_mouse_clicked(MouseButton::Left) {
                    let direction = if io.key_alt() { -1.0 } else { 1.0 };
                    core.camera.do_zoom(direction * 2.0, mx, my);
                }
            }
            _ => {
                let tool = self.captured.unwrap_or(active);
                for (button, mb) in [(0u8, MouseButton::Left), (1, MouseButton::Right)] {
                    if ui.is_mouse_clicked(mb) {
                        core.begin_gesture();
                        if tools.mouse_down(tool, core, mx, my, button) {
                            self.captured = Some(tool);
                        } else {
                            core.end_gesture();
                        }
                    }
                }
                tools.mouse_move(tool, core, mx, my);
                for mb in [MouseButton::Left, MouseButton::Right] {
                    if ui.is_mouse_released(mb) {
                        tools.mouse_up(tool, core);
                        self.captured = None;
                        core.end_gesture();
                    }
                }
            }
        }
    }
}
