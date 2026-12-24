use ui_kit::dear_app::imgui::DrawListMut;

use super::{View, hit_test, rgba};
use crate::core::Core;

#[derive(Debug, Default)]
pub struct SelectTool {
    pub dragging: bool,
    drag_start: (f64, f64),
}

impl SelectTool {
    pub fn on_mouse_down(&mut self, core: &mut Core, x: f64, y: f64, button: u8) -> bool {
        if button != 0 {
            return false;
        }
        let (cx, cy) = core.camera.screen_to_canvas(x, y);
        match hit_test(core.scene(), cx, cy) {
            Some(hit) => {
                core.scene_mut().selection = vec![hit];
                self.dragging = true;
                self.drag_start = (cx, cy);
                core.push_undo("Move");
            }
            None => core.scene_mut().selection.clear(),
        }
        true
    }

    pub fn on_mouse_move(&mut self, core: &mut Core, x: f64, y: f64) {
        if !self.dragging {
            return;
        }
        let (cx, cy) = core.camera.screen_to_canvas(x, y);
        let (dx, dy) = (cx - self.drag_start.0, cy - self.drag_start.1);
        let scene = core.scene_mut();
        let frame = scene.current_frame;
        for (li, ei) in scene.selection.clone() {
            if let Some(entry) = scene.layers[li].keyframe_at_mut(frame).and_then(|k| k.display_list.get_mut(ei)) {
                entry.transform.x += dx;
                entry.transform.y += dy;
            }
        }
        self.drag_start = (cx, cy);
        scene.dirty = true;
    }

    pub fn draw_overlay(&self, core: &Core, dl: &DrawListMut<'_>, view: &View) {
        let scene = core.scene();
        let color = rgba(0.3, 0.6, 1.0, 1.0);
        for &(li, ei) in &scene.selection {
            let Some(de) = scene.layers.get(li).and_then(|l| l.keyframe_at(scene.current_frame)).and_then(|k| k.display_list.get(ei))
            else {
                continue;
            };
            let Some(shape) = scene.library_symbols.get(&de.shape_id) else { continue };
            let [bx, by, bw, bh] = shape.bounds_px();
            let corners = [(bx, by), (bw, by), (bw, bh), (bx, bh)].map(|(x, y)| {
                let (cx, cy) = de.transform.apply(x, y);
                view.to_screen(cx, cy)
            });
            for i in 0..4 {
                dl.add_line(corners[i], corners[(i + 1) % 4], color).thickness(1.5).build();
            }
            for p in corners {
                dl.add_rect([p[0] - 3.0, p[1] - 3.0], [p[0] + 3.0, p[1] + 3.0], color).filled(true).build();
            }
        }
    }
}
