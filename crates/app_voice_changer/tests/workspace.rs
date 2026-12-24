use app_voice_changer::audio_io::FakeBackend;
use app_voice_changer::workspace::{LABELS, VoiceChangerWorkspace};
use dear_implot::PlotContext;
use serde_json::json;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::Context;

fn workspace(root: &std::path::Path) -> VoiceChangerWorkspace {
    let backend = FakeBackend { recorded: vec![0.25; 4410], capture_rate: 44100, ..Default::default() };
    let mut ws = VoiceChangerWorkspace::new(Box::new(backend), root);
    ws.set_vst3_dirs(vec![root.join("vst3")]);
    ws
}

#[test]
fn settings_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = workspace(dir.path());
    let input = dir.path().join("in");
    std::fs::create_dir_all(&input).unwrap();
    app_voice_changer::wav_io::write_pcm16(&input.join("x.wav"), &[0.0; 100], 44100).unwrap();
    let saved = json!({
        "active_preset": "", "active_presets": ["dalek", "vintage"], "input_device": 1, "output_device": 0, "volume": 0.5,
        "end_trim_ms": 120.0, "last_input_folder": input, "last_output_folder": "out", "filter_builder_expanded": {"grp_Dalek": true},
    });
    ws.apply_settings(saved.as_object().unwrap());
    assert_eq!(ws.app.active_preset_slugs, ["dalek", "vintage"]);
    assert_eq!(ws.bulk.files.len(), 1);
    let collected = ws.collect_settings();
    for key in ["active_presets", "input_device", "volume", "end_trim_ms", "last_input_folder", "last_output_folder", "filter_builder_expanded"] {
        assert_eq!(collected[key], saved[key], "{key}");
    }

    let mut legacy = workspace(dir.path());
    legacy.apply_settings(json!({"active_preset": "protectron"}).as_object().unwrap());
    assert_eq!(legacy.app.active_preset_slugs, ["protectron"]);
}

#[test]
fn every_window_draws_headless() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = workspace(dir.path());
    ws.app.add_preset("vintage");
    ws.app.preview_preset("dalek");
    ws.app.active_chain.push(json!({"type": "VST3", "plugin_path": "Z:/missing.vst3", "params": {}}).as_object().unwrap().clone());
    let mut expanded = serde_json::Map::new();
    for k in ["grp_Vintage", "card_5", "card_8"] {
        expanded.insert(k.into(), true.into());
    }
    ws.filters.restore(&expanded);
    ws.start_scan();

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<std::path::PathBuf>).unwrap();
    ctx.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    ctx.io_mut().set_display_size([1280.0, 900.0]);
    ctx.io_mut().set_delta_time(1.0 / 60.0);
    ws.attach_plot_context(PlotContext::try_create(&ctx).unwrap());
    let wav = dir.path().join("line.wav");
    app_voice_changer::wav_io::write_pcm16(&wav, &vec![0.3; 44100], 44100).unwrap();
    ws.recorder.load_audio(&mut ws.app, &wav);
    for _ in 0..3 {
        let ui = ctx.frame();
        ws.draw(ui).unwrap();
        for label in LABELS {
            ui.window(label).build(|| ws.draw_window(ui, label).unwrap());
        }
        let _ = ctx.render_legacy();
    }
    assert_eq!(ws.filters.expanded.get("grp_Vintage"), Some(&json!(true)));
    assert_eq!(ws.filters.expanded.get("card_5"), Some(&json!(true)));
    ws.cleanup();
}

#[test]
fn construction_defers_device_and_folder_reads_to_initialize() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("output");
    std::fs::create_dir_all(&output).unwrap();
    app_voice_changer::wav_io::write_pcm16(&output.join("recording_a.wav"), &[0.0; 100], 44100).unwrap();
    let mut ws = workspace(dir.path());
    assert!(ws.recorder.input_devices.is_empty() && ws.recordings.recordings.is_empty());
    let settings = mk_core::settings::ToolkitSettings::from_path(dir.path().join("t.json"), dir.path().join("e.json"));
    ws.initialize(&mut toolkit_shell::workspace::InitCx { settings: &settings, fonts: None, gpu: None }).unwrap();
    assert_eq!(ws.recorder.input_devices, ["Fake Mic", "Fake Line In"]);
    assert_eq!(ws.recordings.recordings.len(), 1);
}
