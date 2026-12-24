use std::time::Duration;

use app_voice_changer::app::VoiceChangerApp;
use app_voice_changer::audio_io::FakeBackend;
use app_voice_changer::presets::PresetManager;
use app_voice_changer::recorder::{Recorder, Which};
use app_voice_changer::recordings;

fn setup() -> (tempfile::TempDir, VoiceChangerApp, FakeBackend, Recorder) {
    let dir = tempfile::tempdir().unwrap();
    let app = VoiceChangerApp::new(PresetManager::new(dir.path().join("presets")));
    let backend = FakeBackend { recorded: (0..48_000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect(), capture_rate: 48_000, ..Default::default() };
    let mut rec = Recorder::new(dir.path().join("output"));
    rec.refresh_devices(&backend);
    (dir, app, backend, rec)
}

#[test]
fn record_trims_end_and_auto_saves() {
    let (dir, mut app, backend, mut rec) = setup();
    assert_eq!(rec.input_devices, ["Fake Mic", "Fake Line In"]);
    rec.end_trim_ms = 250.0;
    rec.start_recording(&mut app, &backend);
    assert!(rec.is_recording());
    assert_eq!(app.sample_rate, 48_000);
    rec.stop_recording(&mut app);
    assert!(!rec.is_recording());
    assert_eq!(rec.orig.data.as_ref().unwrap().len(), 48_000 - 12_000);
    assert!((rec.orig.duration - 0.75).abs() < 1e-9);
    assert!(rec.orig.wave.len() <= 2001);
    assert!(rec.recordings_changed);
    let saved = recordings::list(&dir.path().join("output"));
    assert_eq!(saved.len(), 1);
    assert!(saved[0].name.starts_with("rec_"));
    assert_eq!(app.log_lines[..2], ["Recording started...".to_owned(), "Recorded 0.8s of audio".to_owned()]);
}

#[test]
fn apply_runs_in_background_then_plays_processed() {
    let (_dir, mut app, backend, mut rec) = setup();
    rec.start_recording(&mut app, &backend);
    rec.stop_recording(&mut app);
    app.active_chain = vec![serde_json::json!({"type": "Gain", "params": {"gain_db": -6.0}}).as_object().unwrap().clone()];
    rec.volume = 0.5;
    rec.start_apply(&mut app);
    assert!(rec.is_processing());
    let mut done = false;
    for _ in 0..500 {
        if rec.poll_worker(&mut app, &backend) {
            done = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(done);
    let proc = rec.proc.data.as_ref().unwrap();
    let peak = proc.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.891_25).abs() < 1e-3, "normalized to -1 dB");
    assert!(rec.proc.playing && !rec.orig.playing);
    assert_eq!(backend.played.lock().unwrap().last(), Some(&(0, proc.len(), 48_000, 0.5)));
    assert!(app.log_lines.iter().any(|l| l == "Effect applied successfully"));
}

#[test]
fn load_play_seek_stop() {
    let (dir, mut app, backend, mut rec) = setup();
    let wav = dir.path().join("in.wav");
    app_voice_changer::wav_io::write_pcm16(&wav, &vec![0.25; 22_050], 22_050).unwrap();
    rec.load_audio(&mut app, &wav);
    assert_eq!(app.sample_rate, 22_050);
    assert_eq!(app.log_lines.last().unwrap(), "Loaded: in.wav (22050Hz, 1.0s)");
    rec.play(Which::Orig, Some(0.5), &backend, app.sample_rate);
    assert!(rec.orig.playing);
    assert_eq!(backend.played.lock().unwrap().last().unwrap().1, 11_025);
    rec.seek(Which::Orig, 0.75, &backend, app.sample_rate);
    assert_eq!(backend.played.lock().unwrap().last().unwrap().1, 5513);
    rec.pause(Which::Orig);
    assert!(!rec.orig.playing && rec.orig.pos == 0.75);
    rec.stop(Which::Orig);
    assert_eq!(rec.orig.pos, 0.0);
    rec.load_audio(&mut app, &dir.path().join("missing.wav"));
    assert!(app.log_lines.last().unwrap().starts_with("Failed to load audio:"));
}
