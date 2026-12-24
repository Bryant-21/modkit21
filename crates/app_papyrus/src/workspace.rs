use ui_kit::widgets::{icon_button, scaled, semantic_color, toolbar_separator};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use mk_core::game_profiles::PROFILES;
use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::addons::Addons;
use toolkit_shell::workspace::{ExitVote, InitCx, TextEditorFactory, Workspace};
use ui_kit::dear_app::imgui::{FontId, Key, NumericFormat, Ui, WindowFlags};

use crate::editor_app::{ExitAction, PapyrusEditorApp, normalize};
use crate::lsp_service::LspService;
use crate::panel_tabs::EditorTabs;
use crate::panel_tree::FileTree;
use crate::{panel_diagnostics, panel_help};

pub const FILES_LABEL: &str = "Files##papyrus";
pub const EDITOR_LABEL: &str = "Editor##papyrus";
pub const DIAGNOSTICS_LABEL: &str = "Diagnostics##papyrus";
const EXIT_POPUP: &str = "Unsaved scripts##papyrus_quit";
pub const HELP_LABEL: &str = "Help##papyrus";

const ICON_NEW: &str = "\u{f477}";
const ICON_OPEN: &str = "\u{f07c}";
const ICON_SAVE: &str = "\u{f0c7}";
const ICON_UNDO: &str = "\u{f2ea}";
const ICON_REDO: &str = "\u{f2f9}";
const ICON_FIND: &str = "\u{f002}";
const ICON_GOTO: &str = "\u{f292}";
const ICON_VIEW: &str = "\u{f034}";

const PEX_FILTERS: &[(&str, &str)] = &[
    ("Papyrus Scripts", "*.psc *.pex"),
    ("Papyrus Source", "*.psc"),
    ("Papyrus Compiled", "*.pex"),
    ("All Files", "*.*"),
];

/// Labelled script roots for the tree and the LSP: per game the install's source dir, then the configured
/// user/base dirs, then legacy `script_source_paths`; existing dirs only, no duplicates.
pub fn script_roots(settings: &ToolkitSettings) -> Vec<(String, PathBuf)> {
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    let mut add = |label: String, dir: &str| {
        let p = normalize(Path::new(dir));
        if !dir.is_empty() && p.is_dir() && !roots.iter().any(|(_, r)| *r == p) {
            roots.push((label, p));
        }
    };
    for profile in PROFILES.iter().filter(|p| p.papyrus_source_subpath.is_some()) {
        if let Some(dir) = settings.get_scripts_source_dir(profile.id) {
            add(format!("{} Scripts", profile.display_name), &dir);
        }
        let (user, base) = settings.get_script_source_dirs(profile.id);
        add(format!("{} User Scripts", profile.display_name), &user);
        add(format!("{} Base Scripts", profile.display_name), &base);
    }
    for v in settings.get_script_source_paths() {
        if let Some(dir) = v.as_str() {
            let name = normalize(Path::new(dir)).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            add(name, dir);
        }
    }
    roots
}

