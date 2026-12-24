use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use esp_authoring_core::editor::{GamePathSource, GamePaths, SessionOptions, detect_game};
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::schema_meta::get_schema;
use mk_core::settings::ToolkitSettings;
use serde_json::Value;

use crate::state::EspEditorApp;

pub const PLUGIN_EXTENSIONS: [&str; 3] = ["esp", "esm", "esl"];
const GAMES: [&str; 6] = ["fo4", "fo76", "skyrimse", "starfield", "fo3", "fnv"];

/// Game folders from the toolkit settings, for `detect_game` and master lookup.
#[derive(Debug, Clone, Default)]
pub struct GamePathTable(pub HashMap<String, GamePaths>);

impl GamePathSource for GamePathTable {
    fn game_paths(&self, game: &str) -> GamePaths {
        self.0.get(game).cloned().unwrap_or_default()
    }
}

impl GamePathTable {
    pub fn from_settings(settings: &ToolkitSettings) -> Self {
        let dir = |obj: &serde_json::Map<String, Value>, key: &str| {
            obj.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(PathBuf::from)
        };
        Self(
            GAMES
                .iter()
                .map(|game| {
                    let obj = settings.get_game_paths(game);
                    let additional = obj
                        .get("additional_paths")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).map(PathBuf::from).collect())
                        .unwrap_or_default();
                    let paths = GamePaths { root_dir: dir(&obj, "root_dir"), extracted_dir: dir(&obj, "extracted_dir"), additional_paths: additional };
                    ((*game).to_owned(), paths)
                })
                .collect(),
        )
    }
}

/// What the worker read about one newly loaded plugin so the tree can draw without native calls.
#[derive(Debug, Clone)]
pub struct Warmup {
    pub handle: u64,
    pub groups: Vec<(String, usize)>,
    pub record_count: usize,
    pub masters: Vec<String>,
    pub flags: u32,
}

pub(crate) fn warmup(handle: u64) -> Warmup {
    let groups = rt::plugin_handle_group_signatures_native(handle).unwrap_or_else(|err| {
        log::error!("group_signatures failed for handle {handle}: {err}");
        Vec::new()
    });
    // Group labels count top-level members, not nested CELL/WRLD records: fetch the real total here.
    let meta = rt::plugin_handle_get_meta_native(handle, true).ok();
    let (record_count, masters, flags) = meta.map_or((0, Vec::new(), 0), |(_, _, _, _, header, count, _)| (count, header.5, header.8));
    Warmup { handle, groups, record_count, masters, flags }
}

enum Target {
    Plugin(PathBuf, Option<String>),
    Folder(PathBuf),
}

