//! Atomic draft of command bindings, plus the chord test the panels use.

use mod_manager::error::Error;
use serde_json::{Map, Value};
use ui_kit::dear_app::imgui::{Ui, sys};

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::shortcuts::{COMMANDS, Key, Shortcuts};
use crate::testing::record;
use crate::toolbar::{button, next_button};

fn imgui_key(key: Key) -> sys::ImGuiKey {
    let code = match key {
        Key::Enter => sys::ImGuiKey_Enter,
        Key::Escape => sys::ImGuiKey_Escape,
        Key::Space => sys::ImGuiKey_Space,
        Key::Delete => sys::ImGuiKey_Delete,
        Key::Up => sys::ImGuiKey_UpArrow,
        Key::Down => sys::ImGuiKey_DownArrow,
        Key::Left => sys::ImGuiKey_LeftArrow,
        Key::Right => sys::ImGuiKey_RightArrow,
        Key::Home => sys::ImGuiKey_Home,
        Key::End => sys::ImGuiKey_End,
        Key::PageUp => sys::ImGuiKey_PageUp,
        Key::PageDown => sys::ImGuiKey_PageDown,
        Key::F(n) => sys::ImGuiKey_F1 + i32::from(n) - 1,
        Key::Letter(c) => sys::ImGuiKey_A + (c as i32 - 'A' as i32),
        Key::Digit(d) => sys::ImGuiKey_0 + i32::from(d),
    };
    code as sys::ImGuiKey
}

/// The command's chord went down this frame with exactly its modifiers.
pub fn pressed(ui: &Ui, keys: &Shortcuts, command: &str) -> bool {
    pressed_repeat(ui, keys, command, false)
}

pub fn pressed_repeat(ui: &Ui, keys: &Shortcuts, command: &str, repeat: bool) -> bool {
    let Some(chord) = keys.chord(command) else { return false };
    let io = ui.io();
    !io.key_super()
        && io.key_ctrl() == chord.ctrl
        && io.key_shift() == chord.shift
        && io.key_alt() == chord.alt
        // SAFETY: inside a frame of the current context.
        && unsafe { sys::igIsKeyPressed_Bool(imgui_key(chord.key), repeat) }
}

#[derive(Default)]
pub struct ShortcutsUi {
    pub draft: Option<Vec<(&'static str, String)>>,
    expected: Option<Shortcuts>,
    pub error: String,
}

impl ShortcutsUi {
    pub fn open(&mut self, cx: &mut Ctx<'_>) {
        self.draft = Some(COMMANDS.iter().map(|(c, ..)| (*c, cx.keys.get(c).to_owned())).collect());
        self.expected = Some(cx.keys.clone());
        self.error.clear();
        cx.nav.dialog = Dialog::Shortcuts;
    }

    fn close(&mut self, cx: &mut Ctx<'_>) {
        cx.nav.dialog = Dialog::None;
        self.draft = None;
        self.error.clear();
    }

    pub fn save(&mut self, current: &Shortcuts) -> Result<Shortcuts, Error> {
        if self.expected.as_ref() != Some(current) {
            return Err(Error::invalid(
                "Shortcut preferences changed while this draft was open. Cancel and reopen it.",
            ));
        }
        let draft = self.draft.iter().flatten();
        let map: Map<String, Value> = draft.map(|(c, v)| ((*c).to_owned(), Value::String(v.clone()))).collect();
        Shortcuts::validate(&map)
    }

