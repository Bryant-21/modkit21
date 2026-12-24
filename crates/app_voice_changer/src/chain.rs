//! Effect chains: nodes stay JSON objects so presets round-trip unchanged.

use serde_json::{Map, Value, json};

use crate::effects::{self, Params};

pub type Node = Map<String, Value>;

pub fn node_type(node: &Node) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or("")
}

/// The node's `enabled` flag, defaulting to true, with truthiness semantics.
pub fn enabled(node: &Node) -> bool {
    match node.get("enabled") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) => false,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub fn params(node: &Node) -> Params {
    node.get("params").and_then(Value::as_object).cloned().unwrap_or_default()
}

/// Something that can run a `VST3` node; the engine skips VST3 nodes without one.
pub trait Vst3Processor {
    fn process(&self, plugin_path: &str, params: &Params, audio: &mut Vec<f32>, sample_rate: u32) -> Result<(), String>;
}

fn round_half_even(x: f64) -> f64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 { 2.0 * (x / 2.0).round() } else { r }
}

/// ParametricEQ -> PeakFilters, HP/LP rolloff -> repeated 6 dB/oct stages.
pub fn expand_chain(chain: &[Node]) -> Vec<Node> {
    let mut out = Vec::new();
    for node in chain {
        let ty = node_type(node);
        if ty == "ParametricEQ" && enabled(node) {
            for band in node.get("bands").and_then(Value::as_array).into_iter().flatten() {
                let get = |k: &str, d: Value| band.get(k).cloned().unwrap_or(d);
                let peak = json!({
                    "type": "PeakFilter",
                    "enabled": true,
                    "params": {
                        "cutoff_frequency_hz": get("freq", json!(1000)),
                        "gain_db": get("gain", json!(0)),
                        "q": get("q", json!(1.0)),
                    },
                });
                out.push(peak.as_object().cloned().unwrap_or_default());
            }
        } else if ty == "HighpassFilter" || ty == "LowpassFilter" {
            let mut p = params(node);
            let rolloff = p.remove("rolloff_db_per_oct").and_then(|v| v.as_f64()).unwrap_or(6.0);
            let count = (round_half_even(rolloff / 6.0) as i64).max(1);
            for _ in 0..count {
                let mut stage = Node::new();
                stage.insert("type".into(), json!(ty));
                stage.insert("enabled".into(), json!(enabled(node)));
                stage.insert("params".into(), Value::Object(p.clone()));
                out.push(stage);
            }
        } else {
            out.push(node.clone());
        }
    }
    out
}

/// Runs the enabled nodes in order; `normalize` applies -1 dB peak normalisation.
pub fn process_chain(audio: &[f32], sample_rate: u32, chain: &[Node], normalize: bool, vst3: Option<&dyn Vst3Processor>) -> Vec<f32> {
    process_chain_reporting(audio, sample_rate, chain, normalize, vst3, &mut Vec::new())
}

/// Like [`process_chain`], and pushes a user-facing line to `warnings` for each skipped effect.
pub fn process_chain_reporting(
    audio: &[f32],
    sample_rate: u32,
    chain: &[Node],
    normalize: bool,
    vst3: Option<&dyn Vst3Processor>,
    warnings: &mut Vec<String>,
) -> Vec<f32> {
    let mut result = audio.to_vec();
    if chain.is_empty() {
        return result;
    }
    for node in expand_chain(chain) {
        if !enabled(&node) {
            continue;
        }
        let ty = node_type(&node);
        if ty == "VST3" {
            let path = node.get("plugin_path").and_then(Value::as_str).unwrap_or("");
            if path.is_empty() {
                continue;
            }
            match vst3 {
                Some(host) => {
                    if let Err(err) = host.process(path, &params(&node), &mut result, sample_rate) {
                        log::error!(target: "toolkit.voice_changer.engine", "Failed to process VST3 plugin: {path}: {err}");
                    }
                }
                None => log::warn!(target: "toolkit.voice_changer.engine", "VST3 plugin not available: {path}"),
            }
        } else if let Err(err) = effects::apply(ty, &params(&node), &mut result, sample_rate) {
            log::warn!(target: "toolkit.voice_changer.engine", "Skipping effect: {ty} ({err})");
            warnings.push(format!("{ty} skipped: {err}"));
        }
    }
    if normalize {
        let peak = result.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        if peak > 0.0 {
            let scale = 10f32.powf(-1.0 / 20.0) / peak;
            result.iter_mut().for_each(|s| *s *= scale);
        }
    }
    result
}
