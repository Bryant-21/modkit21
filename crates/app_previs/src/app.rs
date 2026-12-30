use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mk_core::settings::ToolkitSettings;
use previs_native::build::{BuildOptions, DEFAULT_PATCH_NAME, LoadOrderSpec, build_patch, select_cells};
use previs_native::detect::{CellReport, CheckReport, CheckRequest, ClusterReport, check};
use previs_native::metadata::pack_generation_date;
use previs_sources::{LoadOrder, from_mo2_profile, from_modbox_profile, from_plugin, mo2_game_path, modbox_profiles};
use serde_json::{Map, Value, json};

use crate::state::{BuildSummary, PrevisState};

enum Msg {
    Spec(LoadOrder),
    Progress(String, f32),
    Done(Box<CheckReport>),
    Log(String),
    Built(BuildSummary),
    Error(String),
}

pub struct PrevisApp {
    pub state: PrevisState,
    /// `Settings > Paths` Fallout 4 root.
    pub game_root: Option<PathBuf>,
    /// `<db dir>/mod_manager/library`, as `locations.default_library_path`.
    pub default_library: PathBuf,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    thread: Option<JoinHandle<()>>,
    spec: Option<LoadOrder>,
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// `str(settings.get(key) or "")`.
fn str_setting(settings: &Map<String, Value>, key: &str) -> String {
    match settings.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// `bool(settings.get(key, default))`.
fn bool_setting(settings: &Map<String, Value>, key: &str, default: bool) -> bool {
    settings.get(key).map_or(default, |v| match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    })
}

impl PrevisApp {
    pub fn new(settings: Option<&ToolkitSettings>, db_dir: &Path) -> Self {
        let (tx, rx) = channel();
        Self {
            state: PrevisState::default(),
            game_root: settings.and_then(Self::read_game_root),
            default_library: db_dir.join("mod_manager").join("library"),
            tx,
            rx,
            thread: None,
            spec: None,
        }
    }

    fn read_game_root(settings: &ToolkitSettings) -> Option<PathBuf> {
        settings.get_game_paths("fo4").get("root_dir").and_then(Value::as_str).filter(|r| !r.is_empty()).map(PathBuf::from)
    }

    pub fn refresh_game_root(&mut self, settings: &ToolkitSettings) {
        self.game_root = Self::read_game_root(settings);
    }

    fn library(&self) -> PathBuf {
        if self.state.modbox_library.is_empty() { self.default_library.clone() } else { PathBuf::from(&self.state.modbox_library) }
    }

    pub fn refresh_modbox_profiles(&mut self) {
        match modbox_profiles(&self.library()) {
            Ok(profiles) => {
                let state = &mut self.state;
                state.modbox_profiles = profiles.into_iter().map(|p| (p.id, p.name)).collect();
                if !state.modbox_profiles.iter().any(|(id, _)| *id == state.modbox_profile_id) {
                    state.modbox_profile_id = state.modbox_profiles.first().map(|(id, _)| id.clone()).unwrap_or_default();
                }
            }
            Err(e) => {
                self.state.modbox_profiles.clear();
                self.state.error_message = format!("could not read the ModBox21 library: {e}");
            }
        }
    }

