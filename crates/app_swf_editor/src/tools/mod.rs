//! Canvas tools. Coordinates passed in are viewport-relative pixels.

pub mod direct_select;
pub mod fill;
pub mod pen;
pub mod select;
pub mod shape;

use ui_kit::dear_app::imgui::DrawListMut;

use crate::camera::OrthoCamera;
use crate::core::Core;
use crate::scene::SwfScene;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolId {
    Select,
    DirectSelect,
    Pen,
    Rect,
    Ellipse,
    Line,
    Fill,
    Eyedropper,
    Hand,
    Zoom,
}

impl ToolId {
    /// `(tool, id, tooltip, shortcut letter)` in toolbar order.
    pub const ALL: [(ToolId, &'static str, &'static str, char); 10] = [
        (ToolId::Select, "select", "Select (V)", 'V'),
        (ToolId::DirectSelect, "direct_select", "Direct Select (A)", 'A'),
        (ToolId::Pen, "pen", "Pen (P)", 'P'),
        (ToolId::Rect, "rect", "Rectangle (R)", 'R'),
        (ToolId::Ellipse, "ellipse", "Ellipse (E)", 'E'),
        (ToolId::Line, "line", "Line (L)", 'L'),
        (ToolId::Fill, "fill", "Fill Bucket (G)", 'G'),
        (ToolId::Eyedropper, "eyedropper", "Eyedropper (I)", 'I'),
        (ToolId::Hand, "hand", "Hand (H)", 'H'),
        (ToolId::Zoom, "zoom", "Zoom (Z)", 'Z'),
    ];

    pub fn id(self) -> &'static str {
        Self::ALL.iter().find(|t| t.0 == self).map_or("", |t| t.1)
    }
}

#[derive(Debug, Default)]
pub struct Tools {
    pub select: select::SelectTool,
    pub direct_select: direct_select::DirectSelectTool,
    pub pen: pen::PenTool,
    pub rect: shape::ShapeTool,
    pub ellipse: shape::ShapeTool,
    pub line: shape::ShapeTool,
    pub fill: fill::FillTool,
    pub eyedropper: fill::FillTool,
}

impl Tools {
    pub fn new() -> Self {
        Self {
            rect: shape::ShapeTool::new(shape::ShapeMode::Rectangle),
            ellipse: shape::ShapeTool::new(shape::ShapeMode::Ellipse),
            line: shape::ShapeTool::new(shape::ShapeMode::Line),
            eyedropper: fill::FillTool::new(true),
            ..Self::default()
        }
    }

    pub fn mouse_down(&mut self, tool: ToolId, core: &mut Core, x: f64, y: f64, button: u8) -> bool {
        match tool {
            ToolId::Select => self.select.on_mouse_down(core, x, y, button),
            ToolId::DirectSelect => self.direct_select.on_mouse_down(core, x, y, button),
            ToolId::Pen => self.pen.on_mouse_down(core, x, y, button),
            ToolId::Rect => self.rect.on_mouse_down(core, x, y, button),
            ToolId::Ellipse => self.ellipse.on_mouse_down(core, x, y, button),
            ToolId::Line => self.line.on_mouse_down(core, x, y, button),
            ToolId::Fill => self.fill.on_mouse_down(core, x, y, button),
            ToolId::Eyedropper => self.eyedropper.on_mouse_down(core, x, y, button),
            ToolId::Hand | ToolId::Zoom => false,
        }
    }

    pub fn mouse_move(&mut self, tool: ToolId, core: &mut Core, x: f64, y: f64) {
        match tool {
            ToolId::Select => self.select.on_mouse_move(core, x, y),
            ToolId::DirectSelect => self.direct_select.on_mouse_move(core, x, y),
            ToolId::Pen => self.pen.on_mouse_move(core, x, y),
            ToolId::Rect => self.rect.on_mouse_move(core, x, y),
            ToolId::Ellipse => self.ellipse.on_mouse_move(core, x, y),
            ToolId::Line => self.line.on_mouse_move(core, x, y),
            _ => {}
        }
    }

    pub fn mouse_up(&mut self, tool: ToolId, core: &mut Core) {
        match tool {
            ToolId::Select => self.select.dragging = false,
            ToolId::DirectSelect => self.direct_select.dragging = false,
            ToolId::Pen => self.pen.dragging_handle = false,
            ToolId::Rect => self.rect.on_mouse_up(core),
            ToolId::Ellipse => self.ellipse.on_mouse_up(core),
            ToolId::Line => self.line.on_mouse_up(core),
            _ => {}
        }
    }

    /// Esc; the pen drops its unfinished path.
    pub fn escape(&mut self, tool: ToolId) {
        if tool == ToolId::Pen {
            self.pen.points.clear();
        }
    }

    pub fn draw_overlay(&self, tool: ToolId, core: &Core, dl: &DrawListMut<'_>, view: &View) {
        match tool {
            ToolId::Select => self.select.draw_overlay(core, dl, view),
            ToolId::DirectSelect => self.direct_select.draw_overlay(core, dl, view),
            ToolId::Pen => self.pen.draw_overlay(dl, view),
            ToolId::Rect => self.rect.draw_overlay(dl, view),
            ToolId::Ellipse => self.ellipse.draw_overlay(dl, view),
            ToolId::Line => self.line.draw_overlay(dl, view),
            ToolId::Fill | ToolId::Eyedropper => fill::draw_swatch(core, dl, view),
            _ => {}
        }
    }
}

pub struct View<'a> {
    pub camera: &'a OrthoCamera,
    pub origin: [f32; 2],
    pub size: [f32; 2],
}

impl View<'_> {
    pub fn to_screen(&self, x: f64, y: f64) -> [f32; 2] {
        let (sx, sy) = self.camera.canvas_to_screen(x, y);
        [sx as f32 + self.origin[0], sy as f32 + self.origin[1]]
    }
}

pub fn rgba(r: f32, g: f32, b: f32, a: f32) -> [f32; 4] {
    [r, g, b, a]
}

/// Top-most visible, unlocked placement whose untransformed bounds contain the canvas point.
pub fn hit_test(scene: &SwfScene, cx: f64, cy: f64) -> Option<(usize, usize)> {
    for (li, layer) in scene.layers.iter().enumerate().rev() {
        if !layer.visible || layer.locked {
            continue;
        }
        let Some(kf) = layer.keyframe_at(scene.current_frame) else { continue };
        for (ei, de) in kf.display_list.iter().enumerate() {
            let Some(shape) = scene.library_symbols.get(&de.shape_id) else { continue };
            let [bx, by, bw, bh] = shape.bounds_px();
            let (lx, ly) = de.transform.inverse(cx, cy);
            if bx <= lx && lx <= bw && by <= ly && ly <= bh {
                return Some((li, ei));
            }
        }
    }
    None
}
