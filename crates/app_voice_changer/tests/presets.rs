use app_voice_changer::app::VoiceChangerApp;
use app_voice_changer::presets::PresetManager;
use serde_json::json;

fn manager(user: &std::path::Path) -> PresetManager {
    let text = json!({"name": "Test Preset", "description": "A test preset", "chain": [{"type": "Gain", "enabled": true, "params": {"gain_db": -6.0}}]});
    PresetManager::with_builtin(vec![("test_preset".into(), text.to_string())], user)
}

fn gain_chain(db: f64) -> Vec<app_voice_changer::chain::Node> {
    vec![json!({"type": "Gain", "enabled": true, "params": {"gain_db": db}}).as_object().unwrap().clone()]
}

#[test]
fn load_save_override_reset_delete() {
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path());
    let loaded = m.load_preset("test_preset").unwrap();
    assert_eq!(loaded["name"], "Test Preset");
    assert_eq!(loaded["chain"].as_array().unwrap().len(), 1);

    m.save_preset("my_custom", "My Custom", "custom desc", &gain_chain(0.0)).unwrap();
    assert!(dir.path().join("my_custom.json").exists());
    assert_eq!(m.load_preset("my_custom").unwrap()["name"], "My Custom");
    assert!(!m.is_builtin("my_custom"));
    assert!(m.is_builtin("test_preset"));

    m.save_preset("test_preset", "Test Preset Modified", "modified", &gain_chain(-12.0)).unwrap();
    assert_eq!(m.load_preset("test_preset").unwrap()["name"], "Test Preset Modified");
    let listed = m.list_presets();
    let over = listed.iter().find(|p| p.slug == "test_preset").unwrap();
    assert!(over.builtin && over.name == "Test Preset Modified");
    m.reset_preset("test_preset");
    assert_eq!(m.load_preset("test_preset").unwrap()["name"], "Test Preset");

    m.delete_preset("my_custom");
    assert!(m.load_preset("my_custom").is_none());
    m.delete_preset("test_preset");
    assert!(m.load_preset("test_preset").is_some());
}

#[test]
fn preset_stack_merges_and_reorders() {
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path());
    m.save_preset("b", "B", "", &[gain_chain(1.0), gain_chain(2.0)].concat()).unwrap();
    let mut app = VoiceChangerApp::new(m);
    assert_eq!(app.active_preset_name, "(none)");
    app.preview_preset("b");
    assert_eq!(app.preview_preset_name, "B");
    app.add_preset("test_preset");
    app.add_preset("b");
    assert!(app.preview_preset_slug.is_none(), "adding the previewed preset clears the preview");
    assert_eq!(app.active_chain.len(), 3);
    assert_eq!(app.active_chain_groups, vec![("Test Preset".into(), 0, 1), ("B".into(), 1, 2)]);
    assert_eq!(app.active_preset_slug.as_deref(), Some("b"));
    app.move_preset("b", -1);
    assert_eq!(app.active_preset_slugs, ["b", "test_preset"]);
    app.move_preset("b", -1);
    assert_eq!(app.active_preset_slugs, ["b", "test_preset"]);
    app.move_preset_to("b", 1);
    assert_eq!(app.active_preset_slugs, ["test_preset", "b"]);
    app.toggle_preset("test_preset");
    assert_eq!(app.active_chain_groups, vec![("B".into(), 0, 2)]);
    app.add_preset("missing");
    assert_eq!(app.log_lines.last().unwrap(), "Failed to load preset: missing");
    app.clear_all_presets();
    assert!(app.active_chain.is_empty() && app.active_preset_slug.is_none());
    assert_eq!(app.log_lines.last().unwrap(), "Cleared all presets");
}

#[test]
fn builtin_presets_run_clean() {
    use app_voice_changer::chain::process_chain_reporting;
    let dir = tempfile::tempdir().unwrap();
    let m = PresetManager::new(dir.path());
    let voice: Vec<f32> = (0..22050)
        .map(|i| {
            let t = i as f64 / 44100.0;
            (1..30).map(|h| (2.0 * std::f64::consts::PI * 120.0 * h as f64 * t).sin() / h as f64).sum::<f64>() as f32 * 0.2
        })
        .collect();
    for p in m.list_presets() {
        let data = m.load_preset(&p.slug).unwrap();
        let chain: Vec<_> = data["chain"].as_array().unwrap().iter().map(|n| n.as_object().unwrap().clone()).collect();
        let mut warnings = Vec::new();
        let out = process_chain_reporting(&voice, 44100, &chain, true, None, &mut warnings);
        assert!(warnings.is_empty(), "{}: {warnings:?}", p.slug);
        assert_eq!(out.len(), voice.len());
        let peak = out.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        assert!(out.iter().all(|s| s.is_finite()) && (0.85..0.9).contains(&peak), "{}: peak {peak}", p.slug);
    }
}
