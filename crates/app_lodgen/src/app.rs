use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lodgen_native::input::discover_worldspaces;
use lodgen_native::progress::{LodGenStats, LodPaths, Progress};
use lodgen_native::settings::LodSettings;
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};

use crate::state::LodgenState;

/// One LOD generation: `(world, settings, paths, progress)`. Tests swap in a fixture world.
pub type Runner = Arc<dyn Fn(&str, &LodSettings, &LodPaths, &mut dyn Progress) -> anyhow::Result<LodGenStats> + Send + Sync>;

enum Msg {
    Progress(String, f32),
    Done(LodGenStats),
    Error(String),
    Worldspaces(Result<Vec<String>, String>),
}

struct ChannelProgress(Sender<Msg>);

impl Progress for ChannelProgress {
    fn report(&mut self, msg: &str, frac: f32) {
        let _ = self.0.send(Msg::Progress(msg.into(), frac));
    }
}

pub struct LodgenApp {
    pub state: LodgenState,
    /// `ToolkitSettings.get_game_paths(game)` for the selected game, refreshed every frame by `sync_settings`.
    pub game_paths: Map<String, Value>,
    pub runner: Runner,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    thread: Option<JoinHandle<()>>,
    listing: bool,
}

/// The real run: the named WRLD from the first Data plugin that holds it.
fn run_lod(world: &str, settings: &LodSettings, paths: &LodPaths, progress: &mut dyn Progress) -> anyhow::Result<LodGenStats> {
    lodgen_native::run(world, settings, None, paths, progress)
}

fn is_plugin(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["esm", "esp", "esl"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Union of `discover_worldspaces` over every plugin in the folders, sorted.
pub fn list_worldspaces(dirs: &[PathBuf], game: &str) -> Result<Vec<String>, String> {
    let mut names = BTreeSet::new();
    let mut errors = Vec::new();
    for dir in dirs.iter().filter(|d| d.is_dir()) {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut plugins: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_plugin(p)).collect();
        plugins.sort();
        for plugin in plugins {
            match discover_worldspaces(&plugin, game) {
                Ok(found) => names.extend(found),
                Err(e) => errors.push(format!("{}: {e}", plugin.display())),
            }
        }
    }
    if names.is_empty() && !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(names.into_iter().collect())
}

impl LodgenApp {
    pub fn new(settings: Option<&ToolkitSettings>) -> Self {
        let (tx, rx) = channel();
        let mut app = Self {
            state: LodgenState::default(),
            game_paths: Map::new(),
            runner: Arc::new(run_lod),
            tx,
            rx,
            thread: None,
            listing: false,
        };
        if let Some(s) = settings {
            app.refresh_game_paths(s);
        }
        app
    }

    pub fn refresh_game_paths(&mut self, settings: &ToolkitSettings) {
        let paths = Value::Object(settings.get_game_paths(&self.state.game));
        self.game_paths.insert(self.state.game.clone(), paths);
    }

    pub fn resolve_game_paths(&self) -> Map<String, Value> {
        self.game_paths.get(&self.state.game).and_then(Value::as_object).cloned().unwrap_or_default()
    }

    /// `extracted_dir`, `root_dir/Data`, then `additional_paths`.
    pub fn data_dirs(&self) -> Vec<PathBuf> {
        let paths = self.resolve_game_paths();
        let text = |k: &str| paths.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(PathBuf::from);
        let mut dirs: Vec<PathBuf> = text("extracted_dir").into_iter().collect();
        dirs.extend(text("root_dir").map(|r| r.join("Data")));
        if let Some(extra) = paths.get("additional_paths").and_then(Value::as_array) {
            dirs.extend(extra.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(PathBuf::from));
        }
        dirs
    }

    pub fn is_listing(&self) -> bool {
        self.listing
    }

    pub fn load_worldspaces(&mut self) {
        if self.listing {
            return;
        }
        self.listing = true;
        let (dirs, game, tx) = (self.data_dirs(), self.state.game.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Worldspaces(list_worldspaces(&dirs, &game)));
        });
    }

    pub fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let text = |k: &str| settings.get(k).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned));
        let game = text("game").unwrap_or_else(|| self.state.game.clone());
        self.state.game = if game.is_empty() || game == "null" { "fo4".into() } else { game };
        if let Some(out) = text("output_dir") {
            self.state.output_dir = if out == "null" { String::new() } else { out };
        }
        if let Some(ws) = text("worldspace").filter(|w| !w.is_empty() && w != "null") {
            self.state.worldspace = ws;
        }
    }

    pub fn collect_settings(&self) -> Map<String, Value> {
        let v = json!({"game": self.state.game, "output_dir": self.state.output_dir, "worldspace": self.state.worldspace});
        v.as_object().cloned().unwrap_or_default()
    }

    pub fn start_generate(&mut self) {
        let s = &mut self.state;
        if s.running {
            return;
        }
        if s.worldspace.is_empty() {
            s.error_message = "worldspace is required".into();
            return;
        }
        if s.output_dir.is_empty() {
            s.error_message = "output directory is required".into();
            return;
        }
        s.error_message.clear();
        s.running = true;
        s.progress_frac = 0.0;
        let world = s.worldspace.clone();
        let settings_json = s.settings_json();
        let paths = LodPaths { data_dirs: self.data_dirs(), output_dir: PathBuf::from(&self.state.output_dir), source_data_dir: None };
        let (runner, tx) = (self.runner.clone(), self.tx.clone());
        self.thread = Some(std::thread::spawn(move || {
            let result = serde_json::from_str::<LodSettings>(&settings_json)
                .map_err(|e| anyhow::anyhow!("settings JSON: {e}"))
                .and_then(|settings| runner(&world, &settings, &paths, &mut ChannelProgress(tx.clone())));
            let _ = tx.send(match result {
                Ok(stats) => Msg::Done(stats),
                Err(e) => Msg::Error(format!("{e:#}")),
            });
        }));
    }

    pub fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            let s = &mut self.state;
            match msg {
                Msg::Progress(msg, frac) => {
                    s.log_lines.push(format!("{:.0}% {msg}", frac * 100.0));
                    log::info!(target: "toolkit.lodgen", "{}", s.log_lines.last().expect("just pushed"));
                    s.progress_msg = msg;
                    s.progress_frac = frac;
                }
                Msg::Done(r) => {
                    s.log_lines.push(format!("done: btr={} bto={} dds={} warnings={}", r.btr, r.bto, r.dds, r.warnings.len()));
                    log::info!(target: "toolkit.lodgen", "{}", s.log_lines.last().expect("just pushed"));
                    s.last_result = Some(r);
                    s.running = false;
                }
                Msg::Error(e) => {
                    s.log_lines.push(format!("ERROR: {e}"));
                    log::error!(target: "toolkit.lodgen", "{e}");
                    s.error_message = e;
                    s.running = false;
                }
                Msg::Worldspaces(result) => {
                    self.listing = false;
                    match result {
                        Ok(names) => s.worldspaces = names,
                        Err(e) => s.error_message = e,
                    }
                }
            }
        }
    }

    /// Waits up to 2 s for a running generation (it cannot be cancelled), then detaches it.
    pub fn cleanup(&mut self) {
        let Some(handle) = self.thread.take() else { return };
        let deadline = Instant::now() + Duration::from_secs(2);
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}
