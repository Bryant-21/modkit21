use std::path::{Path, PathBuf};

use dear_app::imgui::{FontId, Key, Ui};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{ExitVote, InitCx, Workspace};

use crate::loading::is_plugin_path;
use crate::state::EspEditorApp;

pub const PLUGINS: &str = "Plugins##esp_editor";
pub const RECORD: &str = "Record##esp_editor";
pub const INFO: &str = "Info##esp_editor";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    OpenFolder,
    ImportLoadOrder,
    Save,
    SaveAs,
    CloseActive,
    Undo,
    Redo,
    CopyAsOverride,
    CheckErrors,
    ScanConflicts,
    BuildReferenceInfo,
    BuildReachableInfo,
    NewPatch,
    AddWinners,
    AutoMerge,
}

/// `None` is a separator.
pub type MenuEntry = Option<(&'static str, &'static str, Action)>;

pub const MENUS: &[(&str, &[MenuEntry])] = &[
    (
        "Plugin",
        &[
            Some(("Open...", "Ctrl+O", Action::Open)),
            Some(("Open Folder...", "", Action::OpenFolder)),
            Some(("Import Load Order...", "", Action::ImportLoadOrder)),
            Some(("Save", "Ctrl+S", Action::Save)),
            Some(("Save As...", "Ctrl+Shift+S", Action::SaveAs)),
            None,
            Some(("Close Active", "", Action::CloseActive)),
        ],
    ),
    ("Edit", &[Some(("Undo", "Ctrl+Z", Action::Undo)), Some(("Redo", "Ctrl+Y", Action::Redo))]),
    (
        "Tools",
        &[
            Some(("Copy as Override", "", Action::CopyAsOverride)),
            Some(("Check Active Plugin for Errors", "", Action::CheckErrors)),
            Some(("Scan Conflicts", "", Action::ScanConflicts)),
            None,
            Some(("Build Reference Info", "", Action::BuildReferenceInfo)),
            Some(("Build Reachable Info", "", Action::BuildReachableInfo)),
        ],
    ),
    (
        "Patch",
        &[
            Some(("New Patch Plugin...", "", Action::NewPatch)),
            Some(("Add Selected Winners to Patch", "", Action::AddWinners)),
            Some(("Auto-Merge Selected", "", Action::AutoMerge)),
        ],
    ),
];

/// `(icon, fallback name, tooltip, action)`; a `None` row is a `|` separator. Add Winner and
/// Auto-Merge only show while a patch target exists.
pub const TOOLBAR: &[Option<(&str, &str, &str, Action)>] = &[
    Some(("\u{f07c}", "Open", "Open plugin (Ctrl+O)", Action::Open)),
    Some(("\u{f802}", "Folder", "Open mod folder", Action::OpenFolder)),
    Some(("\u{f0cb}", "Order", "Import load order...", Action::ImportLoadOrder)),
    Some(("\u{f0c7}", "Save", "Save dirty plugins (Ctrl+S)", Action::Save)),
    Some(("\u{f56e}", "SaveAs", "Save active plugin as... (Ctrl+Shift+S)", Action::SaveAs)),
    Some(("\u{f00d}", "Close", "Close active plugin", Action::CloseActive)),
    None,
    Some(("\u{f2ea}", "Undo", "Undo (Ctrl+Z)", Action::Undo)),
    Some(("\u{f2f9}", "Redo", "Redo (Ctrl+Y)", Action::Redo)),
    None,
    Some(("\u{f06a}", "Check", "Check active plugin for errors", Action::CheckErrors)),
    Some(("\u{e13a}", "Scan", "Scan conflicts", Action::ScanConflicts)),
    Some(("\u{f24d}", "Override", "Copy selection as override: choose a destination plugin", Action::CopyAsOverride)),
    None,
    Some(("\u{e494}", "NewPatch", "New patch plugin...", Action::NewPatch)),
    Some(("+", "AddWinner", "Add {n} winner(s) to patch", Action::AddWinners)),
    Some(("\u{f247}", "AutoMerge", "Auto-merge {n} selection(s) into patch", Action::AutoMerge)),
];

impl EspEditorApp {
    pub fn menu_enabled(&self, action: Action) -> bool {
        match action {
            Action::CheckErrors => self.active.is_some(),
            Action::AddWinners | Action::AutoMerge => self.patch.is_some(),
            _ => true,
        }
    }

