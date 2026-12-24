//! `ui/toolkit/workspaces/material_workspace.py`.
use std::path::Path;
use std::time::Instant;

use mesh_workspace::MeshViewport;
use mesh_workspace::texture_dirs::asset_context;
use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use renderer::AssetContext;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::exit_prompt::{draw_exit_modal, exit_vote};
use toolkit_shell::workspace::{ExitVote, Workspace};
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{FontId, Ui};
use ui_kit::widgets::scaled;

use crate::document::MAX_RECENT;
use crate::editor::MaterialEditor;
use crate::preview::MaterialPreview;

pub const EDITOR_LABEL: &str = "Material Editor##materials";
const GUIDE: &str = "
Open a BGSM or BGEM file, adjust material properties, and save the result.
Use the editor for quick texture and shader setup changes.
";

pub struct MaterialWorkspace {
    pub editor: MaterialEditor,
    pub preview: MaterialPreview,
    /// Snapshot for the active game and its texture dirs; `None` previews with no assets.
    pub settings: Option<ToolkitSettings>,
    viewport: MeshViewport,
    /// Texture search context, keyed by the material path it was built for.
    assets: Option<(Option<String>, AssetContext)>,
    started: Instant,
    exit_popup: bool,
    exit_error: Option<String>,
}

impl Default for MaterialWorkspace {
    fn default() -> Self {
        Self {
            editor: MaterialEditor::default(),
            preview: MaterialPreview::default(),
            settings: None,
            viewport: MeshViewport::default(),
            assets: None,
            started: Instant::now(),
            exit_popup: false,
            exit_error: None,
        }
    }
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = MaterialWorkspace {
        settings: Some(settings.clone()),
        ..Default::default()
    };
    ws.apply_settings(&settings.get_workspace_settings("materials"));
    Box::new(ws)
}

impl MaterialWorkspace {
    fn active_game(&self) -> String {
        self.settings
            .as_ref()
            .map_or("fo4", |s| s.get_active_game())
            .to_owned()
    }

    fn draw_editor(&mut self, ui: &Ui, gpu: Option<&mut GpuApi<'_>>) {
        self.editor.draw_replace_popup(ui);
        self.editor.draw_version_row(ui);
        ui.separator();
        let [w, h] = ui.content_region_avail();
        let side = w >= scaled(ui, 900.0);
        let size = if side {
            [(w * 0.34).clamp(scaled(ui, 300.0), scaled(ui, 380.0)), 0.0]
        } else {
            [0.0, (h * 0.34).clamp(scaled(ui, 220.0), scaled(ui, 360.0))]
        };
        ui.child_window("material_preview")
            .size(size)
            .border(true)
            .build(ui, || self.draw_preview_panel(ui, gpu));
        if side {
            ui.same_line();
        } else {
            ui.spacing();
        }
        ui.child_window("material_editor_tabs")
            .build(ui, || self.editor.draw_tabs(ui));
    }

    fn draw_preview_panel(&mut self, ui: &Ui, gpu: Option<&mut GpuApi<'_>>) {
        let game = self.active_game();
        ui.text(format!("Live Preview ({})", game.to_uppercase()));
        ui.separator();
        let [w, h] = ui.content_region_avail();
        let size = w.min((h - 64.0).max(96.0)).max(96.0).floor();
        let Some(gpu) = gpu else {
            ui.text_disabled("Preview unavailable");
            return;
        };
        let doc = &self.editor.doc;
        if self
            .assets
            .as_ref()
            .is_none_or(|(p, _)| *p != doc.file_path)
        {
            let mods = AppPaths::discover().app_root().join("mods");
            let ctx = asset_context(
                self.settings.as_ref(),
                &game,
                doc.file_path.as_deref().map(Path::new),
                Some(&mods),
            );
            self.assets = Some((doc.file_path.clone(), ctx));
        }
        let assets = &self.assets.as_ref().expect("set above").1;
        let view = self.viewport.ensure(gpu, |_| {});
        let spin = self.started.elapsed().as_secs_f32() * 0.2;
        self.preview.prepare(
            &view.gpu().clone(),
            &mut view.renderer,
            &game,
            doc.file_type,
            doc.version,
            &doc.fields,
            assets,
            spin,
        );
        // The preview camera is fixed; the viewport's orbit input is overwritten every frame.
        view.camera = self.preview.camera.clone();
        view.lighting = self.preview.lighting.clone();
        self.viewport.draw(ui, gpu, Some([size, size]), None);
        for line in &self.preview.status_lines {
            ui.text_wrapped(line);
        }
    }
}

