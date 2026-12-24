use ui_kit::widgets::{icon_button, semantic_color, toolbar_separator};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::addons::Addons;
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{ExitVote, InitCx, Workspace};
use ui_kit::dear_app::imgui::{FontId, Key, StyleColor, Ui};
use ui_kit::image_inspector::TextureRegistry;

use crate::app::SwfEditorApp;
use crate::document::Mode;
use crate::ops::BoolOp;
use crate::panels::document::CodeEditors;
use crate::panels::library::LibraryPanel;
use crate::panels::{document, layers, library, properties, stage, timeline};
use crate::tools::ToolId;

pub const VIEWPORT_LABEL: &str = "Viewport##swf";
pub const LAYERS_LABEL: &str = "Layers##swf";
pub const PROPERTIES_LABEL: &str = "Properties##swf";
pub const LIBRARY_LABEL: &str = "Library##swf";
pub const TIMELINE_LABEL: &str = "Timeline##swf";
pub const DOCUMENT_LABEL: &str = "Document##swf";

const GUIDE: &str = "
Create or open a SWF, edit the scene with the viewport, and manage layers, properties, and timeline controls.
Use the library panel for reusable shapes and export when the file is ready.
Use Document for AS3 sources, project manifests, compiled classes, tags, diagnostics and Ruffle preview.
Save preserves an editing project; Export produces a separate compiled SWF. Binary menus keep untouched tags.
ABC decompilation and game-runtime certification are unavailable; test native callbacks and input in game.
";

const ICON_UNDO: &str = "\u{f2ea}";
const ICON_REDO: &str = "\u{f2f9}";
const ICON_SAVE: &str = "\u{f0c7}";
const ICON_BUILD: &str = "\u{f121}";
const ICON_PLAY: &str = "\u{f04b}";
const TOOL_ICONS: [(ToolId, &str); 10] = [
    (ToolId::Select, "\u{f245}"),
    (ToolId::DirectSelect, "\u{f55b}"),
    (ToolId::Pen, "\u{f5ad}"),
    (ToolId::Rect, "\u{f0c8}"),
    (ToolId::Ellipse, "\u{f111}"),
    (ToolId::Line, "\u{f068}"),
    (ToolId::Fill, "\u{f576}"),
    (ToolId::Eyedropper, "\u{f1fb}"),
    (ToolId::Hand, "\u{f256}"),
    (ToolId::Zoom, "\u{f00e}"),
];

pub struct SwfEditorWorkspace {
    pub app: SwfEditorApp,
    db_dir: PathBuf,
    library_frame: usize,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = SwfEditorWorkspace::new(&AppPaths::discover().db_dir());
    ws.app.extracted_dir = extracted_dir(settings);
    ws.apply_settings(&settings.get_workspace_settings("swf"));
    Box::new(ws)
}

fn extracted_dir(settings: &ToolkitSettings) -> Option<PathBuf> {
    let paths = settings.get_game_paths(settings.get_active_game());
    paths.get("extracted_dir").and_then(Value::as_str).filter(|s| !s.is_empty()).map(PathBuf::from)
}

impl SwfEditorWorkspace {
    pub fn new(db_dir: &Path) -> Self {
        Self { app: SwfEditorApp::default(), db_dir: db_dir.to_path_buf(), library_frame: 0 }
    }

    /// Opens `.swf` / `.swfproj`; false for other files.
    pub fn open_path(&mut self, path: &Path) -> bool {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext != "swf" && ext != "swfproj" {
            return false;
        }
        self.app.open_document(path);
        true
    }

    fn shortcuts(&mut self, ui: &Ui) {
        let io = ui.io();
        let (ctrl, shift) = (io.key_ctrl(), io.key_shift());
        let app = &mut self.app;
        if ctrl {
            if ui.is_key_pressed(Key::O) {
                app.choose_open();
            } else if ui.is_key_pressed(Key::N) {
                app.new_document(false);
            } else if ui.is_key_pressed(Key::S) {
                app.save_document(shift);
            } else if ui.is_key_pressed(Key::E) {
                app.choose_export();
            }
        }
        if ui.is_key_pressed(Key::F5) {
            app.start_build(None, ctrl);
        }
        app.handle_canvas_keys(ui);
    }

    fn draw_viewport(&mut self, ui: &Ui) {
        let app = &mut self.app;
        match app.core.document.mode {
            Mode::Binary => stage::draw_viewport(ui, app),
            Mode::Source => {
                ui.text_wrapped("Use Document for AS3 source, compiled structure and Ruffle preview. The vector canvas is available for artwork projects.");
                ui.text_wrapped(&app.core.status_text);
            }
            Mode::Visual => app.canvas.draw(ui, &mut app.core, &mut app.tools, app.active_tool),
        }
    }
}