    /// Toolbar enable state, which is stricter than the menus.
    pub fn toolbar_enabled(&self, action: Action) -> bool {
        match action {
            Action::Save => !self.dirty_handles.is_empty(),
            Action::SaveAs | Action::CloseActive | Action::CheckErrors => self.active.is_some(),
            Action::Undo => self.can_undo(),
            Action::Redo => self.can_redo(),
            Action::ScanConflicts => !self.plugins.is_empty(),
            Action::CopyAsOverride => self.selection.record.is_some(),
            Action::AddWinners | Action::AutoMerge => !self.p.conflict_selected.is_empty(),
            _ => true,
        }
    }

    pub fn apply(&mut self, action: Action) {
        match action {
            Action::Open => self.open_plugin(None),
            Action::OpenFolder => self.open_folder(None),
            Action::ImportLoadOrder => self.import_load_order(None),
            Action::Save => self.open_save_popup(),
            Action::SaveAs => self.save_active(true, None),
            Action::CloseActive => self.close_active(),
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::CopyAsOverride => self.open_copy_popup(),
            Action::CheckErrors => self.run_validation(None),
            Action::ScanConflicts => self.run_conflict_scan(),
            Action::BuildReferenceInfo => self.run_build_ref_info(),
            Action::BuildReachableInfo => self.run_build_reachable(),
            Action::NewPatch => self.open_new_patch_popup(),
            Action::AddWinners => self.add_selected_to_patch(false),
            Action::AutoMerge => self.add_selected_to_patch(true),
        }
    }

    pub fn shortcut(ctrl: bool, shift: bool, key: Key) -> Option<Action> {
        if !ctrl {
            return None;
        }
        match key {
            Key::S if shift => Some(Action::SaveAs),
            Key::S => Some(Action::Save),
            Key::O => Some(Action::Open),
            Key::Z => Some(Action::Undo),
            Key::Y => Some(Action::Redo),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct EspEditorWorkspace {
    app: Option<EspEditorApp>,
}

impl EspEditorWorkspace {
    pub fn app(&self) -> Option<&EspEditorApp> {
        self.app.as_ref()
    }

    pub fn with_app(app: EspEditorApp) -> Self {
        Self { app: Some(app) }
    }
}

fn separator(ui: &Ui) {
    ui.same_line();
    ui.text("|");
    ui.same_line();
}

impl Workspace for EspEditorWorkspace {
    fn id(&self) -> &str {
        "esp_editor"
    }
    fn name(&self) -> &str {
        "ESP Editor"
    }
    fn icon(&self) -> &str {
        "ESP"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        [(PLUGINS, DockSlot::Left), (RECORD, DockSlot::Main), (INFO, DockSlot::Right)]
            .into_iter()
            .map(|(label, slot)| DockWindow {
                label: label.into(),
                slot,
                visible_by_default: true,
            })
            .collect()
    }

    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        if self.app.is_none() {
            self.app = Some(EspEditorApp::from_settings(cx.settings));
        }
        log::info!("ESP Editor workspace initialized");
        Ok(())
    }

    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        let Some(app) = self.app.as_mut() else { return Ok(()) };
        match label {
            PLUGINS => app.draw_nav_tree(ui),
            RECORD => app.draw_record_view(ui),
            INFO => app.draw_info_tabs(ui),
            _ => {}
        }
        Ok(())
    }

    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        let Some(app) = self.app.as_mut() else { return Ok(()) };
        app.poll();
        app.draw_busy_overlay(ui);
        let io = ui.io();
        if let Some(action) = [Key::S, Key::O, Key::Z, Key::Y]
            .into_iter()
            .find(|k| ui.is_key_pressed(*k))
            .and_then(|k| EspEditorApp::shortcut(io.key_ctrl(), io.key_shift(), k))
        {
            app.apply(action);
        }
        Ok(())
    }

