use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::view_menu;
use toolkit_shell::workspace::{ExitVote, Workspace};
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{FontId, Key, StyleColor, Ui, WindowFlags};
use ui_kit::dialogs::{pick_file, pick_save_file};
use ui_kit::widgets::{semantic_color, toolbar_button};

use crate::app::ClothMakerApp;
use crate::panels::{self, HelpPanel, USER_GUIDE_MARKDOWN};
use crate::viewport::ClothViewport;
use mesh_workspace::SceneSettings;

pub const VIEWPORT: &str = "Viewport##cloth_maker";
pub const CLOTH_TREE: &str = "Cloth Tree##cloth_maker";
pub const VIEWER: &str = "Viewer##cloth_maker";
pub const PARAMETERS: &str = "Parameters##cloth_maker";
pub const PREVIEW: &str = "Preview##cloth_maker";
pub const TEMPLATES: &str = "Templates##cloth_maker";
pub const CLOTH_AREA: &str = "Cloth Area##cloth_maker";
pub const REGION: &str = "Region##cloth_maker";
pub const AUTHORING: &str = "Authoring##cloth_maker";
pub const HELP: &str = "Help##cloth_maker";
pub const LABELS: [&str; 10] =
    [VIEWPORT, CLOTH_TREE, VIEWER, PARAMETERS, PREVIEW, TEMPLATES, CLOTH_AREA, REGION, AUTHORING, HELP];

