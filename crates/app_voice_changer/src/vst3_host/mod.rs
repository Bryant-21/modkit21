pub mod editor;
pub mod module;

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::chain::Vst3Processor;
use crate::effects::Params;
use module::{Instance, Module};

/// pedalboard clamped ±inf to this so the sliders stay usable.
const FLOAT_CLAMP: f64 = 1e18;

#[derive(Debug, Clone, PartialEq)]
pub struct ParamMeta {
    pub id: u32,
    pub min: f64,
    pub max: f64,
    /// A number, or the default entry of `valid_values`.
    pub default: Value,
    pub valid_values: Option<Vec<String>>,
    pub step_count: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginInfo {
    pub name: String,
    pub path: String,
    pub parameters: Vec<(String, ParamMeta)>,
    pub backend: String,
}

impl PluginInfo {
    pub fn param(&self, name: &str) -> Option<&ParamMeta> {
        self.parameters.iter().find(|(n, _)| n == name).map(|(_, m)| m)
    }

    pub fn default_params(&self) -> Map<String, Value> {
        self.parameters.iter().map(|(n, m)| (n.clone(), m.default.clone())).collect()
    }
}

fn finite(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.clamp(-FLOAT_CLAMP, FLOAT_CLAMP) }
}

/// Parameter key from a title: lower case, runs of other characters become `_`.
pub fn param_key(title: &str) -> String {
    let mut out = String::new();
    for c in title.trim().chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_owned();
    if out.is_empty() { "param".into() } else { out }
}

pub fn describe(instance: &Instance) -> Vec<(String, ParamMeta)> {
    let mut seen: Vec<(String, ParamMeta)> = Vec::new();
    for p in instance.parameters() {
        let mut key = param_key(&p.title);
        if seen.iter().any(|(k, _)| *k == key) {
            key = format!("{key}_{}", p.id);
        }
        let (min, max) = (finite(instance.to_plain(p.id, 0.0)), finite(instance.to_plain(p.id, 1.0)));
        let mut meta = ParamMeta { id: p.id, min, max, default: json!(finite(instance.to_plain(p.id, p.default_normalized))), valid_values: None, step_count: p.step_count };
        if (1..=64).contains(&p.step_count) {
            let labels: Vec<String> = (0..=p.step_count).map(|k| instance.value_string(p.id, f64::from(k) / f64::from(p.step_count))).collect();
            if labels.iter().any(|l| !l.is_empty() && l.trim().parse::<f64>().is_err()) {
                let k = (p.default_normalized * f64::from(p.step_count)).round() as usize;
                meta.default = json!(labels.get(k).cloned().unwrap_or_default());
                meta.valid_values = Some(labels);
            }
        }
        seen.push((key, meta));
    }
    seen
}

/// Load one plugin and read its parameter metadata; `None` (logged) if it cannot be hosted.
pub fn load_plugin_info(path: &Path) -> Option<PluginInfo> {
    let result = Module::load(path).and_then(|module| {
        let instance = module.instantiate()?;
        let parameters = describe(&instance);
        drop(instance);
        Ok(parameters)
    });
    match result {
        Ok(parameters) => Some(PluginInfo {
            name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            parameters,
            backend: "vst3".into(),
        }),
        Err(err) => {
            log::warn!(target: "toolkit.voice_changer.vst3", "Failed to load VST3 {}: {err}", path.display());
            None
        }
    }
}

/// `.vst3` files and bundles under `dir` (never descending into a bundle).
pub fn find_vst3(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let is_vst3 = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vst3"));
            if is_vst3 {
                found.push(p);
            } else if p.is_dir() {
                stack.push(p);
            }
        }
    }
    found
}

pub fn scan_vst3_directory(dir: &Path) -> Vec<PluginInfo> {
    let plugins: Vec<PluginInfo> = find_vst3(dir).iter().filter_map(|p| load_plugin_info(p)).collect();
    log::info!(target: "toolkit.voice_changer.vst3", "Scanned VST3 directory {}: found {} plugins", dir.display(), plugins.len());
    plugins
}

/// Chain value -> normalized: numbers through the controller, enum strings by their index.
fn normalized_value(instance: &Instance, meta: &ParamMeta, value: &Value) -> Option<f64> {
    match value {
        Value::String(s) => {
            let list = meta.valid_values.as_ref()?;
            let k = list.iter().position(|v| v == s)?;
            Some(k as f64 / f64::from(meta.step_count.max(1)))
        }
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => Some(instance.to_normalized(meta.id, n.as_f64()?).clamp(0.0, 1.0)),
        _ => None,
    }
}

pub fn chain_value(instance: &Instance, meta: &ParamMeta, normalized: f64) -> Value {
    match &meta.valid_values {
        Some(list) => {
            let k = (normalized * f64::from(meta.step_count.max(1))).round() as usize;
            json!(list.get(k).cloned().unwrap_or_default())
        }
        None => json!(finite(instance.to_plain(meta.id, normalized))),
    }
}

/// `(id, normalized)` for the params a node carries; unknown names are ignored.
pub fn resolve_params(instance: &Instance, described: &[(String, ParamMeta)], params: &Params) -> Vec<(u32, f64)> {
    params
        .iter()
        .filter_map(|(name, value)| {
            let meta = described.iter().find(|(n, _)| n == name).map(|(_, m)| m)?;
            Some((meta.id, normalized_value(instance, meta, value)?))
        })
        .collect()
}

/// Offline processing for chain nodes. shortcut: loads the plugin per call (no instance cache); cache
/// instances per path if applying the chain gets slow with heavy plugins.
pub struct Vst3Host;

impl Vst3Processor for Vst3Host {
    fn process(&self, plugin_path: &str, params: &Params, audio: &mut Vec<f32>, sample_rate: u32) -> Result<(), String> {
        let module = Module::load(Path::new(plugin_path))?;
        let instance = module.instantiate()?;
        let described = describe(&instance);
        let values = resolve_params(&instance, &described, params);
        let out = instance.process_mono(audio, f64::from(sample_rate), &values)?;
        drop(instance);
        *audio = out;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_snake_case() {
        assert_eq!(param_key("Gain (dB)"), "gain_db");
        assert_eq!(param_key("  Mix % "), "mix");
        assert_eq!(param_key("--"), "param");
    }

    #[test]
    fn find_does_not_descend_into_bundles() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("A.vst3/Contents/x86_64-win")).unwrap();
        std::fs::write(dir.path().join("A.vst3/Contents/x86_64-win/A.vst3"), b"").unwrap();
        std::fs::create_dir_all(dir.path().join("vendor")).unwrap();
        std::fs::write(dir.path().join("vendor/B.VST3"), b"").unwrap();
        std::fs::write(dir.path().join("readme.txt"), b"").unwrap();
        let found = find_vst3(dir.path());
        assert_eq!(found, vec![dir.path().join("A.vst3"), dir.path().join("vendor/B.VST3")]);
        assert_eq!(module::module_binary(&found[0]), dir.path().join("A.vst3/Contents/x86_64-win/A.vst3"));
    }
}
