use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use crate::app::VoiceChangerApp;
use crate::chain::Node;

pub const SUPPORTED: [&str; 3] = ["wav", "xwm", "fuz"];

#[derive(Debug, Clone, PartialEq)]
pub struct BulkFile {
    pub name: String,
    pub path: PathBuf,
    /// Upper-case extension (`WAV`, `XWM`, `FUZ`).
    pub ext: String,
    pub checked: bool,
    /// Seconds; WAV only, 0 for the rest.
    pub duration: f64,
}

/// Supported files in `dir`, sorted by name, all checked.
pub fn scan_folder(dir: &Path) -> Vec<BulkFile> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let path = dir.join(&name);
            let ext = path.extension()?.to_string_lossy().to_lowercase();
            if !SUPPORTED.contains(&ext.as_str()) || !path.is_file() {
                return None;
            }
            let duration = if ext == "wav" { crate::wav_io::duration(&path).unwrap_or(0.0) } else { 0.0 };
            Some(BulkFile { name, path, ext: ext.to_uppercase(), checked: true, duration })
        })
        .collect()
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Progress {
    pub processing: bool,
    pub done: usize,
    pub total: usize,
    pub file: String,
}

pub fn process_file(file: &Path, out_dir: &Path, chain: &[Node], warnings: &mut Vec<String>) -> Result<PathBuf, String> {
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let wav_in = audio_native::extract::decode_to_wav(file, tmp.path(), true, None)?;
    let (data, sr) = crate::wav_io::read_first_channel(&wav_in)?;
    let result = VoiceChangerApp::process_audio(chain, &data, sr, warnings);
    let stem = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let out_wav = out_dir.join(format!("{stem}.wav"));
    crate::wav_io::write_pcm16(&out_wav, &result, sr)?;
    if ext == "wav" {
        return Ok(out_wav);
    }
    let out_xwm = out_dir.join(format!("{stem}.xwm"));
    // xWMAEncode runs without -b here, unlike the release pipeline.
    let ok = audio_native::release::create_xwm_with_bitrate(&out_wav.to_string_lossy(), &out_xwm.to_string_lossy(), None);
    let _ = std::fs::remove_file(&out_wav);
    if !ok {
        return Err(format!("XWM encode failed for {stem}"));
    }
    if ext == "xwm" {
        return Ok(out_xwm);
    }
    // The original LIP goes back into the FUZ; a source without one still encodes (audio-only FUZ).
    let lip = tmp.path().join(format!("{stem}.lip"));
    let out_fuz = out_dir.join(format!("{stem}.fuz"));
    let lip = lip.is_file().then(|| lip.to_string_lossy().into_owned());
    let ok = audio_native::release::create_fuz(&out_fuz.to_string_lossy(), &out_xwm.to_string_lossy(), lip.as_deref());
    let _ = std::fs::remove_file(&out_xwm);
    if !ok {
        return Err(format!("FUZ encode failed for {stem}"));
    }
    Ok(out_fuz)
}

pub fn run_batch(files: Vec<PathBuf>, out_dir: PathBuf, chain: Vec<Node>, progress: Arc<Mutex<Progress>>, log: Sender<String>) {
    let set = |f: &dyn Fn(&mut Progress)| f(&mut progress.lock().unwrap_or_else(|e| e.into_inner()));
    set(&|p| {
        p.total = files.len();
        p.done = 0;
    });
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        let _ = log.send(format!("FAILED: {} — {e}", out_dir.display()));
    }
    for file in &files {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        set(&|p| p.file = name.clone());
        let mut warnings = Vec::new();
        let outcome = process_file(file, &out_dir, &chain, &mut warnings);
        warnings.into_iter().for_each(|w| {
            let _ = log.send(format!("Warning: {name} — {w}"));
        });
        match outcome {
            Ok(_) => {
                let _ = log.send(format!("Processed: {name}"));
            }
            Err(e) => {
                log::error!(target: "toolkit.voice_changer.bulk", "Failed to process {name}: {e}");
                let _ = log.send(format!("FAILED: {name} — {e}"));
            }
        }
        set(&|p| p.done += 1);
    }
    let (done, total) = {
        let p = progress.lock().unwrap_or_else(|e| e.into_inner());
        (p.done, p.total)
    };
    set(&|p| p.processing = false);
    let _ = log.send(format!("Batch complete: {done}/{total} files"));
}
