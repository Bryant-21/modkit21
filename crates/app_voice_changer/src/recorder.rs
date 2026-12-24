use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use crate::app::VoiceChangerApp;
use crate::audio_io::{AudioBackend, Capture, Playback};
use crate::recordings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Orig,
    Proc,
}

#[derive(Default)]
pub struct Track {
    pub data: Option<Vec<f32>>,
    /// Every n-th sample (about 2000 points) for the waveform.
    pub wave: Vec<f32>,
    pub duration: f64,
    pub pos: f64,
    pub playing: bool,
    play_start: Option<Instant>,
    play_offset: f64,
}

impl Track {
    fn set(&mut self, data: Vec<f32>, sample_rate: u32) {
        let step = (data.len() / 2000).max(1);
        self.wave = data.iter().step_by(step).copied().collect();
        self.duration = data.len() as f64 / f64::from(sample_rate);
        self.pos = 0.0;
        self.data = Some(data);
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

pub struct Recorder {
    pub orig: Track,
    pub proc: Track,
    pub input_devices: Vec<String>,
    pub output_devices: Vec<String>,
    pub in_device: usize,
    pub out_device: usize,
    pub volume: f32,
    pub end_trim_ms: f32,
    capture: Option<(Box<dyn Capture>, Instant)>,
    playback: Option<Box<dyn Playback>>,
    worker: Option<Receiver<Result<(Vec<f32>, Vec<String>), String>>>,
    apply_and_play: bool,
    pub recordings_dir: PathBuf,
    /// Set when an auto-save landed; the recordings list refreshes and clears it.
    pub recordings_changed: bool,
}

impl Recorder {
    pub fn new(recordings_dir: PathBuf) -> Self {
        Self {
            orig: Track::default(),
            proc: Track::default(),
            input_devices: Vec::new(),
            output_devices: Vec::new(),
            in_device: 0,
            out_device: 0,
            volume: 1.0,
            end_trim_ms: 0.0,
            capture: None,
            playback: None,
            worker: None,
            apply_and_play: false,
            recordings_dir,
            recordings_changed: false,
        }
    }

    /// Lists the devices; kept out of `new` so constructing the workspace opens no audio host.
    pub fn refresh_devices(&mut self, backend: &dyn AudioBackend) {
        self.input_devices = backend.input_devices();
        self.output_devices = backend.output_devices();
    }

    pub fn track(&self, which: Which) -> &Track {
        if which == Which::Orig { &self.orig } else { &self.proc }
    }

    fn track_mut(&mut self, which: Which) -> &mut Track {
        if which == Which::Orig { &mut self.orig } else { &mut self.proc }
    }

    pub fn is_recording(&self) -> bool {
        self.capture.is_some()
    }

    pub fn recording_seconds(&self) -> f64 {
        self.capture.as_ref().map_or(0.0, |(_, t)| t.elapsed().as_secs_f64())
    }

    pub fn is_processing(&self) -> bool {
        self.worker.is_some()
    }

    pub fn start_recording(&mut self, app: &mut VoiceChangerApp, backend: &dyn AudioBackend) {
        match backend.start_capture(self.in_device) {
            Ok(capture) => {
                app.sample_rate = capture.sample_rate();
                self.capture = Some((capture, Instant::now()));
                app.log("Recording started...");
            }
            Err(e) => app.log(format!("Recording failed: {e}")),
        }
    }

    pub fn stop_recording(&mut self, app: &mut VoiceChangerApp) {
        let Some((capture, _)) = self.capture.take() else { return };
        let mut data = capture.stop();
        if data.is_empty() {
            return;
        }
        if self.end_trim_ms > 0.0 {
            let trim = (f64::from(self.end_trim_ms) / 1000.0 * f64::from(app.sample_rate)) as usize;
            if trim < data.len() {
                data.truncate(data.len() - trim);
            }
        }
        self.orig.set(data.clone(), app.sample_rate);
        self.proc.clear();
        app.log(format!("Recorded {:.1}s of audio", self.orig.duration));
        self.auto_save(app, &data, "rec");
    }

    pub fn load_audio(&mut self, app: &mut VoiceChangerApp, path: &Path) {
        match crate::wav_io::read_first_channel(path) {
            Ok((data, sr)) => {
                app.sample_rate = sr;
                self.orig.set(data, sr);
                self.proc.clear();
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                app.log(format!("Loaded: {name} ({sr}Hz, {:.1}s)", self.orig.duration));
            }
            Err(e) => app.log(format!("Failed to load audio: {e}")),
        }
    }

    fn auto_save(&mut self, app: &mut VoiceChangerApp, audio: &[f32], prefix: &str) {
        match recordings::auto_save(&self.recordings_dir, audio, app.sample_rate, prefix) {
            Ok(path) => {
                app.log(format!("Auto-saved: {}", path.file_name().unwrap_or_default().to_string_lossy()));
                self.recordings_changed = true;
            }
            Err(e) => log::error!(target: "toolkit.voice_changer.recordings", "Auto-save failed: {e}"),
        }
    }

    pub fn play(&mut self, which: Which, from_pos: Option<f64>, backend: &dyn AudioBackend, sample_rate: u32) {
        self.playback = None;
        let (volume, device) = (self.volume, self.out_device);
        let other = if which == Which::Orig { Which::Proc } else { Which::Orig };
        self.track_mut(other).playing = false;
        let track = self.track_mut(which);
        let Some(data) = &track.data else { return };
        if let Some(p) = from_pos {
            track.pos = p.clamp(0.0, 1.0);
        }
        let start = (track.pos * data.len() as f64) as usize;
        if start >= data.len() {
            return;
        }
        match backend.play(device, &data[start..], sample_rate, volume) {
            Ok(p) => {
                let track = self.track_mut(which);
                track.playing = true;
                track.play_offset = track.pos * track.duration;
                track.play_start = Some(Instant::now());
                self.playback = Some(p);
            }
            Err(e) => {
                log::error!(target: "toolkit.voice_changer.recorder", "Playback failed: {e}");
                self.orig.playing = false;
                self.proc.playing = false;
            }
        }
    }

    pub fn pause(&mut self, which: Which) {
        self.playback = None;
        self.track_mut(which).playing = false;
    }

    pub fn stop(&mut self, which: Which) {
        self.playback = None;
        let t = self.track_mut(which);
        t.playing = false;
        t.pos = 0.0;
    }

    /// Wall-clock position; at the end the track stops and rewinds.
    pub fn update_position(&mut self, which: Which) {
        let t = self.track_mut(which);
        let Some(start) = t.play_start.filter(|_| t.playing) else { return };
        let current = t.play_offset + start.elapsed().as_secs_f64();
        t.pos = if t.duration > 0.0 { (current / t.duration).min(1.0) } else { 0.0 };
        if t.pos >= 1.0 {
            t.playing = false;
            t.pos = 0.0;
        }
    }

    /// Seek from the waveform; a playing track restarts at the new position.
    pub fn seek(&mut self, which: Which, pos: f64, backend: &dyn AudioBackend, sample_rate: u32) {
        let playing = self.track(which).playing;
        self.track_mut(which).pos = pos.clamp(0.0, 1.0);
        if playing {
            self.play(which, Some(pos), backend, sample_rate);
        }
    }

    pub fn start_apply(&mut self, app: &mut VoiceChangerApp) {
        let Some(data) = self.orig.data.clone() else { return };
        let (chain, sr) = (app.active_chain.clone(), app.sample_rate);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| {
                let mut warnings = Vec::new();
                let audio = VoiceChangerApp::process_audio(&chain, &data, sr, &mut warnings);
                (audio, warnings)
            })
            .map_err(|p| {
                p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "panic".into())
            });
            let _ = tx.send(result);
        });
        self.worker = Some(rx);
        self.apply_and_play = true;
        app.log("Applying effect chain...");
    }

    /// Picks up a finished apply; returns true when one finished this call.
    pub fn poll_worker(&mut self, app: &mut VoiceChangerApp, backend: &dyn AudioBackend) -> bool {
        let Some(rx) = &self.worker else { return false };
        let Ok(result) = rx.try_recv() else { return false };
        self.worker = None;
        match result {
            Err(e) => app.log(format!("Processing failed: {e}")),
            Ok((data, warnings)) => {
                warnings.into_iter().for_each(|w| app.log(format!("Warning: {w}")));
                self.proc.set(data.clone(), app.sample_rate);
                app.log("Effect applied successfully");
                self.auto_save(app, &data, "proc");
                if std::mem::take(&mut self.apply_and_play) {
                    self.play(Which::Proc, Some(0.0), backend, app.sample_rate);
                }
            }
        }
        true
    }

    pub fn save_processed(&self, app: &mut VoiceChangerApp, path: &Path) {
        let Some(data) = &self.proc.data else { return };
        match crate::wav_io::write_pcm16(path, data, app.sample_rate) {
            Ok(()) => app.log(format!("Saved: {}", path.display())),
            Err(e) => app.log(format!("Save failed: {e}")),
        }
    }
}
