use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use dear_app::imgui::Ui;
use log::Level;
use mk_core::settings::{Fo4InstallChoice, ToolkitSettings};
use serde_json::{Map, Value};

use crate::mod_info::{ModKind, read_mod_game};
use crate::mod_settings::{self, ModSettings};
use crate::progress::progress_fraction_from_line;
use crate::runner::{FnRunner, Work};
use crate::settings;

pub const PROGRESS_LINE_LIMIT: usize = 3;

pub type OnDone = Box<dyn FnOnce(&mut ModBuilderApp)>;

#[derive(Debug, Clone, PartialEq)]
pub struct ModEntry {
    pub name: String,
    pub kind: ModKind,
    pub deployed: bool,
}

pub struct ModBuilderApp {
    pub project_root: PathBuf,
    pub mods_dir: PathBuf,
    pub toolkit: Option<ToolkitSettings>,
    /// `workspaces.mod_builder`; the shell reads it back through `collect_settings` and saves it.
    pub ws: Map<String, Value>,
    /// What the shell's settings hold for `ws`; `sync_settings` writes `ws` back only when it differs.
    pub synced_ws: Map<String, Value>,

    pub runner: Option<FnRunner>,
    pub running: bool,
    on_done: Option<OnDone>,
    pub last_runner_exit_code: Option<i32>,

    pub mods: Vec<ModEntry>,
    pub mod_ignored: BTreeSet<String>,
    pub mod_display: HashMap<String, (String, [f32; 4])>,
    pub selected: usize,
    pub mod_filter_text: String,
    pub info_text: String,

    pub ms: ModSettings,
    pub move_archives: bool,
    pub fo4_install_idx: usize,
    pub fo4_install_choices: Vec<Fo4InstallChoice>,

    pub current_mod_version: String,
    pub release_version: String,
    pub next_version: String,
    pub release_notes: String,

    pub loading_label: String,
    pub progress_fraction: Option<f64>,
    pub progress_message: String,
    pub progress_lines: Vec<String>,

    pub release_log: Vec<(Level, String)>,
    pub release_active: bool,
    pub release_error_popup_open: bool,
    pub release_error_message: String,
    pub release_archive_backup_dir: Option<PathBuf>,
    /// Release and Publish: the changelog to post. After the release comes the Nexus plan, then the confirm popup.
    pub publish_after_release: Option<String>,
    pub nexus_confirm: Option<crate::actions::nexus::NexusConfirm>,
    pub nexus_confirm_popup_open: bool,

    pub validation_errors: Vec<String>,
    pub validation_errors_popup_open: bool,

    pub new_mod_name: String,
    pub create_plugin_type_idx: usize,
    pub create_git_repo: bool,

    pub import_src_idx: usize,
    pub migrate_src_dir: String,
    pub migrate_name_override: String,
    pub migrate_add_prefix: bool,
    pub migrate_game_idx: usize,
    pub migrate_git_repo: bool,

    pub addon_registry_entries: Vec<(u64, crate::addon_registry::Info)>,
    pub addon_registry_selected: Option<u64>,
    pub addon_registry_status: String,
    pub addon_registry_needs_refresh: bool,

    pub delete_popup_open: bool,
    pub delete_also_gitea: bool,
    pub delete_also_addon_nodes: bool,
    /// AddonNode allocations of `delete_addon_count_mod`, counted once per popup.
    pub delete_addon_count: Option<usize>,
    pub delete_addon_count_mod: String,
}

impl Default for ModBuilderApp {
    fn default() -> Self {
        Self::blank(mk_core::paths::AppPaths::discover().app_root().to_path_buf(), None)
    }
}

