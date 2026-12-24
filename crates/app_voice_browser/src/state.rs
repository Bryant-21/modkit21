//! Voice Browser state and background jobs; no imgui here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use audio_native::voice_reference::{self, VoiceLine, VoiceReferenceIndex, VoiceReferenceRequest};
use mk_index::voice_index::EspVoiceIndex;
use mk_core::game_profiles::{PROFILES, get_profile};
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use ui_kit::audio_player::InlineAudioPlayer;

use crate::logic::{filter_lines, group_lines, plugin_filter_options, safe_path_component};

const LOADING: &str = "Loading cached voice reference...";
const RETRY: Duration = Duration::from_secs(5);
const PREVIEW_RATE: u32 = 44_100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportMode {
    Fuz,
    Wav,
    WavLip,
}

type Key = (String, String);

enum Msg {
    Progress(usize, usize, String),
    Index(Key, Box<VoiceReferenceIndex>),
    NoIndex(Key),
    Preview(Key, PathBuf),
    ExportGroup(String, usize, PathBuf),
    Error(String),
}

pub struct VoiceBrowser {
    pub games: Vec<&'static str>,
    pub game_idx: usize,
    pub language: String,
    pub query: String,
    pub group_query: String,
    pub selected_group: String,
    pub selected_plugin: String,
    pub available_only: bool,
    pub index: Option<VoiceReferenceIndex>,
    /// Indices into `index.lines`.
    pub results: Vec<usize>,
    pub groups: Vec<(String, usize)>,
    pub selected_line_idx: Option<usize>,
    pub dirty_filter: bool,
    pub busy: bool,
    pub job_label: String,
    pub progress: f32,
    pub status_msg: String,
    pub error_msg: String,
    pub result_msg: String,
    pub audio_player: InlineAudioPlayer,
    /// The loaded preview's length: the player does not expose it.
    pub audio_duration: f64,
    pub db_dir: PathBuf,
    pub preview_root: PathBuf,
    /// game id -> (root_dir, extracted_dir) from the shell's settings.
    pub game_paths: HashMap<String, (String, String)>,
    last_progress_log: String,
    load_attempt_key: Option<Key>,
    next_cache_load: Option<Instant>,
    audio_loaded_key: Option<Key>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl VoiceBrowser {
    pub fn new(db_dir: PathBuf, audio_player: InlineAudioPlayer) -> Self {
        let (tx, rx) = channel();
        let games: Vec<&'static str> = PROFILES.iter().map(|p| p.id).collect();
        Self {
            game_idx: games.iter().position(|g| *g == "fo4").unwrap_or(0),
            games,
            language: "English".into(),
            query: String::new(),
            group_query: String::new(),
            selected_group: String::new(),
            selected_plugin: String::new(),
            available_only: false,
            index: None,
            results: Vec::new(),
            groups: Vec::new(),
            selected_line_idx: None,
            dirty_filter: true,
            busy: false,
            job_label: String::new(),
            progress: 0.0,
            status_msg: LOADING.into(),
            error_msg: String::new(),
            result_msg: String::new(),
            audio_player,
            audio_duration: 0.0,
            db_dir,
            preview_root: std::env::temp_dir().join("modbox_voice_browser"),
            game_paths: HashMap::new(),
            last_progress_log: String::new(),
            load_attempt_key: None,
            next_cache_load: None,
            audio_loaded_key: None,
            tx,
            rx,
        }
    }

    pub fn selected_game(&self) -> &'static str {
        self.games.get(self.game_idx.min(self.games.len().saturating_sub(1))).copied().unwrap_or("fo4")
    }

    pub fn selected_line(&self) -> Option<&VoiceLine> {
        let index = self.index.as_ref()?;
        self.selected_line_idx.and_then(|i| self.results.get(i)).map(|&l| &index.lines[l])
    }

    pub fn line(&self, row: usize) -> &VoiceLine {
        &self.index.as_ref().expect("results come from the index").lines[self.results[row]]
    }

    pub fn settings_defaults() -> Map<String, Value> {
        json!({"game": "fo4", "plugin": "", "available_only": false}).as_object().cloned().unwrap_or_default()
    }

