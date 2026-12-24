use std::f64::consts::PI;

use swf_native::shapes::{ShapeDef, ShapeRecord, StyleChange};
use swf_native::types::{FillStyle, Rgba};
use ui_kit::dear_app::imgui::DrawSegmentCount;
use ui_kit::dear_app::imgui::{DrawFlags, DrawListMut};

use super::{View, rgba};
use crate::core::Core;
use crate::scene::{AffineTransform, EditorDisplayEntry, py_round};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShapeMode {
    #[default]
    Rectangle,
    Ellipse,
    Line,
}

impl ShapeMode {
    fn title(self) -> &'static str {
        match self {
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Line => "Line",
        }
    }
}

#[derive(Debug, Default)]
pub struct ShapeTool {
    pub mode: ShapeMode,
    pub drawing: bool,
    start: (f64, f64),
    end: (f64, f64),
}

fn mv(x: i64, y: i64) -> ShapeRecord {
    ShapeRecord::Style(StyleChange { move_x: Some(x), move_y: Some(y), fill1: Some(1), ..StyleChange::default() })
}

pub fn rect_records(w: f64, h: f64) -> Vec<ShapeRecord> {
    let (tw, th) = (w * 20.0, h * 20.0);
    vec![
        mv(0, 0),
        ShapeRecord::Straight { dx: tw as i64, dy: 0 },
        ShapeRecord::Straight { dx: 0, dy: th as i64 },
        ShapeRecord::Straight { dx: (-tw) as i64, dy: 0 },
        ShapeRecord::Straight { dx: 0, dy: (-th) as i64 },
        ShapeRecord::End,
    ]
}

/// Eight quadratic arcs with quantized endpoints and exact closure.
pub fn ellipse_records(w: f64, h: f64) -> Vec<ShapeRecord> {
    let (rx, ry) = (w * 10.0, h * 10.0);
    let r = |v: f64| py_round(v) as i64;
    let start = (r(rx), 0);
    let mut records = vec![mv(start.0, start.1)];
    let mut previous = start;
    let k = (PI / 8.0).cos();
    for i in 0..8 {
        let a0 = -PI / 2.0 + i as f64 * PI / 4.0;
        let a1 = a0 + PI / 4.0;
        let mid = (a0 + a1) / 2.0;
        let control = (r(rx + rx * mid.cos() / k), r(ry + ry * mid.sin() / k));
        let end = if i == 7 { start } else { (r(rx + rx * a1.cos()), r(ry + ry * a1.sin())) };
        records.push(ShapeRecord::Curved {
            cx: control.0 - previous.0,
            cy: control.1 - previous.1,
            ax: end.0 - control.0,
            ay: end.1 - control.1,
        });
        previous = end;
    }
    records.push(ShapeRecord::End);
    records
}

