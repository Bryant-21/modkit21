use std::path::Path;

use serde_json::{Map, Value, json};
use world_renderer_native::extract::load_worldspace;
use world_renderer_native::model::{
    CameraQuery, CellBounds, OfflineRenderJob, RenderSettings, Report, SupportedGame, Warning, WorldScene, WorldSession,
    WorldSessionConfig,
};
use world_renderer_native::{offline, query, records};

pub const GAMES: [&str; 6] = ["fo4", "fo76", "skyrimse", "fnv", "fo3", "oblivion"];

pub struct WorldViewerState {
    pub game: String,
    pub plugin_paths: Vec<String>,
    pub data_paths: Vec<String>,
    pub archive_paths: Vec<String>,
    pub worldspace: String,
    pub bounds: CellBounds,
    pub settings: RenderSettings,
    pub selected_instance_id: Option<u64>,
    pub selected_report: Option<Report>,
    pub last_report: Option<Report>,
    pub stats_report: Option<Report>,
    pub visible_report: Option<Report>,
    pub worldspaces: Vec<String>,
    pub warnings: Vec<Warning>,
    pub error_message: String,
    pub render_output_path: String,
    pub render_width: i32,
    pub render_height: i32,
}

impl Default for WorldViewerState {
    fn default() -> Self {
        Self {
            game: "fo4".into(),
            plugin_paths: Vec::new(),
            data_paths: Vec::new(),
            archive_paths: Vec::new(),
            worldspace: String::new(),
            bounds: CellBounds::default(),
            settings: RenderSettings::default(),
            selected_instance_id: None,
            selected_report: None,
            last_report: None,
            stats_report: None,
            visible_report: None,
            worldspaces: Vec::new(),
            warnings: Vec::new(),
            error_message: String::new(),
            render_output_path: "world_view.png".into(),
            render_width: 1280,
            render_height: 720,
        }
    }
}

pub struct ViewportSummary {
    pub loaded: bool,
    pub worldspace: String,
    pub bounds: CellBounds,
    pub counts: Vec<(String, u64)>,
    pub timings_ms: Vec<(String, f64)>,
    pub batches: Vec<Value>,
    pub error_message: String,
}

#[derive(Default)]
pub struct WorldViewerApp {
    pub state: WorldViewerState,
    /// `ToolkitSettings.paths` (per-game path objects) captured when the workspace was built.
    pub game_paths: Map<String, Value>,
    pub session: Option<WorldSession>,
    pub scene: Option<WorldScene>,
    /// Bumped whenever `scene` is replaced, so the viewport rebuilds its GPU scene.
    pub scene_serial: u64,
    /// Set by "Render Current View"; the viewport renders the GPU view (or the preview without a GPU).
    pub render_requested: bool,
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value.and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

fn parse_game(game: &str) -> anyhow::Result<SupportedGame> {
    let game = game.trim().to_lowercase();
    serde_json::from_value(Value::String(game.clone()))
        .map_err(|_| anyhow::anyhow!("Unsupported world renderer game: {game}"))
}

impl WorldViewerApp {
    pub fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let s = &mut self.state;
        if let Some(game) = settings.get("game").and_then(Value::as_str) {
            s.game = if game.is_empty() { "fo4".into() } else { game.to_owned() };
        }
        if let Some(v) = strings(settings.get("plugin_paths")) {
            s.plugin_paths = v;
        }
        if let Some(v) = strings(settings.get("data_paths")) {
            s.data_paths = v;
        }
        if let Some(v) = strings(settings.get("archive_paths")) {
            s.archive_paths = v;
        }
        if let Some(ws) = settings.get("worldspace").and_then(Value::as_str) {
            s.worldspace = ws.to_owned();
        }
        let int = |key: &str, current: i32| settings.get(key).and_then(Value::as_i64).map_or(current, |v| v as i32);
        s.bounds = CellBounds {
            min_x: int("min_x", s.bounds.min_x),
            min_y: int("min_y", s.bounds.min_y),
            max_x: int("max_x", s.bounds.max_x),
            max_y: int("max_y", s.bounds.max_y),
        };
    }

    pub fn collect_settings(&self) -> Map<String, Value> {
        let s = &self.state;
        let Value::Object(map) = json!({
            "game": s.game,
            "plugin_paths": s.plugin_paths,
            "data_paths": s.data_paths,
            "archive_paths": s.archive_paths,
            "worldspace": s.worldspace,
            "min_x": s.bounds.min_x,
            "min_y": s.bounds.min_y,
            "max_x": s.bounds.max_x,
            "max_y": s.bounds.max_y,
        }) else {
            unreachable!("json! object")
        };
        map
    }

    pub fn resolve_game_paths(&self) -> Map<String, Value> {
        match self.game_paths.get(&self.state.game) {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        }
    }

    /// `state.data_paths`, then the game's data / data_dir / extracted_dir, then `<root>/Data`.
    pub fn resolved_data_paths(&self) -> Vec<String> {
        let paths = self.resolve_game_paths();
        let get = |key: &str| paths.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        let mut data_paths = self.state.data_paths.clone();
        for key in ["data", "data_dir", "extracted_dir"] {
            if let Some(path) = get(key)
                && !data_paths.contains(&path)
            {
                data_paths.push(path);
            }
        }
        if let Some(root) = get("root_dir").or_else(|| get("game_root")) {
            let data_dir = Path::new(&root).join("Data").to_string_lossy().into_owned();
            if !data_paths.contains(&data_dir) {
                data_paths.push(data_dir);
            }
        }
        data_paths
    }