const ICON_FOLDER_OPEN: &str = "\u{f07c}";
const ICON_UNDO: &str = "\u{f2ea}";
const ICON_REDO: &str = "\u{f2f9}";
const ICON_EXPAND: &str = "\u{f065}";
const ICON_KEYBOARD: &str = "\u{f11c}";
/// (id, label, icon, tooltip) of the exclusive right-hand panels.
pub const RIGHT_PANELS: [(&str, &str, &str, &str); 4] = [
    ("viewer", VIEWER, "\u{f06e}", "Viewer"),
    ("parameters", PARAMETERS, "\u{f1de}", "Parameters"),
    ("preview", PREVIEW, "\u{f04b}", "Preview"),
    ("authoring", AUTHORING, "\u{f5ae}", "Authoring"),
];
const NIF_FILTERS: [(&str, &str); 2] = [("NIF files", "*.nif"), ("All files", "*.*")];
const UNSAVED_POPUP: &str = "Unsaved Cloth Changes##cloth_maker";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAction {
    Exit,
    Import(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardChoice {
    Save,
    Discard,
    Cancel,
}

#[derive(Default)]
pub struct ClothMakerWorkspace {
    pub app: ClothMakerApp,
    pub viewport: ClothViewport,
    pub help: HelpPanel,
    pub active_right_panel: String,
    pub pending: Option<PendingAction>,
    exit_ready: bool,
    exit_cancelled: bool,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = ClothMakerWorkspace::new();
    ws.app.settings = Some(settings.clone());
    ws.apply_settings(&settings.get_workspace_settings("cloth_maker"));
    Box::new(ws)
}

fn import_dialog() -> Option<String> {
    pick_file("Import NIF", &NIF_FILTERS, "").map(|p| p.display().to_string())
}

fn export_dialog() -> Option<PathBuf> {
    pick_save_file("Export Cloth NIF", &NIF_FILTERS, ".nif", "", "")
}

impl ClothMakerWorkspace {
    pub fn new() -> Self {
        Self {
            active_right_panel: "viewer".into(),
            ..Self::default()
        }
    }

    pub fn set_right_panel(&mut self, panel_id: &str) {
        self.active_right_panel = panel_id.into();
        for (id, label, _, _) in RIGHT_PANELS {
            view_menu::register(label, id == "viewer");
            view_menu::set_visible(label, id == panel_id);
        }
    }

    /// Imports `path`, first asking Save / Discard / Cancel when the current NIF has unsaved edits.
    pub fn request_import(&mut self, path: String) {
        if self.app.is_dirty() {
            self.pending = Some(PendingAction::Import(path));
        } else {
            self.app.import_nif(&path);
        }
    }

    /// `ExitVote` for the shell's quit transaction; `ui` draws the prompt while it waits.
    pub fn exit_vote(&mut self, ui: Option<&Ui>) -> ExitVote {
        if std::mem::take(&mut self.exit_cancelled) {
            return ExitVote::Cancel;
        }
        if std::mem::take(&mut self.exit_ready) || !self.app.is_dirty() {
            return ExitVote::Ready;
        }
        if self.pending.is_none() {
            self.pending = Some(PendingAction::Exit);
        }
        if let Some(ui) = ui {
            self.draw_pending_dialog(ui);
        }
        ExitVote::Waiting
    }

    /// False keeps the prompt open (Save had no destination or the export failed); Save exports to the last
    /// export path, else to `pick`'s.
    pub fn resolve_pending(&mut self, choice: GuardChoice, pick: impl FnOnce() -> Option<PathBuf>) -> bool {
        let Some(action) = self.pending.clone() else { return false };
        match choice {
            GuardChoice::Cancel => {
                self.exit_cancelled = action == PendingAction::Exit;
                self.pending = None;
                return true;
            }
            GuardChoice::Save => {
                let Some(dest) = self.app.last_export_path.clone().or_else(pick) else { return false };
                self.app.export_nif(&dest);
                if self.app.is_dirty() {
                    return false;
                }
            }
            GuardChoice::Discard => {}
        }
        self.pending = None;
        match action {
            // Approval only: a later workspace can still cancel the quit.
            PendingAction::Exit => self.exit_ready = true,
            PendingAction::Import(path) => self.app.import_nif(&path),
        }
        true
    }

    fn draw_pending_dialog(&mut self, ui: &Ui) {
        let Some(action) = &self.pending else { return };
        if !ui.is_popup_open(UNSAVED_POPUP) {
            ui.open_popup(UNSAVED_POPUP);
        }
        let Some(_popup) = ui.begin_modal_popup_config(UNSAVED_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
            return;
        };
        let what = match action {
            PendingAction::Exit => "quitting".to_owned(),
            PendingAction::Import(path) => {
                format!("opening {}", Path::new(path).file_name().unwrap_or_default().to_string_lossy())
            }
        };
        let file = Path::new(&self.app.scene.nif_path).file_name().unwrap_or_default().to_string_lossy().into_owned();
        ui.text_wrapped(format!("{file} has cloth edits that are not exported. Export them before {what}?"));
        match &self.app.last_export_path {
            Some(dest) => ui.text_disabled(format!("Save exports to {}", dest.display())),
            None => ui.text_disabled("Save asks where to export"),
        }
        for (label, choice) in [("Save", GuardChoice::Save), ("Discard", GuardChoice::Discard), ("Cancel", GuardChoice::Cancel)] {
            if ui.button(label) && self.resolve_pending(choice, export_dialog) {
                ui.close_current_popup();
            }
            ui.same_line();
        }
        ui.new_line();
        if self.app.status_text.starts_with("Export") && self.app.is_dirty() {
            ui.text_wrapped(&self.app.status_text);
        }
    }

    fn toggle_grid(&mut self) {
        let ss = &mut self.app.scene_settings;
        ss.grid_visible = !ss.grid_visible;
    }

    fn draw_open_recent(&mut self, ui: &Ui) {
        let recents = self.app.recent.list();
        if let Some(_menu) = ui.begin_menu_with_enabled("Open Recent", !recents.is_empty()) {
            for (i, path) in recents.iter().enumerate() {
                let name = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
                if ui.menu_item(format!("{name}##{i}")) {
                    self.request_import(path.clone());
                }
                if ui.is_item_hovered() {
                    ui.tooltip_text(path);
                }
            }
            if !recents.is_empty() {
                ui.separator();
                if ui.menu_item("Clear Recent") {
                    self.app.recent.clear();
                }
            }
        }
        view_menu::draw(ui, &LABELS);
    }
}

impl Workspace for ClothMakerWorkspace {
    fn id(&self) -> &str {
        "cloth_maker"
    }
    fn name(&self) -> &str {
        "Cloth"
    }
    fn icon(&self) -> &str {
        "CLT"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        let w = |label: &str, slot, visible_by_default| DockWindow { label: label.into(), slot, visible_by_default };
        vec![
            w(VIEWPORT, DockSlot::Main, true),
            w(CLOTH_TREE, DockSlot::Left, true),
            w(VIEWER, DockSlot::Right, true),
            w(PARAMETERS, DockSlot::Right, false),
            w(PREVIEW, DockSlot::Right, false),
            w(TEMPLATES, DockSlot::Left, true),
            w(CLOTH_AREA, DockSlot::Left, true),
            w(REGION, DockSlot::LeftBottom, true),
            w(AUTHORING, DockSlot::Right, false),
            w(HELP, DockSlot::Right, false),
        ]
    }
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == VIEWPORT {
            WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE
        } else {
            WindowFlags::empty()
        }
    }
    fn window_padding(&self, label: &str) -> Option<[f32; 2]> {
        (label == VIEWPORT).then_some([0.0, 0.0])
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        let app = &mut self.app;
        match label {
            CLOTH_TREE => panels::draw_cloth_tree(ui, app),
            VIEWER => panels::draw_viewer(ui, app),
            PARAMETERS => panels::draw_params(ui, app),
            PREVIEW => panels::draw_preview(ui, app),
            TEMPLATES => panels::draw_templates(ui, app),
            CLOTH_AREA => panels::draw_cloth_area(ui, app),
            REGION => panels::draw_region(ui, app),
            AUTHORING => panels::draw_authoring(ui, app),
            HELP => self.help.draw(ui),
            VIEWPORT => ui.text_disabled("3D viewport needs the GPU hook"),
            _ => {}
        }
        Ok(())
    }
    fn draw_window_gpu(&mut self, ui: &Ui, label: &str, gpu: &mut GpuApi<'_>) -> anyhow::Result<()> {
        if label == VIEWPORT {
            self.viewport.draw(ui, gpu, &mut self.app);
            return Ok(());
        }
        self.draw_window(ui, label)
    }
    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        // The quit prompt is drawn by `confirm_exit`, which the shell calls every frame while it waits.
        if matches!(self.pending, Some(PendingAction::Import(_))) {
            self.draw_pending_dialog(ui);
        }
        if self.app.show_controls_overlay {
            let brush = self.app.is_brush_active();
            self.viewport.controls.draw(ui, self.viewport.rect(), brush);
        }
        let io = ui.io();
        if !io.want_text_input() {
            if ui.is_key_pressed(Key::F1) {
                view_menu::toggle(HELP);
            }
            if io.key_ctrl() && ui.is_key_pressed(Key::Z) {
                self.app.undo();
            }
            if io.key_ctrl() && ui.is_key_pressed(Key::Y) {
                self.app.redo();
            }
            if io.key_ctrl() && ui.is_key_pressed(Key::I) && let Some(path) = import_dialog() {
                self.request_import(path);
            }
            if io.key_ctrl() && ui.is_key_pressed(Key::E) && self.app.scene.loaded() && let Some(path) = export_dialog() {
                self.app.export_nif(&path);
            }
            if ui.is_key_pressed(Key::G) {
                self.toggle_grid();
            }
        }
        Ok(())
    }
    fn draw_menu(&mut self, ui: &Ui) {
        let has_cloth = self.app.scene.loaded();
        if let Some(_m) = ui.begin_menu("File") {
            if ui.menu_item_enabled_selected("Import NIF...", Some("Ctrl+I"), false, true)
                && let Some(path) = import_dialog()
            {
                self.request_import(path);
            }
            self.draw_open_recent(ui);
            ui.separator();
            if ui.menu_item_enabled_selected("Export NIF...", Some("Ctrl+E"), false, has_cloth)
                && let Some(path) = export_dialog()
            {
                self.app.export_nif(&path);
            }
        }
        if let Some(_m) = ui.begin_menu("Edit") {
            let stack = &self.app.undo_stack;
            let (can_undo, can_redo) = (stack.can_undo(), stack.can_redo());
            let undo = if can_undo { format!("Undo: {}", stack.undo_label()) } else { "Undo".into() };
            let redo = if can_redo { format!("Redo: {}", stack.redo_label()) } else { "Redo".into() };
            if ui.menu_item_enabled_selected(undo, Some("Ctrl+Z"), false, can_undo) {
                self.app.undo();
            }
            if ui.menu_item_enabled_selected(redo, Some("Ctrl+Y"), false, can_redo) {
                self.app.redo();
            }
        }
        if let Some(_m) = ui.begin_menu("View") {
            let app = &mut self.app;
            let check = |label: &str, shortcut: Option<&str>, v: &mut bool| {
                if ui.menu_item_enabled_selected(label, shortcut, *v, true) {
                    *v = !*v;
                }
            };
            check("Wireframe", None, &mut app.wireframe);
            check("Backface Culling", None, &mut app.backface_culling);
            check("Grid", Some("G"), &mut app.scene_settings.grid_visible);
            ui.separator();
            if has_cloth {
                let s = &mut app.scene;
                check("Particles", None, &mut s.show_particles);
                check("Constraints", None, &mut s.show_constraints);
                check("Capsules", None, &mut s.show_capsules);
                check("Pin Markers", None, &mut s.show_pins);
            } else {
                ui.text_disabled("No cloth loaded");
            }
            ui.separator();
            check("Controls Overlay", Some("H"), &mut app.show_controls_overlay);
        }
    }
    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        let font = Some(icon_font);
        if toolbar_button(ui, font, ICON_FOLDER_OPEN)
            && let Some(path) = import_dialog()
        {
            self.request_import(path);
        }
        ui.set_item_tooltip("Import NIF");
        ui.same_line();
        let stack = &self.app.undo_stack;
        let (can_undo, can_redo) = (stack.can_undo(), stack.can_redo());
        let undo_tip = if can_undo { format!("Undo: {}", stack.undo_label()) } else { "Undo".into() };
        let redo_tip = if can_redo { format!("Redo: {}", stack.redo_label()) } else { "Redo".into() };
        {
            let _d = ui.begin_disabled_with_cond(!can_undo);
            if toolbar_button(ui, font, &format!("{ICON_UNDO}##cm_undo")) {
                self.app.undo();
            }
            ui.set_item_tooltip(&undo_tip);
        }
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!can_redo);
            if toolbar_button(ui, font, &format!("{ICON_REDO}##cm_redo")) {
                self.app.redo();
            }
            ui.set_item_tooltip(&redo_tip);
        }
        ui.same_line();
        if toolbar_button(ui, font, &format!("{ICON_EXPAND}##cm_frame")) {
            self.app.frame_on_content();
        }
        ui.set_item_tooltip("Frame camera on mesh (F)");
        ui.same_line();
        ui.text("|");
        ui.same_line();
        for (id, _, icon, tip) in RIGHT_PANELS {
            let clicked = {
                let _c = (self.active_right_panel == id).then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
                toolbar_button(ui, font, &format!("{icon}##{id}"))
            };
            if clicked {
                self.set_right_panel(id);
            }
            ui.set_item_tooltip(tip);
            ui.same_line();
        }
        ui.text("|");
        ui.same_line();
        let on = self.app.show_controls_overlay;
        let clicked = {
            let _c = on.then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
            toolbar_button(ui, font, &format!("{ICON_KEYBOARD}##cm_controls_overlay"))
        };
        if clicked {
            self.app.show_controls_overlay = !on;
        }
        ui.set_item_tooltip("Controls Overlay (H)");
        ui.same_line();
        true
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide {
            title: "Cloth Maker User Guide".into(),
            body: format!("\n{USER_GUIDE_MARKDOWN}"),
            window_id: "cloth_maker_user_guide".into(),
        })
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        let scene = SceneSettings { grid_visible: false, ..SceneSettings::default() };
        let Value::Object(map) = json!({
            "show_particles": true,
            "show_constraints": true,
            "show_capsules": true,
            "show_pins": true,
            "show_controls_overlay": false,
            "wireframe": false,
            "backface_culling": true,
            "active_right_panel": "viewer",
            "last_import_path": "",
            "scene": scene.to_dict(),
        }) else {
            unreachable!()
        };
        map
    }
    fn exit_state(&self) -> Option<u64> {
        let mut h = DefaultHasher::new();
        (self.app.revision, self.app.saved_revision, &self.app.scene.nif_path).hash(&mut h);
        Some(h.finish())
    }
    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        self.exit_vote(Some(ui))
    }
    fn reset_exit_confirmation(&mut self) {
        if self.pending == Some(PendingAction::Exit) {
            self.pending = None;
        }
        self.exit_ready = false;
        self.exit_cancelled = false;
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.app.settings = Some(settings.clone());
        false
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let b = |k: &str, d: bool| settings.get(k).and_then(Value::as_bool).unwrap_or(d);
        let app = &mut self.app;
        app.scene.show_particles = b("show_particles", true);
        app.scene.show_constraints = b("show_constraints", true);
        app.scene.show_capsules = b("show_capsules", true);
        app.scene.show_pins = b("show_pins", true);
        app.wireframe = b("wireframe", false);
        app.backface_culling = b("backface_culling", true);
        app.show_controls_overlay = b("show_controls_overlay", false);
        let panel = settings.get("active_right_panel").and_then(Value::as_str).unwrap_or("viewer").to_owned();
        self.set_right_panel(&panel);
        if let Some(scene) = settings.get("scene").and_then(Value::as_object).filter(|m| !m.is_empty()) {
            self.app.scene_settings = SceneSettings::from_dict(scene);
        }
    }
    fn collect_settings(&self) -> Map<String, Value> {
        let app = &self.app;
        let Value::Object(map) = json!({
            "show_particles": app.scene.show_particles,
            "show_constraints": app.scene.show_constraints,
            "show_capsules": app.scene.show_capsules,
            "show_pins": app.scene.show_pins,
            "show_controls_overlay": app.show_controls_overlay,
            "wireframe": app.wireframe,
            "backface_culling": app.backface_culling,
            "active_right_panel": self.active_right_panel,
            "last_import_path": app.scene.nif_path,
            "scene": app.scene_settings.to_dict(),
        }) else {
            unreachable!()
        };
        map
    }
}