impl ModBuilderApp {
    pub fn blank(project_root: PathBuf, toolkit: Option<ToolkitSettings>) -> Self {
        let ws = toolkit.as_ref().map(|s| s.get_workspace_settings(settings::WORKSPACE_ID)).unwrap_or_default();
        Self {
            mods_dir: project_root.join("mods"),
            project_root,
            move_archives: settings::move_archives(&ws),
            toolkit,
            synced_ws: ws.clone(),
            ws,
            runner: None,
            running: false,
            on_done: None,
            last_runner_exit_code: None,
            mods: Vec::new(),
            mod_ignored: BTreeSet::new(),
            mod_display: HashMap::new(),
            selected: 0,
            mod_filter_text: String::new(),
            info_text: "No mod selected".into(),
            ms: ModSettings::default(),
            fo4_install_idx: 0,
            fo4_install_choices: Vec::new(),
            current_mod_version: String::new(),
            release_version: String::new(),
            next_version: String::new(),
            release_notes: String::new(),
            loading_label: String::new(),
            progress_fraction: None,
            progress_message: String::new(),
            progress_lines: Vec::new(),
            release_log: Vec::new(),
            release_active: false,
            release_error_popup_open: false,
            release_error_message: String::new(),
            release_archive_backup_dir: None,
            publish_after_release: None,
            nexus_confirm: None,
            nexus_confirm_popup_open: false,
            validation_errors: Vec::new(),
            validation_errors_popup_open: false,
            new_mod_name: String::new(),
            create_plugin_type_idx: 2,
            create_git_repo: true,
            import_src_idx: 0,
            migrate_src_dir: String::new(),
            migrate_name_override: String::new(),
            migrate_add_prefix: true,
            migrate_game_idx: 0,
            migrate_git_repo: true,
            addon_registry_entries: Vec::new(),
            addon_registry_selected: None,
            addon_registry_status: "Registry not loaded".into(),
            addon_registry_needs_refresh: true,
            delete_popup_open: false,
            delete_also_gitea: false,
            delete_also_addon_nodes: true,
            delete_addon_count: None,
            delete_addon_count_mod: String::new(),
        }
    }

    pub fn new(project_root: PathBuf, toolkit: Option<ToolkitSettings>) -> Self {
        let mut app = Self::blank(project_root, toolkit);
        app.refresh_fo4_install_choices();
        app.refresh_mods();
        app
    }

    pub fn set_toolkit_settings(&mut self, toolkit: ToolkitSettings) {
        self.toolkit = Some(toolkit);
        self.refresh_fo4_install_choices();
    }

    pub fn apply_workspace_settings(&mut self, ws: &Map<String, Value>) {
        self.ws = ws.clone();
        // The shell injects the index list for tools that read it; the builder does not, and must not persist it.
        self.ws.remove("indexes");
        self.synced_ws = self.ws.clone();
        self.move_archives = settings::move_archives(&self.ws);
    }

    pub fn mod_prefix(&self) -> String {
        self.toolkit.as_ref().map(|s| s.mod_prefix.clone()).unwrap_or_default()
    }

    pub fn active_game(&self) -> String {
        self.toolkit.as_ref().map_or_else(|| "fo4".to_string(), |s| s.get_active_game().to_string())
    }

    pub fn archive_max_size_gb(&self) -> f64 {
        settings::archive_max_size_gb(&self.ws)
    }

    pub fn set_archive_max_size_gb(&mut self, value: f64) {
        settings::set_archive_max_size_gb(&mut self.ws, value);
    }

    pub fn set_move_archives(&mut self, value: bool) {
        self.move_archives = value;
        settings::set_move_archives(&mut self.ws, value);
    }

    pub fn asset_workers(&self) -> usize {
        settings::asset_workers(&self.ws)
    }

    pub fn set_asset_workers(&mut self, value: i64) {
        settings::set_asset_workers(&mut self.ws, value);
    }

    pub fn selected_entry(&self) -> Option<&ModEntry> {
        self.mods.get(self.selected)
    }

    /// `""` when nothing is selected.
    pub fn selected_mod(&self) -> &str {
        self.selected_entry().map_or("", |e| e.name.as_str())
    }

    pub fn selected_kind(&self) -> ModKind {
        self.selected_entry().map_or(ModKind::Mod, |e| e.kind)
    }

    pub fn selected_mod_dir(&self) -> Option<PathBuf> {
        self.selected_entry().map(|e| self.mods_dir.join(&e.name))
    }

    pub fn selected_xse_src_dir(&self) -> Option<PathBuf> {
        self.selected_entry().filter(|e| e.kind.has_xse()).map(|e| self.mods_dir.join(&e.name))
    }

    pub fn selected_mod_has_git_repo(&self) -> bool {
        self.selected_mod_dir().is_some_and(|dir| dir.join(".git").is_dir())
    }

    pub fn mod_game(&self) -> String {
        match self.selected_mod_dir() {
            Some(dir) => read_mod_game(&dir, &self.active_game()),
            None => self.active_game(),
        }
    }

    pub fn has_creation_kit(&self) -> bool {
        let game = self.mod_game();
        game == "fo4"
            && self
                .resolve_game_data_path(&game)
                .is_ok_and(|data| data.parent().unwrap_or(Path::new("")).join("CreationKit.exe").is_file())
    }

