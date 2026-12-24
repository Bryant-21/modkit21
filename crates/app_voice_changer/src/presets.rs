use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::chain::Node;

const BUILTIN: [(&str, &str); 16] = [
    ("assaultron", include_str!("../presets/assaultron.json")),
    ("automatron_robot", include_str!("../presets/automatron_robot.json")),
    ("computerized_ai", include_str!("../presets/computerized_ai.json")),
    ("dalek", include_str!("../presets/dalek.json")),
    ("eyebot", include_str!("../presets/eyebot.json")),
    ("metallic_robot", include_str!("../presets/metallic_robot.json")),
    ("mr_gutsy", include_str!("../presets/mr_gutsy.json")),
    ("mr_handy", include_str!("../presets/mr_handy.json")),
    ("old_timey_radio", include_str!("../presets/old_timey_radio.json")),
    ("protectron", include_str!("../presets/protectron.json")),
    ("robobrain", include_str!("../presets/robobrain.json")),
    ("sentry_bot", include_str!("../presets/sentry_bot.json")),
    ("super_mutant", include_str!("../presets/super_mutant.json")),
    ("synth_gen1", include_str!("../presets/synth_gen1.json")),
    ("vintage", include_str!("../presets/vintage.json")),
    ("walkie_talkie", include_str!("../presets/walkie_talkie.json")),
];

#[derive(Debug, Clone, PartialEq)]
pub struct PresetInfo {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
}

pub struct PresetManager {
    builtin: Vec<(String, String)>,
    user_dir: PathBuf,
}

fn parse(text: &str, origin: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(m)) => Some(m),
        _ => {
            log::warn!(target: "toolkit.voice_changer.presets", "Failed to read preset: {origin}");
            None
        }
    }
}

fn str_field(data: &Map<String, Value>, key: &str, default: &str) -> String {
    data.get(key).and_then(Value::as_str).unwrap_or(default).to_owned()
}

impl PresetManager {
    pub fn new(user_dir: impl Into<PathBuf>) -> Self {
        Self::with_builtin(BUILTIN.iter().map(|(s, t)| (s.to_string(), t.to_string())).collect(), user_dir)
    }

    /// `builtin` is `(slug, json text)`.
    pub fn with_builtin(builtin: Vec<(String, String)>, user_dir: impl Into<PathBuf>) -> Self {
        let user_dir = user_dir.into();
        let _ = fs::create_dir_all(&user_dir);
        Self { builtin, user_dir }
    }

    pub fn user_dir(&self) -> &Path {
        &self.user_dir
    }

    fn user_path(&self, slug: &str) -> PathBuf {
        self.user_dir.join(format!("{slug}.json"))
    }

    fn user_slugs(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.user_dir) else { return Vec::new() };
        let mut slugs: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".json").map(str::to_owned))
            .collect();
        slugs.sort();
        slugs
    }

    fn read_user(&self, slug: &str) -> Option<Map<String, Value>> {
        let path = self.user_path(slug);
        let text = fs::read_to_string(&path).ok()?;
        parse(&text, &path.to_string_lossy())
    }

    /// Built-ins first, then user presets (a user file with a built-in's slug overrides its name and
    /// description but stays `builtin`); sorted by name.
    pub fn list_presets(&self) -> Vec<PresetInfo> {
        let mut seen: Vec<PresetInfo> = Vec::new();
        for (slug, text) in &self.builtin {
            if let Some(data) = parse(text, slug) {
                seen.push(PresetInfo { slug: slug.clone(), name: str_field(&data, "name", slug), description: str_field(&data, "description", ""), builtin: true });
            }
        }
        for slug in self.user_slugs() {
            let Some(data) = self.read_user(&slug) else { continue };
            let (name, description) = (str_field(&data, "name", &slug), str_field(&data, "description", ""));
            match seen.iter_mut().find(|p| p.slug == slug) {
                Some(existing) => {
                    existing.name = name;
                    existing.description = description;
                }
                None => seen.push(PresetInfo { slug, name, description, builtin: false }),
            }
        }
        seen.sort_by(|a, b| a.name.cmp(&b.name));
        seen
    }

    pub fn load_preset(&self, slug: &str) -> Option<Map<String, Value>> {
        if self.user_path(slug).is_file() {
            return self.read_user(slug);
        }
        let (_, text) = self.builtin.iter().find(|(s, _)| s == slug)?;
        parse(text, slug)
    }

    pub fn save_preset(&self, slug: &str, name: &str, description: &str, chain: &[Node]) -> Result<(), String> {
        let data = json!({"name": name, "description": description, "chain": chain});
        let path = self.user_path(slug);
        fs::write(&path, serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", path.display()))?;
        log::info!(target: "toolkit.voice_changer.presets", "Saved preset: {slug} -> {}", path.display());
        Ok(())
    }

    pub fn reset_preset(&self, slug: &str) {
        let _ = fs::remove_file(self.user_path(slug));
    }

    /// Built-ins cannot be deleted; only the user file goes.
    pub fn delete_preset(&self, slug: &str) {
        let _ = fs::remove_file(self.user_path(slug));
    }

    pub fn is_builtin(&self, slug: &str) -> bool {
        self.builtin.iter().any(|(s, _)| s == slug)
    }
}

/// The Save As popup's slug: lower case, spaces and dashes to `_`, then only alphanumerics and `_`.
pub fn slugify(name: &str) -> String {
    name.to_lowercase().replace([' ', '-'], "_").chars().filter(|c| c.is_alphanumeric() || *c == '_').collect()
}
