use ui_kit::dear_app::imgui::{StyleColor, TreeNodeFlags, Ui};
use ui_kit::widgets::{dense, semantic_color};

/// Same ids and open-state semantics as `Ui::collapsing_header`, drawn without the accent bar.
pub fn disclosure(ui: &Ui, label: impl AsRef<str>, flags: TreeNodeFlags) -> bool {
    draw(ui, label.as_ref(), flags, None)
}

pub fn disclosure_warn(ui: &Ui, label: impl AsRef<str>, flags: TreeNodeFlags, problem: bool) -> bool {
    let tint = problem.then(|| semantic_color(ui, "warning"));
    draw(ui, label.as_ref(), flags, tint)
}

fn draw(ui: &Ui, label: &str, flags: TreeNodeFlags, tint: Option<[f32; 4]>) -> bool {
    let hover = ui.style_color(StyleColor::HeaderHovered);
    let _dense = dense(ui);
    let _idle = ui.push_style_color(StyleColor::Header, [0.0; 4]);
    let _hovered = ui.push_style_color(StyleColor::HeaderHovered, [hover[0], hover[1], hover[2], hover[3] * 0.25]);
    let _active = ui.push_style_color(StyleColor::HeaderActive, [hover[0], hover[1], hover[2], hover[3] * 0.4]);
    let _text = tint.map(|colour| ui.push_style_color(StyleColor::Text, colour));
    ui.collapsing_header(label, flags)
}