    pub fn refresh_fo4_install_choices(&mut self) {
        self.fo4_install_choices = settings::fo4_install_choices(self.toolkit.as_ref());
        if self.fo4_install_idx >= self.fo4_install_choices.len() {
            self.fo4_install_idx = 0;
        }
    }

    pub fn selected_fo4_install_root(&self) -> Option<String> {
        let idx = self.fo4_install_idx;
        (idx > 0).then(|| self.fo4_install_choices.get(idx)).flatten().map(|c| c.root_dir.clone()).filter(|r| !r.is_empty())
    }

    pub fn resolve_game_data_path(&self, game: &str) -> Result<PathBuf, String> {
        settings::resolve_game_data_dir(self.toolkit.as_ref(), game, self.selected_fo4_install_root().as_deref())
    }

    pub fn resolve_game_dir_path(&self, game: &str) -> Result<PathBuf, String> {
        settings::resolve_game_dir(self.toolkit.as_ref(), game, self.selected_fo4_install_root().as_deref())
    }

    /// Where `game`'s mods are deployed (the deploy folder in folder mode), or `None` when not configured.
    pub fn game_data_path_for_game(&self, game: &str) -> Option<PathBuf> {
        if self.ms.deploy_to_mo2 {
            let dir = self.ms.mo2_deploy_dir.trim();
            return (!dir.is_empty()).then(|| PathBuf::from(dir));
        }
        self.resolve_game_data_path(game).ok()
    }

    pub fn resolve_deploy_data_path(&self, game: &str) -> Result<PathBuf, String> {
        if self.ms.deploy_to_mo2 {
            let dir = self.ms.mo2_deploy_dir.trim();
            if dir.is_empty() {
                return Err("Deploy folder is not set".into());
            }
            return Ok(PathBuf::from(dir));
        }
        self.resolve_game_data_path(game)
    }

    /// The deploy folder plus the additional ones (folder mode only), absolute and without duplicates.
    pub fn resolve_deploy_data_paths(&self, game: &str) -> Result<Vec<PathBuf>, String> {
        let mut paths = vec![self.resolve_deploy_data_path(game)?];
        if self.ms.deploy_to_mo2 {
            paths.extend(self.ms.additional_deploy_dirs.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).map(PathBuf::from));
        }
        let mut unique: Vec<PathBuf> = Vec::new();
        for path in paths {
            let path = std::path::absolute(&path).unwrap_or(path);
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        Ok(unique)
    }

    pub fn gitea_env(&self, init_git: bool, game_override: Option<&str>) -> Option<Map<String, Value>> {
        let game = game_override.map_or_else(|| self.active_game(), str::to_string);
        settings::gitea_env(self.toolkit.as_ref(), init_git, &game)
    }

    pub fn load_mod_settings(&mut self) {
        self.ms = self.selected_mod_dir().map(|dir| mod_settings::load(&dir)).unwrap_or_default();
    }

    pub fn save_mod_settings(&self) {
        if let Some(dir) = self.selected_mod_dir() {
            mod_settings::save(&dir, &self.ms);
        }
    }

    /// Logs under `toolkit.mod_builder`; while a release runs, also into the release log.
    pub fn log(&mut self, level: Level, message: impl Into<String>) {
        let message = message.into();
        log::log!(target: "toolkit.mod_builder", level, "{message}");
        if self.release_active {
            self.release_log.push((level, message));
        }
    }

    pub fn reset_progress_state(&mut self, label: &str) {
        self.loading_label = label.to_string();
        self.progress_fraction = None;
        self.progress_message = "Starting...".into();
        self.progress_lines.clear();
    }

    pub fn record_progress_line(&mut self, line: &str) {
        let message = line.trim();
        if message.is_empty() {
            return;
        }
        self.progress_message = message.to_string();
        self.progress_lines.push(message.to_string());
        let excess = self.progress_lines.len().saturating_sub(PROGRESS_LINE_LIMIT);
        self.progress_lines.drain(..excess);
        if let Some(fraction) = progress_fraction_from_line(message) {
            self.progress_fraction = Some(fraction);
        }
    }

    /// Starts `work` on a worker thread unless one is already running; `on_done` runs on the UI thread after it.
    pub fn run_fn(&mut self, work: Work, on_done: Option<OnDone>, description: &str) {
        if self.running {
            self.log(Level::Warn, "A command is already running.");
            return;
        }
        self.running = true;
        self.reset_progress_state(if description.is_empty() { "Working..." } else { description });
        self.validation_errors.clear();
        self.on_done = on_done;
        if !description.is_empty() {
            self.log(Level::Info, format!("> {description}"));
        }
        self.runner = Some(FnRunner::start(work));
    }

