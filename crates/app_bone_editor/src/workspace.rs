use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use mk_core::settings::ToolkitSettings;
use renderer::Gpu;
use serde_json::{Map, Value};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell_modding::reference_body::{PresetLoad, ReferenceBodyPanel};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{FontId, StyleColor, Ui, WindowFlags};
use ui_kit::widgets::{semantic_color, toolbar_button};

use crate::app::BoneEditorApp;
use crate::panels::{ApplyPanel, BonePanel, SetupPanel};
use crate::viewport::BoneViewport;

pub const VIEWPORT: &str = "Viewport##bone_editor";
pub const SETUP: &str = "Setup##bone_editor";
pub const APPLY: &str = "Apply##bone_editor";
pub const BONES: &str = "Bones##bone_editor";
const PRESET_POPUP: &str = "Preset Body##bone_editor_popup";
const GUIDE: &str = "Load a reference body and apply bone edits to meshes in bulk.\nUse the setup, bones, and apply panels to prepare and commit pose changes.";
const ICON_UNDO: &str = "\u{f2ea}";
const ICON_REDO: &str = "\u{f2f9}";
const ICON_PERSON: &str = "\u{f183}";
const ICON_PLAY: &str = "\u{f04b}";
const ICON_REPEAT: &str = "\u{f363}";
const ICON_STOP: &str = "\u{f04d}";

#[derive(Default)]
pub struct BoneEditorWorkspace {
    pub app: BoneEditorApp,
    pub setup: SetupPanel,
    pub bones: BonePanel,
    pub apply: ApplyPanel,
    viewport: BoneViewport,
    gpu: Option<Gpu>,
    ref_body: Option<ReferenceBodyPanel>,
    pending_preset: Rc<RefCell<Option<PresetLoad>>>,
    open_preset_popup: bool,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = BoneEditorWorkspace::default();
    let pending = ws.pending_preset.clone();
    ws.ref_body = Some(ReferenceBodyPanel::new(
        Box::new(move |load: &PresetLoad| {
            *pending.borrow_mut() = Some(load.clone());
            Ok(())
        }),
        Some(&["fo4"]),
    ));
    ws.app.settings = Some(settings.clone());
    ws.apply_settings(&settings.get_workspace_settings("bone_editor"));
    Box::new(ws)
}

impl BoneEditorWorkspace {
    fn draw_preset_popup(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.open_preset_popup) && self.ref_body.is_some() {
            ui.open_popup(PRESET_POPUP);
        }
        if let (Some(panel), Some(settings)) = (self.ref_body.as_mut(), self.app.settings.as_ref())
            && let Some(_popup) = ui.begin_popup(PRESET_POPUP)
        {
            panel.draw(ui, settings);
        }
        let Some(load) = self.pending_preset.borrow_mut().take() else {
            return;
        };
        let Some(gpu) = self.gpu.clone() else {
            self.app.status_text = "Viewport not ready".into();
            return;
        };
        let body: Vec<PathBuf> = load.body_nifs.iter().map(PathBuf::from).collect();
        self.setup.on_preset_load(
            &mut self.app,
            &gpu,
            &PathBuf::from(&load.skeleton_hkx),
            load.skeleton_nif.as_deref().map(std::path::Path::new),
            &body,
        );
    }

    fn draw_viewport(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>) {
        let hidden = self.bones.extra_hidden(&self.app);
        let show_poles = self.bones.show_pole_handles;
        if self
            .viewport
            .draw(ui, gpu, &mut self.app, &hidden, show_poles)
        {
            self.open_preset_popup = true;
        }
        if self.gpu.is_none() {
            self.gpu = self.viewport.view.view.as_ref().map(|v| v.gpu().clone());
        }
    }
}