/// Stable temp `.psc` for a decompiled `.pex`: `<temp>/modbox21/papyrus_decompiled/<stem>.<sha1[:10]>.decompiled.psc`.
pub fn decompiled_pex_path(pex: &Path) -> PathBuf {
    let abs = std::path::absolute(pex).unwrap_or_else(|_| pex.to_path_buf());
    let digest = Sha1::digest(abs.to_string_lossy().as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let stem = pex.file_stem().unwrap_or_default().to_string_lossy();
    std::env::temp_dir().join("modbox21").join("papyrus_decompiled").join(format!("{stem}.{}.decompiled.psc", &hex[..10]))
}

pub struct PapyrusWorkspace {
    pub app: PapyrusEditorApp,
    pub tabs: EditorTabs,
    pub tree: Option<FileTree>,
    project_root: PathBuf,
    pending_open_files: Vec<PathBuf>,
    pending_active_file: Option<PathBuf>,
    pending_tree_state: HashMap<String, bool>,
    active: bool,
    exit_popup: bool,
    exit_error: Option<String>,
    editor_factory: Option<TextEditorFactory>,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let _ = settings;
    Box::new(PapyrusWorkspace::new(AppPaths::discover().app_root().to_path_buf()))
}

impl PapyrusWorkspace {
    pub fn new(project_root: PathBuf) -> Self {
        Self {
            app: PapyrusEditorApp::default(),
            tabs: EditorTabs::default(),
            tree: None,
            project_root,
            pending_open_files: Vec::new(),
            pending_active_file: None,
            pending_tree_state: HashMap::new(),
            active: false,
            exit_popup: false,
            exit_error: None,
            editor_factory: None,
        }
    }

    pub fn setup(&mut self, settings: &ToolkitSettings) {
        let roots = script_roots(settings);
        let mut lsp = LspService::new("fo4", roots.iter().map(|(_, p)| p.clone()).collect());
        lsp.start();
        self.app = PapyrusEditorApp::new(lsp);
        self.app.editor_factory = self.editor_factory.clone();
        let mut tree = FileTree::new(self.project_root.clone(), roots.into_iter().map(|(l, p)| (Some(l), p)).collect());
        tree.set_tree_state(self.pending_tree_state.clone());
        tree.start_watching();
        self.tree = Some(tree);
        for path in std::mem::take(&mut self.pending_open_files) {
            if path.exists()
                && let Err(e) = self.app.open_file(&path)
            {
                log::warn!("{e}");
            }
        }
        if let Some(active) = self.pending_active_file.take().map(|p| normalize(&p))
            && self.app.buffer(&active).is_some()
        {
            self.app.active_path = Some(active);
        }
    }

    /// `.psc` opens directly; `.pex` is decompiled to a read-only temp `.psc`. `Ok(false)` for other files.
    pub fn open_path(&mut self, path: &Path) -> anyhow::Result<bool> {
        let path = normalize(path);
        match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
            Some("psc") => {
                self.app.open_file(&path)?;
                self.app.active_path = Some(path);
                Ok(true)
            }
            Some("pex") => {
                let source = papyrus_core::pex_source::decompile_pex_to_source(&path)
                    .map_err(|e| anyhow::anyhow!("failed to decompile {}: {e}", path.display()))?;
                let out = decompiled_pex_path(&path);
                std::fs::create_dir_all(out.parent().unwrap())?;
                std::fs::write(&out, source)?;
                self.app.open_file(&out)?;
                let out = normalize(&out);
                if let Some(buf) = self.app.buffer_mut(&out) {
                    // A view of compiled bytecode, not an editable source.
                    buf.editor.set_read_only(true);
                }
                self.app.active_path = Some(out);
                log::info!("decompiled {} for viewing", path.display());
                Ok(true)
            }
            _ => {
                log::warn!("unsupported Papyrus file type: {}", path.display());
                Ok(false)
            }
        }
    }

    fn open_logged(&mut self, path: &Path) {
        if let Err(e) = self.open_path(path) {
            log::error!("{e}");
        }
    }

    fn save_active(&mut self) {
        if let Err(e) = self.app.save_active() {
            log::error!("{e}");
        }
    }

    fn open_file_dialog(&mut self) {
        let root = self.project_root.display().to_string();
        if let Some(p) = ui_kit::dialogs::pick_file("Open Papyrus Script", PEX_FILTERS, &root) {
            self.open_logged(&p);
        }
    }

    fn new_file_dialog(&mut self) {
        let mut mods: Vec<PathBuf> =
            std::fs::read_dir(self.project_root.join("mods")).into_iter().flatten().flatten().map(|e| e.path()).collect();
        mods.sort();
        let start = mods.iter().map(|m| m.join("Scripts/Source/User")).find(|d| d.is_dir()).unwrap_or_else(|| self.project_root.clone());
        let filters = [("Papyrus Script", "*.psc"), ("All Files", "*.*")];
        let Some(path) = ui_kit::dialogs::pick_save_file("New Papyrus Script", &filters, ".psc", "", &start.display().to_string()) else {
            return;
        };
        let path = if path.extension().is_some_and(|e| e == "psc") { path } else { PathBuf::from(format!("{}.psc", path.display())) };
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if let Err(e) = std::fs::write(&path, format!("Scriptname {name}\n\n")) {
            log::error!("new script {}: {e}", path.display());
            return;
        }
        self.open_logged(&path);
    }

}

