//! Bulk scan and a WAV batch end to end (XWM/FUZ need the bundled encoders and are not run here).

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use app_voice_changer::bulk::{Progress, process_file, run_batch, scan_folder};
use app_voice_changer::wav_io::{read_first_channel, write_pcm16};

#[test]
fn scan_lists_supported_files_sorted() {
    let dir = tempfile::tempdir().unwrap();
    write_pcm16(&dir.path().join("b.wav"), &[0.0; 4410], 44100).unwrap();
    std::fs::write(dir.path().join("a.XWM"), b"x").unwrap();
    std::fs::write(dir.path().join("c.fuz"), b"x").unwrap();
    std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
    let files = scan_folder(dir.path());
    let names: Vec<_> = files.iter().map(|f| (f.name.as_str(), f.ext.as_str())).collect();
    assert_eq!(names, [("a.XWM", "XWM"), ("b.wav", "WAV"), ("c.fuz", "FUZ")]);
    assert!((files[1].duration - 0.1).abs() < 1e-9);
    assert_eq!(files[0].duration, 0.0);
    assert!(files.iter().all(|f| f.checked));
}

#[test]
fn wav_batch_processes_and_reports() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("line.wav");
    write_pcm16(&input, &vec![0.1; 4410], 44100).unwrap();
    let out = dir.path().join("processed");
    let chain = vec![serde_json::json!({"type": "Gain", "enabled": true, "params": {"gain_db": -6.0}}).as_object().unwrap().clone()];
    let progress = Arc::new(Mutex::new(Progress { processing: true, ..Default::default() }));
    let (tx, rx) = channel();
    run_batch(vec![input, dir.path().join("missing.wav")], out.clone(), chain, progress.clone(), tx);
    let log: Vec<String> = rx.try_iter().collect();
    assert_eq!(log[0], "Processed: line.wav");
    assert!(log[1].starts_with("FAILED: missing.wav"));
    assert_eq!(log[2], "Batch complete: 2/2 files");
    assert_eq!(*progress.lock().unwrap(), Progress { processing: false, done: 2, total: 2, file: "missing.wav".into() });
    let (data, sr) = read_first_channel(&out.join("line.wav")).unwrap();
    assert_eq!((data.len(), sr), (4410, 44100));
    assert!((data[0] - 0.891).abs() < 1e-3, "normalized output");
}

#[test]
fn fuz_without_lip_is_reencoded() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("line.wav");
    write_pcm16(&wav, &vec![0.1; 22050], 22050).unwrap();
    let xwm = dir.path().join("line.xwm");
    assert!(audio_native::release::create_xwm(wav.to_str().unwrap(), xwm.to_str().unwrap()));
    let fuz = dir.path().join("line.fuz");
    assert!(audio_native::release::create_fuz(fuz.to_str().unwrap(), xwm.to_str().unwrap(), None));
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let result = process_file(&fuz, &out, &[], &mut Vec::new()).unwrap();
    assert_eq!(result, out.join("line.fuz"));
    assert_eq!(audio_native::lip::fuz_lip(&std::fs::read(&result).unwrap()), Some(&[][..]));
}
