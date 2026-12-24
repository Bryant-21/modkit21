//! Closing plugins and the quit guard.

use std::hash::{DefaultHasher, Hash, Hasher};

use dear_app::imgui::{Ui, WindowFlags};
use toolkit_shell::workspace::ExitVote;

use crate::save_export::SaveEntry;
use crate::state::{EspEditorApp, Selection};

const CLOSE_ID: &str = "Unsaved changes##esp_close";
const QUIT_ID: &str = "Unsaved plugins##esp_quit";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitAction {
    SaveAll,
    DiscardAll,
    Cancel,
}

impl EspEditorApp {
    pub fn close_active(&mut self) {
        if self.is_busy() {
            return;
        }
        let Some(handle) = self.active else { return };
        if self.dirty_handles.contains(&handle) {
            self.p.close_popup_handle = Some(handle);
            self.p.close_popup_requested = true;
            return;
        }
        self.close_plugin(handle);
    }

    pub fn close_plugin(&mut self, handle: u64) {
        let session = self.session.clone();
        self.start_background(
            "Closing plugin...",
            move || session.write().map_err(|e| e.to_string())?.close(handle, false).map_err(|e| e.to_string()),
            move |app, result| {
                if let Err(err) = result {
                    return app.show_error(err);
                }
                app.forget_plugin(handle);
            },
        );
    }

    pub(crate) fn forget_plugin(&mut self, handle: u64) {
        self.invalidate_plugin_tree(handle, true);
        self.dirty_handles.remove(&handle);
        self.dirty_records.remove(&handle);
        self.plugin_record_counts.remove(&handle);
        self.cached_groups.remove(&handle);
        if self.active == Some(handle) {
            self.active = self.plugins.iter().find(|p| !p.is_master).map(|p| p.handle);
        }
        if self.selection.plugin_handle == Some(handle) {
            self.selection = Selection::default();
        }
        self.after_plugins_loaded();
    }

    fn save_then_close(&mut self, handle: u64) {
        let Some(path) = self.plugin(handle).map(|p| p.path.clone()) else { return };
        let (backup, name) = (self.save_backup, self.plugin(handle).map(|p| p.plugin_name.clone()).unwrap_or_default());
        self.start_background(
            format!("Saving {name}..."),
            move || {
                if backup {
                    crate::backup::make_backup(&path).map_err(|e| e.to_string())?;
                }
                esp_authoring_core::plugin_runtime::plugin_handle_save_native(handle, &path.to_string_lossy()).map_err(|e| e.to_string())
            },
            move |app, result| match result {
                Err(err) => app.show_error(format!("Save failed: {err}")),
                Ok(()) => {
                    app.dirty_handles.remove(&handle);
                    app.close_plugin(handle);
                }
            },
        );
    }