impl Workspace for BoneEditorWorkspace {
    fn id(&self) -> &str {
        "bone_editor"
    }
    fn name(&self) -> &str {
        "Bulk Editor"
    }
    fn icon(&self) -> &str {
        "BNE"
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
            w(APPLY, DockSlot::LeftBottom),
            w(BONES, DockSlot::Right),
        ]
    }
    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        // Advance playback before the viewport draws; one-shot playback stops itself at the end.
        if self.app.playback.is_active() {
            self.app.playback.update(f64::from(ui.io().delta_time()));
        }
        if let Some(session) = self.app.session.as_mut() {
            self.app.playback.sync(session);
        }
        Ok(())
    }
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == VIEWPORT {
            WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE
        } else {
            WindowFlags::empty()
        }
    }
    fn window_padding(&self, label: &str) -> Option<[f32; 2]> {
        (label == VIEWPORT).then_some([0.0, 0.0])
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            SETUP => {
                let gpu = self.gpu.clone();
                self.setup.draw(ui, &mut self.app, gpu.as_ref());
                self.draw_preset_popup(ui);
            }
            BONES => self.bones.draw(ui, &mut self.app),
            APPLY => self.apply.draw(ui, &self.app, &self.setup),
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
        let font = Some(icon_font);
        let playing = self.app.playback.is_active();
        let looping = self.app.playback.is_looping();
        let session = self.app.session.as_mut();
        let has_undo = !playing && session.as_ref().is_some_and(|s| s.can_undo());
        let has_redo = !playing && session.as_ref().is_some_and(|s| s.can_redo());
        let skeleton_bones = session.as_ref().map(|s| s.skeleton.bone_count());
        if let Some(session) = session {
            {
                let _d = ui.begin_disabled_with_cond(!has_undo);
                if toolbar_button(ui, font, &format!("{ICON_UNDO}##be_undo")) {
                    session.undo();
                }
            }
            ui.set_item_tooltip("Undo (Ctrl+Z)");
            ui.same_line();
            {
                let _d = ui.begin_disabled_with_cond(!has_redo);
                if toolbar_button(ui, font, &format!("{ICON_REDO}##be_redo")) {
                    session.redo();
                }
            }
        } else {
            let _d = ui.begin_disabled();
            toolbar_button(ui, font, &format!("{ICON_UNDO}##be_undo"));
            ui.set_item_tooltip("Undo (Ctrl+Z)");
            ui.same_line();
            toolbar_button(ui, font, &format!("{ICON_REDO}##be_redo"));
        }
        ui.set_item_tooltip("Redo (Ctrl+Y)");
        ui.same_line();
        ui.text("|");
        ui.same_line();

        {
            let _active = skeleton_bones.map(|_| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
            if toolbar_button(ui, font, &format!("{ICON_PERSON}##be_char")) {
                self.open_preset_popup = true;
            }
        }
        ui.set_item_tooltip(match skeleton_bones {
            Some(n) => format!("Character: {n} bones"),
            None => "Load Reference Body".into(),
        });
        ui.same_line();
        ui.text("|");
        ui.same_line();

        let has_frames = self.app.playback.has_frames();
        {
            let _d = ui.begin_disabled_with_cond(!has_frames || playing);
            if toolbar_button(ui, font, &format!("{ICON_PLAY}##be_play")) {
                self.app.playback.play(false);
            }
        }
        ui.set_item_tooltip(if has_frames {
            "Play animation once"
        } else {
            "Play once (disabled — no animation loaded)"
        });
        ui.same_line();
        {
            let _active = looping.then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
            let _d = ui.begin_disabled_with_cond(!has_frames);
            if toolbar_button(ui, font, &format!("{ICON_REPEAT}##be_loop")) {
                if looping {
                    self.app.playback.stop();
                } else {
                    self.app.playback.play(true);
                }
            }
        }
        ui.set_item_tooltip(if has_frames {
            "Loop animation (click to toggle)"
        } else {
            "Loop (disabled — no animation loaded)"
        });
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!playing);
            if toolbar_button(ui, font, &format!("{ICON_STOP}##be_stop")) {
                self.app.playback.stop();
            }
        }
        ui.set_item_tooltip("Stop playback");
        if let Some(session) = self.app.session.as_mut() {
            self.app.playback.sync(session);
        }
        true
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide {
            title: "Bulk Editor User Guide".into(),
            body: GUIDE.into(),
            window_id: "user_guide_bone_editor".into(),
        })
    }
    /// Nothing is saved, but `paths` from older settings files are honoured.
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.app.settings = Some(settings.clone());
        false
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let Some(paths) = settings.get("paths").and_then(Value::as_object) else {
            return;
        };
        let get = |key: &str| paths.get(key).and_then(Value::as_str).map(str::to_owned);
        let setup = &mut self.setup;
        for (key, slot) in [
            ("skeleton", &mut setup.skeleton_path),
            ("body", &mut setup.body_mesh_path),
            ("weapon", &mut setup.weapon_mesh_path),
            ("anim_folder", &mut setup.anim_folder_path),
            ("output_folder", &mut setup.output_folder_path),
        ] {
            if let Some(v) = get(key) {
                *slot = v;
            }
        }
    }
}
