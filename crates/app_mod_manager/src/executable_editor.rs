//! The executable list is a local draft: Save commits the list, order and default; Cancel discards it.

use std::path::PathBuf;
use std::time::SystemTime;

use mod_manager::controller::Controller;
use mod_manager::error::Result;
use mod_manager::executable_catalog::{preferences, snapshot};
use mod_manager::executables::{Executable, identity};
use ui_kit::dear_app::imgui::{ChildFlags, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::scaled;

use crate::ctx::Ctx;
use crate::launcher::MODES;
use crate::nav::Dialog;
use crate::nexus::{button, report};
use crate::testing::record;

#[derive(Default)]
pub struct ExecutableEditor {
    pub items: Vec<Executable>,
    pub selected_id: String,
    pub default: String,
    pub draft: Executable,
    expected: String,
    instance_id: String,
    owner: Option<PathBuf>,
}

fn library_root(ctl: &Controller) -> Option<PathBuf> {
    ctl.library.as_ref().map(|library| library.root().to_path_buf())
}

impl ExecutableEditor {
    pub fn open(&mut self, ctl: &Controller, selected: Option<&Executable>) -> Result<()> {
        self.owner = library_root(ctl);
        self.instance_id = ctl.instance_id();
        self.items = ctl.state.executables.clone();
        (self.expected, self.default) = match &ctl.library {
            Some(library) => (snapshot(library, &self.instance_id)?, preferences(library, &self.instance_id)?.default),
            None => Default::default(),
        };
        let matched = selected.and_then(|selected| {
            self.items.iter().find(|item| item.id == selected.id || item.binary.to_lowercase() == selected.binary.to_lowercase())
        });
        let id = matched.or(self.items.first()).map_or_else(String::new, |item| item.id.clone());
        self.select(&id);
        Ok(())
    }

    pub fn select(&mut self, id: &str) {
        self.selected_id = id.into();
        if let Some(item) = self.items.iter().find(|item| item.id == id) {
            self.draft = item.clone();
        }
    }

    pub fn capture(&mut self) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == self.selected_id) {
            *item = Executable { id: item.id.clone(), instance_id: item.instance_id.clone(), ..self.draft.clone() };
        }
    }

    pub fn add(&mut self) {
        self.capture();
        let stamp = format!("{:?}{}", SystemTime::now(), self.items.len());
        let item = Executable { id: identity(&stamp), title: "New executable".into(), instance_id: self.instance_id.clone(), ..Default::default() };
        let id = item.id.clone();
        self.items.push(item);
        self.select(&id);
    }

    pub fn remove(&mut self) {
        self.items.retain(|item| item.id != self.selected_id);
        if self.default == self.selected_id {
            self.default.clear();
        }
        let first = self.items.first().map_or_else(String::new, |item| item.id.clone());
        self.select(&first);
    }

    fn position(&self) -> Option<usize> {
        self.items.iter().position(|item| item.id == self.selected_id)
    }

    pub fn can_move(&self, delta: isize) -> bool {
        self.position().and_then(|p| p.checked_add_signed(delta)).is_some_and(|to| to < self.items.len())
    }

    pub fn move_by(&mut self, delta: isize) {
        if !self.can_move(delta) {
            return;
        }
        self.capture();
        let from = self.position().unwrap_or(0);
        self.items.swap(from, from.saturating_add_signed(delta));
    }

    /// Saves the draft; returns the id the launcher selects next.
    pub fn save(&mut self, ctl: &mut Controller) -> Result<String> {
        self.capture();
        ctl.save_executables(&self.instance_id, &self.expected, &self.items, &self.default)?;
        if !ctl.state.target_id.is_empty() {
            ctl.select_target("")?;
        }
        Ok(if self.default.is_empty() { self.selected_id.clone() } else { self.default.clone() })
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, selected: Option<&Executable>) {
        if self.owner != library_root(cx.ctl) {
            let opened = self.open(cx.ctl, selected);
            report(cx.ctl, opened);
        }
        ui.text_wrapped("Edit a local copy of your executable configurations. Save commits the entire list, order and default; Cancel discards this draft.");
        let available = ui.content_region_avail();
        let height = scaled(ui, 100.0).max(available[1] - ui.frame_height_with_spacing() - scaled(ui, 12.0));
        let left = scaled(ui, 280.0).min(scaled(ui, 190.0).max(available[0] * 0.29));
        ui.child_window("executable_list").size([left, height]).child_flags(ChildFlags::BORDERS).build(ui, || self.draw_list(ui));
        ui.same_line();
        let target = !cx.ctl.state.target_id.is_empty();
        ui.child_window("executable_fields").size([0.0, height]).child_flags(ChildFlags::BORDERS).build(ui, || self.draw_fields(ui, target));
        {
            let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
            if button(ui, "Save and close##mm_executables", true, cx.ctl.library.is_some()) {
                let saved = self.save(cx.ctl);
                if let Some(id) = report(cx.ctl, saved) {
                    crate::launcher::LauncherUi::choose(cx.ctl, cx.prefs, id);
                    cx.nav.dialog = Dialog::None;
                }
            }
        }
        ui.same_line();
        if button(ui, "Cancel##mm_executables", false, true) {
            cx.nav.dialog = Dialog::None;
        }
    }

    fn draw_list(&mut self, ui: &Ui) {
        ui.text("Executables");
        let mut chosen = None;
        ui.child_window("executable_entries").size([0.0, -ui.frame_height_with_spacing() * 3.0]).build(ui, || {
            for item in &self.items {
                let _id = ui.push_id(item.id.as_str());
                let suffix = if item.id == self.default { "  (default)" } else if item.hidden { "  (hidden)" } else { "" };
                if ui.selectable_config(format!("{}{suffix}###entry", item.title)).selected(item.id == self.selected_id).size([0.0, ui.frame_height()]).build() {
                    chosen = Some(item.id.clone());
                }
                ui.set_item_tooltip(&item.binary);
            }
        });
        if let Some(id) = chosen {
            self.capture();
            self.select(&id);
        }
        if button(ui, "Add##mm_executables", false, true) {
            self.add();
        }
        ui.same_line();
        if button(ui, "Remove##mm_executables", false, !self.selected_id.is_empty()) {
            self.remove();
        }
        if button(ui, "Move up##mm_executables", false, self.can_move(-1)) {
            self.move_by(-1);
        }
        ui.same_line();
        if button(ui, "Move down##mm_executables", false, self.can_move(1)) {
            self.move_by(1);
        }
        if button(ui, "Set as default##mm_executables", false, !self.selected_id.is_empty() && !self.draft.hidden) {
            self.default = self.selected_id.clone();
        }
    }

    fn draw_fields(&mut self, ui: &Ui, target: bool) {
        if self.selected_id.is_empty() {
            ui.text_wrapped("Add an executable to configure its title, paths and arguments.");
            return;
        }
        let draft = &mut self.draft;
        for (label, id, browse) in [
            ("Title", "title", false),
            ("Executable", "binary", true),
            ("Working directory", "cwd", true),
            ("Arguments", "arguments", false),
            ("Steam application ID (optional)", "steam_app_id", false),
        ] {
            let value = match id {
                "title" => &mut draft.title,
                "binary" => &mut draft.binary,
                "cwd" => &mut draft.working_directory,
                "arguments" => &mut draft.arguments,
                _ => &mut draft.steam_app_id,
            };
            ui.text(label);
            let width = if browse { scaled(ui, 80.0).max(ui.content_region_avail()[0] - scaled(ui, 94.0)) } else { -1.0 };
            ui.set_next_item_width(width);
            let field = format!("##exe_{id}");
            ui.input_text(&field, value).build();
            record(ui, &field);
            if browse {
                ui.same_line();
                if button(ui, &format!("Browse##{id}"), false, true) {
                    let picked = if id == "binary" {
                        pick_file("Choose executable", &[("Windows executable", "*.exe")], "")
                    } else {
                        pick_folder("Choose working directory", value)
                    };
                    if let Some(path) = picked {
                        *value = path.display().to_string();
                    }
                }
            }
        }
        ui.text("Launch mode");
        let mut mode = MODES.iter().position(|(id, _)| *id == draft.mode).unwrap_or(0);
        let labels = MODES.map(|(_, label)| label);
        ui.set_next_item_width(-1.0);
        if ui.combo_simple_string("##exe_mode", &mut mode, &labels) {
            draft.mode = MODES[mode].0.into();
        }
        if ui.checkbox("Hide from launcher##mm_executables", &mut draft.hidden) && draft.hidden && self.default == self.selected_id {
            self.default.clear();
        }
        ui.spacing();
        ui.text_wrapped("F4SE uses the validated Fallout 4 installation beside its loader. A manager-staged loader uses its explicit launch target. Direct mode uses the normal filesystem.");
        if target {
            ui.text_wrapped("The current launch target keeps its own settings, saves and output. Managed loader packages are configured in FO4 folders.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn draft_add_order_default_and_save() {
        let mut fixture = Fixture::new();
        let mut editor = ExecutableEditor::default();
        editor.open(&fixture.ctl, None).unwrap();
        let before = editor.items.len();
        editor.add();
        assert_eq!(editor.items.len(), before + 1);
        assert_eq!(editor.selected_id.len(), 32);
        editor.draft.title = "Tool".into();
        editor.draft.binary = fixture.dir.path().join("game").join("Fallout4.exe").display().to_string();
        editor.draft.mode = "direct".into();
        editor.default = editor.selected_id.clone();
        if before > 0 {
            assert!(editor.can_move(-1) && !editor.can_move(1));
            editor.move_by(-1);
            assert_eq!(editor.items[before - 1].title, "Tool", "the draft is captured before moving");
        }
        let id = editor.save(&mut fixture.ctl).unwrap();
        assert_eq!(id, editor.default);
        assert!(fixture.ctl.state.executables.iter().any(|item| item.title == "Tool"), "{}", fixture.ctl.state.error);
        editor.draft.hidden = true;
        editor.remove();
        assert!(editor.default.is_empty(), "removing the default clears it");
    }
}
