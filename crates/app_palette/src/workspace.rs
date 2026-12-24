//! `ui/toolkit/workspaces/palette_workspace.py`.
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::image_inspector::TextureRegistry;

use crate::app::PaletteApp;

pub const PALETTE_LABEL: &str = "Palette##palette_ws";
const GUIDE: &str = include_str!("guide.md");

#[derive(Default)]
pub struct PaletteWorkspace {
    pub app: PaletteApp,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = PaletteWorkspace::default();
    ws.app.apply_settings(&settings.get_workspace_settings("palette"));
    Box::new(ws)
}

impl Workspace for PaletteWorkspace {
    fn id(&self) -> &str {
        "palette"
    }
    fn name(&self) -> &str {
        "Palette"
    }
    fn icon(&self) -> &str {
        "PAL"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![DockWindow { label: PALETTE_LABEL.into(), slot: DockSlot::Main, visible_by_default: true }]
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        if label == PALETTE_LABEL {
            self.app.draw(ui);
        }
        Ok(())
    }
    fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        self.app.textures.upload(textures);
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide {
            title: "Palette Texture Generator User Guide".into(),
            body: GUIDE.replace("\r\n", "\n"),
            window_id: "palette_user_guide".into(),
        })
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "last_source_path": "",
            "last_output_path": "",
            "n_zones": 6,
            "gradient_width": 32,
            "active_tab": "auto",
            "debug_preview": false,
            "gradient_banded": false,
            "paint_index": 1.0,
            "variant_remap_path": "",
            "variant_output_path": "",
        }) else {
            unreachable!("json! object")
        };
        map
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.app.apply_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.app.collect_settings()
    }
}
