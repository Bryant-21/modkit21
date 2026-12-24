//! Persisted by merging into the editor settings JSON.

use std::path::{Path, PathBuf};

use dear_app::imgui::{Condition, TreeNodeFlags, Ui, WindowFlags};
use mesh_workspace::SceneSettings;
use renderer::lighting::{LightType, ScenePreset};
use renderer::{LightingSetup, OrbitCamera};
use serde_json::{Map, Value, json};

use renderer::ShadingTuning;
use ui_kit::widgets::{scaled, semantic_color};

pub const NAV_LABELS: [&str; 3] = ["3ds Max  (Alt+MMB=orbit, MMB=pan)", "Blender  (MMB=orbit, Shift+MMB=pan)", "Default  (Ctrl+LMB=orbit, MMB=pan)"];
pub const NAV_KEYS: [&str; 3] = ["3dsmax", "blender", "default"];
pub const OUTLINE_LABELS: [&str; 3] = ["Wireframe", "Glow", "None"];
pub const OUTLINE_KEYS: [&str; 3] = ["wireframe", "glow", "none"];
pub const LIGHTING_LABELS: [&str; 3] = ["Studio", "Dramatic", "Outdoor"];

/// The live pieces the settings drive; the app lends them for the frame.
pub struct SceneTargets<'a> {
    pub lighting: &'a mut LightingSetup,
    pub camera: &'a mut OrbitCamera,
    pub grid_visible: &'a mut bool,
    pub bg_color: &'a mut [f32; 3],
    pub tuning: &'a mut ShadingTuning,
}

pub struct SettingsPanel {
    pub visible: bool,
    path: PathBuf,
    pub scene: SceneSettings,
    nav_style_idx: usize,
    lighting_preset_idx: usize,
    pub light_type_idx: usize,
    pub fps_visible: bool,
    outline_style_idx: usize,
    pub outline_color: [f32; 3],
    pub nif_reload_prompt: bool,
    pub exposure: f32,
}

fn load_settings(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| if let Value::Object(m) = v { Some(m) } else { None })
        .unwrap_or_default()
}

fn index_of(keys: &[&str], key: &str) -> Option<usize> {
    keys.iter().position(|k| *k == key)
}

