//! Fill Bucket and Eyedropper. Both share `Core::fill_color`.

use ui_kit::dear_app::imgui::DrawListMut;

use super::{View, hit_test, rgba};
use crate::core::Core;

#[derive(Debug, Default)]
pub struct FillTool {
    pub eyedropper: bool,
}

impl FillTool {
    pub fn new(eyedropper: bool) -> Self {
        Self { eyedropper }
    }

    pub fn on_mouse_down(&mut self, core: &mut Core, x: f64, y: f64, button: u8) -> bool {
        if button != 0 {
            return false;
        }
        let (cx, cy) = core.camera.screen_to_canvas(x, y);
        let scene = core.scene();
        let Some((li, ei)) = hit_test(scene, cx, cy) else { return true };
        let shape_id = scene.layers[li].keyframe_at(scene.current_frame).unwrap().display_list[ei].shape_id;
        let shape = &scene.library_symbols[&shape_id];
        if self.eyedropper {
            if let Some(color) = shape.fill_styles.first().and_then(|f| f.color) {
                core.fill_color = color;
            }
        } else if !shape.fill_styles.is_empty() {
            core.push_undo("Fill Color");
            let color = core.fill_color;
            let scene = core.scene_mut();
            scene.library_symbols.get_mut(&shape_id).unwrap().fill_styles[0].color = Some(color);
            scene.dirty = true;
        }
        true
    }
}

pub fn draw_swatch(core: &Core, dl: &DrawListMut<'_>, view: &View) {
    let c = core.fill_color;
    let bottom = view.origin[1] + view.size[1];
    let color = rgba(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, c.a as f32 / 255.0);
    dl.add_rect([view.origin[0] + 10.0, bottom - 30.0], [view.origin[0] + 30.0, bottom - 10.0], color).filled(true).build();
}
