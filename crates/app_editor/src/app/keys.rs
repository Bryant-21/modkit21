//! Editor keyboard shortcuts. Mapping keys to commands is pure so
//! it is tested without ImGui; the gizmo and Escape commands are applied by the viewport.

use dear_app::imgui::{Key, Ui};
use renderer::RenderMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoOp {
    Translate,
    Rotate,
    Scale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCommand {
    Save,
    SaveAs,
    SaveAll,
    SaveAllAs,
    Open,
    FrameAll,
    Undo,
    Redo,
    ToggleRenderMode(RenderMode),
    Gizmo(GizmoOp),
    TogglePalette,
    Escape,
}

pub fn key_commands(pressed: impl Fn(Key) -> bool, ctrl: bool, shift: bool, multiple_nifs: bool, blender_nav: bool) -> Vec<KeyCommand> {
    use KeyCommand::*;
    let mut out = Vec::new();
    if ctrl && pressed(Key::S) {
        out.push(match (multiple_nifs, shift) {
            (true, true) => SaveAllAs,
            (true, false) => SaveAll,
            (false, true) => SaveAs,
            (false, false) => Save,
        });
    }
    if pressed(Key::O) && !ctrl {
        out.push(Open);
    }
    if pressed(Key::F) {
        out.push(FrameAll);
    }
    if ctrl && pressed(Key::Z) {
        out.push(Undo);
    }
    if ctrl && pressed(Key::Y) {
        out.push(Redo);
    }
    for (key, mode) in [Key::Key1, Key::Key2, Key::Key3, Key::Key4, Key::Key5].into_iter().zip(RenderMode::ALL) {
        if pressed(key) {
            out.push(ToggleRenderMode(mode));
        }
    }
    let gizmo_keys = if blender_nav { [Key::G, Key::R, Key::S] } else { [Key::W, Key::E, Key::R] };
    for (key, op) in gizmo_keys.into_iter().zip([GizmoOp::Translate, GizmoOp::Rotate, GizmoOp::Scale]) {
        if pressed(key) {
            out.push(Gizmo(op));
        }
    }
    if ctrl && pressed(Key::P) {
        out.push(TogglePalette);
    }
    if pressed(Key::Escape) {
        out.push(Escape);
    }
    out
}

/// This frame's commands, or none while a text field has the keyboard.
pub fn frame_commands(ui: &Ui, multiple_nifs: bool, blender_nav: bool) -> Vec<KeyCommand> {
    let io = ui.io();
    if io.want_capture_keyboard() {
        return Vec::new();
    }
    key_commands(|k| ui.is_key_pressed(k), io.key_ctrl(), io.key_shift(), multiple_nifs, blender_nav)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(keys: &[Key], ctrl: bool, shift: bool, multi: bool, blender: bool) -> Vec<KeyCommand> {
        key_commands(|k| keys.contains(&k), ctrl, shift, multi, blender)
    }

    #[test]
    fn save_variants_and_modes() {
        assert_eq!(run(&[Key::S], true, false, false, false), [KeyCommand::Save]);
        assert_eq!(run(&[Key::S], true, true, true, false), [KeyCommand::SaveAllAs]);
        assert_eq!(run(&[Key::O], true, false, false, false), []);
        assert_eq!(run(&[Key::Key3], false, false, false, false), [KeyCommand::ToggleRenderMode(RenderMode::Normals)]);
        assert_eq!(run(&[Key::S], false, false, false, true), [KeyCommand::Gizmo(GizmoOp::Scale)]);
        assert_eq!(run(&[Key::R], false, false, false, false), [KeyCommand::Gizmo(GizmoOp::Scale)]);
        assert_eq!(run(&[Key::R], false, false, false, true), [KeyCommand::Gizmo(GizmoOp::Rotate)]);
        assert_eq!(run(&[Key::Z, Key::Escape], true, false, false, false), [KeyCommand::Undo, KeyCommand::Escape]);
    }
}