impl SettingsPanel {
    /// Reads `path`; a missing or unreadable file gives the defaults.
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let saved = load_settings(&path);
        let scene = SceneSettings::from_dict(&saved);
        let preset_keys: Vec<_> = ScenePreset::ALL.iter().map(|p| p.name()).collect();
        let light_keys: Vec<_> = LightType::ALL.iter().map(|t| t.name()).collect();
        let outline_color = saved
            .get("outline_color")
            .and_then(Value::as_array)
            .and_then(|a| <[f32; 3]>::try_from(a.iter().filter_map(Value::as_f64).map(|v| v as f32).collect::<Vec<_>>()).ok())
            .unwrap_or([0.3, 0.6, 1.0]);
        Self {
            visible: false,
            nav_style_idx: index_of(&NAV_KEYS, &scene.nav_style).unwrap_or(0),
            lighting_preset_idx: index_of(&preset_keys, &scene.lighting_preset).unwrap_or(0),
            light_type_idx: index_of(&light_keys, &scene.light_type).unwrap_or(0),
            fps_visible: saved.get("fps_visible").and_then(Value::as_bool).unwrap_or(true),
            outline_style_idx: saved.get("outline_style").and_then(Value::as_str).and_then(|s| index_of(&OUTLINE_KEYS, s)).unwrap_or(1),
            outline_color,
            nif_reload_prompt: saved.get("nif_reload_prompt").and_then(Value::as_bool).unwrap_or(true),
            exposure: saved.get("exposure").and_then(Value::as_f64).map_or(ShadingTuning::default().exposure, |v| v as f32),
            scene,
            path,
        }
    }

    pub fn apply_startup(&self, t: &mut SceneTargets) {
        self.scene.apply_to(Some(&mut *t.lighting), None, Some(&mut *t.camera));
        *t.grid_visible = self.scene.grid_visible;
        if let [r, g, b, ..] = self.scene.bg_color[..] {
            *t.bg_color = [r as f32, g as f32, b as f32];
        }
        t.tuning.exposure = self.exposure;
    }

    pub fn outline_style(&self) -> &'static str {
        OUTLINE_KEYS[self.outline_style_idx]
    }

    pub fn show(&mut self) {
        self.visible = true;
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    /// Merges the current values into the settings file; other keys are kept, the retired lighting-tuning
    /// presets (`tbr_preset`, `lighting_tuning`) are dropped.
    pub fn persist(&mut self) {
        self.scene.nav_style = NAV_KEYS[self.nav_style_idx].into();
        self.scene.lighting_preset = ScenePreset::ALL[self.lighting_preset_idx].name().into();
        self.scene.light_type = LightType::ALL[self.light_type_idx].name().into();
        let mut existing = load_settings(&self.path);
        existing.extend(self.scene.to_dict());
        for (k, v) in [
            ("fps_visible", json!(self.fps_visible)),
            ("outline_style", json!(self.outline_style())),
            ("outline_color", json!(self.outline_color)),
            ("exposure", json!(self.exposure)),
            ("nif_reload_prompt", json!(self.nif_reload_prompt)),
        ] {
            existing.insert(k.into(), v);
        }
        existing.remove("tbr_preset");
        existing.remove("lighting_tuning");
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(existing))
            && let Err(e) = std::fs::write(&self.path, text)
        {
            log::warn!("Settings save failed ({}): {e}", self.path.display());
        }
    }

    pub fn set_grid_visible(&mut self, visible: bool, grid_visible: &mut bool) {
        self.scene.grid_visible = visible;
        *grid_visible = visible;
        self.persist();
    }

    pub fn draw(&mut self, ui: &Ui, t: &mut SceneTargets) {
        if !self.visible {
            return;
        }
        let display = ui.io().display_size();
        let mut visible = true;
        ui.window("Settings##popup")
            .opened(&mut visible)
            .flags(WindowFlags::NO_DOCKING)
            .size([scaled(ui, 500.0), scaled(ui, 550.0)], Condition::FirstUseEver)
            .position([display[0] / 2.0 - scaled(ui, 250.0), display[1] / 2.0 - scaled(ui, 275.0)], Condition::FirstUseEver)
            .build(|| self.draw_body(ui, t));
        self.visible &= visible;
    }

    /// The settings content without the popup window (the shell's Settings page uses it).
    pub fn draw_body(&mut self, ui: &Ui, t: &mut SceneTargets) {
        if ui.collapsing_header("Controls", TreeNodeFlags::DEFAULT_OPEN) {
            if ui.combo_simple_string("Navigation Style", &mut self.nav_style_idx, &NAV_LABELS) {
                self.scene.nav_style = NAV_KEYS[self.nav_style_idx].into();
                self.scene.apply_to(None, None, Some(&mut *t.camera));
                self.persist();
            }
            ui.spacing();
            ui.text_disabled("Quick Reference:");
            for (key, action) in quick_reference(NAV_KEYS[self.nav_style_idx]) {
                ui.text_colored(semantic_color(ui, "accent"), format!("  {key}"));
                ui.same_line_with_pos(scaled(ui, 200.0));
                ui.text(action);
            }
        }
        if ui.collapsing_header("Lighting", TreeNodeFlags::DEFAULT_OPEN) {
            if ui.combo_simple_string("Lighting Preset", &mut self.lighting_preset_idx, &LIGHTING_LABELS) {
                t.lighting.set_preset(ScenePreset::ALL[self.lighting_preset_idx]);
                self.persist();
            }
            let labels: Vec<_> = LightType::ALL.iter().map(|l| l.label()).collect();
            if ui.combo_simple_string("Light Type", &mut self.light_type_idx, &labels) {
                t.lighting.set_light_type(LightType::ALL[self.light_type_idx]);
                self.persist();
            }
        }
        if ui.collapsing_header("Appearance", TreeNodeFlags::NONE) {
            let mut bg = *t.bg_color;
            if ui.color_edit3("Background", &mut bg) {
                *t.bg_color = bg;
                self.scene.bg_color = bg.iter().map(|&c| c as f64).collect();
                self.persist();
            }
            ui.spacing();
            if ui.combo_simple_string("Selection Outline", &mut self.outline_style_idx, &OUTLINE_LABELS) {
                self.persist();
            }
            if self.outline_style() != "none" && ui.color_edit3("Outline Color", &mut self.outline_color) {
                self.persist();
            }
        }
        if ui.collapsing_header("File Watching", TreeNodeFlags::DEFAULT_OPEN) {
            if ui.checkbox("Prompt before reloading changed NIF files", &mut self.nif_reload_prompt) {
                self.persist();
            }
            ui.text_disabled("  When disabled, NIF files reload automatically.");
        }
    }
}