    pub fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let s = &mut self.state;
        let kind = str_setting(settings, "source_kind");
        if !kind.is_empty() {
            s.source_kind = kind;
        }
        s.mo2_profile_dir = str_setting(settings, "mo2_profile_dir");
        s.modbox_library = str_setting(settings, "modbox_library");
        s.modbox_profile_id = str_setting(settings, "modbox_profile_id");
        s.plugin_path = str_setting(settings, "plugin_path");
        s.against = settings
            .get("against")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).collect())
            .unwrap_or_default();
        s.include_base_conflicts = bool_setting(settings, "include_base_conflicts", false);
        s.restore_disabled = bool_setting(settings, "restore_disabled", false);
        s.unprecombined_enabled = bool_setting(settings, "unprecombined_enabled", false);
        // `int(x or 5)`: zero and missing both mean 5.
        s.unprecombined_threshold =
            settings.get("unprecombined_threshold").and_then(Value::as_f64).map(|f| f as i32).filter(|n| *n != 0).unwrap_or(5);
        s.output_dir = str_setting(settings, "output_dir");
        s.patch_name = str_setting(settings, "patch_name");
        let scope = str_setting(settings, "scope");
        s.scope = if scope.is_empty() { "broken".into() } else { scope };
        s.into_plugin = bool_setting(settings, "into_plugin", false);
        s.plugin_type = if settings.get("plugin_type").and_then(Value::as_str) == Some("esp") { "esp" } else { "esm" }.into();
        s.pack = bool_setting(settings, "pack", true);
        s.small_model_cull = bool_setting(settings, "small_model_cull", false);
    }

    pub fn collect_settings(&self) -> Map<String, Value> {
        let s = &self.state;
        let v = json!({
            "source_kind": s.source_kind,
            "mo2_profile_dir": s.mo2_profile_dir,
            "modbox_library": s.modbox_library,
            "modbox_profile_id": s.modbox_profile_id,
            "plugin_path": s.plugin_path,
            "against": s.against,
            "include_base_conflicts": s.include_base_conflicts,
            "restore_disabled": s.restore_disabled,
            "unprecombined_enabled": s.unprecombined_enabled,
            "unprecombined_threshold": s.unprecombined_threshold,
            "output_dir": s.output_dir,
            "patch_name": s.patch_name,
            "scope": s.scope,
            "into_plugin": s.into_plugin,
            "plugin_type": s.plugin_type,
            "pack": s.pack,
            "small_model_cull": s.small_model_cull,
        });
        v.as_object().cloned().unwrap_or_default()
    }

    fn build_spec(state: &PrevisState, game_root: Option<&Path>, library: &Path) -> Result<LoadOrder, String> {
        if state.source_kind == "modbox" {
            return from_modbox_profile(library, &state.modbox_profile_id).map_err(|e| e.to_string());
        }
        if state.source_kind == "mo2" {
            if state.mo2_profile_dir.is_empty() {
                return Err("choose an MO2 profile folder".into());
            }
            let profile = Path::new(&state.mo2_profile_dir);
            let instance = profile.parent().and_then(Path::parent).unwrap_or(Path::new("."));
            let Some(root) = game_root.map(Path::to_path_buf).or_else(|| mo2_game_path(instance)) else {
                return Err(format!("no game folder given and {} has no gamePath", instance.join("ModOrganizer.ini").display()));
            };
            return from_mo2_profile(profile, &root).map_err(|e| e.to_string());
        }
        if state.plugin_path.is_empty() {
            return Err("choose a plugin".into());
        }
        let Some(root) = game_root else { return Err("set the Fallout 4 folder in Settings > Paths".into()) };
        let against: Vec<PathBuf> = state.against_paths().iter().map(PathBuf::from).collect();
        from_plugin(Path::new(&state.plugin_path), root, &against).map_err(|e| e.to_string())
    }

    fn begin(&mut self, message: &str) {
        let s = &mut self.state;
        s.error_message.clear();
        s.build_log.clear();
        s.build_result = None;
        s.running = true;
        s.progress_frac = 0.0;
        s.progress_msg = message.into();
    }

    pub fn start_check(&mut self) {
        if self.state.running {
            return;
        }
        self.begin("reading load order");
        let s = &self.state;
        let mut options = json!({
            "ignore_base_only": !s.include_base_conflicts,
            "restore_disabled": s.restore_disabled,
            "rebuild_all": s.scope == "all",
        });
        if s.unprecombined_enabled {
            options["unprecombined_threshold"] = json!(s.unprecombined_threshold.max(0));
        }
        if s.single_plugin() && s.scope == "plugin" {
            options["rebuild_plugin"] = json!(file_name(&s.plugin_path));
        }
        let source = PrevisState {
            source_kind: s.source_kind.clone(),
            mo2_profile_dir: s.mo2_profile_dir.clone(),
            modbox_profile_id: s.modbox_profile_id.clone(),
            plugin_path: s.plugin_path.clone(),
            against: s.against.clone(),
            ..PrevisState::default()
        };
        let (game_root, library, tx) = (self.game_root.clone(), self.library(), self.tx.clone());
        self.thread = Some(std::thread::spawn(move || {
            let run = || -> Result<CheckReport, String> {
                let spec = Self::build_spec(&source, game_root.as_deref(), &library)?;
                let request: CheckRequest = serde_json::from_value(spec.request(options)).map_err(|e| e.to_string())?;
                let _ = tx.send(Msg::Spec(spec));
                let progress = |stage: &str, done: usize, total: usize| {
                    let index = match stage {
                        "loading plugins" => 0.0,
                        "indexing previsbine assets" => 1.0,
                        _ => 2.0,
                    };
                    let part = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                    let _ = tx.send(Msg::Progress(stage.into(), (index + part) / 3.0));
                };
                previs_native::worker_pool(None).install(|| check(&request, &progress)).map_err(|e| e.to_string())
            };
            let _ = tx.send(match run() {
                Ok(report) => Msg::Done(Box::new(report)),
                Err(e) => Msg::Error(e),
            });
        }));
    }

    /// Cells whose precombines are rebuilt, and every CELL the patch build copies.
    pub fn rebuild_counts(&self) -> (usize, usize) {
        self.state.report.as_ref().map_or((0, 0), |r| {
            let (precombine, seed) = select_cells(r);
            (precombine.len(), seed.len())
        })
    }

    pub fn start_build(&mut self) {
        let (Some(spec), Some(report)) = (&self.spec, &self.state.report) else { return };
        if self.state.running {
            return;
        }
        if self.state.output_dir.is_empty() {
            self.state.error_message = "choose an output folder for the patch".into();
            return;
        }
        let order = LoadOrderSpec { plugins: spec.plugins.clone(), data_sources: spec.data_sources(), base_plugins: spec.base_plugins.clone() };
        let report = report.clone();
        let today = chrono::Local::now().date_naive();
        let date = match pack_generation_date(chrono::Datelike::year(&today), chrono::Datelike::month(&today), chrono::Datelike::day(&today)) {
            Ok(date) => date,
            Err(e) => {
                self.state.error_message = e.to_string();
                return;
            }
        };
        self.begin("building patch");
        let s = &self.state;
        let output = PathBuf::from(&s.output_dir);
        let mut work_name = output.file_name().unwrap_or_default().to_os_string();
        work_name.push("-work");
        let against = s.against_paths();
        let required_masters: Vec<String> = if against.is_empty() {
            Vec::new()
        } else {
            against.iter().map(|p| file_name(p)).chain([file_name(&s.plugin_path)]).collect()
        };
        let patch_name = match s.patch_name.trim() {
            "" => s.default_patch_name(DEFAULT_PATCH_NAME),
            name => name.to_string(),
        };
        let options = BuildOptions {
            work_dir: output.with_file_name(work_name),
            patch_name,
            into_plugin: s.stamps_plugin().then(|| PathBuf::from(&s.plugin_path)),
            pack: s.pack,
            required_masters,
            plugin_type: s.plugin_type.clone(),
            workers: None,
            small_model_cull: s.small_model_cull,
            outdoor_gates: false,
            date,
        };
        let tx = self.tx.clone();
        self.thread = Some(std::thread::spawn(move || {
            let log_tx = tx.clone();
            let log = move |message: &str| {
                let _ = log_tx.send(Msg::Log(message.into()));
            };
            let _ = tx.send(match build_patch(&order, &report, &output, &options, &log) {
                Ok(result) => {
                    let text = |p: &Option<PathBuf>| p.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                    let outcome = result.patch_outcome.as_ref();
                    Msg::Built(BuildSummary {
                        patch: text(&result.patch),
                        archive: text(&result.archive),
                        cells: outcome.map(|o| o.cells.clone()).unwrap_or_default(),
                        unchanged: outcome.map(|o| o.unchanged.clone()).unwrap_or_default(),
                        added: outcome.map(|o| o.added_cells.clone()).unwrap_or_default(),
                        skipped: result.skipped().iter().map(|c| (c.form_key.clone(), c.reason.clone())).collect(),
                        after: result.recheck.as_ref().map(|r| r.summary.clone()),
                    })
                }
                Err(e) => Msg::Error(e.to_string()),
            });
        }));
    }

    pub fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            let s = &mut self.state;
            match msg {
                Msg::Spec(spec) => {
                    s.load_order_label = spec.label.clone();
                    s.plugins = spec.plugins.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
                    self.spec = Some(spec);
                }
                Msg::Log(line) => s.build_log.push(line),
                Msg::Built(summary) => {
                    s.build_result = Some(summary);
                    (s.progress_msg, s.progress_frac) = ("patch built".into(), 1.0);
                    s.running = false;
                }
                Msg::Progress(stage, fraction) => (s.progress_msg, s.progress_frac) = (stage, fraction),
                Msg::Done(report) => {
                    s.report = Some(*report);
                    s.selected_cell.clear();
                    s.selected_cluster.clear();
                    (s.progress_msg, s.progress_frac) = ("done".into(), 1.0);
                    s.running = false;
                }
                Msg::Error(e) => {
                    s.error_message = e;
                    s.progress_msg.clear();
                    s.running = false;
                }
            }
        }
    }

    pub fn selected_cell(&self) -> Option<&CellReport> {
        let report = self.state.report.as_ref()?;
        if self.state.selected_cell.is_empty() {
            return None;
        }
        report.cells.iter().find(|c| c.form_key == self.state.selected_cell)
    }

    pub fn cluster(&self, form_key: &str) -> Option<&ClusterReport> {
        let report = self.state.report.as_ref()?;
        if form_key.is_empty() {
            return None;
        }
        report.clusters.iter().find(|c| c.form_key == form_key)
    }

    /// Waits up to 2 s for a running check or build (neither can be cancelled), then detaches it.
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
