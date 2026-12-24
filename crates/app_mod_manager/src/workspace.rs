//! Two docked pages (Library, Settings) plus the workflow window.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use mod_manager::controller::{Controller, JobState};
use mod_manager::download_scheduler::Selector;
use mod_manager::host::HostPaths;
use mod_manager::nexus::parse_nxm;
use serde_json::{Map, Value};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{Background, ExitVote, InitCx, Workspace};
use ui_kit::dear_app::imgui::{FocusedFlags, Ui, sys};
use ui_kit::image_inspector::TextureRegistry;

use crate::ctx::Ctx;
use crate::library_page::LibraryPage;
use crate::nav::{Dialog, Nav, NavRequest, Page};
use crate::prefs::{self, Prefs};
use crate::shared::Shared;
use crate::shortcuts::Shortcuts;
use crate::testing::record;
use crate::toolbar::{ToolbarRequest, menu_item};

pub const LIBRARY: &str = "Library##mod_manager";
pub const SETTINGS: &str = "Settings##mod_manager";

const MENU: [(&str, Dialog); 10] = [
    ("Create game instance...", Dialog::Setup),
    ("Install package...", Dialog::Install),
    ("Inspect files", Dialog::Files),
    ("Manage owned overwrite...", Dialog::Overwrite),
    ("Profile configuration", Dialog::ProfileConfiguration),
    ("Profile backups...", Dialog::ProfileBackups),
    ("Configure executables...", Dialog::Executables),
    ("Stage profile export...", Dialog::Stage),
    ("Recovery", Dialog::Recovery),
    ("Import MO2 instance...", Dialog::Import),
];

pub struct ModManagerWorkspace {
    pub ctl: Controller,
    pub nav: Nav,
    pub shared: Shared,
    pub prefs: Prefs,
    pub keys: Shortcuts,
    pub page: LibraryPage,
    was_busy: bool,
    /// The dialog open last frame; closing one returns focus to the Library page.
    last_dialog: Dialog,
}

macro_rules! cx {
    ($self:ident) => {
        Ctx { ctl: &mut $self.ctl, nav: &mut $self.nav, shared: &mut $self.shared, prefs: &mut $self.prefs, keys: &$self.keys }
    };
}

fn focus_window(label: &str) {
    // The shell registers windows by WindowKey, so the ID is the `###` form of the full label.
    let name = std::ffi::CString::new(format!("###{label}")).expect("window names have no NUL");
    // SAFETY: inside a frame of the current context; the name outlives the call.
    unsafe { sys::igSetWindowFocus_Str(name.as_ptr()) }
}

impl ModManagerWorkspace {
    pub fn new(ctl: Controller) -> Self {
        let mut workspace = Self {
            ctl,
            nav: Nav::default(),
            shared: Shared::default(),
            prefs: Prefs::default(),
            keys: Shortcuts::default(),
            page: LibraryPage::default(),
            was_busy: false,
            last_dialog: Dialog::None,
        };
        workspace.apply_settings(&prefs::defaults());
        workspace
    }

    pub fn for_app() -> Self {
        let paths = AppPaths::discover();
        let exe = std::env::current_exe().unwrap_or_else(|_| AppPaths::exe_dir().join("ModBox21.exe"));
        Self::new(Controller::new(HostPaths::new(paths.db_dir(), paths.code_root(), exe)))
    }

    fn refresh_configured_root(&mut self, settings: &ToolkitSettings) {
        let fo4 = settings.get_game_paths("fo4");
        self.page.launcher.configured_root = fo4.get("root_dir").and_then(Value::as_str).unwrap_or_default().to_owned();
    }

