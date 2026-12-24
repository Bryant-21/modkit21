//! `crosshair_overlay.py`: red crosshair at the viewport centre.
use ui_kit::dear_app::imgui::Ui;

const LINE_HALF: f32 = 20.0;
const COLOR: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const CIRCLE_RADIUS: f32 = 4.0;
const THICKNESS: f32 = 2.0;

pub fn draw_crosshair(ui: &Ui, viewport_pos: [f32; 2], viewport_size: [f32; 2]) {
    let draw = ui.get_window_draw_list();
    let (cx, cy) = (
        viewport_pos[0] + viewport_size[0] * 0.5,
        viewport_pos[1] + viewport_size[1] * 0.5,
    );
    draw.add_line([cx - LINE_HALF, cy], [cx + LINE_HALF, cy], COLOR)
        .thickness(THICKNESS)
        .build();
    draw.add_line([cx, cy - LINE_HALF], [cx, cy + LINE_HALF], COLOR)
        .thickness(THICKNESS)
        .build();
    draw.add_circle([cx, cy], CIRCLE_RADIUS, COLOR)
        .num_segments(std::num::NonZeroUsize::new(12).expect("non-zero"))
        .thickness(THICKNESS)
        .build();
}