    /// Returns the saved bindings for the workspace to install.
    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) -> Option<Shortcuts> {
        if self.draft.is_none() {
            self.open(cx);
        }
        ui.text_wrapped("Bind manager commands, for example Ctrl+Shift+J or F6. Empty disables a command. Shared chords are allowed between separate Mod and Plugin panes. Standard text editing and arrow navigation stay with the toolkit.");
        if !self.error.is_empty() {
            ui.text_wrapped(&self.error);
        }
        let height = -ui.frame_height_with_spacing() * 2.0;
        ui.child_window("shortcut_preferences").size([0.0, height]).build(ui, || {
            for ((_, binding), (command, _, title)) in self.draft.iter_mut().flatten().zip(COMMANDS) {
                let _id = ui.push_id(command);
                ui.text(title);
                ui.set_next_item_width(-1.0);
                let label = format!("##binding_{command}");
                ui.input_text(&label, binding).build();
                record(ui, &label);
            }
        });
        let mut saved = None;
        if button(ui, "Reset shortcut draft", false, true) {
            self.draft = Some(COMMANDS.iter().map(|(c, d, _)| (*c, (*d).to_owned())).collect());
            self.error.clear();
        }
        next_button(ui, "Save shortcuts");
        if button(ui, "Save shortcuts", true, true) {
            match self.save(cx.keys) {
                Ok(keys) => {
                    saved = Some(keys);
                    self.close(cx);
                }
                Err(error) => self.error = error.to_string(),
            }
        }
        next_button(ui, "Cancel shortcuts");
        if button(ui, "Cancel shortcuts", false, true) {
            self.close(cx);
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Key as ImKey;

    fn host(ui: &Ui, body: impl FnOnce()) {
        use ui_kit::dear_app::imgui::Condition;
        ui.window("Settings##mod_manager").position([0.0, 0.0], Condition::Always).size([900.0, 700.0], Condition::Always).build(body);
    }

    #[test]
    fn rebinding_saves_validated_chords_and_conflicts_keep_the_current_ones() {
        let mut f = fixtures::empty();
        let mut p = Parts::new(&mut f.controller);
        let mut page = ShortcutsUi::default();
        let mut h = Headless::new([900.0, 700.0]);
        let mut installed: Option<Shortcuts> = None;
        macro_rules! draw {
            () => {
                |ui: &Ui| host(ui, || {
                    if p.nav.dialog != Dialog::Shortcuts {
                        return;
                    }
                    if let Some(keys) = page.draw(ui, &mut p.cx(&mut f.controller)) {
                        installed = Some(keys);
                    }
                })
            };
        }
        page.open(&mut p.cx(&mut f.controller));
        h.warm(draw!());
        assert_eq!(p.nav.dialog, Dialog::Shortcuts);
        let field = h.find("##binding_search");
        h.text(&field, "ctrl+shift+j", draw!());
        h.click(&h.find("Save shortcuts"), draw!());
        assert_eq!(installed.take().unwrap().get("search"), "Ctrl+Shift+J");
        assert_eq!(p.nav.dialog, Dialog::None);

        page.open(&mut p.cx(&mut f.controller));
        h.warm(draw!());
        page.draft.as_mut().unwrap().iter_mut().find(|(c, _)| *c == "mod_edit").unwrap().1 = "Ctrl+E".into();
        h.click(&h.find("Save shortcuts"), draw!());
        assert!(page.error.contains("conflicts"), "{}", page.error);
        assert!(installed.is_none());
        h.click(&h.find("Cancel shortcuts"), draw!());
        assert!(page.draft.is_none() && p.nav.dialog == Dialog::None);
    }

    #[test]
    fn stale_draft_is_refused() {
        let mut f = fixtures::empty();
        let mut p = Parts::new(&mut f.controller);
        let mut page = ShortcutsUi::default();
        page.open(&mut p.cx(&mut f.controller));
        let changed = Shortcuts::validate(serde_json::json!({"refresh": "F6"}).as_object().unwrap()).unwrap();
        assert!(page.save(&changed).unwrap_err().to_string().contains("changed while this draft"));
    }

    #[test]
    fn pressed_matches_exact_modifiers() {
        let keys = Shortcuts::default();
        let mut h = Headless::new([400.0, 300.0]);
        let mut hits = vec![];
        h.chord(&[ImKey::ModCtrl], ImKey::F, |ui| {
            hits.push((pressed(ui, &keys, "search"), pressed(ui, &keys, "refresh")));
        });
        h.key(ImKey::F5, |ui| hits.push((pressed(ui, &keys, "search"), pressed(ui, &keys, "refresh"))));
        assert!(hits.contains(&(true, false)) && hits.contains(&(false, true)));
        assert!(!hits.contains(&(true, true)));
    }
}