pub fn quick_reference(nav: &str) -> Vec<(&'static str, &'static str)> {
    let mut rows = match nav {
        "3dsmax" => vec![("Alt + MMB Drag", "Orbit"), ("MMB Drag", "Pan"), ("Scroll", "Zoom")],
        "blender" => vec![("MMB Drag", "Orbit"), ("Shift + MMB Drag", "Pan"), ("Scroll", "Zoom")],
        _ => vec![("Ctrl + LMB Drag", "Orbit"), ("MMB Drag", "Pan"), ("Scroll", "Zoom")],
    };
    rows.extend([("LMB Click", "Select"), ("RMB Click", "Context Menu"), ("Alt + LMB Drag", "Rotate Light")]);
    if nav == "blender" {
        rows.extend([("G", "Move Gizmo"), ("R", "Rotate Gizmo"), ("S", "Scale Gizmo")]);
    } else {
        rows.extend([("W", "Move Gizmo"), ("E", "Rotate Gizmo"), ("R", "Scale Gizmo")]);
    }
    rows
}

#[cfg(test)]
pub(crate) mod tests {
    use renderer::camera::NavStyle;

    use super::*;

    pub(crate) struct Targets {
        pub lighting: LightingSetup,
        pub camera: OrbitCamera,
        pub grid: bool,
        pub bg: [f32; 3],
        pub tuning: ShadingTuning,
    }

    impl Targets {
        pub fn new() -> Self {
            Self { lighting: LightingSetup::default(), camera: OrbitCamera::default(), grid: false, bg: [0.0; 3], tuning: ShadingTuning::default() }
        }

        pub fn borrow(&mut self) -> SceneTargets<'_> {
            SceneTargets { lighting: &mut self.lighting, camera: &mut self.camera, grid_visible: &mut self.grid, bg_color: &mut self.bg, tuning: &mut self.tuning }
        }
    }

    #[test]
    fn persist_merges_and_drops_retired_tuning_presets() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("editor_settings.json");
        std::fs::write(&path, r#"{"tbr_preset": "Fallout 76", "nav_style": "blender", "undo_limit": 80, "outline_style": "none"}"#).unwrap();
        let mut s = SettingsPanel::load(&path);
        assert_eq!((s.exposure, s.outline_style(), s.nav_style_idx), (1.0, "none", 1));
        s.nif_reload_prompt = false;
        s.exposure = 1.5;
        s.persist();
        let saved = load_settings(&path);
        assert_eq!(saved["undo_limit"], 80);
        assert_eq!(saved["exposure"], 1.5);
        assert!(!saved.contains_key("lighting_tuning"));
        assert_eq!(saved["nav_style"], "blender");
        assert_eq!(saved["nif_reload_prompt"], false);
        assert!(!saved.contains_key("tbr_preset"));
        let again = SettingsPanel::load(&path);
        assert!(!again.nif_reload_prompt && again.exposure == 1.5);
    }

    #[test]
    fn apply_startup_pushes_scene_and_tuning() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("s.json");
        std::fs::write(&path, r#"{"nav_style": "default", "grid_visible": true, "bg_color": [0.5, 0.25, 0.0], "exposure": 2.0, "light_type": "neon"}"#).unwrap();
        let s = SettingsPanel::load(&path);
        let mut t = Targets::new();
        s.apply_startup(&mut t.borrow());
        assert_eq!(t.camera.nav_style, NavStyle::Default);
        assert!(t.grid);
        assert_eq!(t.bg, [0.5, 0.25, 0.0]);
        assert_eq!(t.tuning.exposure, 2.0);
        assert_eq!(t.lighting.light_type(), LightType::Neon);
    }
}
