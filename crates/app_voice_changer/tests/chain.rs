use app_voice_changer::chain::{Node, process_chain, process_chain_reporting};
use app_voice_changer::effects;
use serde_json::{Map, json};

fn sine(freq: f32, duration: f32, sr: u32) -> Vec<f32> {
    let n = (sr as f32 * duration) as usize;
    (0..n).map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / sr as f32).sin()).collect()
}

fn node(v: serde_json::Value) -> Node {
    v.as_object().unwrap().clone()
}

fn peak(a: &[f32]) -> f32 {
    a.iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn disabled_effect_skipped() {
    let a = sine(440.0, 0.5, 44100);
    let r = process_chain(&a, 44100, &[node(json!({"type": "Gain", "enabled": false, "params": {"gain_db": -60.0}}))], false, None);
    assert_eq!(r, a);
}

#[test]
fn normalize_flag_raises_quiet_signal_to_minus_one_db() {
    let a: Vec<f32> = sine(440.0, 0.5, 44100).iter().map(|s| s * 0.1).collect();
    let r = process_chain(&a, 44100, &[node(json!({"type": "Gain", "enabled": true, "params": {"gain_db": 0.0}}))], true, None);
    assert!((peak(&r) - 0.891_25).abs() < 1e-4);
}

#[test]
fn unknown_type_is_an_error_and_skipped_in_chains() {
    let mut a = vec![0.5f32; 8];
    assert!(effects::apply("FakeEffect", &Map::new(), &mut a, 44100).unwrap_err().contains("Unknown effect type"));
    let r = process_chain(&a, 44100, &[node(json!({"type": "FakeEffect"}))], false, None);
    assert_eq!(r, a);
}

#[test]
fn every_menu_effect_is_known() {
    let mut a = vec![0.1f32; 4096];
    for ty in effects::NATIVE_EFFECTS.iter().chain(effects::CUSTOM_EFFECTS.iter()).chain(effects::ROBOT_EFFECTS.iter()) {
        effects::apply(ty, &Map::new(), &mut a, 44100).unwrap();
    }
}

#[test]
fn skipped_codec_effect_is_reported() {
    let a = sine(440.0, 0.2, 44100);
    let chain = [node(json!({"type": "MP3Compressor", "enabled": true, "params": {}})), node(json!({"type": "NoSuchEffect", "enabled": true, "params": {}}))];
    let mut warnings = Vec::new();
    process_chain_reporting(&a, 44100, &chain, false, None, &mut warnings);
    assert!(!warnings.iter().any(|w| w.starts_with("MP3Compressor")), "{warnings:?}");
    assert!(warnings.iter().any(|w| w.starts_with("NoSuchEffect skipped")), "{warnings:?}");
}