    /// Call once per frame.
    pub fn poll_runner(&mut self) {
        let Some(runner) = self.runner.as_mut() else { return };
        let mut lines = runner.drain();
        let finished = runner.finished();
        if finished.is_some() {
            lines.extend(runner.drain());
        }
        for line in lines {
            self.record_progress_line(&line);
            if let Some(error) = line.strip_prefix("VALIDATION_ERROR:") {
                self.validation_errors.push(error.trim().to_string());
                self.log(Level::Warn, line);
            } else if line.starts_with("WARNING:") {
                self.log(Level::Warn, line);
            } else if line.starts_with("ERROR:") {
                self.log(Level::Error, line);
            } else {
                self.log(Level::Info, line);
            }
        }
        let Some(exit_code) = finished else { return };
        self.last_runner_exit_code = Some(exit_code);
        if exit_code == 0 {
            self.log(Level::Info, "Done.");
        } else {
            self.log(Level::Error, format!("Failed (exit code {exit_code})"));
        }
        if !self.validation_errors.is_empty() {
            self.validation_errors_popup_open = true;
        }
        self.running = false;
        self.loading_label.clear();
        self.runner = None;
        self.refresh_deployed_state();
        self.refresh_mod_display(true);
        self.on_mod_changed();
        if let Some(on_done) = self.on_done.take() {
            on_done(self);
        }
    }

    pub fn cancel_runner(&mut self) {
        if let Some(runner) = &self.runner {
            runner.cancel();
        }
    }

    pub fn draw_main(&mut self, ui: &Ui) {
        ui.text_disabled(&self.info_text);
        ui.separator();
        if let Some(_bar) = ui.tab_bar("##mod_tabs") {
            use crate::tabs::Tab;
            for (label, tab) in [
                ("Create", Tab::Create),
                ("Deploy", Tab::Deploy),
                ("Addon Registry", Tab::AddonRegistry),
                ("Import", Tab::Import),
                ("Release", Tab::Release),
                ("Utils", Tab::Utils),
                ("Migrate", Tab::Migrate),
            ] {
                if let Some(_item) = ui.tab_item(label) {
                    crate::tabs::draw(tab, self, ui);
                }
            }
        }
        crate::popups::draw(self, ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn app_with_mods(root: &Path, names: &[&str]) -> ModBuilderApp {
        let mut app = ModBuilderApp::blank(root.to_path_buf(), None);
        for name in names {
            std::fs::create_dir_all(root.join("mods").join(name)).unwrap();
            app.mods.push(ModEntry { name: name.to_string(), kind: ModKind::Mod, deployed: false });
        }
        app
    }

    fn toolkit(dir: &Path, workspace: Value) -> ToolkitSettings {
        let mut settings = ToolkitSettings::from_path(dir.join("s.json"), dir.join("e.json"));
        settings.set_workspace_settings("mod_builder", workspace.as_object().unwrap().clone());
        settings
    }

    #[test]
    fn multiple_deploy_folders_persist_and_deduplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = app_with_mods(t, &["B21_Test"]);
        app.ms.deploy_to_mo2 = true;
        app.ms.mo2_deploy_dir = t.join("First").display().to_string();
        app.ms.additional_deploy_dirs =
            vec![t.join("Second").display().to_string(), String::new(), t.join("First").display().to_string()];
        app.save_mod_settings();
        app.ms.additional_deploy_dirs.clear();
        app.load_mod_settings();
        let want = vec![t.join("First"), t.join("Second")];
        assert_eq!(app.resolve_deploy_data_paths("fo4").unwrap(), want);
        assert_eq!(app.resolve_deploy_data_paths("sse").unwrap(), want);
        app.ms.deploy_to_mo2 = false;
        let mut settings = ToolkitSettings::from_path(t.join("s.json"), t.join("e.json"));
        settings.paths.insert("fo4".into(), json!({"root_dir": t.join("Game").display().to_string()}));
        app.toolkit = Some(settings);
        assert_eq!(app.resolve_deploy_data_paths("fo4").unwrap(), vec![t.join("Game").join("Data")]);
    }

    #[test]
    fn deploy_folders_survive_restart_per_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let old_global = json!({"deploy_to_mo2": true, "mo2_deploy_dir": t.join("OldGlobalTarget").display().to_string()});
        let mut app = app_with_mods(t, &["B21_A", "B21_B"]);
        app.toolkit = Some(toolkit(t, old_global.clone()));
        for index in 0..2 {
            app.selected = index;
            app.load_mod_settings();
            assert!(!app.ms.deploy_to_mo2);
            assert_eq!(app.ms.mo2_deploy_dir, "");
            app.ms.deploy_to_mo2 = true;
            app.ms.mo2_deploy_dir = t.join(app.selected_mod()).display().to_string();
            app.save_mod_settings();
        }
        let mut restarted = ModBuilderApp::blank(t.to_path_buf(), Some(toolkit(t, old_global)));
        restarted.mods = app.mods.clone();
        for index in 0..2 {
            restarted.selected = index;
            restarted.load_mod_settings();
            assert!(restarted.ms.deploy_to_mo2);
            assert_eq!(restarted.resolve_deploy_data_path("fo4").unwrap(), t.join(restarted.selected_mod()));
        }
    }

