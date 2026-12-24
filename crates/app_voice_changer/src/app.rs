use serde_json::Value;

use crate::chain::{Node, process_chain_reporting};
use crate::presets::PresetManager;
use crate::vst3_host::{PluginInfo, Vst3Host};

pub struct VoiceChangerApp {
    pub preset_manager: PresetManager,
    pub vst3_plugins: Vec<PluginInfo>,
    pub active_chain: Vec<Node>,
    /// `(preset name, first index, count)` into `active_chain`.
    pub active_chain_groups: Vec<(String, usize, usize)>,
    pub active_preset_slugs: Vec<String>,
    pub active_preset_names: Vec<String>,
    pub active_preset_slug: Option<String>,
    pub active_preset_name: String,
    pub preview_preset_slug: Option<String>,
    pub preview_preset_name: String,
    pub preview_chain: Vec<Node>,
    pub sample_rate: u32,
    pub log_lines: Vec<String>,
    pub focus_filter_builder: bool,
}

fn chain_of(data: &serde_json::Map<String, Value>) -> Vec<Node> {
    data.get("chain").and_then(Value::as_array).map(|a| a.iter().filter_map(|n| n.as_object().cloned()).collect()).unwrap_or_default()
}

fn name_of(data: &serde_json::Map<String, Value>, slug: &str) -> String {
    data.get("name").and_then(Value::as_str).unwrap_or(slug).to_owned()
}

impl VoiceChangerApp {
    pub fn new(preset_manager: PresetManager) -> Self {
        Self {
            preset_manager,
            vst3_plugins: Vec::new(),
            active_chain: Vec::new(),
            active_chain_groups: Vec::new(),
            active_preset_slugs: Vec::new(),
            active_preset_names: Vec::new(),
            active_preset_slug: None,
            active_preset_name: "(none)".into(),
            preview_preset_slug: None,
            preview_preset_name: String::new(),
            preview_chain: Vec::new(),
            sample_rate: 44100,
            log_lines: Vec::new(),
            focus_filter_builder: false,
        }
    }

    pub fn log(&mut self, message: impl Into<String>) {
        let message = message.into();
        log::info!(target: "toolkit.voice_changer", "{message}");
        self.log_lines.push(message);
    }

    pub fn preview_preset(&mut self, slug: &str) {
        if self.preview_preset_slug.as_deref() == Some(slug) {
            return;
        }
        if let Some(data) = self.preset_manager.load_preset(slug) {
            self.preview_preset_slug = Some(slug.to_owned());
            self.preview_preset_name = name_of(&data, slug);
            self.preview_chain = chain_of(&data);
        }
    }

    pub fn clear_preview(&mut self) {
        self.preview_preset_slug = None;
        self.preview_preset_name.clear();
        self.preview_chain.clear();
    }

    pub fn toggle_preset(&mut self, slug: &str) {
        if self.active_preset_slugs.iter().any(|s| s == slug) { self.remove_preset(slug) } else { self.add_preset(slug) }
    }

    pub fn add_preset(&mut self, slug: &str) {
        if self.active_preset_slugs.iter().any(|s| s == slug) {
            return;
        }
        match self.preset_manager.load_preset(slug) {
            Some(data) => {
                let name = name_of(&data, slug);
                self.active_preset_slugs.push(slug.to_owned());
                self.active_preset_names.push(name.clone());
                self.rebuild_chain();
                if self.preview_preset_slug.as_deref() == Some(slug) {
                    self.clear_preview();
                }
                self.log(format!("Enabled preset: {name}"));
            }
            None => self.log(format!("Failed to load preset: {slug}")),
        }
    }

    pub fn remove_preset(&mut self, slug: &str) {
        let Some(idx) = self.active_preset_slugs.iter().position(|s| s == slug) else { return };
        self.active_preset_slugs.remove(idx);
        let name = self.active_preset_names.remove(idx);
        self.rebuild_chain();
        self.log(format!("Removed preset: {name}"));
    }

    pub fn move_preset(&mut self, slug: &str, direction: i32) {
        let Some(idx) = self.active_preset_slugs.iter().position(|s| s == slug) else { return };
        let new_idx = idx as i64 + i64::from(direction);
        if new_idx < 0 || new_idx >= self.active_preset_slugs.len() as i64 {
            return;
        }
        self.active_preset_slugs.swap(idx, new_idx as usize);
        self.active_preset_names.swap(idx, new_idx as usize);
        self.rebuild_chain();
    }

    pub fn move_preset_to(&mut self, slug: &str, target: usize) {
        let Some(idx) = self.active_preset_slugs.iter().position(|s| s == slug) else { return };
        if idx == target {
            return;
        }
        let s = self.active_preset_slugs.remove(idx);
        let n = self.active_preset_names.remove(idx);
        let target = target.min(self.active_preset_slugs.len());
        self.active_preset_slugs.insert(target, s);
        self.active_preset_names.insert(target, n);
        self.rebuild_chain();
    }

    pub fn clear_all_presets(&mut self) {
        self.active_preset_slugs.clear();
        self.active_preset_names.clear();
        self.active_chain.clear();
        self.active_chain_groups.clear();
        self.active_preset_slug = None;
        self.active_preset_name = "(none)".into();
        self.log("Cleared all presets");
    }

    pub fn load_preset(&mut self, slug: &str) {
        self.active_preset_slugs.clear();
        self.active_preset_names.clear();
        self.add_preset(slug);
    }

    fn rebuild_chain(&mut self) {
        let mut merged = Vec::new();
        let mut groups = Vec::new();
        for (i, slug) in self.active_preset_slugs.iter().enumerate() {
            if let Some(data) = self.preset_manager.load_preset(slug) {
                let chain = chain_of(&data);
                let name = self.active_preset_names.get(i).cloned().unwrap_or_else(|| slug.clone());
                groups.push((name, merged.len(), chain.len()));
                merged.extend(chain);
            }
        }
        self.active_chain = merged;
        self.active_chain_groups = groups;
        self.active_preset_slug = self.active_preset_slugs.last().cloned();
        self.active_preset_name = self.active_preset_names.last().cloned().unwrap_or_else(|| "(none)".into());
    }

    pub fn process_audio(chain: &[Node], audio: &[f32], sample_rate: u32, warnings: &mut Vec<String>) -> Vec<f32> {
        process_chain_reporting(audio, sample_rate, chain, true, Some(&Vst3Host), warnings)
    }
}
