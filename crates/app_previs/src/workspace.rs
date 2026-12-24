use std::path::Path;

use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::Ui;

use crate::app::PrevisApp;
use crate::{panel_details, panel_findings, panel_source};

const SOURCE_LABEL: &str = "Load Order##previs";
const FINDINGS_LABEL: &str = "Findings##previs";
const DETAILS_LABEL: &str = "Details##previs";

const USER_GUIDE: &str = "Check a load order (MO2 profile, ModBox21 profile, or one plugin with its masters) for cells whose precombines or previs\n\
the load order has broken, outdated or disabled. Each cell lists what must be rebuilt and which plugin caused it.\n\
Nothing is written: this is the native, Creation-Kit-free check that the repair patch builds on.";

pub struct PrevisWorkspace {
    pub app: PrevisApp,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    Box::new(PrevisWorkspace::new(Some(settings), &AppPaths::discover().db_dir()))
}

impl PrevisWorkspace {
    pub fn new(settings: Option<&ToolkitSettings>, db_dir: &Path) -> Self {
        Self { app: PrevisApp::new(settings, db_dir) }
    }
}

impl Workspace for PrevisWorkspace {
    fn id(&self) -> &str {
        "previs"
    }
    fn name(&self) -> &str {
        "Previs and Precombines"
    }
    fn icon(&self) -> &str {
        "PV"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![
            DockWindow { label: SOURCE_LABEL.into(), slot: DockSlot::Left, visible_by_default: true },
            DockWindow { label: FINDINGS_LABEL.into(), slot: DockSlot::Main, visible_by_default: true },
            DockWindow { label: DETAILS_LABEL.into(), slot: DockSlot::Right, visible_by_default: true },
        ]
    }
    fn draw(&mut self, _ui: &Ui) -> anyhow::Result<()> {
        self.app.poll();
        Ok(())
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            SOURCE_LABEL => panel_source::draw(ui, &mut self.app),
            FINDINGS_LABEL => panel_findings::draw(ui, &mut self.app),
            DETAILS_LABEL => panel_details::draw(ui, &mut self.app),
            _ => {}
        }
        Ok(())
    }
    fn cleanup(&mut self) {
        self.app.cleanup();
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        PrevisApp::new(None, Path::new("")).collect_settings()
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.app.apply_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.app.collect_settings()
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.app.refresh_game_root(settings);
        false
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide {
            title: "Previs and Precombines User Guide".into(),
            body: USER_GUIDE.into(),
            window_id: "user_guide_previs".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_settings_picks_up_a_folder_set_after_construction() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
        let mut ws = PrevisWorkspace::new(Some(&settings), dir.path());
        assert!(ws.app.game_root.is_none());
        settings.set_game_root_dir("fo4", "C:/FO4").unwrap();
        assert!(!ws.sync_settings(&mut settings));
        assert_eq!(ws.app.game_root.as_deref(), Some(Path::new("C:/FO4")));
    }
}