    pub fn create_session(&self) -> anyhow::Result<WorldSession> {
        let data_paths = self.resolved_data_paths();
        let archive_paths =
            if self.state.archive_paths.is_empty() { data_archives(&data_paths) } else { self.state.archive_paths.clone() };
        Ok(WorldSession::from_config(WorldSessionConfig {
            game: parse_game(&self.state.game)?,
            plugin_paths: self.state.plugin_paths.clone(),
            data_paths,
            archive_paths,
        }))
    }

    pub fn load_worldspaces(&mut self) -> Vec<String> {
        if self.session.is_none() {
            match self.create_session() {
                Ok(session) => self.session = Some(session),
                Err(err) => {
                    self.record_error(err.to_string());
                    return Vec::new();
                }
            }
        }
        let session = self.session.as_ref().expect("set above");
        match records::list_worldspaces(session) {
            Ok(report) => {
                self.state.worldspaces = extract_worldspaces(&report);
                self.state.warnings = report.warnings.clone();
                self.state.last_report = Some(report);
                self.state.worldspaces.clone()
            }
            Err(err) => {
                self.record_error(err.to_string());
                Vec::new()
            }
        }
    }

    /// Loads the worldspace in a fresh session; on failure the previous session and scene stay.
    pub fn load_scene(&mut self) -> bool {
        if self.state.worldspace.is_empty() {
            self.record_error("worldspace is required".into());
            return false;
        }
        let loaded = self.create_session().and_then(|session| {
            let scene = load_worldspace(&session, &self.state.worldspace, self.state.bounds, self.state.settings.clone())?;
            Ok((session, scene))
        });
        match loaded {
            Ok((session, scene)) => {
                let stats = query::scene_stats(&scene);
                self.session = Some(session);
                self.scene = Some(scene);
                self.scene_serial += 1;
                self.state.error_message.clear();
                self.state.warnings = stats.warnings.clone();
                self.state.last_report = Some(stats.clone());
                self.state.stats_report = Some(stats);
                true
            }
            Err(err) => {
                self.record_error(err.to_string());
                false
            }
        }
    }

    pub fn query_visible(&mut self) -> Option<Report> {
        let scene = self.scene.as_ref()?;
        let report = query::query_visible(scene, CameraQuery::default(), self.state.settings.clone());
        self.state.warnings = report.warnings.clone();
        self.state.visible_report = Some(report.clone());
        self.state.last_report = Some(report.clone());
        Some(report)
    }

    pub fn viewport_summary(&mut self) -> ViewportSummary {
        let report = if self.scene.is_some() { self.query_visible() } else { self.state.visible_report.clone() };
        let report = report.or_else(|| self.state.stats_report.clone().or_else(|| self.state.last_report.clone()));
        let (counts, timings_ms, batches) = match &report {
            Some(r) => (
                r.counts.iter().map(|(k, v)| (k.clone(), *v)).collect(),
                r.timings_ms.iter().map(|(k, v)| (k.clone(), *v)).collect(),
                r.data.get("batches").and_then(Value::as_array).cloned().unwrap_or_default(),
            ),
            None => Default::default(),
        };
        ViewportSummary {
            loaded: self.scene.is_some(),
            worldspace: self.state.worldspace.clone(),
            bounds: self.state.bounds,
            counts,
            timings_ms,
            batches,
            error_message: self.state.error_message.clone(),
        }
    }

    pub fn select_instance(&mut self, instance_id: Option<u64>) {
        self.state.selected_instance_id = instance_id;
        let (Some(scene), Some(id)) = (&self.scene, instance_id) else {
            self.state.selected_report = None;
            return;
        };
        let report = query::inspect_instance(scene, id);
        self.state.warnings = report.warnings.clone();
        self.state.last_report = Some(report.clone());
        self.state.selected_report = Some(report);
    }

    pub fn render_current_view(&mut self) -> Option<Report> {
        let Some(scene) = &self.scene else {
            self.record_error("no world scene is loaded".into());
            return None;
        };
        let job = OfflineRenderJob {
            output_path: self.state.render_output_path.clone(),
            width: self.state.render_width.max(1) as u32,
            height: self.state.render_height.max(1) as u32,
            camera: None,
            settings: None,
        };
        match offline::render_world_scene_offscreen(scene, &job) {
            Ok(report) => {
                self.state.warnings = report.warnings.clone();
                self.state.last_report = Some(report.clone());
                Some(report)
            }
            Err(err) => {
                self.record_error(err.to_string());
                None
            }
        }
    }

    pub fn cleanup(&mut self) {
        self.scene = None;
        self.session = None;
        self.scene_serial += 1;
    }

    fn record_error(&mut self, message: String) {
        self.state.warnings.push(Warning { code: "world_viewer_error".into(), message: message.clone() });
        self.state.error_message = message;
    }
}

/// The BA2/BSA archives directly in the data folders, in name order, so packed meshes and textures resolve
/// without settings entries.
pub fn data_archives(data_paths: &[String]) -> Vec<String> {
    let mut archives = Vec::new();
    for dir in data_paths {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut found: Vec<String> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ba2") || e.eq_ignore_ascii_case("bsa")))
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        found.sort();
        archives.extend(found);
    }
    archives
}

/// Names from `data.worldspaces` (strings, or objects by editor_id / id / name).
pub fn extract_worldspaces(report: &Report) -> Vec<String> {
    let items = report.data.get("worldspaces").and_then(Value::as_array).cloned().unwrap_or_default();
    items
        .iter()
        .filter_map(|item| match item {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => ["editor_id", "id", "name"]
                .iter()
                .find_map(|k| o.get(*k).filter(|v| !v.is_null() && v.as_str() != Some("")))
                .map(mk_core::py_json::py_str),
            _ => None,
        })
        .filter(|s| !s.is_empty())
        .collect()
}
