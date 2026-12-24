//! Pen tool: click corners, drag handles, click the first point to close.

use swf_native::shapes::{ShapeDef, ShapeRecord, StyleChange};
use swf_native::svg_io::compute_bounds;
use swf_native::types::{FillStyle, Rgba};
use ui_kit::dear_app::imgui::DrawListMut;

use super::{View, rgba};
use crate::core::Core;
use crate::geometry::cubic_to_quadratic_records;
use crate::scene::{AffineTransform, EditorDisplayEntry};

/// Anchor plus incoming and outgoing handles, canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PenPoint {
    pub x: f64,
    pub y: f64,
    pub in_x: f64,
    pub in_y: f64,
    pub out_x: f64,
    pub out_y: f64,
}

#[derive(Debug, Default)]
pub struct PenTool {
    pub points: Vec<PenPoint>,
    pub dragging_handle: bool,
    preview: (f64, f64),
}

impl PenTool {
    pub fn on_mouse_down(&mut self, core: &mut Core, x: f64, y: f64, button: u8) -> bool {
        if button != 0 || core.active_layer_locked() {
            return false;
        }
        let (cx, cy) = core.camera.screen_to_canvas(x, y);
        if self.points.len() >= 3 {
            let first = self.points[0];
            if (cx - first.x).hypot(cy - first.y) < 5.0 / core.camera.zoom {
                self.close_path(core);
                return true;
            }
        }
        self.points.push(PenPoint { x: cx, y: cy, in_x: cx, in_y: cy, out_x: cx, out_y: cy });
        self.dragging_handle = true;
        true
    }

    pub fn on_mouse_move(&mut self, core: &mut Core, x: f64, y: f64) {
        let (cx, cy) = core.camera.screen_to_canvas(x, y);
        self.preview = (cx, cy);
        if self.dragging_handle {
            if let Some(p) = self.points.last_mut() {
                let (dx, dy) = (cx - p.x, cy - p.y);
                *p = PenPoint { x: p.x, y: p.y, in_x: p.x - dx, in_y: p.y - dy, out_x: cx, out_y: cy };
            }
        }
    }

    fn close_path(&mut self, core: &mut Core) {
        let points = std::mem::take(&mut self.points);
        if points.len() < 3 {
            return;
        }
        core.push_undo("Pen Path");
        let first = points[0];
        let mut records = vec![ShapeRecord::Style(StyleChange {
            move_x: Some((first.x * 20.0) as i64),
            move_y: Some((first.y * 20.0) as i64),
            fill1: Some(1),
            ..StyleChange::default()
        })];
        for (i, p0) in points.iter().enumerate() {
            let p1 = points[(i + 1) % points.len()];
            let is_line = (p0.out_x - p0.x).abs() < 0.01
                && (p0.out_y - p0.y).abs() < 0.01
                && (p1.in_x - p1.x).abs() < 0.01
                && (p1.in_y - p1.y).abs() < 0.01;
            if is_line {
                records.push(ShapeRecord::Straight { dx: ((p1.x - p0.x) * 20.0) as i64, dy: ((p1.y - p0.y) * 20.0) as i64 });
            } else {
                records.extend(cubic_to_quadratic_records((p0.x, p0.y), (p0.out_x, p0.out_y), (p1.in_x, p1.in_y), (p1.x, p1.y), 0.25));
            }
        }
        records.push(ShapeRecord::End);
        let id = core.next_shape_id() as u16;
        let shape = ShapeDef {
            shape_id: id,
            bounds: compute_bounds(&records),
            fill_styles: vec![FillStyle::solid(Rgba::new(255, 255, 255, 255))],
            line_styles: Vec::new(),
            records,
            shape_version: 1,
            edge_bounds: None,
            shape_flags: 0,
        };
        core.scene_mut().library_symbols.insert(id, shape);
        core.active_keyframe().display_list.push(EditorDisplayEntry::new(id, AffineTransform::default()));
        core.scene_mut().dirty = true;
    }

    pub fn draw_overlay(&self, dl: &DrawListMut<'_>, view: &View) {
        let Some(last) = self.points.last() else { return };
        let color = rgba(0.3, 0.6, 1.0, 1.0);
        let handle = rgba(0.3, 0.6, 1.0, 0.5);
        for pair in self.points.windows(2) {
            dl.add_line(view.to_screen(pair[0].x, pair[0].y), view.to_screen(pair[1].x, pair[1].y), color).thickness(1.5).build();
        }
        dl.add_line(view.to_screen(last.x, last.y), view.to_screen(self.preview.0, self.preview.1), rgba(0.3, 0.6, 1.0, 0.4))
            .build();
        for p in &self.points {
            let sp = view.to_screen(p.x, p.y);
            dl.add_circle(sp, 4.0, color).filled(true).build();
            if (p.out_x - p.x).abs() > 0.01 || (p.out_y - p.y).abs() > 0.01 {
                let sh = view.to_screen(p.out_x, p.out_y);
                dl.add_line(sp, sh, handle).build();
                dl.add_circle(sh, 3.0, handle).filled(true).build();
            }
        }
    }
}