impl Workspace for SwfEditorWorkspace {
    fn id(&self) -> &str {
        "swf"
    }
    fn name(&self) -> &str {
        "SWF Editor"
    }
    fn icon(&self) -> &str {
        "SWF"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        [
            (VIEWPORT_LABEL, DockSlot::Main),
            (LAYERS_LABEL, DockSlot::Left),
            (PROPERTIES_LABEL, DockSlot::Right),
            (LIBRARY_LABEL, DockSlot::Right),
            (TIMELINE_LABEL, DockSlot::Bottom),
            (DOCUMENT_LABEL, DockSlot::Main),
        ]
        .into_iter()
        .map(|(label, slot)| DockWindow { label: label.into(), slot, visible_by_default: true })
        .collect()
    }

    fn required_addons(&self) -> Addons {
        Addons::TEXT_EDITOR
    }

    fn attach_text_editors(&mut self, make: toolkit_shell::workspace::TextEditorFactory) {
        match CodeEditors::new(&mut || make()) {
            Ok(editors) => self.app.panels.editors = Some(editors),
            Err(e) => log::error!("SWF editor text editors unavailable: {e:#}"),
        }
    }

    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.app.extracted_dir = extracted_dir(settings);
        false
    }

    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        self.app.extracted_dir = extracted_dir(cx.settings);
        if self.app.library.is_none() {
            self.app.library = Some(LibraryPanel::new(&self.db_dir));
        }
        Ok(())
    }

    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        let app = &mut self.app;
        match label {
            VIEWPORT_LABEL => self.draw_viewport(ui),
            LAYERS_LABEL => layers::draw(ui, app),
            PROPERTIES_LABEL => properties::draw(ui, app),
            LIBRARY_LABEL => {
                self.library_frame = ui.frame_count();
                library::draw(ui, app);
            }
            TIMELINE_LABEL => timeline::draw(ui, app),
            DOCUMENT_LABEL => document::draw(ui, app),
            _ => {}
        }
        Ok(())
    }

    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        // The gallery stops asking for previews while another dock tab hides it, but jobs still drain.
        if ui.frame_count() > self.library_frame + 1 {
            if let Some(mut panel) = self.app.library.take() {
                panel.pause();
                panel.poll(&mut self.app);
                self.app.library = Some(panel);
            }
        }
        let app = &mut self.app;
        let generation = app.generation();
        app.panels.stage.tick(&app.core, &mut app.textures, app.extracted_dir.as_deref(), generation, ui.frame_count());
        self.shortcuts(ui);
        self.app.poll();
        self.app.draw_pending_dialog(ui);
        // A recovered method or "Inspect bound AS3" brings Document to the front, even from a hidden dock tab.
        if self.app.core.focus_source.is_some() || self.app.panels.document.focus_next {
            self.app.panels.document.focus_next = false;
            ui.set_window_focus(Some(&format!("###{DOCUMENT_LABEL}"))); // the shell registers windows by WindowKey, so the ID is the ### form
        }
        Ok(())
    }

    fn draw_menu(&mut self, ui: &Ui) {
        let app = &mut self.app;
        let visual = app.core.visual();
        if let Some(_m) = ui.begin_menu("File") {
            if ui.menu_item_enabled_selected("New SWF", Some("Ctrl+N"), false, true) {
                app.new_document(false);
            }
            if ui.menu_item("New AS3 menu") {
                app.new_document(true);
            }
            if ui.menu_item_enabled_selected("Open SWF...", Some("Ctrl+O"), false, true) {
                app.choose_open();
            }
            if ui.menu_item_enabled_selected("Save project", Some("Ctrl+S"), false, true) {
                app.save_document(false);
            }
            if ui.menu_item_enabled_selected("Save project as...", Some("Ctrl+Shift+S"), false, true) {
                app.save_document(true);
            }
            ui.separator();
            if ui.menu_item_enabled_selected("Export SWF...", Some("Ctrl+E"), false, true) {
                app.choose_export();
            }
            if ui.menu_item_enabled_selected("Import SVG / raster...", None::<&str>, false, visual) {
                app.choose_import();
            }
            if ui.menu_item_enabled_selected("Export selected SVG...", None::<&str>, false, visual) {
                app.export_svg();
            }
        }
        if let Some(_m) = ui.begin_menu("Edit") {
            let stack = &app.core.undo_stack;
            let (can_undo, can_redo) = (stack.can_undo(), stack.can_redo());
            let undo = if can_undo { format!("Undo {}", stack.undo_label()) } else { "Undo".into() };
            let redo = if can_redo { format!("Redo {}", stack.redo_label()) } else { "Redo".into() };
            if ui.menu_item_enabled_selected(undo, Some("Ctrl+Z"), false, can_undo) {
                app.core.undo();
            }
            if ui.menu_item_enabled_selected(redo, Some("Ctrl+Shift+Z"), false, can_redo) {
                app.core.redo();
            }
            ui.separator();
            let selected = app.core.scene().selection.len();
            for (title, op) in BoolOp::ALL {
                if ui.menu_item_enabled_selected(title, None::<&str>, false, visual && selected >= 2) {
                    app.boolean_op(op);
                }
            }
            if ui.menu_item_enabled_selected("Outline Stroke", None::<&str>, false, visual && selected > 0) {
                app.outline_stroke();
            }
        }
        if let Some(_m) = ui.begin_menu("Build") {
            let busy = app.jobs.busy();
            if ui.menu_item_enabled_selected("Compile / validate", Some("F5"), false, !busy) {
                app.start_build(None, false);
            }
            if ui.menu_item_enabled_selected("Compile & preview in Ruffle", Some("Ctrl+F5"), false, !busy) {
                app.start_build(None, true);
            }
            if ui.menu_item_enabled_selected("Cancel operation", None::<&str>, false, busy) {
                app.jobs.cancel();
            }
        }
        if let Some(_m) = ui.begin_menu("View") {
            if ui.menu_item_enabled_selected("Fit Canvas", Some("Ctrl+0"), false, true) {
                app.core.camera.fit_canvas();
            }
            let snap = app.core.camera.snap_to_grid;
            if ui.menu_item_enabled_selected("Grid Snap", None::<&str>, snap, true) {
                app.core.camera.snap_to_grid = !snap;
            }
        }
    }

    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        let app = &mut self.app;
        let (can_undo, can_redo) = (app.core.undo_stack.can_undo(), app.core.undo_stack.can_redo());
        {
            let _d = ui.begin_disabled_with_cond(!can_undo);
            if icon_button(ui, Some(icon_font), ICON_UNDO, "Undo (Ctrl+Z)", true) {
                app.core.undo();
            }
        }
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!can_redo);
            if icon_button(ui, Some(icon_font), ICON_REDO, "Redo (Ctrl+Shift+Z)", true) {
                app.core.redo();
            }
        }
        ui.same_line();
        toolbar_separator(ui);
        let visual = app.core.visual();
        for (tool, icon) in TOOL_ICONS {
            let tooltip = ToolId::ALL.iter().find(|t| t.0 == tool).map_or("", |t| t.2);
            let _d = ui.begin_disabled_with_cond(!visual);
            let _c = (app.active_tool == tool).then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
            if icon_button(ui, Some(icon_font), icon, tooltip, true) {
                app.select_tool(tool);
            }
            ui.same_line();
        }
        toolbar_separator(ui);
        if visual {
            ui.text(format!("{}%", (app.core.camera.zoom * 100.0) as i64));
        } else {
            ui.text(app.core.document.mode.title());
        }
        ui.same_line();
        toolbar_separator(ui);
        if icon_button(ui, Some(icon_font), ICON_SAVE, "Save editing project (Ctrl+S)", true) {
            app.save_document(false);
        }
        ui.same_line();
        let _d = ui.begin_disabled_with_cond(app.jobs.busy());
        if icon_button(ui, Some(icon_font), ICON_BUILD, "Compile / validate (F5)", true) {
            app.start_build(None, false);
        }
        ui.same_line();
        if icon_button(ui, Some(icon_font), ICON_PLAY, "Compile & preview in Ruffle (Ctrl+F5)", true) {
            app.start_build(None, true);
        }
        true
    }

    fn user_guide(&self) -> Option<UserGuide> {
        UserGuide::from_body(self.name(), self.id(), GUIDE)
    }

    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        Ok(self.open_path(path))
    }

    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        paths.iter().any(|p| self.open_path(p))
    }

    fn exit_state(&self) -> Option<u64> {
        let mut h = DefaultHasher::new();
        self.app.exit_state_key().hash(&mut h);
        Some(h.finish())
    }

    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        self.app.poll();
        match self.app.confirm_exit(Some(ui)) {
            Some(true) => ExitVote::Ready,
            Some(false) => ExitVote::Cancel,
            None => ExitVote::Waiting,
        }
    }

    fn reset_exit_confirmation(&mut self) {
        self.app.reset_exit_confirmation();
    }

    fn cleanup(&mut self) {
        self.app.cleanup();
        self.app.panels.stage.close();
        if let Some(mut panel) = self.app.library.take() {
            panel.close(&mut self.app.textures);
        }
    }

    fn settings_defaults(&self) -> Map<String, Value> {
        json!({"grid_snap": false, "onion_skin": false}).as_object().cloned().unwrap_or_default()
    }

    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.app.core.camera.snap_to_grid = settings.get("grid_snap").and_then(Value::as_bool).unwrap_or(false);
        if let Some(player) = settings.get("preview_player").and_then(Value::as_str).filter(|p| !p.is_empty()) {
            self.app.preview_player = player.into();
        }
        self.app.canvas.onion_skin = settings.get("onion_skin").and_then(Value::as_bool).unwrap_or(false);
    }

    fn collect_settings(&self) -> Map<String, Value> {
        json!({
            "grid_snap": self.app.core.camera.snap_to_grid,
            "onion_skin": self.app.canvas.onion_skin,
            "preview_player": self.app.preview_player,
        })
        .as_object()
        .cloned()
        .unwrap_or_default()
    }

    fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        self.app.textures.upload(textures);
    }
}
