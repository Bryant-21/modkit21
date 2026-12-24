//! The host against `voice_vst3_fixture` in a temporary `.vst3` bundle; no system plugins are touched.

use std::path::{Path, PathBuf};

use app_voice_changer::chain::{Node, Vst3Processor, process_chain};
use app_voice_changer::vst3_host::{Vst3Host, scan_vst3_directory};
use serde_json::json;

fn fixture_dll() -> PathBuf {
    let deps = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let dll = deps.join("voice_vst3_fixture.dll");
    assert!(dll.is_file(), "fixture plugin not built: {}", dll.display());
    dll
}

fn bundle(root: &Path) -> PathBuf {
    let bin = root.join("Fixture.vst3/Contents/x86_64-win");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(fixture_dll(), bin.join("Fixture.vst3")).unwrap();
    root.join("Fixture.vst3")
}

#[test]
fn scan_lists_fixture_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let path = bundle(dir.path());
    let plugins = scan_vst3_directory(dir.path());
    assert_eq!(plugins.len(), 1);
    let p = &plugins[0];
    assert_eq!(p.name, "Fixture");
    assert_eq!(p.path, path.to_string_lossy());
    let gain = p.param("gain").unwrap();
    assert_eq!((gain.min, gain.max, gain.default.clone()), (0.0, 2.0, json!(1.0)));
    let mode = p.param("mode").unwrap();
    assert_eq!(mode.valid_values.as_deref(), Some(&["Normal".to_owned(), "Invert".into(), "Mute".into()][..]));
    assert_eq!(mode.default, json!("Normal"));
    assert_eq!(p.default_params(), json!({"gain": 1.0, "mode": "Normal"}).as_object().unwrap().clone());
}

#[test]
fn processing_applies_params_and_compensates_latency() {
    let dir = tempfile::tempdir().unwrap();
    let path = bundle(dir.path());
    let input: Vec<f32> = (0..1500).map(|i| (i as f32 * 0.01).sin() * 0.25).collect();
    let mut audio = input.clone();
    let params = json!({"gain": 2.0, "mode": "Invert", "unknown": 3}).as_object().unwrap().clone();
    Vst3Host.process(&path.to_string_lossy(), &params, &mut audio, 44100).unwrap();
    assert_eq!(audio.len(), input.len());
    for (a, b) in audio.iter().zip(&input) {
        assert!((a + 2.0 * b).abs() < 1e-6);
    }

    let node: Node = json!({"type": "VST3", "enabled": true, "plugin_path": path.to_string_lossy(), "backend": "vst3", "params": {"mode": "Mute"}})
        .as_object()
        .unwrap()
        .clone();
    let muted = process_chain(&input, 44100, &[node], false, Some(&Vst3Host));
    assert!(muted.iter().all(|s| *s == 0.0));
}

#[test]
fn missing_plugin_is_an_error_and_chain_keeps_audio() {
    let mut audio = vec![0.5f32; 16];
    assert!(Vst3Host.process("Z:/missing.vst3", &Default::default(), &mut audio, 44100).is_err());
    let node: Node = json!({"type": "VST3", "plugin_path": "Z:/missing.vst3", "params": {}}).as_object().unwrap().clone();
    assert_eq!(process_chain(&audio, 44100, &[node], false, Some(&Vst3Host)), audio);
}

#[test]
fn editor_helper_reports_missing_view() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let path = bundle(dir.path());
    let mut child = Command::new(env!("CARGO_BIN_EXE_voice_vst3_editor")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", json!({"plugin_path": path, "params": {"gain": 1.0}})).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), r#"{"error":"Plugin has no editor"}"#);
}