    pub fn draw_close_popup(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.p.close_popup_requested) {
            ui.open_popup(CLOSE_ID);
        }
        let Some(_popup) = ui.begin_modal_popup_config(CLOSE_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let Some(plugin) = self.p.close_popup_handle.and_then(|h| self.plugin(h)).cloned() else {
            ui.close_current_popup();
            return;
        };
        ui.text_wrapped(format!("{} has unsaved changes.", plugin.plugin_name));
        if ui.button("Save and close") {
            self.save_then_close(plugin.handle);
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button("Discard and close") {
            self.close_plugin(plugin.handle);
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button("Cancel") {
            self.p.close_popup_handle = None;
            ui.close_current_popup();
        }
    }

    /// Changes whenever an approval would no longer cover the state: load order, edits, pending jobs.
    pub fn exit_state_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.view_stamp().hash(&mut hasher);
        self.dirty_handles.hash(&mut hasher);
        self.dirty_records.hash(&mut hasher);
        self.busy_message().hash(&mut hasher);
        hasher.finish()
    }

    pub fn reset_exit_confirmation(&mut self) {
        self.p.exit_popup_active = false;
    }

    /// The quit decision for one frame; `action` is the button pressed in the quit popup, if any.
    pub fn exit_step(&mut self, action: Option<ExitAction>) -> ExitVote {
        self.poll();
        let clean = !self.is_busy() && self.dirty_handles.is_empty();
        if clean {
            self.p.exit_popup_active = false;
            return ExitVote::Ready;
        }
        self.p.exit_popup_active = true;
        match action {
            Some(ExitAction::Cancel) => {
                self.p.exit_popup_active = false;
                ExitVote::Cancel
            }
            Some(ExitAction::DiscardAll) if !self.is_busy() => {
                self.p.exit_popup_active = false;
                ExitVote::Ready
            }
            Some(ExitAction::SaveAll) if !self.is_busy() => {
                self.p.save_entries = self
                    .plugins
                    .iter()
                    .filter(|p| self.dirty_handles.contains(&p.handle))
                    .map(|p| SaveEntry { handle: p.handle, plugin_name: p.plugin_name.clone(), path: p.path.clone(), selected: true })
                    .collect();
                self.execute_save_selected();
                ExitVote::Waiting
            }
            _ => ExitVote::Waiting,
        }
    }

    /// Protects every dirty plugin, also when this workspace is not the active one.
    pub fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        if !self.p.exit_popup_active {
            let vote = self.exit_step(None);
            if vote != ExitVote::Waiting {
                return vote;
            }
            ui.open_popup(QUIT_ID);
        }
        let Some(_popup) = ui.begin_modal_popup_config(QUIT_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
            return ExitVote::Waiting;
        };
        let mut action = None;
        ui.text_wrapped("Save your changed plugins before quitting ModBox21?");
        for plugin in self.plugins.iter().filter(|p| self.dirty_handles.contains(&p.handle)) {
            ui.text_wrapped(format!("* {}", plugin.plugin_name));
        }
        if let Some(message) = self.busy_message() {
            ui.text_wrapped(message);
        } else if let Some(error) = self.latest_error() {
            ui.text_wrapped(error);
        }
        ui.checkbox("Create backup (.bak)##quit_backup", &mut self.save_backup);
        ui.separator();
        {
            let _disabled = ui.begin_disabled_with_cond(self.is_busy());
            if ui.button("Save all and quit") {
                action = Some(ExitAction::SaveAll);
            }
            ui.same_line();
            if ui.button("Discard all and quit") {
                action = Some(ExitAction::DiscardAll);
            }
        }
        ui.same_line();
        if ui.button("Cancel") {
            action = Some(ExitAction::Cancel);
        }
        let vote = self.exit_step(action);
        if vote != ExitVote::Waiting {
            ui.close_current_popup();
        }
        vote
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FixtureSession, wait_idle};

    fn dirty_app(fx: &FixtureSession) -> EspEditorApp {
        let mut app = fx.app();
        for name in ["E1Patch.esp", "E1Third.esp"] {
            let handle = fx.handle(&app, name);
            app.dirty_handles.insert(handle);
        }
        app
    }

    #[test]
    fn cancel_keeps_edits_and_repeated_quit_prompts_again() {
        let fx = FixtureSession::new();
        let mut app = dirty_app(&fx);
        let before = app.exit_state_hash();
        assert_eq!(app.exit_step(None), ExitVote::Waiting);
        assert_eq!(app.exit_step(Some(ExitAction::Cancel)), ExitVote::Cancel);
        assert_eq!(app.dirty_handles.len(), 2);
        assert_eq!(app.exit_step(None), ExitVote::Waiting);
        assert_eq!(app.exit_state_hash(), before);
        assert_eq!(app.exit_step(Some(ExitAction::DiscardAll)), ExitVote::Ready);
        assert_eq!(app.plugins().len(), 4, "destruction waits for cleanup");
    }

    #[test]
    fn save_all_and_quit_waits_for_every_write() {
        let fx = FixtureSession::new();
        let mut app = dirty_app(&fx);
        assert_eq!(app.exit_step(Some(ExitAction::SaveAll)), ExitVote::Waiting);
        assert!(app.is_busy());
        assert_eq!(app.exit_step(Some(ExitAction::DiscardAll)), ExitVote::Waiting, "discard is disabled while saving");
        wait_idle(&mut app);
        assert_eq!(app.exit_step(None), ExitVote::Ready);
        assert!(fx.path("E1Patch.esp.bak").is_file() && fx.path("E1Third.esp.bak").is_file());
    }

    #[test]
    fn close_clean_plugin_drops_it_and_its_dependents_stay_unloaded_state() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let loc = fx.handle(&app, "E1Loc.esp");
        app.active = Some(loc);
        app.close_active();
        wait_idle(&mut app);
        assert!(app.plugin(loc).is_none());
        app.active = Some(fx.handle(&app, "E1Third.esp"));
        app.dirty_handles.insert(app.active.unwrap());
        app.close_active();
        assert!(app.p.close_popup_requested && !app.is_busy());
    }
}
