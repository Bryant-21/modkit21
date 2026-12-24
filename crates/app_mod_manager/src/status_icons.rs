//! Small vector status marks, independent of icon fonts and emoji coverage.

use mod_manager::status::Badge;
use ui_kit::dear_app::imgui::{DrawListMut, Ui};
use ui_kit::widgets::{scaled, semantic_color};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Triangle,
    Check,
    ArrowUp,
    ArrowDown,
    Bolt,
    NotEqual,
    /// Neutral unknown/off/empty states; the exact text is in the tooltip.
    Circle,
    CircleSlash,
}

pub fn shape(icon: &str) -> Shape {
    if icon.contains("TRIANGLE") {
        Shape::Triangle
    } else if icon.contains("CHECK") {
        Shape::Check
    } else if icon.contains("ARROW") {
        if icon.contains("UP") { Shape::ArrowUp } else { Shape::ArrowDown }
    } else if icon.contains("BOLT") {
        Shape::Bolt
    } else if icon.contains("NOT_EQUAL") {
        Shape::NotEqual
    } else if icon.contains("SLASH") {
        Shape::CircleSlash
    } else {
        Shape::Circle
    }
}

/// Whether a badge says something worth a mark: unknown/empty states and muted "all fine" checks
/// stay blank, like MO2's Conflicts/Flags columns.
pub fn meaningful(badge: &Badge) -> bool {
    match shape(&badge.icon) {
        Shape::Circle => false,
        Shape::Check => badge.role != "muted",
        // "off" (only disabled providers) repeats the unchecked box; MO2 leaves disabled mods blank.
        Shape::CircleSlash => badge.text != "off",
        _ => true,
    }
}

pub fn draw_badge(ui: &Ui, draw: &DrawListMut<'_>, badge: &Badge, x: f32, y: f32, size: f32) {
    let color = ui.get_color_u32_from_rgba(semantic_color(ui, &badge.role));
    let (r, line) = (size * 0.36, scaled(ui, 2.0).max(1.0));
    let (cx, cy) = (x + size * 0.5, y + size * 0.5);
    let seg = |a: [f32; 2], b: [f32; 2]| draw.add_line(a, b, color).thickness(line).build();
    match shape(&badge.icon) {
        Shape::Triangle => {
            draw.add_triangle([cx, cy - r], [cx - r, cy + r], [cx + r, cy + r], color).thickness(line).build();
            seg([cx, cy - r * 0.4], [cx, cy + r * 0.3]);
        }
        Shape::Check => {
            seg([cx - r, cy], [cx - r * 0.2, cy + r * 0.7]);
            seg([cx - r * 0.2, cy + r * 0.7], [cx + r, cy - r * 0.7]);
        }
        s @ (Shape::ArrowUp | Shape::ArrowDown) => {
            let d = if s == Shape::ArrowUp { -1.0 } else { 1.0 };
            let tip = cy + r * d;
            seg([cx, cy - r * d], [cx, tip]);
            seg([cx, tip], [cx - r * 0.65, tip - r * 0.65 * d]);
            seg([cx, tip], [cx + r * 0.65, tip - r * 0.65 * d]);
        }
        Shape::Bolt => {
            seg([cx + r * 0.5, cy - r], [cx - r * 0.5, cy]);
            seg([cx - r * 0.5, cy], [cx + r * 0.5, cy]);
            seg([cx + r * 0.5, cy], [cx - r * 0.5, cy + r]);
        }
        Shape::NotEqual => {
            for offset in [-0.3, 0.3] {
                seg([cx - r, cy + r * offset], [cx + r, cy + r * offset]);
            }
            seg([cx - r * 0.6, cy + r], [cx + r * 0.6, cy - r]);
        }
        s @ (Shape::Circle | Shape::CircleSlash) => {
            draw.add_circle([cx, cy], r, color).num_segments(std::num::NonZeroUsize::new(12).unwrap()).thickness(line).build();
            seg([cx - r * 0.45, cy], [cx + r * 0.45, cy]);
            if s == Shape::CircleSlash {
                seg([cx - r, cy - r], [cx + r, cy + r]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_meaningful_badges_are_marked() {
        let badge = |icon, role| Badge::with_role("x", icon, "d", role);
        assert!(!meaningful(&badge("ICON_FA_CIRCLE_QUESTION", "muted")));
        assert!(!meaningful(&badge("ICON_FA_MINUS", "muted")));
        assert!(!meaningful(&badge("ICON_FA_CHECK", "muted")));
        assert!(meaningful(&badge("ICON_FA_CHECK", "success")));
        assert!(meaningful(&badge("ICON_FA_ARROW_DOWN", "warning")));
        assert!(meaningful(&badge("ICON_FA_EYE_SLASH", "muted")));
        assert!(!meaningful(&Badge::with_role("off", "ICON_FA_EYE_SLASH", "d", "muted")));
    }
}