    fn update(&mut self) {
        let was_busy = self.ctl.busy() || self.was_busy;
        let mut cx = cx!(self);
        crate::inbox::poll(&mut self.page.nexus, &mut cx);
        self.page.nexus.poll(&mut cx);
        self.was_busy = self.ctl.busy();
        let reviews = &self.ctl.state.reviews;
        if was_busy && !self.ctl.busy() && self.ctl.state.job_state == JobState::Completed {
            let done = match self.nav.dialog {
                Dialog::CopySources => reviews.migration_review.is_none(),
                Dialog::Install => self.ctl.state.install.prepared.is_none(),
                _ => false,
            };
            if done {
                self.nav.dialog = Dialog::None;
            }
        }
        let import = &mut self.page.import;
        if import.show_imported && !self.ctl.busy() && self.ctl.state.reviews.deleted_reimport.is_none() {
            import.show_imported = false;
            if let Some(library) = &self.ctl.library {
                self.shared.library_path = library.root().to_path_buf();
                self.prefs.library_path = library.root().display().to_string();
            }
            let completed = self.ctl.state.job_state == JobState::Completed;
            if completed || import.one_click && self.ctl.state.reviews.instance_migration.is_some() {
                self.nav.request = Some(NavRequest::Page(Page::Library));
                let mappings = self.ctl.state.reviews.import_preview.as_ref().map(|p| p.configuration["source_mappings"].clone());
                if let (true, Some(Value::Object(mappings)), Value::Object(current)) =
                    (import.one_click, mappings, &mut self.shared.source_mappings)
                {
                    current.extend(mappings);
                }
            }
            import.one_click = false;
        }
        if self.prefs.restore_library && !self.ctl.busy() {
            self.prefs.restore_library = false;
            let path = self.prefs.library_path.clone();
            let mut cx = cx!(self);
            cx.act(|c| Ok(c.open_library(&path, false)?));
        }
        let mut cx = cx!(self);
        if let Some(path) = crate::intake::poll(&mut cx) {
            self.page.prepare(&mut cx, path, "");
        }
        if self.last_dialog != Dialog::None && self.nav.dialog == Dialog::None {
            self.nav.focus_page = Page::Library;
            focus_window(LIBRARY);
        }
        self.apply_request();
        self.last_dialog = self.nav.dialog;
    }

    fn apply_request(&mut self) {
        let Some(request) = self.nav.request.take() else { return };
        let page = match request {
            NavRequest::Page(page) => {
                self.nav.dialog = Dialog::None;
                page
            }
            NavRequest::Nexus => {
                self.nav.settings_tab = "Nexus".into();
                self.nav.dialog = Dialog::None;
                Page::Settings
            }
            NavRequest::Dialog(dialog) => {
                self.nav.dialog = dialog;
                // Focusing the Library page below must not bury the dialog window it opens.
                self.page.workflow_kind = Dialog::None;
                Page::Library
            }
        };
        self.nav.page = page;
        focus_window(if page == Page::Settings { SETTINGS } else { LIBRARY });
    }

    fn open(&mut self, path: &Path) -> anyhow::Result<()> {
        let text = path.to_string_lossy();
        if text.to_lowercase().starts_with("nxm:") {
            let link = parse_nxm(&text)?;
            self.page.nexus.handle_nxm(&mut self.ctl, &mut self.nav, &link)?;
        } else {
            crate::intake::accept(&mut cx!(self), path)?;
        }
        Ok(())
    }
}