/// A 1 px wide filled quad along the line.
pub fn line_records(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<ShapeRecord> {
    let length = (x1 - x0).hypot(y1 - y0).max(0.01);
    let (nx, ny) = (-(y1 - y0) / length * 0.5, (x1 - x0) / length * 0.5);
    let points = [(x0 + nx, y0 + ny), (x1 + nx, y1 + ny), (x1 - nx, y1 - ny), (x0 - nx, y0 - ny)]
        .map(|(x, y)| (py_round(x * 20.0) as i64, py_round(y * 20.0) as i64));
    let mut records = vec![mv(points[0].0, points[0].1)];
    for i in 0..4 {
        let (a, b) = (points[i], points[(i + 1) % 4]);
        records.push(ShapeRecord::Straight { dx: b.0 - a.0, dy: b.1 - a.1 });
    }
    records.push(ShapeRecord::End);
    records
}

impl ShapeTool {
    pub fn new(mode: ShapeMode) -> Self {
        Self { mode, ..Self::default() }
    }

    pub fn on_mouse_down(&mut self, core: &mut Core, x: f64, y: f64, button: u8) -> bool {
        if button != 0 || core.active_layer_locked() {
            return false;
        }
        let p = core.camera.screen_to_canvas(x, y);
        self.drawing = true;
        self.start = p;
        self.end = p;
        true
    }

    pub fn on_mouse_move(&mut self, core: &mut Core, x: f64, y: f64) {
        if !self.drawing {
            return;
        }
        let (mut cx, mut cy) = core.camera.screen_to_canvas(x, y);
        if core.shift {
            let (dx, dy) = (cx - self.start.0, cy - self.start.1);
            if self.mode == ShapeMode::Line {
                let angle = py_round(dy.atan2(dx) / (PI / 4.0)) * PI / 4.0;
                let length = dx.hypot(dy);
                (cx, cy) = (self.start.0 + length * angle.cos(), self.start.1 + length * angle.sin());
            } else {
                let side = dx.abs().max(dy.abs());
                (cx, cy) = (self.start.0 + side.copysign(dx), self.start.1 + side.copysign(dy));
            }
        }
        self.end = core.camera.snap(cx, cy);
    }

    pub fn on_mouse_up(&mut self, core: &mut Core) {
        if !self.drawing {
            return;
        }
        self.drawing = false;
        let (dx, dy) = ((self.end.0 - self.start.0).abs(), (self.end.1 - self.start.1).abs());
        let too_small = match self.mode {
            ShapeMode::Line => dx < 1.0 && dy < 1.0,
            _ => dx < 2.0 || dy < 2.0,
        };
        if too_small {
            return;
        }
        core.push_undo(&format!("Draw {}", self.mode.title()));
        let (x0, y0) = (self.start.0.min(self.end.0), self.start.1.min(self.end.1));
        let (w, h) = (self.start.0.max(self.end.0) - x0, self.start.1.max(self.end.1) - y0);
        let records = match self.mode {
            ShapeMode::Rectangle => rect_records(w, h),
            ShapeMode::Ellipse => ellipse_records(w, h),
            ShapeMode::Line => line_records(self.start.0 - x0, self.start.1 - y0, self.end.0 - x0, self.end.1 - y0),
        };
        let id = core.next_shape_id() as u16;
        let shape = ShapeDef {
            shape_id: id,
            bounds: [0, 0, py_round(w * 20.0) as i64, py_round(h * 20.0) as i64],
            fill_styles: vec![FillStyle::solid(Rgba::new(255, 255, 255, 255))],
            line_styles: Vec::new(),
            records,
            shape_version: 1,
            edge_bounds: None,
            shape_flags: 0,
        };
        core.scene_mut().library_symbols.insert(id, shape);
        core.active_keyframe().display_list.push(EditorDisplayEntry::new(id, AffineTransform::at(x0, y0)));
        core.scene_mut().dirty = true;
    }

    pub fn draw_overlay(&self, dl: &DrawListMut<'_>, view: &View) {
        if !self.drawing {
            return;
        }
        let (s0, s1) = (view.to_screen(self.start.0, self.start.1), view.to_screen(self.end.0, self.end.1));
        let color = rgba(0.3, 0.6, 1.0, 0.6);
        match self.mode {
            ShapeMode::Line => dl.add_line(s0, s1, color).thickness(1.5).build(),
            ShapeMode::Rectangle => dl
                .add_rect([s0[0].min(s1[0]), s0[1].min(s1[1])], [s0[0].max(s1[0]), s0[1].max(s1[1])], color)
                .thickness(1.5)
                .build(),
            ShapeMode::Ellipse => dl.add_ellipse(
                [(s0[0] + s1[0]) / 2.0, (s0[1] + s1[1]) / 2.0],
                [(s1[0] - s0[0]).abs() / 2.0, (s1[1] - s0[1]).abs() / 2.0],
                color,
                0.0,
                DrawSegmentCount::AUTO,
                1.5,
                DrawFlags::NONE,
            ),
        }
    }
}
