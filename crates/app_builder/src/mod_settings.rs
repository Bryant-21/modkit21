//! Deploy- and Release-tab options remembered per mod in `mods/<mod>/.builder.json`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::settings::PC_RES_OPTIONS;

pub const MOD_SETTINGS_FILE: &str = ".builder.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModSettings {
    pub deploy_to_mo2: bool,
    pub mo2_deploy_dir: String,
    pub additional_deploy_dirs: Vec<String>,
    pub skip_build: bool,
    pub skip_pack: bool,
    pub skip_papyrus_compile: bool,
    pub preserve_xse_inis: bool,
    pub esp_only: bool,
    pub xbox: bool,
    pub ps: bool,
    pub expanded_archives: bool,
    pub update_fo4_archive_ini: bool,
    pub lz4_archives: bool,
    /// Asciim0v's Faster Archives layout; exclusive with `lz4_archives`.
    pub faster_archives: bool,
    /// zlib, chosen by hand. With none of the three set, a mod that links Fusion Framework packs Faster Archives.
    pub standard_archives: bool,
    pub deploy_patches: bool,
    pub skip_validation: bool,
    pub pc_max_res_idx: usize,
    pub pc_effects_max_res_idx: Option<usize>,
    pub xbox_max_res_idx: usize,
    pub xbox_effects_max_res_idx: Option<usize>,
    pub ps_max_res_idx: usize,
    pub ps_effects_max_res_idx: Option<usize>,
    pub release_localize: bool,
    pub release_create_fuz: bool,
    pub release_create_xwm: bool,
    pub release_previs: bool,
    pub release_anim_data: bool,
    pub release_xbox: bool,
    pub release_ps: bool,
    pub release_expanded_archives: bool,
    /// Off (the default) ships the release notes and changelog .md files in the zip.
    pub release_omit_markdown: bool,
    /// One zip per patch plugin (`patches/<name>/yaml`) instead of one for the mod.
    pub release_per_patch: bool,
    pub release_pc_max_res_idx: usize,
    pub release_pc_effects_max_res_idx: Option<usize>,
    pub release_xbox_max_res_idx: usize,
    pub release_xbox_effects_max_res_idx: Option<usize>,
    pub release_ps_max_res_idx: usize,
    pub release_ps_effects_max_res_idx: Option<usize>,
    pub verified_creation: bool,
    pub build_env: String,
}

fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

impl ModSettings {
    /// `PackOptions::faster_archives`: None leaves it to the packer.
    pub fn faster_archives_choice(&self) -> Option<bool> {
        if self.lz4_archives || self.standard_archives {
            Some(false)
        } else {
            self.faster_archives.then_some(true)
        }
    }

    /// Overlays the stored keys on the defaults: bools by truthiness, lists only when a list; a wrong-typed
    /// value keeps the default.
    pub fn from_stored(stored: &Map<String, Value>) -> Self {
        let Value::Object(mut merged) = serde_json::to_value(Self::default()).unwrap_or_default() else {
            return Self::default();
        };
        for (key, default) in merged.iter_mut() {
            let Some(value) = stored.get(key) else { continue };
            *default = match default {
                Value::Bool(_) => Value::Bool(py_truthy(value)),
                Value::Array(_) => Value::Array(value.as_array().cloned().unwrap_or_default()),
                _ => value.clone(),
            };
        }
        let merged = Value::Object(merged);
        let mut parsed: Self = serde_json::from_value(merged.clone()).unwrap_or_else(|_| Self::lenient(merged));
        parsed.reset_out_of_range_resolutions();
        parsed
    }

    /// An index past `PC_RES_OPTIONS` falls back to "No Limit" (effects: follow the max) instead of panicking later.
    fn reset_out_of_range_resolutions(&mut self) {
        let valid = |idx: usize| idx < PC_RES_OPTIONS.len();
        for max in [
            &mut self.pc_max_res_idx,
            &mut self.xbox_max_res_idx,
            &mut self.ps_max_res_idx,
            &mut self.release_pc_max_res_idx,
            &mut self.release_xbox_max_res_idx,
            &mut self.release_ps_max_res_idx,
        ] {
            if !valid(*max) {
                *max = 0;
            }
        }
        for effects in [
            &mut self.pc_effects_max_res_idx,
            &mut self.xbox_effects_max_res_idx,
            &mut self.ps_effects_max_res_idx,
            &mut self.release_pc_effects_max_res_idx,
            &mut self.release_xbox_effects_max_res_idx,
            &mut self.release_ps_effects_max_res_idx,
        ] {
            if effects.is_some_and(|idx| !valid(idx)) {
                *effects = None;
            }
        }
    }