    fn fo4_app(t: &Path, idx: usize) -> ModBuilderApp {
        let mut settings = ToolkitSettings::from_path(t.join("s.json"), t.join("e.json"));
        settings.paths.insert("fo4".into(), json!({"root_dir": t.join("FO4").display().to_string()}));
        settings.paths.insert("skyrimse".into(), json!({"root_dir": t.join("Skyrim").display().to_string()}));
        let mut app = ModBuilderApp::blank(t.to_path_buf(), Some(settings));
        app.fo4_install_choices = vec![
            Fo4InstallChoice { label: "Primary install".into(), root_dir: t.join("FO4").display().to_string(), primary: true },
            Fo4InstallChoice { label: "NextGen".into(), root_dir: t.join("FO4NG").display().to_string(), primary: false },
        ];
        app.fo4_install_idx = idx;
        app
    }

    #[test]
    fn fo4_install_selection_drives_game_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let app = fo4_app(t, 1);
        assert_eq!(app.resolve_game_data_path("fo4").unwrap(), t.join("FO4NG").join("Data"));
        assert_eq!(app.resolve_deploy_data_path("fo4").unwrap(), t.join("FO4NG").join("Data"));
        assert_eq!(app.resolve_game_dir_path("fo4").unwrap(), t.join("FO4NG"));
        assert_eq!(app.resolve_game_data_path("skyrimse").unwrap(), t.join("Skyrim").join("Data"));
        assert_eq!(fo4_app(t, 0).resolve_game_data_path("fo4").unwrap(), t.join("FO4").join("Data"));

        let mut bare = ModBuilderApp::blank(t.to_path_buf(), None);
        bare.refresh_fo4_install_choices();
        assert!(bare.fo4_install_choices.is_empty());
        assert_eq!(bare.selected_fo4_install_root(), None);
    }

    #[test]
    fn mo2_deploy_folder_replaces_only_the_deploy_path() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = fo4_app(t, 0);
        let mo2 = t.join("ModOrganizer").join("mods").join("SeventySix");
        app.ms.deploy_to_mo2 = true;
        app.ms.mo2_deploy_dir = mo2.display().to_string();
        assert_eq!(app.resolve_game_data_path("fo4").unwrap(), t.join("FO4").join("Data"));
        assert_eq!(app.resolve_deploy_data_path("fo4").unwrap(), mo2);
        assert_eq!(app.resolve_game_dir_path("fo4").unwrap(), t.join("FO4"));
        app.ms.mo2_deploy_dir = "  ".into();
        assert_eq!(app.resolve_deploy_data_path("fo4").unwrap_err(), "Deploy folder is not set");
    }

    #[test]
    fn run_fn_streams_lines_validation_errors_and_on_done() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        app.release_active = true;
        app.run_fn(
            Box::new(|emit| {
                emit("VALIDATION_ERROR: bad record");
                emit("[1/1] step");
                Err("boom".into())
            }),
            Some(Box::new(|app: &mut ModBuilderApp| app.release_notes = "called".into())),
            "Testing",
        );
        assert!(app.running);
        app.run_fn(Box::new(|_| Ok(())), None, "second");
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.running {
            app.poll_runner();
            assert!(Instant::now() < deadline, "runner hung");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.last_runner_exit_code, Some(1));
        assert_eq!(app.validation_errors, ["bad record"]);
        assert!(app.validation_errors_popup_open);
        assert_eq!(app.release_notes, "called");
        let messages: Vec<&str> = app.release_log.iter().map(|(_, m)| m.as_str()).collect();
        assert_eq!(
            messages,
            ["> Testing", "A command is already running.", "VALIDATION_ERROR: bad record", "[1/1] step", "ERROR: boom", "Failed (exit code 1)"]
        );
        assert_eq!(app.release_log[2].0, Level::Warn);
    }
}
