use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{Ui, WindowFlags};

use crate::app::WorldViewerApp;
use crate::panels;
use crate::view::WorldViewport;

pub const WORLD: &str = "World##world_viewer";
pub const VIEWPORT: &str = "Viewport##world_viewer";
pub const LAYERS: &str = "Layers##world_viewer";
pub const SELECTION: &str = "Selection##world_viewer";
pub const RENDER: &str = "Render##world_viewer";
pub const STATS: &str = "Stats##world_viewer";

const GUIDE: &str = "
Load a worldspace to browse its cells and placed references in the 3D viewport.
Use the World panel to pick a worldspace and bounds, then inspect layers, selection, and render stats in the side panels.
The viewport draws terrain, water and placed references with the game's material shading. Hold the right mouse
button to look around, fly with W/A/S/D (Q/E down/up, Shift faster), zoom with the wheel, pan with the middle
button and click a reference or the ground to inspect its record.
";

#[derive(Default)]
pub struct WorldViewerWorkspace {
    pub app: WorldViewerApp,
    pub viewport: WorldViewport,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = WorldViewerWorkspace::default();
    ws.app.game_paths = settings.paths.clone();
    ws.app.apply_settings(&settings.get_workspace_settings("world_viewer"));
    Box::new(ws)
}

impl Workspace for WorldViewerWorkspace {
    fn id(&self) -> &str {
        "world_viewer"
    }
    fn name(&self) -> &str {
        "World Viewer"
    }
    fn icon(&self) -> &str {
        "WRLD"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        [
            (WORLD, DockSlot::Left),
            (VIEWPORT, DockSlot::Main),
            (LAYERS, DockSlot::Right),
            (SELECTION, DockSlot::Right),
            (RENDER, DockSlot::Bottom),
            (STATS, DockSlot::Bottom),
        ]
        .into_iter()
        .map(|(label, slot)| DockWindow { label: label.into(), slot, visible_by_default: true })
        .collect()
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            WORLD => panels::world(ui, &mut self.app),
            VIEWPORT => panels::viewport(ui, &mut self.app),
            LAYERS => panels::layers(ui, &mut self.app),
            SELECTION => panels::selection(ui, &mut self.app),
            RENDER => panels::render(ui, &mut self.app),
            STATS => panels::stats(ui, &self.app),
            _ => {}
        }
        Ok(())
    }
    fn draw_window_gpu(&mut self, ui: &Ui, label: &str, gpu: &mut GpuApi<'_>) -> anyhow::Result<()> {
        match label {
            VIEWPORT => self.viewport.draw(ui, gpu, &mut self.app),
            _ => self.draw_window(ui, label)?,
        }
        Ok(())
    }
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == VIEWPORT { WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE } else { WindowFlags::empty() }
    }
    fn window_padding(&self, label: &str) -> Option<[f32; 2]> {
        (label == VIEWPORT).then_some([0.0, 0.0])
    }
    fn user_guide(&self) -> Option<UserGuide> {
        UserGuide::from_body(self.name(), self.id(), GUIDE)
    }
    fn cleanup(&mut self) {
        self.app.cleanup();
        self.viewport.gpu_scene = None;
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "game": "fo4",
            "plugin_paths": [],
            "data_paths": [],
            "archive_paths": [],
            "worldspace": "",
            "min_x": -1,
            "min_y": -1,
            "max_x": 1,
            "max_y": 1,
        }) else {
            unreachable!("json! object")
        };
        map
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.app.game_paths = settings.paths.clone();
        false
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.app.apply_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.app.collect_settings()
    }
}
