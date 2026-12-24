//! The editor settings JSON is shared with [`crate::panels::settings::SettingsPanel`], so saving merges into it.

use std::path::Path;

use nif_core::operations::import::ImportOptions;
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, PartialEq)]
pub struct EditorSettings {
    pub nav_style: String,
    pub fov: f64,
    pub import_options: ImportOptions,
    pub validation_visible: bool,
    pub skeleton_ops_visible: bool,
    pub animation_editor_visible: bool,
    pub shadows: bool,
    pub ssao: bool,
    pub show_vertices: bool,
    pub show_collision: bool,
    pub show_lights: bool,
    pub undo_limit: usize,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            nav_style: "3dsmax".into(),
            fov: 45.0,
            import_options: ImportOptions::default(),
            validation_visible: false,
            skeleton_ops_visible: false,
            animation_editor_visible: true,
            shadows: true,
            ssao: false,
            show_vertices: false,
            show_collision: false,
            show_lights: true,
            undo_limit: 50,
        }
    }
}

fn read(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).and_then(|v: Value| v.as_object().cloned()).unwrap_or_default()
}

fn flag(map: &Map<String, Value>, key: &str, default: bool) -> bool {
    map.get(key).and_then(Value::as_bool).unwrap_or(default)
}

impl EditorSettings {
    /// A missing or unreadable file gives the defaults.
    pub fn load(path: &Path) -> Self {
        let s = read(path);
        let d = Self::default();
        let empty = Map::new();
        let section = |key: &str| s.get(key).and_then(Value::as_object).unwrap_or(&empty);
        let (imports, panels, toggles) = (section("import_options"), section("panel_visibility"), section("render_toggles"));
        let io = ImportOptions::default();
        Self {
            nav_style: s.get("nav_style").and_then(Value::as_str).unwrap_or(&d.nav_style).to_owned(),
            fov: s.get("fov").and_then(Value::as_f64).unwrap_or(d.fov),
            import_options: ImportOptions {
                import_geometry: flag(imports, "import_geometry", io.import_geometry),
                import_animations: flag(imports, "import_animations", io.import_animations),
                import_connect_points: flag(imports, "import_connect_points", io.import_connect_points),
                import_root_extra_data: flag(imports, "import_root_extra_data", io.import_root_extra_data),
            },
            validation_visible: flag(panels, "validation", d.validation_visible),
            skeleton_ops_visible: flag(panels, "skeleton_ops", d.skeleton_ops_visible),
            animation_editor_visible: flag(panels, "animation_editor", d.animation_editor_visible),
            shadows: flag(toggles, "shadows", d.shadows),
            ssao: flag(toggles, "ssao", d.ssao),
            show_vertices: flag(toggles, "show_vertices", d.show_vertices),
            show_collision: flag(&s, "show_collision", d.show_collision),
            show_lights: flag(&s, "show_lights", d.show_lights),
            undo_limit: s.get("undo_limit").and_then(Value::as_u64).map_or(d.undo_limit, |n| n as usize),
        }
    }

    /// Merges these keys into the file; other keys (the settings panel's) are kept, `extra_paths` is dropped.
    pub fn save(&self, path: &Path) {
        let mut existing = read(path);
        existing.remove("extra_paths");
        let o = &self.import_options;
        for (k, v) in [
            ("nav_style", json!(self.nav_style)),
            ("fov", json!(self.fov)),
            (
                "import_options",
                json!({
                    "import_geometry": o.import_geometry,
                    "import_animations": o.import_animations,
                    "import_connect_points": o.import_connect_points,
                    "import_root_extra_data": o.import_root_extra_data,
                }),
            ),
            (
                "panel_visibility",
                json!({"validation": self.validation_visible, "skeleton_ops": self.skeleton_ops_visible, "animation_editor": self.animation_editor_visible}),
            ),
            ("render_toggles", json!({"shadows": self.shadows, "ssao": self.ssao, "show_vertices": self.show_vertices})),
            ("show_collision", json!(self.show_collision)),
            ("show_lights", json!(self.show_lights)),
        ] {
            existing.insert(k.into(), v);
        }
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(existing))
            && let Err(e) = std::fs::write(path, text)
        {
            log::warn!("Editor settings save failed ({}): {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_other_keys_and_drops_extra_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("editor_settings.json");
        std::fs::write(&path, r#"{"outline_style": "glow", "extra_paths": ["x"], "undo_limit": 7}"#).unwrap();
        let mut s = EditorSettings::load(&path);
        assert_eq!((s.undo_limit, s.nav_style.as_str(), s.show_lights), (7, "3dsmax", true));
        s.show_collision = true;
        s.import_options.import_animations = false;
        s.validation_visible = true;
        s.save(&path);
        let raw = read(&path);
        assert_eq!(raw["outline_style"], "glow");
        assert!(!raw.contains_key("extra_paths"));
        assert_eq!(EditorSettings::load(&path), s);
    }
}