impl Workspace for MaterialWorkspace {
    fn id(&self) -> &str {
        "materials"
    }
    fn name(&self) -> &str {
        "Materials"
    }
    fn icon(&self) -> &str {
        "MAT"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![DockWindow {
            label: EDITOR_LABEL.into(),
            slot: DockSlot::Main,
            visible_by_default: true,
        }]
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        if label == EDITOR_LABEL {
            self.draw_editor(ui, None);
        }
        Ok(())
    }
    fn draw_window_gpu(
        &mut self,
        ui: &Ui,
        label: &str,
        gpu: &mut GpuApi<'_>,
    ) -> anyhow::Result<()> {
        if label == EDITOR_LABEL {
            self.draw_editor(ui, Some(gpu));
        }
        Ok(())
    }
    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        self.editor.process_shortcuts(ui);
        Ok(())
    }
    fn draw_menu(&mut self, ui: &Ui) {
        self.editor.draw_menu(ui);
    }
    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        self.editor.draw_toolbar(ui, icon_font);
        true
    }
    fn user_guide(&self) -> Option<UserGuide> {
        UserGuide::from_body(self.name(), self.id(), GUIDE)
    }
    fn draw_settings(&mut self, ui: &Ui) -> bool {
        ui.text("Material Editor Settings");
        ui.separator();
        ui.text_disabled("No additional settings at this time.");
        true
    }
    fn exit_state(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        let doc = &self.editor.doc;
        (doc.dirty, doc.undo_stack.len(), &doc.file_path).hash(&mut hasher);
        Some(hasher.finish())
    }

    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        const ID: &str = "Unsaved material##material_quit";
        if !self.exit_popup {
            let (vote, _) = exit_vote(self.editor.doc.dirty, None, || Ok(()));
            if vote != ExitVote::Waiting {
                return vote;
            }
            self.exit_popup = true;
            ui.open_popup(ID);
        }
        let name = self.editor.doc.file_path.clone().unwrap_or_else(|| "Untitled material".into());
        let dirty = self.editor.doc.dirty;
        let mut error = self.exit_error.take();
        let vote = draw_exit_modal(ui, ID, "Save your changed material before quitting?", &[name], &mut error, true, |choice| {
            exit_vote(dirty, choice, || self.editor.save_for_guard())
        });
        self.exit_error = error;
        if vote != ExitVote::Waiting {
            self.exit_popup = false;
        }
        vote
    }

    fn reset_exit_confirmation(&mut self) {
        self.exit_popup = false;
    }

    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        self.editor.open_file(&path.to_string_lossy());
        Ok(true)
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({"recent_files": [], "default_game": "fo4"}) else {
            unreachable!()
        };
        map
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        let paths_changed = self
            .settings
            .as_ref()
            .is_none_or(|old| old.get_active_game() != settings.get_active_game() || old.paths != settings.paths);
        if paths_changed {
            self.assets = None;
        }
        self.settings = Some(settings.clone());
        false
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.editor.doc.recent_files = settings
            .get("recent_files")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
    }
    fn collect_settings(&self) -> Map<String, Value> {
        let recent: Vec<&String> = self
            .editor
            .doc
            .recent_files
            .iter()
            .take(MAX_RECENT)
            .collect();
        let Value::Object(map) = json!({ "recent_files": recent }) else {
            unreachable!()
        };
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_settings_delivers_live_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
        let mut ws = MaterialWorkspace { settings: Some(settings.clone()), ..Default::default() };
        settings.set_game_root_dir("fo4", "C:/FO4").unwrap();
        assert!(!ws.sync_settings(&mut settings));
        assert_eq!(ws.settings.as_ref().unwrap().get_game_paths("fo4")["root_dir"], "C:/FO4");
    }
}
