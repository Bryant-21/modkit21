use swf_native::shapes::ShapeRecord;
use swf_native::svg_io::compute_bounds;
use ui_kit::dear_app::imgui::DrawListMut;

use super::{View, rgba};
use crate::core::Core;
use crate::scene::{EditorDisplayEntry, py_round};

#[derive(Debug)]
pub struct DirectSelectTool {
    pub selected_record: Option<usize>,
    pub dragging: bool,
    drag_start: (f64, f64),
    editing_control: bool,
}

impl Default for DirectSelectTool {
    fn default() -> Self {
        Self { selected_record: None, dragging: false, drag_start: (0.0, 0.0), editing_control: false }
    }
}

fn selected_entry(core: &Core) -> Option<(usize, usize, EditorDisplayEntry)> {
    let scene = core.scene();
    let &(li, ei) = scene.selection.first()?;
    let entry = scene.layers.get(li)?.keyframe_at(scene.current_frame)?.display_list.get(ei)?.clone();
    Some((li, ei, entry))
}

impl DirectSelectTool {
    pub fn on_mouse_down(&mut self, core: &mut Core, x: f64, y: f64, button: u8) -> bool {
        if button != 0 {
            return false;
        }
        let (cx, cy) = core.camera.screen_to_canvas(x, y);
        let Some((li, _, de)) = selected_entry(core) else { return false };
        if core.scene().layers[li].locked {
            return false;
        }
        let Some(shape) = core.scene().library_symbols.get(&de.shape_id) else { return false };
        let threshold = 6.0 / core.camera.zoom;
        let (mut best, mut best_dist) = (None, f64::INFINITY);
        self.editing_control = false;
        let (mut cur_x, mut cur_y) = (0.0, 0.0);
        for (i, rec) in shape.records.iter().enumerate() {
            match rec {
                ShapeRecord::Style(sc) if sc.has_move() => {
                    cur_x = sc.move_x.unwrap_or(0) as f64 / 20.0;
                    cur_y = sc.move_y.unwrap_or(0) as f64 / 20.0;
                }
                ShapeRecord::Straight { dx, dy } => {
                    cur_x += *dx as f64 / 20.0;
                    cur_y += *dy as f64 / 20.0;
                }
                ShapeRecord::Curved { cx: qx, cy: qy, ax, ay } => {
                    let (hx, hy) = de.transform.apply(cur_x + *qx as f64 / 20.0, cur_y + *qy as f64 / 20.0);
                    let d = (cx - hx).hypot(cy - hy);
                    if d < threshold && d < best_dist {
                        (best_dist, best) = (d, Some(i));
                        self.editing_control = true;
                    }
                    cur_x += (qx + ax) as f64 / 20.0;
                    cur_y += (qy + ay) as f64 / 20.0;
                }
                _ => {}
            }
            let (px, py) = de.transform.apply(cur_x, cur_y);
            let d = (cx - px).hypot(cy - py);
            if d < threshold && d < best_dist {
                (best_dist, best) = (d, Some(i));
                self.editing_control = false;
            }
        }
        self.selected_record = best;
        if best.is_some() {
            self.dragging = true;
            self.drag_start = (cx, cy);
            core.push_undo("Move Anchor");
        }
        true
    }

    pub fn on_mouse_move(&mut self, core: &mut Core, x: f64, y: f64) {
        let Some(index) = self.selected_record.filter(|_| self.dragging) else { return };
        let (cx, cy) = core.camera.screen_to_canvas(x, y);
        let Some((_, _, de)) = selected_entry(core) else { return };
        let start = de.transform.inverse(self.drag_start.0, self.drag_start.1);
        let end = de.transform.inverse(cx, cy);
        let (dx, dy) = (py_round((end.0 - start.0) * 20.0) as i64, py_round((end.1 - start.1) * 20.0) as i64);
        let editing_control = self.editing_control;
        let scene = core.scene_mut();
        let Some(shape) = scene.library_symbols.get_mut(&de.shape_id) else { return };
        if index >= shape.records.len() {
            return;
        }
        match &mut shape.records[index] {
            ShapeRecord::Style(sc) if sc.has_move() => {
                sc.move_x = Some(sc.move_x.unwrap_or(0) + dx);
                sc.move_y = Some(sc.move_y.unwrap_or(0) + dy);
            }
            ShapeRecord::Straight { dx: rx, dy: ry } => {
                *rx += dx;
                *ry += dy;
            }
            ShapeRecord::Curved { cx: qx, cy: qy, ax, ay } => {
                if editing_control {
                    *qx += dx;
                    *qy += dy;
                    *ax -= dx;
                    *ay -= dy;
                } else {
                    *ax += dx;
                    *ay += dy;
                }
            }
            _ => {}
        }
        if !editing_control {
            // Relative SWF edges would otherwise move every later anchor.
            for following in &mut shape.records[index + 1..] {
                match following {
                    ShapeRecord::Style(sc) if sc.has_move() => break,
                    ShapeRecord::Straight { dx: rx, dy: ry } => {
                        *rx -= dx;
                        *ry -= dy;
                        break;
                    }
                    ShapeRecord::Curved { cx: qx, cy: qy, .. } => {
                        *qx -= dx;
                        *qy -= dy;
                        break;
                    }
                    _ => {}
                }
            }
        }
        shape.bounds = compute_bounds(&shape.records);
        if shape.edge_bounds.is_some() {
            shape.edge_bounds = Some(shape.bounds);
        }
        self.drag_start = (cx, cy);
        scene.dirty = true;
    }

    pub fn draw_overlay(&self, core: &Core, dl: &DrawListMut<'_>, view: &View) {
        let Some((_, _, de)) = selected_entry(core) else { return };
        let Some(shape) = core.scene().library_symbols.get(&de.shape_id) else { return };
        let point = rgba(1.0, 1.0, 1.0, 1.0);
        let selected = rgba(0.3, 0.6, 1.0, 1.0);
        let handle = rgba(0.5, 0.5, 1.0, 0.6);
        let screen = |x: f64, y: f64| {
            let (a, b) = de.transform.apply(x, y);
            view.to_screen(a, b)
        };
        let (mut cur_x, mut cur_y) = (0.0, 0.0);
        for (i, rec) in shape.records.iter().enumerate() {
            match rec {
                ShapeRecord::Style(sc) if sc.has_move() => {
                    cur_x = sc.move_x.unwrap_or(0) as f64 / 20.0;
                    cur_y = sc.move_y.unwrap_or(0) as f64 / 20.0;
                }
                ShapeRecord::Straight { dx, dy } => {
                    cur_x += *dx as f64 / 20.0;
                    cur_y += *dy as f64 / 20.0;
                }
                ShapeRecord::Curved { cx, cy, ax, ay } => {
                    let (hx, hy) = (cur_x + *cx as f64 / 20.0, cur_y + *cy as f64 / 20.0);
                    let (sc, sh) = (screen(cur_x, cur_y), screen(hx, hy));
                    dl.add_line(sc, sh, handle).build();
                    dl.add_circle(sh, 3.0, handle).filled(true).build();
                    cur_x = hx + *ax as f64 / 20.0;
                    cur_y = hy + *ay as f64 / 20.0;
                }
                _ => continue,
            }
            let c = if self.selected_record == Some(i) { selected } else { point };
            dl.add_circle(screen(cur_x, cur_y), 4.0, c).filled(true).build();
        }
    }
}
