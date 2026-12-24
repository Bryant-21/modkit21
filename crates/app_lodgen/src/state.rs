use lodgen_native::progress::LodGenStats;
use lodgen_native::settings::default_settings_json;
use serde_json::{Map, Value, json};

pub fn default_settings() -> Map<String, Value> {
    serde_json::from_str(&default_settings_json()).expect("default LOD settings are a JSON object")
}

#[derive(Debug)]
pub struct LodgenState {
    pub game: String,
    pub worldspace: String,
    pub worldspaces: Vec<String>,
    pub output_dir: String,
    pub settings: Map<String, Value>,
    pub running: bool,
    pub progress_frac: f32,
    pub progress_msg: String,
    pub log_lines: Vec<String>,
    pub error_message: String,
    pub last_result: Option<LodGenStats>,
}

impl Default for LodgenState {
    fn default() -> Self {
        Self {
            game: "fo4".into(),
            worldspace: String::new(),
            worldspaces: Vec::new(),
            output_dir: String::new(),
            settings: default_settings(),
            running: false,
            progress_frac: 0.0,
            progress_msg: String::new(),
            log_lines: Vec::new(),
            error_message: String::new(),
            last_result: None,
        }
    }
}

/// `str(preset.get(key, current) or fallback)`.
fn preset_text(preset: &Value, key: &str, current: &str, fallback: &str) -> String {
    match preset.get(key) {
        None => if current.is_empty() { fallback.into() } else { current.into() },
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(Value::String(_) | Value::Null | Value::Bool(false)) => fallback.into(),
        Some(other) => other.to_string(),
    }
}

impl LodgenState {
    pub fn reset_to_defaults(&mut self) {
        self.apply_preset(&json!({"settings": Value::Object(default_settings())}));
    }

    /// Top-level keys of the preset's `settings` replace the defaults' keys wholesale.
    pub fn apply_preset(&mut self, preset: &Value) {
        self.game = preset_text(preset, "game", &self.game, "fo4");
        self.worldspace = preset_text(preset, "worldspace", &self.worldspace, "");
        self.output_dir = preset_text(preset, "output_dir", &self.output_dir, "");
        if let Some(Value::Object(incoming)) = preset.get("settings") {
            let mut merged = default_settings();
            merged.extend(incoming.clone());
            self.settings = merged;
        }
    }

    pub fn collect_preset(&self) -> Value {
        json!({
            "game": self.game,
            "worldspace": self.worldspace,
            "output_dir": self.output_dir,
            "settings": self.settings,
        })
    }

    /// `settings_to_json`: what `generate_lod` deserialises into `LodSettings`.
    pub fn settings_json(&self) -> String {
        Value::Object(self.settings.clone()).to_string()
    }
}