    pub fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let game = settings.get("game").and_then(Value::as_str).unwrap_or("fo4");
        if let Some(i) = self.games.iter().position(|g| *g == game) {
            self.game_idx = i;
        }
        // The language is always English; an older saved `language` is ignored.
        self.language = "English".into();
        self.selected_plugin = settings.get("plugin").and_then(Value::as_str).unwrap_or_default().to_string();
        self.available_only = settings.get("available_only").and_then(Value::as_bool).unwrap_or(false);
    }

    pub fn collect_settings(&self) -> Map<String, Value> {
        json!({"game": self.selected_game(), "plugin": self.selected_plugin, "available_only": self.available_only})
            .as_object()
            .cloned()
            .unwrap_or_default()
    }

    pub fn refresh_game_paths(&mut self, settings: &ToolkitSettings) {
        for game in &self.games {
            let paths = settings.get_game_paths(game);
            let get = |k: &str| paths.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            self.game_paths.insert(game.to_string(), (get("root_dir"), get("extracted_dir")));
        }
    }

    /// Also drops the loaded index, like the game combo.
    pub fn set_game(&mut self, game_id: &str) {
        let Some(i) = self.games.iter().position(|g| *g == game_id) else {
            log::warn!("Ignoring unknown game for voice browser: {game_id}");
            return;
        };
        if i == self.game_idx {
            return;
        }
        self.game_idx = i;
        self.index = None;
        self.selected_group.clear();
        self.selected_plugin.clear();
        self.selected_line_idx = None;
        self.dirty_filter = true;
        self.load_attempt_key = None;
        self.next_cache_load = None;
        self.status_msg = LOADING.into();
        self.error_msg.clear();
        self.result_msg.clear();
    }

    pub fn plugin_options(&self) -> Vec<String> {
        plugin_filter_options(self.index.as_ref())
    }

    pub fn filtered_groups(&self) -> Vec<(String, usize)> {
        let needle = self.group_query.trim().to_lowercase();
        self.groups.iter().filter(|(g, _)| needle.is_empty() || g.to_lowercase().contains(&needle)).cloned().collect()
    }

    pub fn ensure_filtered(&mut self) {
        if !self.dirty_filter {
            return;
        }
        match &self.index {
            None => (self.results, self.groups) = (Vec::new(), Vec::new()),
            Some(index) => {
                self.groups = group_lines(index, &self.query, &self.selected_plugin, self.available_only);
                self.results = filter_lines(index, &self.query, &self.selected_group, &self.selected_plugin, self.available_only);
            }
        }
        if self.selected_line_idx.is_some_and(|i| i >= self.results.len()) {
            self.selected_line_idx = None;
        }
        self.dirty_filter = false;
    }

    pub fn all_line_count(&self) -> usize {
        self.index.as_ref().map_or(0, |i| filter_lines(i, &self.query, "", &self.selected_plugin, self.available_only).len())
    }

    pub fn update(&mut self) {
        self.poll_jobs();
        self.maybe_start_cached_index_load();
        self.audio_player.update();
    }

    fn resolve_game_paths(&self) -> Result<(PathBuf, PathBuf), String> {
        let game = self.selected_game();
        let (root, extracted) = self.game_paths.get(game).cloned().unwrap_or_default();
        if root.trim().is_empty() {
            let name = get_profile(game).map_or(game, |p| p.display_name);
            return Err(format!("No root directory configured for {name}."));
        }
        let root = PathBuf::from(root.trim());
        let mut data = root.join("Data");
        if !data.is_dir() && root.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("data")) {
            data = root.clone();
        }
        if !data.is_dir() {
            return Err(format!("Data directory not found: {}", data.display()));
        }
        let mut strings = data.join("Strings");
        if !strings.is_dir() {
            let extracted = PathBuf::from(extracted);
            if let Some(found) = [extracted.join("Strings"), extracted.join("Data").join("Strings")].into_iter().find(|c| c.is_dir()) {
                strings = found;
            }
        }
        Ok((std::path::absolute(&data).unwrap_or(data), std::path::absolute(&strings).unwrap_or(strings)))
    }

    pub fn maybe_start_cached_index_load(&mut self) {
        if self.busy || self.index.is_some() {
            return;
        }
        let key = (self.selected_game().to_string(), self.language.clone());
        if self.load_attempt_key.as_ref() == Some(&key) && self.next_cache_load.is_some_and(|t| Instant::now() < t) {
            return;
        }
        self.start_cached_index_load(key);
    }

    fn start_cached_index_load(&mut self, key: Key) {
        let (data_dir, strings_dir) = match self.resolve_game_paths() {
            Ok(paths) => paths,
            Err(e) => {
                log::error!("Voice reference cache load could not start: {e}");
                self.error_msg = e;
                self.load_attempt_key = Some(key);
                self.next_cache_load = Some(Instant::now() + RETRY);
                return;
            }
        };
        log::info!(
            "Loading cached voice reference: game={} data_dir={} strings_dir={} db_dir={} language={}",
            key.0,
            data_dir.display(),
            strings_dir.display(),
            self.db_dir.display(),
            key.1
        );
        self.busy = true;
        self.progress = 0.0;
        self.job_label = "Loading voice reference...".into();
        self.last_progress_log = self.job_label.clone();
        self.load_attempt_key = Some(key.clone());
        self.error_msg.clear();
        self.result_msg.clear();
        let (tx, db_dir) = (self.tx.clone(), self.db_dir.clone());
        std::thread::spawn(move || {
            let mut request = VoiceReferenceRequest::new(&key.0, &data_dir);
            request.strings_dir = Some(&strings_dir);
            request.db_dir = Some(&db_dir);
            request.language = &key.1;
            let msg = match voice_reference::load_cached_voice_reference(&request, &EspVoiceIndex) {
                Ok(Some(index)) => Msg::Index(key.clone(), Box::new(index)),
                Ok(None) => Msg::NoIndex(key.clone()),
                Err(e) => Msg::Error(e),
            };
            let _ = tx.send(msg);
        });
    }

    pub fn set_index(&mut self, index: VoiceReferenceIndex) {
        let key = (self.selected_game().to_string(), self.language.clone());
        let _ = self.tx.send(Msg::Index(key, Box::new(index)));
        self.busy = true;
        self.poll_jobs();
    }

    pub fn poll_jobs(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            let current = (self.selected_game().to_string(), self.language.clone());
            match msg {
                Msg::Progress(done, total, message) => {
                    self.progress = done as f32 / total.max(1) as f32;
                    self.job_label = message;
                    if self.job_label != self.last_progress_log {
                        log::info!("Voice reference progress: {} ({done}/{total})", self.job_label);
                        self.last_progress_log = self.job_label.clone();
                    }
                }
                Msg::Index(key, index) => {
                    self.busy = false;
                    if key != current {
                        continue;
                    }
                    self.index = Some(*index);
                    self.progress = 1.0;
                    self.dirty_filter = true;
                    self.selected_group.clear();
                    if !self.selected_plugin.is_empty() && !self.plugin_options().contains(&self.selected_plugin) {
                        self.selected_plugin.clear();
                    }
                    self.selected_line_idx = None;
                    let count = self.index.as_ref().map_or(0, |i| i.lines.len());
                    self.result_msg = format!("Loaded {} voice line(s).", thousands(count));
                    self.status_msg = self.result_msg.clone();
                    log::info!("Voice reference cache loaded: {count} line(s)");
                }
                Msg::NoIndex(key) => {
                    self.busy = false;
                    if key != current {
                        continue;
                    }
                    self.progress = 0.0;
                    self.next_cache_load = Some(Instant::now() + RETRY);
                    self.status_msg = "No voice reference index found. Build it from Settings > Indexes.".into();
                }
                Msg::Preview(key, path) => {
                    self.busy = false;
                    self.load_preview(key, &path);
                }
                Msg::ExportGroup(group, exported, dir) => {
                    self.busy = false;
                    self.progress = 1.0;
                    self.result_msg = format!("Exported {} line(s) for {group} to {}.", thousands(exported), dir.display());
                    self.status_msg = self.result_msg.clone();
                }
                Msg::Error(e) => {
                    self.busy = false;
                    log::error!("Voice reference job failed: {e}");
                    self.error_msg = e;
                    self.next_cache_load = Some(Instant::now() + RETRY);
                }
            }
        }
    }

    pub fn toggle_preview(&mut self) {
        let Some(line) = self.selected_line().filter(|l| l.available()).cloned() else { return };
        let key = (line.archive_path.clone(), line.member_path.clone());
        if self.audio_loaded_key.as_ref() == Some(&key) && self.audio_player.has_audio() {
            if self.audio_player.is_playing() {
                self.audio_player.pause();
            } else if let Err(e) = self.audio_player.play(None) {
                self.error_msg = e;
            }
            return;
        }
        self.start_preview(line, key);
    }

    fn start_preview(&mut self, line: VoiceLine, key: Key) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.job_label = format!("Preparing {}", line.response_filename);
        self.progress = 0.0;
        self.error_msg.clear();
        let (tx, root) = (self.tx.clone(), self.preview_root.clone());
        std::thread::spawn(move || {
            let msg = match prepare_preview_file(&root, &line) {
                Ok(path) => Msg::Preview(key, path),
                Err(e) => Msg::Error(e),
            };
            let _ = tx.send(msg);
        });
    }

    fn load_preview(&mut self, key: Key, path: &Path) {
        let name = Path::new(&key.1).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let loaded = audio_native::decode::load_audio(path, PREVIEW_RATE, 1).and_then(|samples| {
            self.audio_duration = samples.len() as f64 / f64::from(PREVIEW_RATE);
            self.audio_player.load_samples(samples, PREVIEW_RATE, &path.to_string_lossy(), &name);
            self.audio_player.play(Some(0.0))
        });
        match loaded {
            Ok(()) => self.audio_loaded_key = Some(key),
            Err(e) => {
                self.audio_loaded_key = None;
                self.error_msg = e;
            }
        }
    }

    pub fn export_selected(&mut self, mode: ExportMode, target_dir: &Path) {
        let Some(line) = self.selected_line().filter(|l| l.available()).cloned() else { return };
        match export_line(&line, target_dir, mode) {
            Ok(()) => {
                self.result_msg = format!("Exported {}.", line.response_filename);
                self.error_msg.clear();
            }
            Err(e) => self.error_msg = e,
        }
    }

    /// The available lines of `group` under the current plugin filter, or why there are none.
    pub fn group_export_lines(&mut self, group: &str) -> Option<Vec<VoiceLine>> {
        let index = self.index.as_ref()?;
        let lines: Vec<VoiceLine> =
            filter_lines(index, "", group, &self.selected_plugin, true).into_iter().map(|i| index.lines[i].clone()).collect();
        if lines.is_empty() {
            self.result_msg.clear();
            self.error_msg = format!("No available voice files found for {group}.");
            return None;
        }
        Some(lines)
    }

    pub fn start_group_export(&mut self, group: &str, lines: Vec<VoiceLine>, target_dir: PathBuf, mode: ExportMode) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.progress = 0.0;
        self.job_label = format!("Exporting {group}...");
        self.error_msg.clear();
        self.result_msg.clear();
        let (tx, group) = (self.tx.clone(), group.to_string());
        std::thread::spawn(move || {
            let total = lines.len();
            let group_root = target_dir.join(safe_path_component(&group));
            for (i, line) in lines.iter().enumerate() {
                let _ = tx.send(Msg::Progress(i, total, format!("Exporting {group}: {}", line.response_filename)));
                let voice = if line.voice_type.is_empty() { "Unknown Voice" } else { &line.voice_type };
                let dir = group_root.join(safe_path_component(&line.plugin)).join(safe_path_component(voice));
                if let Err(e) = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| export_line(line, &dir, mode)) {
                    let _ = tx.send(Msg::Error(e));
                    return;
                }
            }
            let _ = tx.send(Msg::Progress(total, total, format!("Exported {} line(s)", thousands(total))));
            let _ = tx.send(Msg::ExportGroup(group, total, group_root));
        });
    }

    pub fn cleanup(&mut self) {
        self.audio_player.clear();
        let _ = std::fs::remove_dir_all(&self.preview_root);
    }
}

fn export_line(line: &VoiceLine, dir: &Path, mode: ExportMode) -> Result<(), String> {
    let extracted = voice_reference::extract_voice_line(line, dir, false)?;
    if mode != ExportMode::Fuz {
        audio_native::extract::decode_to_wav(&extracted, dir, mode == ExportMode::WavLip, None)?;
    }
    Ok(())
}

fn prepare_preview_file(root: &Path, line: &VoiceLine) -> Result<PathBuf, String> {
    let digest = Sha1::digest(format!("{}|{}", line.archive_path, line.member_path).as_bytes());
    let cache_id: String = digest.iter().map(|b| format!("{b:02x}")).collect::<String>()[..16].to_string();
    let dir = root.join(cache_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let extracted = voice_reference::extract_voice_line(line, &dir, false)?;
    audio_native::extract::decode_to_wav(&extracted, &dir, false, None)
}

pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
