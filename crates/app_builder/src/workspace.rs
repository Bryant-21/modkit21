use dear_app::imgui::Ui;
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{InitCx, Workspace};

use crate::app::ModBuilderApp;
use crate::panels::help::{GUIDE, HelpPanel};
use crate::settings::{self, TRANSCRIPTION_LABELS, TRANSCRIPTION_OPTIONS};

#[derive(Default)]
pub struct ModBuilderWorkspace {
    pub app: ModBuilderApp,
    help: HelpPanel,
}

impl ModBuilderWorkspace {
    fn draw_settings_page(&mut self, ui: &Ui) {
        let ws = &mut self.app.ws;

        ui.text("Release Audio");
        ui.separator();
        ui.spacing();
        let current = settings::transcription_fallback(ws);
        let mut idx = TRANSCRIPTION_OPTIONS.iter().position(|o| *o == current).unwrap_or(0);
        ui.text("Transcription Fallback:");
        if ui.is_item_hovered() {
            ui.set_tooltip(
                "When a voice WAV has no transcript in YAML, use this model\n\
                 to auto-transcribe for LIP generation.\n\
                 This build has no transcription models: every choice skips those WAVs.",
            );
        }
        ui.same_line();
        ui.set_next_item_width(ui_kit::widgets::scaled(ui, 300.0));
        if ui.combo_simple_string("##trans_fallback", &mut idx, &TRANSCRIPTION_LABELS) {
            ws.insert("transcription_fallback".into(), json!(TRANSCRIPTION_OPTIONS[idx]));
        }

        ui.spacing();
        ui.text("Archive Packing");
        ui.separator();
        ui.spacing();
        let mut size = settings::settings_page_archive_size_gb(ws);
        ui.text("Max Archive Size (GiB):");
        if ui.is_item_hovered() {
            ui.set_tooltip("Archives larger than this are split during BA2/BSA packing.");
        }
        ui.same_line();
        ui.set_next_item_width(ui_kit::widgets::scaled(ui, 120.0));
        let input = ui.input_double_config("##archive_max_size_gb").step(0.25).step_fast(1.0);
        if input.try_display_format("%.2f").is_ok_and(|input| input.build(&mut size)) {
            settings::set_archive_max_size_gb(ws, size);
        }
    }
}

impl Workspace for ModBuilderWorkspace {
    fn id(&self) -> &str {
        settings::WORKSPACE_ID
    }
    fn name(&self) -> &str {
        "Mod Builder"
    }
    fn icon(&self) -> &str {
        "MOD"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        [("Mods", DockSlot::Left, true), ("Mod Builder", DockSlot::Main, true), ("Help", DockSlot::Right, false)]
            .into_iter()
            .map(|(label, slot, visible_by_default)| DockWindow { label: label.into(), slot, visible_by_default })
            .collect()
    }
    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        let ws = std::mem::take(&mut self.app.ws);
        self.app = ModBuilderApp::new(self.app.project_root.clone(), Some(cx.settings.clone()));
        if !ws.is_empty() {
            self.app.apply_workspace_settings(&ws);
        }
        log::info!(target: "toolkit.mod_builder", "Mod Builder workspace initialized");
        Ok(())
    }
    fn draw(&mut self, _ui: &Ui) -> anyhow::Result<()> {
        self.app.poll_runner();
        Ok(())
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            "Mods" => crate::panels::mod_list::draw(&mut self.app, ui),
            "Mod Builder" => self.app.draw_main(ui),
            "Help" => self.help.draw(ui),
            _ => {}
        }
        Ok(())
    }
    fn cleanup(&mut self) {
        self.app.cancel_runner();
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        settings::workspace_defaults()
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.app.apply_workspace_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.app.ws.clone()
    }
    fn draw_settings(&mut self, ui: &Ui) -> bool {
        self.draw_settings_page(ui);
        true
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        let changed = self.app.ws != self.app.synced_ws;
        // Before `initialize` there is no app state to refresh.
        let initialized = self.app.toolkit.is_some();
        if changed {
            settings.set_workspace_settings(settings::WORKSPACE_ID, self.app.ws.clone());
            self.app.synced_ws = self.app.ws.clone();
        }
        if initialized {
            self.app.set_toolkit_settings(settings.clone());
        }
        changed
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide { title: "Mod Builder User Guide".into(), body: GUIDE.into(), window_id: "mod_builder_user_guide".into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applied_settings_round_trip_with_app_changes() {
        let mut ws = ModBuilderWorkspace::default();
        let applied = json!({"archive_max_size_gb": 2.5, "move_archives": true, "transcription_fallback": "whisper"});
        ws.apply_settings(applied.as_object().unwrap());
        assert!(ws.app.move_archives);
        assert_eq!(settings::transcription_fallback(&ws.app.ws), "whisper");
        ws.app.set_asset_workers(3);
        let mut want = applied.as_object().unwrap().clone();
        want.insert("asset_workers".into(), json!(3));
        assert_eq!(ws.collect_settings(), want);
    }
}