pub fn is_plugin_path(path: &Path) -> bool {
    path.extension().is_some_and(|e| PLUGIN_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

impl EspEditorApp {
    pub fn from_settings(settings: &ToolkitSettings) -> Self {
        let table = GamePathTable::from_settings(settings);
        let game = settings.get_active_game();
        let mut app = Self::new(SessionOptions {
            default_game: if game.is_empty() { "fo4".into() } else { game.to_owned() },
            game_paths: Some(Box::new(table.clone())),
            ..SessionOptions::default()
        });
        app.game_paths = Some(table);
        app
    }

    fn detect(&self, path: &Path) -> String {
        detect_game(path, self.game_paths.as_ref().map(|t| t as &dyn GamePathSource), &self.default_game)
    }

    /// `None` asks with a file dialog.
    pub fn open_plugin(&mut self, path: Option<PathBuf>) {
        if self.is_busy() {
            return;
        }
        let Some(path) = path.or_else(|| ui_kit::dialogs::pick_file("Open plugin", &[("Plugin", "*.esp;*.esm;*.esl"), ("All", "*.*")], "")) else {
            return;
        };
        let game = self.detect(&path);
        let message = format!("Loading {}...", file_name(&path));
        self.start_load(message, vec![Target::Plugin(path, Some(game))], "Failed to load");
    }

    pub fn open_folder(&mut self, path: Option<PathBuf>) {
        if self.is_busy() {
            return;
        }
        let Some(path) = path.or_else(|| ui_kit::dialogs::pick_folder("Open mod folder", "")) else { return };
        let game = self.default_game.clone();
        self.preload_schema(&game);
        let message = format!("Loading folder {}...", file_name(&path));
        self.start_load(message, vec![Target::Folder(path)], "Failed to load folder");
    }

    /// Dropped or shell-opened paths: plugins and folders load in one job. `false` if none apply.
    pub fn open_paths(&mut self, paths: &[PathBuf]) -> bool {
        let targets: Vec<Target> = paths
            .iter()
            .filter_map(|p| {
                if p.is_dir() {
                    Some(Target::Folder(p.clone()))
                } else if is_plugin_path(p) {
                    Some(Target::Plugin(p.clone(), Some(self.detect(p))))
                } else {
                    None
                }
            })
            .collect();
        if targets.is_empty() || self.is_busy() {
            return false;
        }
        let message = match paths {
            [one] => format!("Loading {}...", file_name(one)),
            _ => format!("Loading {} items...", targets.len()),
        };
        self.start_load(message, targets, "Failed to load");
        true
    }

    fn start_load(&mut self, message: String, targets: Vec<Target>, error_prefix: &'static str) {
        let session = self.session.clone();
        let games: HashSet<String> = targets.iter().filter_map(|t| if let Target::Plugin(_, g) = t { g.clone() } else { None }).collect();
        for game in games {
            self.preload_schema(&game);
        }
        self.start_background(
            message,
            move || {
                let mut session = session.write().map_err(|e| e.to_string())?;
                let known: HashSet<u64> = session.plugins().iter().map(|p| p.handle).collect();
                let mut first_error = None;
                for target in targets {
                    let result = match &target {
                        Target::Plugin(path, game) => session.load(path, game.as_deref(), None).map(|_| ()),
                        Target::Folder(path) => {
                            let exts: Vec<String> = PLUGIN_EXTENSIONS.iter().map(|e| format!(".{e}")).collect();
                            let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
                            session.load_folder(path, None, None, &exts).map(|_| ())
                        }
                    };
                    if let Err(err) = result {
                        first_error.get_or_insert(err.to_string());
                    }
                }
                let fresh: Vec<u64> = session.plugins().iter().map(|p| p.handle).filter(|h| !known.contains(h)).collect();
                drop(session);
                match first_error {
                    Some(err) if fresh.is_empty() => Err(err),
                    error => Ok((fresh.into_iter().map(warmup).collect::<Vec<_>>(), error)),
                }
            },
            move |app, result| match result {
                Err(err) => app.show_error(format!("{error_prefix}: {err}")),
                Ok((warm, partial_error)) => {
                    if let Some(err) = partial_error {
                        app.show_error(format!("{error_prefix}: {err}"));
                    }
                    let games: HashSet<String> = app.plugins.iter().map(|p| p.game.clone()).collect();
                    for game in games {
                        app.preload_schema(&game);
                    }
                    log::info!("Loaded {} plugin(s)", warm.len());
                    for w in warm {
                        app.absorb_warmup(w);
                    }
                    app.after_plugins_loaded();
                }
            },
        );
    }

    pub(crate) fn absorb_warmup(&mut self, warm: Warmup) {
        let handle = warm.handle;
        self.invalidate_plugin_tree(handle, true);
        self.cached_groups.insert(handle, warm.groups);
        self.plugin_record_counts.insert(handle, warm.record_count);
        self.plugin_masters.insert(handle, warm.masters);
        self.plugin_flags.insert(handle, warm.flags);
    }

    pub(crate) fn after_plugins_loaded(&mut self) {
        self.start_auto_conflict_scan();
    }

    pub fn import_load_order(&mut self, path: Option<PathBuf>) {
        if self.is_busy() {
            return;
        }
        let Some(path) = path.or_else(|| ui_kit::dialogs::pick_file("Import load order", &[("Load order", "*.txt"), ("All", "*.*")], "")) else {
            return;
        };
        let session = self.session.clone();
        self.start_background(
            "Importing load order...",
            move || {
                session.write().map_err(|e| e.to_string())?.import_load_order(&path);
                Ok(())
            },
            |app, result| {
                if let Err(err) = result {
                    return app.show_error(format!("Import load order failed: {err}"));
                }
                for handle in app.plugins.iter().map(|p| p.handle).collect::<Vec<_>>() {
                    app.invalidate_plugin_tree(handle, false);
                }
                app.after_plugins_loaded();
            },
        );
    }

    /// Warms the schema cache for `game` on a thread so the first record selection does not block.
    pub(crate) fn preload_schema(&mut self, game: &str) {
        if game.is_empty() || !self.schema_preload_started.insert(game.to_owned()) {
            return;
        }
        let game = game.to_owned();
        std::thread::spawn(move || {
            let _ = get_schema(&game);
        });
    }

    /// Drops every cache tied to `handle` after an edit or reload, then re-reads its header facts.
    pub(crate) fn invalidate_plugin_tree(&mut self, handle: u64, reset_history: bool) {
        self.cached_groups.remove(&handle);
        self.plugin_masters.remove(&handle);
        self.plugin_flags.remove(&handle);
        self.p.header_cache.remove(&handle);
        self.p.header_jobs.remove(&handle);
        self.content_revision += 1;
        if reset_history {
            self.drop_history_for(handle);
        }
        self.forget_plugin_groups(handle);
        self.p.conflict_scan = None;
        self.p.scan_complete = false;
        self.cancel_override_analysis();
        self.reload_selection_for(handle);
        if self.plugins.iter().any(|p| p.handle == handle) {
            let w = warmup(handle);
            self.cached_groups.insert(handle, w.groups);
            self.plugin_masters.insert(handle, w.masters);
            self.plugin_flags.insert(handle, w.flags);
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FixtureSession, wait_idle};

    #[test]
    fn open_plugin_loads_masters_first_and_warms_the_tree() {
        let fx = FixtureSession::new();
        let mut app = EspEditorApp::new(fx.options());
        app.open_plugin(Some(fx.path("E1Third.esp")));
        assert!(app.is_busy());
        wait_idle(&mut app);
        let names: Vec<&str> = app.plugins().iter().map(|p| p.plugin_name.as_str()).collect();
        assert_eq!(names, ["E1Base.esm", "E1Patch.esp", "E1Third.esp"]);
        let third = fx.handle(&app, "E1Third.esp");
        assert_eq!(app.plugin_masters[&third], ["E1Base.esm", "E1Patch.esp"]);
        assert_eq!(app.plugin_record_counts[&third], 4);
        assert!(app.cached_groups[&third].iter().any(|(sig, _)| sig == "MISC"));
        assert_eq!(app.active, Some(third), "masters loaded for it never become active");
    }

    #[test]
    fn folder_and_drop_load_everything_once() {
        let fx = FixtureSession::new();
        let mut app = EspEditorApp::new(fx.options());
        app.open_folder(Some(fx.dir.path().to_path_buf()));
        wait_idle(&mut app);
        assert_eq!(app.plugins().len(), 4);
        assert!(app.open_paths(&[fx.path("E1Loc.esp")]), "already loaded is still a plugin path");
        wait_idle(&mut app);
        assert_eq!(app.plugins().len(), 4);
        assert!(!app.open_paths(&[fx.path("notes.txt")]));
    }

    #[test]
    fn missing_file_reports_failed_to_load() {
        let fx = FixtureSession::new();
        let mut app = EspEditorApp::new(fx.options());
        app.open_plugin(Some(fx.path("Nope.esp")));
        wait_idle(&mut app);
        assert!(app.latest_error().unwrap().starts_with("Failed to load: "));
        assert!(app.plugins().is_empty());
    }
}