    fn draw_menu(&mut self, ui: &Ui) {
        let Some(app) = self.app.as_mut() else { return };
        for (menu, entries) in MENUS {
            let Some(_menu) = ui.begin_menu(menu) else { continue };
            for entry in *entries {
                match entry {
                    None => ui.separator(),
                    Some((label, shortcut, action)) => {
                        let shortcut = (!shortcut.is_empty()).then_some(*shortcut);
                        if ui.menu_item_enabled_selected(label, shortcut, false, app.menu_enabled(*action)) {
                            app.apply(*action);
                        }
                    }
                }
            }
        }
    }

    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        let Some(app) = self.app.as_mut() else { return false };
        let selected = app.p.conflict_selected.len();
        let mut first = true;
        for row in TOOLBAR {
            let Some((icon, _, tooltip, action)) = row else {
                separator(ui);
                first = true;
                continue;
            };
            if matches!(action, Action::AddWinners | Action::AutoMerge) && app.patch.is_none() {
                continue;
            }
            if !first {
                ui.same_line();
            }
            first = false;
            let clicked = {
                let _disabled = ui.begin_disabled_with_cond(!app.toolbar_enabled(*action));
                ui_kit::widgets::toolbar_button(ui, Some(icon_font), &format!("{icon}##esp_tb_{action:?}"))
            };
            ui.set_item_tooltip(tooltip.replace("{n}", &selected.to_string()));
            if clicked {
                app.apply(*action);
            }
        }
        true
    }

    fn user_guide(&self) -> Option<UserGuide> {
        UserGuide::from_body(self.name(), self.id(), include_str!("../resources/guide.md"))
    }

    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        let Some(app) = self.app.as_mut() else { return Ok(false) };
        Ok(is_plugin_path(path) && app.open_paths(&[path.to_path_buf()]))
    }

    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        self.app.as_mut().is_some_and(|app| app.open_paths(paths))
    }

    fn exit_state(&self) -> Option<u64> {
        self.app.as_ref().map(EspEditorApp::exit_state_hash)
    }

    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        self.app.as_mut().map_or(ExitVote::Ready, |app| app.confirm_exit(ui))
    }

    fn reset_exit_confirmation(&mut self) {
        if let Some(app) = self.app.as_mut() {
            app.reset_exit_confirmation();
        }
    }

    fn cleanup(&mut self) {
        if let Some(app) = self.app.as_mut() {
            app.cleanup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FixtureSession;

    #[test]
    fn runs_inside_the_shell_host_and_its_quit_transaction() {
        use dear_app::imgui::Context;
        use mk_core::settings::ToolkitSettings;
        use toolkit_shell::frame::{ShellFrame, configure_io};
        use toolkit_shell::host::ToolkitHost;
        use toolkit_shell_modding::variants::get_variant;

        let fx = FixtureSession::new();
        let mut app = fx.app();
        let patch = fx.handle(&app, "E1Patch.esp");
        app.dirty_handles.insert(patch);
        let dir = tempfile::tempdir().unwrap();
        let settings = ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
        let mut host = ToolkitHost::new(settings, vec![Box::new(EspEditorWorkspace::with_app(app))]);
        let mut frame = ShellFrame::new(get_variant("full").unwrap(), &host, None);
        assert_eq!(frame.dock.slot_labels(DockSlot::Left), [PLUGINS]);
        assert!(frame.dock.slot_labels(DockSlot::Right).contains(&"Help##esp_editor"));

        let mut ctx = Context::create();
        ctx.set_ini_filename(None::<std::path::PathBuf>).unwrap();
        ctx.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
        configure_io(ctx.io_mut());
        ctx.io_mut().set_display_size([1400.0, 900.0]);
        ctx.io_mut().set_delta_time(1.0 / 60.0);
        let mut run = |host: &mut ToolkitHost, frame: &mut ShellFrame| {
            let ui = ctx.frame();
            let outcome = frame.draw(ui, host, None);
            let _ = ctx.render_legacy();
            outcome.exit
        };
        for _ in 0..3 {
            assert!(!run(&mut host, &mut frame));
        }
        assert_eq!(host.active_id(), Some("esp_editor"));
        host.request_quit();
        assert!(!run(&mut host, &mut frame), "unsaved edits hold the quit");
        assert!(!run(&mut host, &mut frame), "still waiting on the quit popup");
        host.cancel_quit();
        assert!(!run(&mut host, &mut frame));
    }

    #[test]
    fn exit_table_and_drop() {
        let fx = FixtureSession::new();
        let mut ws = EspEditorWorkspace::with_app(fx.app());
        let clean = ws.exit_state().unwrap();
        assert_eq!(ws.app.as_mut().unwrap().exit_step(None), ExitVote::Ready);
        let patch = fx.handle(ws.app().unwrap(), "E1Patch.esp");
        ws.app.as_mut().unwrap().dirty_handles.insert(patch);
        assert_ne!(ws.exit_state().unwrap(), clean, "an edit invalidates an earlier approval");
        let app = ws.app.as_mut().unwrap();
        assert_eq!(app.exit_step(None), ExitVote::Waiting);
        assert_eq!(app.exit_step(Some(crate::close::ExitAction::Cancel)), ExitVote::Cancel);
        assert_eq!(app.exit_step(Some(crate::close::ExitAction::DiscardAll)), ExitVote::Ready);
        assert!(!ws.handle_file_drop(&[PathBuf::from("notes.txt")], [0.0, 0.0]));
        assert!(!ws.open_file(Path::new("notes.txt")).unwrap());
    }
}
