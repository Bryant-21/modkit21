//! Effects and chains against recorded goldens in `<parity>/a1/voice`.

use std::path::PathBuf;

use app_voice_changer::chain::{Node, expand_chain, process_chain};
use serde_json::Value;

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn parity_dir() -> PathBuf {
    PathBuf::from(std::env::var("MK_PARITY_DIR").unwrap_or_default()).join("a1/voice")
}

fn read_f32(name: &str) -> Vec<f32> {
    std::fs::read(parity_dir().join(name)).expect(name).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

fn manifest() -> Value {
    serde_json::from_str(&std::fs::read_to_string(parity_dir().join("manifest.json")).expect("manifest")).unwrap()
}

fn max_abs(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(x, y)| f64::from((x - y).abs())).fold(0.0, f64::max)
}

fn rel_rms(got: &[f32], want: &[f32]) -> f64 {
    let err: f64 = got.iter().zip(want).map(|(x, y)| f64::from(x - y).powi(2)).sum();
    let base: f64 = want.iter().map(|y| f64::from(*y).powi(2)).sum();
    (err / base.max(1e-30)).sqrt()
}

fn rms_ratio(got: &[f32], want: &[f32]) -> f64 {
    let r = |v: &[f32]| (v.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
    r(got) / r(want)
}

enum Budget {
    MaxAbs(f64),
    RelRms(f64),
    Level(f64),
}

fn budget(ty: &str) -> Budget {
    match ty {
        "Gain" | "Clipping" | "Distortion" | "Bitcrush" | "CombFilter" | "Tremolo" | "HighpassFilter" | "LowpassFilter" | "PeakFilter"
        | "LowShelfFilter" | "HighShelfFilter" | "ParametricEQ" => Budget::MaxAbs(1e-4),
        "FormantShift" | "Subharmonic" => Budget::MaxAbs(1e-3),
        // Rubber Band vs a phase vocoder: measured 0.78 (-5 st), 0.82 (+4 st).
        "PitchShift" => Budget::Level(0.25),
        "MP3Compressor" | "GSMFullRateCompressor" => Budget::Level(0.2),
        _ => Budget::RelRms(0.10),
    }
}

#[test]
fn effects_match_baseline() {
    if parity_missing() { return; }
    let m = manifest();
    let sr = m["sample_rate"].as_u64().unwrap() as u32;
    let signal = read_f32("signal.f32");
    let mut report = Vec::new();
    let mut failures = Vec::new();
    for case in m["effects"].as_array().unwrap() {
        let node: Node = case["node"].as_object().unwrap().clone();
        let ty = node["type"].as_str().unwrap().to_owned();
        let want = read_f32(case["output"].as_str().unwrap());
        let got = process_chain(&signal, sr, std::slice::from_ref(&node), case["normalize"].as_bool().unwrap_or(false), None);
        assert_eq!(got.len(), want.len(), "{ty} length");
        let (ok, measured) = match budget(&ty) {
            Budget::MaxAbs(t) => (max_abs(&got, &want) <= t, format!("max_abs {:.2e}", max_abs(&got, &want))),
            Budget::RelRms(t) => (rel_rms(&got, &want) <= t, format!("rel_rms {:.4}", rel_rms(&got, &want))),
            Budget::Level(t) => ((rms_ratio(&got, &want) - 1.0).abs() <= t, format!("rms_ratio {:.4}", rms_ratio(&got, &want))),
        };
        let line = format!("{} {}: {measured}", case["output"].as_str().unwrap(), serde_json::to_string(&node["params"]).unwrap());
        if !ok {
            failures.push(line.clone());
        }
        report.push(line);
    }
    println!("{}", report.join("\n"));
    assert!(failures.is_empty(), "over budget:\n{}", failures.join("\n"));
}

/// Retuned against vanilla Fallout 4 robot lines, so they no longer match the baseline.
const RETUNED: [&str; 3] = ["mr_handy", "protectron", "sentry_bot"];

/// Built-in presets end to end (WhiteNoiseMix dropped on both sides).
#[test]
fn presets_match_baseline() {
    if parity_missing() { return; }
    let m = manifest();
    let sr = m["sample_rate"].as_u64().unwrap() as u32;
    let signal = read_f32("signal.f32");
    let mut failures = Vec::new();
    for case in m["presets"].as_array().unwrap() {
        let slug = case["slug"].as_str().unwrap();
        if RETUNED.contains(&slug) {
            continue;
        }
        let preset: Value = serde_json::from_str(&std::fs::read_to_string(format!("{}/presets/{slug}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
        let chain: Vec<Node> = preset["chain"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|n| n.as_object().cloned())
            .filter(|n| n["type"] != "WhiteNoiseMix")
            .collect();
        let want = read_f32(case["output"].as_str().unwrap());
        let got = process_chain(&signal, sr, &chain, true, None);
        let pitched = chain.iter().any(|n| n["type"] == "PitchShift");
        let (ok, measured) = if pitched {
            let r = rms_ratio(&got, &want);
            ((r - 1.0).abs() <= 0.2, format!("rms_ratio {r:.4}"))
        } else {
            let e = rel_rms(&got, &want);
            (e <= 0.15, format!("rel_rms {e:.4}"))
        };
        println!("preset {slug}: {measured}");
        if !ok {
            failures.push(format!("{slug}: {measured}"));
        }
    }
    assert!(failures.is_empty(), "over budget: {failures:?}");
}

/// Numbers compared as f64 so `1000` and `1000.0` agree (json keeps the int).
fn normalize(v: &Value) -> Value {
    match v {
        Value::Number(n) => serde_json::json!(n.as_f64().unwrap()),
        Value::Array(a) => Value::Array(a.iter().map(normalize).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), normalize(v))).collect()),
        other => other.clone(),
    }
}

#[test]
fn expand_chain_matches_baseline() {
    if parity_missing() { return; }
    for case in manifest()["expand"].as_array().unwrap() {
        let input: Vec<Node> = case["input"].as_array().unwrap().iter().map(|n| n.as_object().unwrap().clone()).collect();
        let got = Value::Array(expand_chain(&input).into_iter().map(Value::Object).collect());
        assert_eq!(normalize(&got), normalize(&case["output"]), "input {}", case["input"]);
    }
}