impl Workspace for PapyrusWorkspace {
    fn id(&self) -> &str {
        "papyrus"
    }
    fn name(&self) -> &str {
        "Papyrus"
    }
    fn icon(&self) -> &str {
        "PSC"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![
            DockWindow { label: FILES_LABEL.into(), slot: DockSlot::Left, visible_by_default: true },
            DockWindow { label: EDITOR_LABEL.into(), slot: DockSlot::Main, visible_by_default: true },
            DockWindow { label: DIAGNOSTICS_LABEL.into(), slot: DockSlot::Bottom, visible_by_default: true },
            DockWindow { label: HELP_LABEL.into(), slot: DockSlot::Right, visible_by_default: false },
        ]
    }

    fn required_addons(&self) -> Addons {
        Addons::TEXT_EDITOR
    }

    fn attach_text_editors(&mut self, make: TextEditorFactory) {
        self.app.editor_factory = Some(make.clone());
        self.editor_factory = Some(make);
    }

    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        self.setup(cx.settings);
        log::info!("PapyrusWorkspace initialized");
        Ok(())
    }

    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            FILES_LABEL => {
                if let Some(path) = self.tree.as_mut().and_then(|t| t.draw(ui, &self.app)) {
                    self.open_logged(&path);
                }
            }
            EDITOR_LABEL => self.tabs.draw(ui, &mut self.app),
            DIAGNOSTICS_LABEL => panel_diagnostics::draw(ui, &mut self.app),
            HELP_LABEL => {
                let mut open = true;
                panel_help::draw(ui, &mut open);
                if !open {
                    toolkit_shell::view_menu::set_visible(HELP_LABEL, false);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        let ctrl = ui.io().key_ctrl();
        if ctrl && ui.is_key_pressed(Key::S) {
            self.save_active();
        }
        if ctrl && ui.is_key_pressed(Key::O) {
            self.open_file_dialog();
        }
        if ctrl && ui.is_key_pressed(Key::N) {
            self.new_file_dialog();
        }
        Ok(())
    }

    fn draw_menu(&mut self, ui: &Ui) {
        if let Some(_menu) = ui.begin_menu("File") {
            if ui.menu_item_enabled_selected("Open...", Some("Ctrl+O"), false, true) {
                self.open_file_dialog();
            }
            if ui.menu_item_enabled_selected("Save", Some("Ctrl+S"), false, true) {
                self.save_active();
            }
        }
    }

    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        if icon_button(ui, Some(icon_font), ICON_NEW, "New Script (Ctrl+N)", true) {
            self.new_file_dialog();
        }
        ui.same_line();
        if icon_button(ui, Some(icon_font), ICON_OPEN, "Open Script", true) {
            self.open_file_dialog();
        }
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(self.app.active_path.is_none());
            if icon_button(ui, Some(icon_font), ICON_SAVE, "Save Script (Ctrl+S)", true) {
                self.save_active();
            }
        }
        toolbar_separator(ui);
        let (can_undo, can_redo, has_editor) =
            self.app.active().map_or((false, false, false), |b| (b.editor.can_undo(), b.editor.can_redo(), true));
        {
            let _d = ui.begin_disabled_with_cond(!can_undo);
            if icon_button(ui, Some(icon_font), ICON_UNDO, "Undo (Ctrl+Z)", true)
                && let Some(b) = self.app.active_mut()
            {
                b.editor.undo();
            }
        }
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!can_redo);
            if icon_button(ui, Some(icon_font), ICON_REDO, "Redo (Ctrl+Y)", true)
                && let Some(b) = self.app.active_mut()
            {
                b.editor.redo();
            }
        }
        toolbar_separator(ui);
        {
            let _d = ui.begin_disabled_with_cond(!has_editor);
            if icon_button(ui, Some(icon_font), ICON_FIND, "Find / Replace  (Ctrl+F, Ctrl+H)", true)
                && let Some(b) = self.app.active_mut()
            {
                b.editor.open_find_replace();
            }
            ui.same_line();
            if icon_button(ui, Some(icon_font), ICON_GOTO, "Go to Line  (Ctrl+G)", true) {
                self.tabs.open_goto();
            }
        }
        toolbar_separator(ui);
        if icon_button(ui, Some(icon_font), ICON_VIEW, "View Settings", true) {
            ui.open_popup("##papyrus_view");
        }
        if let Some(_p) = ui.begin_popup("##papyrus_view") {
            ui.text("View Settings");
            ui.separator();
            ui.set_next_item_width(scaled(ui, 160.0));
            ui.slider_config("Font Scale", 0.5f32, 2.0).display_format(NumericFormat::new("%.2f").unwrap()).build(&mut self.tabs.font_scale);
            ui.set_next_item_width(scaled(ui, 160.0));
            ui.slider_config("Line Spacing", 0.0f32, 16.0).display_format(NumericFormat::new("%.0f px").unwrap()).build(&mut self.tabs.extra_line_spacing);
            if ui.button("Reset") {
                self.tabs.font_scale = 1.0;
                self.tabs.extra_line_spacing = 0.0;
            }
        }
        true
    }

    fn user_guide(&self) -> Option<UserGuide> {
        Some(panel_help::guide())
    }

    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        self.open_path(path)
    }

    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        let Some(p) = paths.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("psc") || e.eq_ignore_ascii_case("pex")))
        else {
            return false;
        };
        self.open_logged(&p.clone());
        true
    }

    fn exit_state(&self) -> Option<u64> {
        Some(self.app.exit_state_hash())
    }

    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        if !self.exit_popup {
            let (vote, _) = self.app.exit_step(None);
            if vote != ExitVote::Waiting {
                return vote;
            }
            self.exit_popup = true;
            ui.open_popup(EXIT_POPUP);
        }
        let Some(_popup) = ui.begin_modal_popup_config(EXIT_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
            return ExitVote::Waiting;
        };
        ui.text_wrapped("Save your changed scripts before quitting?");
        for path in self.app.dirty_paths() {
            ui.text_wrapped(format!("* {}", path.display()));
        }
        if let Some(error) = &self.exit_error {
            ui.text_colored(semantic_color(ui, "error"), error);
        }
        ui.separator();
        let mut action = None;
        if ui.button("Save all and quit") {
            action = Some(ExitAction::SaveAll);
        }
        ui.same_line();
        if ui.button("Discard all and quit") {
            action = Some(ExitAction::DiscardAll);
        }
        ui.same_line();
        if ui.button("Cancel##papyrus_exit") {
            action = Some(ExitAction::Cancel);
        }
        let (vote, error) = self.app.exit_step(action);
        self.exit_error = error;
        if vote != ExitVote::Waiting {
            self.exit_popup = false;
            ui.close_current_popup();
        }
        vote
    }

    fn reset_exit_confirmation(&mut self) {
        self.exit_popup = false;
    }

    fn on_activate(&mut self) {
        self.active = true;
    }

    fn on_deactivate(&mut self) {
        self.active = false;
    }

    fn cleanup(&mut self) {
        if let Some(t) = self.tree.as_mut() {
            t.stop_watching();
        }
        self.app.cleanup();
        self.app.lsp.stop();
    }

    fn settings_defaults(&self) -> Map<String, Value> {
        json!({"open_files": [], "active_file": null, "font_scale": 1.0, "extra_line_spacing": 0.0, "tree_state": {}})
            .as_object()
            .cloned()
            .unwrap_or_default()
    }

    fn apply_settings(&mut self, s: &Map<String, Value>) {
        self.pending_open_files =
            s.get("open_files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect();
        self.pending_active_file = s.get("active_file").and_then(Value::as_str).map(PathBuf::from);
        self.pending_tree_state = s
            .get("tree_state")
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect())
            .unwrap_or_default();
        self.tabs.font_scale = s.get("font_scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        self.tabs.extra_line_spacing = s.get("extra_line_spacing").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        if let Some(t) = self.tree.as_mut() {
            t.set_tree_state(self.pending_tree_state.clone());
        }
    }

    fn collect_settings(&self) -> Map<String, Value> {
        // Before `setup` the restored session is still pending; saving the empty app would wipe it.
        let (open, active): (Vec<String>, Option<String>) = if self.tree.is_some() {
            (
                self.app.open_files.iter().map(|b| b.path.display().to_string()).collect(),
                self.app.active_path.as_ref().map(|p| p.display().to_string()),
            )
        } else {
            (
                self.pending_open_files.iter().map(|p| p.display().to_string()).collect(),
                self.pending_active_file.as_ref().map(|p| p.display().to_string()),
            )
        };
        let tree_state = match &self.tree {
            Some(t) => t.tree_state(),
            None => self.pending_tree_state.clone(),
        };
        json!({
            "open_files": open,
            "active_file": active,
            "font_scale": self.tabs.font_scale,
            "extra_line_spacing": self.tabs.extra_line_spacing,
            "tree_state": tree_state,
        })
        .as_object()
        .cloned()
        .unwrap_or_default()
    }
}