impl Workspace for ModManagerWorkspace {
    fn id(&self) -> &str {
        "mod_manager"
    }
    fn name(&self) -> &str {
        "Modlist Manager"
    }
    fn icon(&self) -> &str {
        "MODS"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        [LIBRARY, SETTINGS]
            .into_iter()
            .map(|label| DockWindow { label: label.into(), slot: DockSlot::Main, visible_by_default: true })
            .collect()
    }

    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        self.refresh_configured_root(cx.settings);
        Ok(())
    }

    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.refresh_configured_root(settings);
        false
    }

    fn draw_settings(&mut self, ui: &Ui) -> bool {
        crate::settings_page::general(ui, &mut cx!(self), &mut self.page);
        true
    }

    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        self.update();
        self.page.draw_workflow(ui, &mut cx!(self));
        if let Some(keys) = self.page.new_shortcuts.take() {
            self.keys = keys;
        }
        Ok(())
    }

    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        let page = if label == SETTINGS { Page::Settings } else { Page::Library };
        if ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS) {
            self.nav.page = page;
        }
        let mut cx = cx!(self);
        match page {
            Page::Library => self.page.draw(ui, &mut cx),
            Page::Settings => crate::settings_page::draw(ui, &mut cx, &mut self.page),
        }
        Ok(())
    }

    fn draw_menu(&mut self, ui: &Ui) {
        let menu = ui.begin_menu("Mods");
        record(ui, "Mods");
        let Some(_menu) = menu else { return };
        let idle = !self.ctl.busy() && !self.ctl.runtime_active();
        for (label, dialog) in MENU {
            if menu_item(ui, label, "", idle) {
                if dialog == Dialog::Executables {
                    self.page.toolbar.requests.push(ToolbarRequest::Executables);
                }
                self.nav.request = Some(NavRequest::Dialog(dialog));
            }
        }
        let profile = !self.ctl.state.profile_id.is_empty() && !self.ctl.busy();
        if menu_item(ui, "Create group...", "", profile) {
            self.nav.request = Some(NavRequest::Dialog(Dialog::NewGroup));
        }
        let undo = self.keys.label("mod_undo").to_owned();
        if menu_item(ui, "Undo organization", &undo, profile) {
            cx!(self).act(|c| Ok(c.undo_organization()?));
        }
        self.page.route(&mut cx!(self));
    }

    fn cleanup(&mut self) {
        self.page.nexus.cleanup();
        self.ctl.cleanup();
    }

    fn settings_defaults(&self) -> Map<String, Value> {
        prefs::defaults()
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.prefs.apply(settings, &mut self.shared, &mut self.keys, &mut self.ctl);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        let mut prefs = self.prefs.clone();
        prefs.library_path = self.shared.library_path.display().to_string();
        prefs.collect(&self.shared, &self.keys, &self.ctl)
    }

    fn user_guide(&self) -> Option<UserGuide> {
        Some(crate::guide::guide())
    }

    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        self.open(path)?;
        Ok(true)
    }

    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        let [path] = paths else {
            self.ctl.state.error = "Drop one mod archive or unpacked folder for review at a time.".into();
            return false;
        };
        match self.open(path) {
            Ok(()) => true,
            Err(error) => {
                self.ctl.state.error = error.to_string();
                log::error!(target: "toolkit.mod_manager", "{error:#}");
                false
            }
        }
    }

    fn exit_state(&self) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        (self.ctl.busy(), self.ctl.downloads_active(), format!("{:?}", self.ctl.state.job_state)).hash(&mut hasher);
        Some(hasher.finish())
    }

    fn confirm_exit(&mut self, _ui: &Ui) -> ExitVote {
        if self.ctl.downloads_active() {
            self.ctl.pause_download(&Selector::All);
            let _ = self.ctl.poll();
            return if self.ctl.downloads_active() { ExitVote::Waiting } else { ExitVote::Ready };
        }
        if self.ctl.busy() {
            self.ctl.cancel();
            let _ = self.ctl.poll();
        }
        if self.ctl.busy() { ExitVote::Waiting } else { ExitVote::Ready }
    }

    fn background(&mut self, bg: &mut Background) {
        if crate::inbox::poll(&mut self.page.nexus, &mut cx!(self)) {
            bg.switch_to = Some("mod_manager");
        }
    }

    fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        self.page.pre_frame(textures, &self.ctl);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Condition;

    fn draw(ws: &mut ModManagerWorkspace, ui: &Ui) {
        ws.draw(ui).unwrap();
        for (label, x) in [(LIBRARY, 0.0), (SETTINGS, 1300.0)] {
            ui.window(label).position([x, 0.0], Condition::Always).size([1260.0, 780.0], Condition::Always).build(|| {
                ws.draw_window(ui, label).unwrap();
            });
        }
    }

    #[test]
    fn workspace_draws_both_pages_and_routes_nav_requests() {
        let f = fixtures::seeded();
        let mut ws = ModManagerWorkspace::new(f.controller);
        let mut h = Headless::new([2600.0, 800.0]);
        h.warm(|ui| draw(&mut ws, ui));
        assert_eq!(h.all("Install").len(), 1);
        assert_eq!(h.all("General").len(), 1);
        ws.nav.request = Some(NavRequest::Nexus);
        h.frame(|ui| draw(&mut ws, ui));
        assert_eq!((ws.nav.page, ws.nav.settings_tab.as_str()), (Page::Settings, ""));
        ws.nav.request = Some(NavRequest::Dialog(Dialog::Recovery));
        h.warm(|ui| draw(&mut ws, ui));
        assert_eq!(h.all("Back to Library").len(), 1);
        let settings = ws.collect_settings();
        assert_eq!(settings["pane_ratio"], ws.settings_defaults()["pane_ratio"]);
    }

    #[test]
    fn sync_settings_refreshes_the_configured_game_root() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
        let mut ws = ModManagerWorkspace::new(fixtures::empty().controller);
        assert!(ws.page.launcher.configured_root.is_empty());
        settings.set_game_root_dir("fo4", "C:/FO4").unwrap();
        assert!(!ws.sync_settings(&mut settings));
        assert_eq!(ws.page.launcher.configured_root, "C:/FO4");
    }

    #[test]
    fn drops_need_exactly_one_path_and_exit_waits_for_jobs() {
        let f = fixtures::empty();
        let mut ws = ModManagerWorkspace::new(f.controller);
        assert!(!ws.handle_file_drop(&[PathBuf::from("a.zip"), PathBuf::from("b.zip")], [0.0, 0.0]));
        assert_eq!(ws.ctl.state.error, "Drop one mod archive or unpacked folder for review at a time.");
        assert_eq!(ws.exit_state(), ws.exit_state());
        assert_eq!(ws.user_guide().map(|g| g.window_id), Some("user_guide_mod_manager".into()));
        let mut h = Headless::new([800.0, 600.0]);
        let mut vote = None;
        h.frame(|ui| vote = Some(ws.confirm_exit(ui)));
        assert_eq!(vote, Some(ExitVote::Ready));
    }
}
