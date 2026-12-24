use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::Ui;

use crate::app::LodgenApp;
use crate::{panel_generate, panel_object, panel_terrain, panel_tree, panel_world};

const WORLD_LABEL: &str = "World##lodgen";
const TERRAIN_LABEL: &str = "Terrain##lodgen";
const OBJECT_LABEL: &str = "Object##lodgen";
const TREE_LABEL: &str = "Tree##lodgen";
const GENERATE_LABEL: &str = "Generate##lodgen";

const USER_GUIDE: &str = "Generate terrain, object, and tree LOD for a worldspace from the World, Terrain, Object, and Tree panels.\n\
Configure the output settings, then run generation from the Generate panel and monitor progress.";

pub struct LodgenWorkspace {
    pub app: LodgenApp,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    Box::new(LodgenWorkspace { app: LodgenApp::new(Some(settings)) })
}

impl Workspace for LodgenWorkspace {
    fn id(&self) -> &str {
        "lodgen"
    }
    fn name(&self) -> &str {
        "LOD Generator"
    }
    fn icon(&self) -> &str {
        "LOD"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![
            DockWindow { label: WORLD_LABEL.into(), slot: DockSlot::Left, visible_by_default: true },
            DockWindow { label: TERRAIN_LABEL.into(), slot: DockSlot::Main, visible_by_default: true },
            DockWindow { label: OBJECT_LABEL.into(), slot: DockSlot::Main, visible_by_default: true },
            DockWindow { label: TREE_LABEL.into(), slot: DockSlot::Main, visible_by_default: true },
            DockWindow { label: GENERATE_LABEL.into(), slot: DockSlot::Right, visible_by_default: true },
        ]
    }
    fn draw(&mut self, _ui: &Ui) -> anyhow::Result<()> {
        self.app.poll();
        Ok(())
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            WORLD_LABEL => panel_world::draw(ui, &mut self.app),
            TERRAIN_LABEL => panel_terrain::draw(ui, &mut self.app),
            OBJECT_LABEL => panel_object::draw(ui, &mut self.app),
            TREE_LABEL => panel_tree::draw(ui, &mut self.app),
            GENERATE_LABEL => panel_generate::draw(ui, &mut self.app),
            _ => {}
        }
        Ok(())
    }
    fn cleanup(&mut self) {
        self.app.cleanup();
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        json!({"game": "fo4", "output_dir": "", "worldspace": ""}).as_object().cloned().unwrap_or_default()
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.app.apply_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.app.collect_settings()
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.app.refresh_game_paths(settings);
        false
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide { title: "LOD Generator User Guide".into(), body: USER_GUIDE.into(), window_id: "user_guide_lodgen".into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_settings_fills_game_paths_for_the_selected_game() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
        let mut ws = LodgenWorkspace { app: LodgenApp::new(Some(&settings)) };
        assert!(ws.app.data_dirs().is_empty());
        settings.set_game_root_dir("fo4", "C:/FO4").unwrap();
        assert!(!ws.sync_settings(&mut settings));
        assert_eq!(ws.app.data_dirs(), [std::path::PathBuf::from("C:/FO4").join("Data")]);
    }
}