    /// Field by field, so one bad value only resets itself.
    fn lenient(merged: Value) -> Self {
        let defaults = serde_json::to_value(Self::default()).unwrap_or_default();
        let mut out = defaults.clone();
        for (key, value) in merged.as_object().into_iter().flatten() {
            let mut trial = defaults.clone();
            trial[key] = value.clone();
            if serde_json::from_value::<Self>(trial).is_ok() {
                out[key] = value.clone();
            }
        }
        serde_json::from_value(out).unwrap_or_default()
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

/// `{}` when missing, unreadable or not a JSON object.
pub fn read_mod_settings(mod_dir: &Path) -> Map<String, Value> {
    let path = mod_dir.join(MOD_SETTINGS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else { return Map::new() };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        Ok(_) => Map::new(),
        Err(_) => {
            log::warn!("Ignoring unreadable builder settings: {}", path.display());
            Map::new()
        }
    }
}

/// Writes 2-space-indented JSON with sorted keys in text mode; a write failure is logged, not raised.
pub fn write_mod_settings(mod_dir: &Path, settings: &Value) {
    let path = mod_dir.join(MOD_SETTINGS_FILE);
    if std::fs::write(&path, crate::text_mode(&mk_core::py_json::dumps_indent2_sorted(settings))).is_err() {
        log::warn!("Could not save builder settings: {}", path.display());
    }
}

pub fn load(mod_dir: &Path) -> ModSettings {
    ModSettings::from_stored(&read_mod_settings(mod_dir))
}

pub fn save(mod_dir: &Path, settings: &ModSettings) {
    if mod_dir.is_dir() {
        write_mod_settings(mod_dir, &settings.to_json());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::golden;
    use serde_json::json;

    #[test]
    fn defaults_match_baseline_keys_and_values() {
        if crate::test_support::parity_missing() { return; }
        assert_eq!(ModSettings::default().to_json(), golden("mod_info")["settings_defaults"]);
    }

    #[test]
    fn read_write_round_trip_matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("mod_info");
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Value::Object(read_mod_settings(dir.path())), g["settings_missing"]);
        let sample = json!({"zeta": 1, "alpha": [1, 2], "nested": {"b": 2, "a": 1}, "s": "é"});
        write_mod_settings(dir.path(), &sample);
        let text = std::fs::read_to_string(dir.path().join(MOD_SETTINGS_FILE)).unwrap();
        assert_eq!(text, g["settings_written_text"].as_str().unwrap());
        assert_eq!(Value::Object(read_mod_settings(dir.path())), g["settings_read_back"]);
        std::fs::write(dir.path().join(MOD_SETTINGS_FILE), "{broken").unwrap();
        assert_eq!(Value::Object(read_mod_settings(dir.path())), g["settings_unreadable"]);
        std::fs::write(dir.path().join(MOD_SETTINGS_FILE), "[1, 2]").unwrap();
        assert_eq!(Value::Object(read_mod_settings(dir.path())), g["settings_non_dict"]);
    }

    #[test]
    fn load_coerces_like_the_baseline() {
        let stored = json!({
            "skip_build": 1, "xbox": "", "additional_deploy_dirs": "notalist", "pc_max_res_idx": 3,
            "pc_effects_max_res_idx": "bad", "verified_creation": true, "unknown": 5
        });
        let s = ModSettings::from_stored(stored.as_object().unwrap());
        assert!(s.skip_build && !s.xbox && s.verified_creation);
        assert!(s.additional_deploy_dirs.is_empty());
        assert_eq!((s.pc_max_res_idx, s.pc_effects_max_res_idx), (3, None));
    }

    #[test]
    fn out_of_range_resolution_indexes_reset() {
        let stored = json!({"pc_max_res_idx": 9, "release_xbox_max_res_idx": 5, "release_ps_effects_max_res_idx": 7, "xbox_effects_max_res_idx": 4});
        let s = ModSettings::from_stored(stored.as_object().unwrap());
        assert_eq!((s.pc_max_res_idx, s.release_xbox_max_res_idx, s.release_ps_effects_max_res_idx), (0, 0, None));
        assert_eq!(s.xbox_effects_max_res_idx, Some(4));
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let s = ModSettings { deploy_to_mo2: true, additional_deploy_dirs: vec!["D:/x".into()], xbox_effects_max_res_idx: Some(2), build_env: "FUSIONFRAMEWORK_DIR=D:/fw".into(), ..Default::default() };
        save(dir.path(), &s);
        assert_eq!(load(dir.path()), s);
    }
}
