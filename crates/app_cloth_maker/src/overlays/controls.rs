use ui_kit::dear_app::imgui::{Condition, Ui, WindowFlags};
use ui_kit::widgets::{scaled, semantic_color};

const CAMERA: [(&str, &str); 4] = [
    ("Alt + LMB Drag", "Orbit"),
    ("MMB Drag", "Pan"),
    ("Scroll", "Zoom"),
    ("F", "Frame Mesh"),
];
const BRUSH: [(&str, &str); 2] = [("LMB", "Paint"), ("Shift + LMB", "Erase")];
const SHORTCUTS: [(&str, &str); 4] = [
    ("Ctrl+I", "Import NIF"),
    ("Ctrl+E", "Export NIF"),
    ("F1", "Help"),
    ("H", "Toggle Controls"),
];

#[derive(Debug, Default)]
pub struct ControlsOverlay {
    /// Window height from the previous frame.
    last_h: f32,
}

fn section(ui: &Ui, title: &str, rows: &[(&str, &str)]) {
    ui.text_colored(semantic_color(ui, "accent"), title);
    ui.separator();
    for (key, action) in rows {
        ui.text_colored(semantic_color(ui, "accent"), key);
        ui.same_line_with_pos(scaled(ui, 150.0));
        ui.text(action);
    }
}

impl ControlsOverlay {
    /// `viewport` is the image's (origin, size); `None` anchors to the display.
    pub fn draw(&mut self, ui: &Ui, viewport: Option<([f32; 2], [f32; 2])>, brush_active: bool) {
        let pad = scaled(ui, 16.0);
        let (anchor, top) = match viewport {
            Some((o, s)) => ([o[0] + s[0], o[1] + s[1]], Some(o[1] + pad)),
            None => (ui.io().display_size(), None),
        };
        let panel_w = scaled(ui, 240.0);
        let lines = CAMERA.len() + SHORTCUTS.len() + 3 + if brush_active { BRUSH.len() + 2 } else { 0 };
        let panel_h = if self.last_h > 0.0 { self.last_h } else { lines as f32 * scaled(ui, 20.0) + scaled(ui, 16.0) };
        let x = anchor[0] - panel_w - pad;
        let mut y = anchor[1] - panel_h - pad;
        if let Some(top) = top {
            y = y.max(top);
        }
        let flags = WindowFlags::NO_TITLE_BAR
            | WindowFlags::NO_RESIZE
            | WindowFlags::NO_MOVE
            | WindowFlags::NO_SCROLLBAR
            | WindowFlags::NO_SAVED_SETTINGS
            | WindowFlags::NO_FOCUS_ON_APPEARING
            | WindowFlags::NO_NAV
            | WindowFlags::ALWAYS_AUTO_RESIZE
            | WindowFlags::NO_DOCKING;
        let mut height = self.last_h;
        ui.window("##cloth_controls_overlay")
            .position([x, y], Condition::Always)
            .size([panel_w, 0.0], Condition::Always)
            .bg_alpha(0.6)
            .flags(flags)
            .build(|| {
                height = ui.window_size()[1];
                section(ui, "Camera", &CAMERA);
                if brush_active {
                    ui.spacing();
                    section(ui, "Brush", &BRUSH);
                }
                ui.spacing();
                section(ui, "Shortcuts", &SHORTCUTS);
            });
        self.last_h = height;
    }
}
