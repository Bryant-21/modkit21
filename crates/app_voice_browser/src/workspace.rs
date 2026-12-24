use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::audio_player::InlineAudioPlayer;
use ui_kit::dear_app::imgui::{Ui, WindowFlags};

use crate::panels::{self, LINES, PREVIEW, VOICES};
use crate::state::VoiceBrowser;

pub const ID: &str = "voice_browser";

const USER_GUIDE: &str = "Load the cached voice reference for a game, then filter by plugin, voice type, or text.\n\
Preview lines, inspect their archive members, and export audio from the results list.";

pub struct VoiceBrowserWorkspace {
    pub browser: VoiceBrowser,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut browser = VoiceBrowser::new(AppPaths::discover().db_dir(), InlineAudioPlayer::new());
    browser.refresh_game_paths(settings);
    browser.apply_settings(&settings.get_workspace_settings(ID));
    Box::new(VoiceBrowserWorkspace { browser })
}

impl Workspace for VoiceBrowserWorkspace {
    fn id(&self) -> &str {
        ID
    }
    fn name(&self) -> &str {
        "Voice Browser"
    }
    fn icon(&self) -> &str {
        "VOC"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        [(VOICES, DockSlot::Left), (LINES, DockSlot::Main), (PREVIEW, DockSlot::Right)]
            .into_iter()
            .map(|(label, slot)| DockWindow { label: label.into(), slot, visible_by_default: true })
            .collect()
    }
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == LINES { WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE } else { WindowFlags::empty() }
    }
    fn draw(&mut self, _ui: &Ui) -> anyhow::Result<()> {
        self.browser.update();
        Ok(())
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            VOICES => panels::draw_groups(ui, &mut self.browser),
            LINES => panels::draw_lines(ui, &mut self.browser),
            PREVIEW => panels::draw_preview(ui, &mut self.browser),
            _ => return Ok(()),
        }
        panels::draw_loading_mask(ui, &self.browser);
        Ok(())
    }
    fn cleanup(&mut self) {
        self.browser.cleanup();
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        VoiceBrowser::settings_defaults()
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.browser.apply_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.browser.collect_settings()
    }
    /// Game root/extracted folders live in the shell's settings; read them live.
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.browser.refresh_game_paths(settings);
        false
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide { title: "Voice Browser User Guide".into(), body: USER_GUIDE.into(), window_id: "user_guide_voice_browser".into() })
    }
}
