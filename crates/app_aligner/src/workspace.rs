use std::cell::RefCell;
use std::rc::Rc;

use mesh_workspace::MeshViewport;
use mesh_workspace::lines::LinesOverlay;
use mesh_workspace::skinned::SkinnedOverlay;
use mk_core::settings::ToolkitSettings;
use renderer::Gpu;
use renderer::overlay::DrawStyle;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell_modding::reference_body::{PresetLoad, ReferenceBodyPanel};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{FontId, StyleColor, Ui, WindowFlags};
use ui_kit::widgets::{scaled, semantic_color, toolbar_button};

use crate::app::AlignerApp;
use crate::panels::{SetupPanel, draw_offsets, draw_output, draw_viewport_overlays, pick_body_nif};

pub const VIEWPORT: &str = "Viewport##aligner";
pub const SETUP: &str = "Setup##aligner";
pub const OFFSETS: &str = "Offsets##aligner";
pub const OUTPUT: &str = "Output##aligner";
const PRESET_POPUP: &str = "Preset Body##aligner_popup";
const ICON_PERSON: &str = "\u{f183}";
const GUIDE: &str = include_str!("guide.md");

#[derive(Default)]
pub struct AlignerWorkspace {
    pub app: AlignerApp,
    pub setup: SetupPanel,
    viewport: MeshViewport,
    gpu: Option<Gpu>,
    ref_body: Option<ReferenceBodyPanel>,
    pending_preset: Rc<RefCell<Option<PresetLoad>>>,
    open_preset_popup: bool,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = AlignerWorkspace::default();
    let pending = ws.pending_preset.clone();
    ws.ref_body = Some(ReferenceBodyPanel::new(
        Box::new(move |load: &PresetLoad| {
            *pending.borrow_mut() = Some(load.clone());
            Ok(())
        }),
        Some(&["fo4"]),
    ));
    ws.app.settings = Some(settings.clone());
    ws.app.load_skeleton();
    ws.apply_settings(&settings.get_workspace_settings("aligner"));
    Box::new(ws)
}

impl AlignerWorkspace {
    fn draw_viewport(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>) {
        let app = &mut self.app;
        let view = self.viewport.ensure(gpu, |view| {
            view.renderer.init_grid(0.0);
            view.renderer.grid_visible = true;
            let (lines, handle) = LinesOverlay::new(
                1.0,
                DrawStyle {
                    depth_test: false,
                    blend: true,
                },
            );
            view.renderer.overlays.push(lines);
            app.skeleton_lines = Some(handle);
            let (skinned, handle) = SkinnedOverlay::new();
            view.renderer.overlays.push(skinned);
            app.skinned = Some(handle);
        });
        self.gpu.get_or_insert_with(|| view.gpu().clone());
        if app.scene_dirty {
            view.renderer.scene_root = app.scene.clone();
            app.scene_dirty = false;
        }
        app.update_body_pose();
        view.camera = app.camera.render_camera();
        self.viewport.draw(ui, gpu, None, None);
        if app.camera.mode == mesh_workspace::skeleton::CameraMode::Orbit
            && let Some(view) = &self.viewport.view
        {
            app.camera.orbit = view.camera.clone();
        }
        draw_viewport_overlays(ui, app, self.viewport.origin, self.viewport.size);
        self.draw_preset_popup(ui);
        let y = ui.window_size()[1] - ui.text_line_height_with_spacing() - scaled(ui, 4.0);
        ui.set_cursor_pos([ui.cursor_pos()[0], y]);
        ui.text(&self.app.status_text);
    }

    fn draw_preset_popup(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.open_preset_popup) && self.ref_body.is_some() {
            ui.open_popup(PRESET_POPUP);
        }
        let (Some(panel), Some(settings)) = (self.ref_body.as_mut(), self.app.settings.as_ref())
        else {
            return;
        };
        if let Some(_popup) = ui.begin_popup(PRESET_POPUP) {
            panel.draw(ui, settings);
            ui.spacing();
            ui.separator();
            ui.spacing();
            // Picking a custom NIF closes the dialog without loading it.
            if ui.button_with_size("Browse Custom NIF...", [-1.0, 0.0]) && pick_body_nif().is_some()
            {
                ui.close_current_popup();
            }
        }
        let Some(load) = self.pending_preset.borrow_mut().take() else {
            return;
        };
        let Some(gpu) = self.gpu.clone() else { return };
        let hkx = load.skeleton_hkx.clone();
        if let Err(err) =
            self.app
                .load_composite_body(&gpu, &hkx, load.skeleton_nif.as_deref(), &load.body_nifs)
        {
            log::error!("Failed to load preset body: {err:#}");
            self.app.status_text = format!("Error: {err}");
        }
    }
}

impl Workspace for AlignerWorkspace {
    fn id(&self) -> &str {
        "aligner"
    }
    fn name(&self) -> &str {
        "Scope Aligner"
    }
    fn icon(&self) -> &str {
        "AIM"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        let w = |label: &str, slot| DockWindow {
            label: label.into(),
            slot,
            visible_by_default: true,
        };
        vec![
            w(VIEWPORT, DockSlot::Main),
            w(SETUP, DockSlot::Left),
            w(OFFSETS, DockSlot::LeftBottom),
            w(OUTPUT, DockSlot::LeftBottom),
        ]
    }
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == VIEWPORT {
            WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE
        } else {
            WindowFlags::empty()
        }
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            SETUP => self.setup.draw(ui, &mut self.app, self.gpu.as_ref()),
            OFFSETS => draw_offsets(ui, &mut self.app),
            OUTPUT => draw_output(ui, &self.app),
            VIEWPORT => ui.text_disabled("Viewport unavailable"),
            _ => {}
        }
        Ok(())
    }
    fn draw_window_gpu(
        &mut self,
        ui: &Ui,
        label: &str,
        gpu: &mut GpuApi<'_>,
    ) -> anyhow::Result<()> {
        if label == VIEWPORT {
            self.draw_viewport(ui, gpu);
            return Ok(());
        }
        self.draw_window(ui, label)
    }
    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        let has_mesh = self.app.body_meshes > 0;
        let _active =
            has_mesh.then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
        if toolbar_button(ui, Some(icon_font), ICON_PERSON) {
            self.open_preset_popup = true;
        }
        ui.set_item_tooltip(if has_mesh {
            format!("Body loaded ({} meshes)", self.app.body_meshes)
        } else {
            "Load Preset Body".into()
        });
        true
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide {
            title: "Scope Aligner User Guide".into(),
            body: GUIDE.replace("\r\n", "\n"),
            window_id: "aligner_user_guide".into(),
        })
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({"weapon_path": "", "scope_path": "", "anim_path": ""})
        else {
            unreachable!("json! object")
        };
        map
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.app.settings = Some(settings.clone());
        false
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let get = |key| settings.get(key).and_then(Value::as_str).unwrap_or("");
        self.setup
            .restore_paths(get("weapon_path"), get("scope_path"), get("anim_path"));
    }
    fn collect_settings(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "weapon_path": self.setup.weapon_path,
            "scope_path": self.setup.scope_path,
            "anim_path": self.setup.anim_path,
        }) else {
            unreachable!("json! object")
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
        let mut ws = AlignerWorkspace::default();
        settings.set_game_root_dir("fo4", "C:/FO4").unwrap();
        assert!(!ws.sync_settings(&mut settings));
        assert_eq!(ws.app.settings.as_ref().unwrap().get_game_paths("fo4")["root_dir"], "C:/FO4");
    }
}
