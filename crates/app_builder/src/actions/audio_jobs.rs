//! Transcripts come from the YAML dialogue only (no transcription model), so WAVs without a transcript are skipped.

use std::path::{Path, PathBuf};

use audio_native::release::{build_transcript_map, find_sfx_wavs, find_voice_wavs, process_sfx_wav, process_voice_wav};

use crate::app::ModBuilderApp;
use crate::mod_info::plugin_ext;
use crate::settings;

#[derive(Debug, Default, PartialEq)]
pub struct AudioResults {
    pub fuz: Vec<String>,
    pub xwm: Vec<String>,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub fn process_audio(
    mod_dir: &Path,
    mod_name: &str,
    create_fuz: bool,
    create_xwm: bool,
    transcription_fallback: &str,
    emit: &mut (dyn FnMut(&str) + Send),
) -> AudioResults {
    let mut results = AudioResults::default();
    if create_fuz && transcription_fallback != "none" {
        emit("WARNING: transcription backend not available in this build");
    }
    let plugin_name = format!("{mod_name}.{}", plugin_ext(mod_dir));
    if create_fuz {
        let transcripts = build_transcript_map(&mod_dir.join("yaml"));
        let voice = find_voice_wavs(mod_dir, &plugin_name);
        emit(&format!("Found {} voice WAVs, {} transcripts", voice.len(), transcripts.len()));
        for wav in voice {
            let stem = wav.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
            let Some(transcript) = transcripts.get(&stem).filter(|t| !t.is_empty()) else {
                emit(&format!("WARNING: No transcript for {} — skipping LIP/FUZ", file_name(&wav)));
                results.skipped.push(file_name(&wav));
                continue;
            };
            let lip = match lipgen::lip_from_wav(&wav, transcript) {
                Ok(lip) => lip,
                Err(error) => {
                    emit(&format!("ERROR: LIP for {}: {error}", file_name(&wav)));
                    results.errors.push(file_name(&wav));
                    continue;
                }
            };
            match process_voice_wav(&wav.to_string_lossy(), &lip, true) {
                Some(fuz) => results.fuz.push(fuz),
                None => results.errors.push(file_name(&wav)),
            }
        }
    }
    if create_xwm {
        let sfx = find_sfx_wavs(mod_dir);
        emit(&format!("Found {} SFX WAVs", sfx.len()));
        results.xwm.extend(sfx.iter().filter_map(|wav| process_sfx_wav(&wav.to_string_lossy())));
    }
    results
}

impl ModBuilderApp {
    pub fn on_utils_audio(&mut self, create_fuz: bool, create_xwm: bool) {
        let Some(mod_dir): Option<PathBuf> = self.selected_mod_dir() else { return };
        let name = self.selected_mod().to_string();
        let fallback = settings::transcription_fallback(&self.ws);
        let description = format!("Processing audio for {name}...");
        self.run_fn(
            Box::new(move |emit| {
                let r = process_audio(&mod_dir, &name, create_fuz, create_xwm, &fallback, emit);
                emit(&format!(
                    "Audio done — FUZ: {}, XWM: {}, skipped: {}, errors: {}",
                    r.fuz.len(),
                    r.xwm.len(),
                    r.skipped.len(),
                    r.errors.len()
                ));
                Ok(())
            }),
            None,
            &description,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn voice_wavs_without_a_transcript_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let voice = tmp.path().join("data/Sound/Voice/B21_A.esp/NPC");
        fs::create_dir_all(&voice).unwrap();
        fs::write(voice.join("00001234_1.wav"), b"RIFF").unwrap();
        let mut lines = Vec::new();
        let r = process_audio(tmp.path(), "B21_A", true, false, "whisper", &mut |l| lines.push(l.to_string()));
        assert_eq!(r.skipped, ["00001234_1.wav"]);
        assert!(r.fuz.is_empty() && r.errors.is_empty());
        assert_eq!(lines, ["WARNING: transcription backend not available in this build", "Found 1 voice WAVs, 0 transcripts", "WARNING: No transcript for 00001234_1.wav — skipping LIP/FUZ"]);
    }

    #[test]
    fn voice_wav_gets_a_fuz_with_a_lipgen_lip() {
        let tmp = tempfile::tempdir().unwrap();
        let wav = tmp.path().join("00001234_1.wav");
        let pcm: Vec<i16> = (0..44_100).map(|i| if (6_000..36_000).contains(&i) { ((i as f32 * 0.04).sin() * 8000.0) as i16 } else { 0 }).collect();
        audio_native::wav::write_pcm16_mono(&wav, &pcm, 44_100).unwrap();
        let lip = lipgen::lip_from_wav(&wav, "Get out of here.").unwrap();
        let fuz = process_voice_wav(&wav.to_string_lossy(), &lip, true).expect("FUZ");
        let bytes = fs::read(fuz).unwrap();
        assert_eq!(audio_native::lip::fuz_lip(&bytes), Some(&lip[..]));
        assert!(audio_native::lip::Lip::parse(&lip).unwrap().is_fo4_layout());
    }
}
