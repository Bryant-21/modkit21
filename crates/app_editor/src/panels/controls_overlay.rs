//! Semi-transparent HUD with the navigation controls, bottom-right of the viewport.

use dear_app::imgui::{FontId, Ui, WindowFlags};
use renderer::camera::NavStyle;
use ui_kit::widgets::{scaled, semantic_color};

const FONT_SCALE: f32 = 0.90;

type Rows = Vec<(&'static str, &'static str)>;

/// `(controls, shortcuts)` for a navigation style.
pub fn control_rows(nav: NavStyle) -> (Rows, Rows) {
    let mut controls = vec![("LMB Click", "Select"), ("RMB Click", "Context Menu"), ("Alt + LMB Drag", "Rotate Light")];
    match nav {
        NavStyle::Blender => controls.extend([
            ("MMB Drag", "Orbit"),
            ("Shift + MMB Drag", "Pan"),
            ("Scroll", "Zoom"),
            ("G", "Move Gizmo"),
            ("R", "Rotate Gizmo"),
            ("S", "Scale Gizmo"),
        ]),
        NavStyle::ThreeDsMax => controls.extend([("Alt + MMB Drag", "Orbit"), ("MMB Drag", "Pan"), ("Scroll", "Zoom")]),
        NavStyle::Default => controls.extend([("Ctrl + LMB Drag", "Orbit"), ("MMB Drag", "Pan"), ("Scroll", "Zoom")]),
    }
    if nav != NavStyle::Blender {
        controls.extend([("W", "Move Gizmo"), ("E", "Rotate Gizmo"), ("R", "Scale Gizmo")]);
    }
    let shortcuts = vec![("F", "Frame All"), ("O", "Open File"), ("Ctrl+S", "Save"), ("Esc", "Quit")];
    (controls, shortcuts)
}

pub fn nav_style_label(nav: NavStyle) -> &'static str {
    match nav {
        NavStyle::Default => "Default",
        NavStyle::Blender => "Blender",
        NavStyle::ThreeDsMax => "3ds Max",
    }
}

pub struct ControlsOverlay {
    pub visible: bool,
    /// Last frame's real height, for accurate bottom anchoring.
    last_h: f32,
}

impl Default for ControlsOverlay {
    fn default() -> Self {
        Self { visible: true, last_h: 0.0 }
    }
}

impl ControlsOverlay {
    /// `viewport` is the viewport window's `(pos, size)`; `None` anchors to the display.
    pub fn draw(&mut self, ui: &Ui, nav: NavStyle, viewport: Option<([f32; 2], [f32; 2])>, small_font: Option<FontId>) {
        if !self.visible {
            return;
        }
        let (controls, shortcuts) = control_rows(nav);
        let scale = scaled(ui, 1.0);
        let pad = 16.0 * scale;
        let (anchor_x, anchor_y) = match viewport {
            Some((pos, size)) => (pos[0] + size[0], pos[1] + size[1]),
            None => {
                let d = ui.io().display_size();
                (d[0], d[1])
            }
        };
        let _font = small_font.map(|font| ui.push_font_with_size(Some(font), ui.current_font_size() * FONT_SCALE));
        let padding_x = ui.clone_style().window_padding()[0];
        let rows = controls.iter().chain(&shortcuts);
        let key_column = padding_x + rows.clone().map(|(k, _)| ui.calc_text_size(k)[0]).fold(0.0, f32::max) + 16.0 * scale;
        let panel_w = (240.0 * scale).max(key_column + rows.map(|(_, a)| ui.calc_text_size(a)[0]).fold(0.0, f32::max) + padding_x);
        let panel_h = if self.last_h > 0.0 { self.last_h } else { ((controls.len() + shortcuts.len() + 3) as f32 * 20.0 + 16.0) * scale };

        let pos_x = anchor_x - panel_w - pad;
        let mut pos_y = anchor_y - panel_h - pad;
        if let Some((pos, _)) = viewport {
            pos_y = pos_y.max(pos[1] + pad);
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
        let (text, accent) = (semantic_color(ui, "text"), semantic_color(ui, "accent"));
        let h = ui
            .window("##controls_overlay")
            .flags(flags)
            .position([pos_x, pos_y], dear_app::imgui::Condition::Always)
            .size([panel_w, 0.0], dear_app::imgui::Condition::Always)
            .bg_alpha(0.6)
            .build(|| {
                let section = |title: String, rows: &Rows| {
                    ui.text_colored(text, title);
                    ui.separator();
                    for (key, action) in rows {
                        ui.text_colored(accent, key);
                        ui.same_line_with_pos(key_column);
                        ui.text(action);
                    }
                };
                section(format!("Navigation ({})", nav_style_label(nav)), &controls);
                ui.spacing();
                section("Shortcuts".into(), &shortcuts);
                ui.window_size()[1]
            });
        if let Some(h) = h {
            self.last_h = h;
        }
    }
}
