use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell_modding::reference_body::{PresetLoad, ReferenceBodyPanel};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::exit_prompt::{draw_exit_modal, exit_vote};
use toolkit_shell::workspace::{ExitVote, Workspace};
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{FontId, StyleColor, Ui, WindowFlags};
use ui_kit::widgets::{semantic_color, toolbar_button};

use crate::app::{DisplayMode, WeightPainterApp};
use crate::panels::{BoneTreePanel, BrushPanel, SegmentPanel};
use crate::viewport::{WeightViewport, handle_undo_keys};

pub const VIEWPORT: &str = "Viewport##weight_painter";
pub const BONES: &str = "Bones##weight_painter";
pub const BRUSH: &str = "Brush##weight_painter";
pub const SEGMENTS: &str = "Segments##weight_painter";
const REFERENCE_POPUP: &str = "Reference Body##ref_body_popup";
const GUIDE: &str = include_str!("guide.md");
const ICON_FOLDER: &str = "\u{f07c}";
const ICON_PERSON: &str = "\u{f183}";
const ICON_WAND: &str = "\u{e2ca}";
const ICON_SAVE: &str = "\u{f0c7}";
const MODES: [(DisplayMode, &str, &str, &str); 3] = [
    (DisplayMode::Weights, "weights", "\u{f5cd}", "Weight Heatmap"),
    (DisplayMode::Segments, "segments", "\u{f12e}", "Segment Colors"),
    (DisplayMode::Shaded, "shaded", "\u{f1b2}", "Shaded"),
];
const MESH_FILTERS: [(&str, &str); 4] = [
    ("Mesh files", "*.nif *.obj"),
    ("NIF files", "*.nif"),
    ("OBJ files", "*.obj"),
    ("All files", "*.*"),
];
const NIF_FILTERS: [(&str, &str); 2] = [("NIF files", "*.nif"), ("All files", "*.*")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replace {
    Import,
    Close,
}

const REPLACE_POPUP: &str = "Unsaved weights##weight_replace";
const EXIT_POPUP: &str = "Unsaved weights##weight_quit";

#[derive(Default)]
pub struct WeightPainterWorkspace {
    pub app: WeightPainterApp,
    pub bones: BoneTreePanel,
    pub brush: BrushPanel,
    pub segments: SegmentPanel,
    pub viewport: WeightViewport,
    settings: Option<ToolkitSettings>,
    ref_body: Option<ReferenceBodyPanel>,
    pending_preset: Rc<RefCell<Option<PresetLoad>>>,
    close_requested: bool,
    pending_replace: Option<Replace>,
    open_replace_popup: bool,
    exit_popup: bool,
    exit_error: Option<String>,
}

/// Exports to the default `<stem>_skinned.nif` path; the guard's "save" for a mesh that came from a NIF.
fn save_for_guard(app: &mut WeightPainterApp) -> Result<(), String> {
    let path = app.default_export_path().ok_or("No export path")?;
    app.export_nif(&path);
    if app.modified { Err(app.status_text.clone()) } else { Ok(()) }
}

impl WeightPainterWorkspace {
    fn request_replace(&mut self, command: Replace) {
        if self.app.skin_data.is_some() && self.app.modified {
            self.pending_replace = Some(command);
            self.open_replace_popup = true;
        } else {
            self.run_replace(command);
        }
    }

    fn run_replace(&mut self, command: Replace) {
        match command {
            Replace::Import => self.app.show_import_pick = true,
            Replace::Close => self.app.close_mesh(),
        }
    }

    fn draw_replace_popup(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.open_replace_popup) {
            ui.open_popup(REPLACE_POPUP);
        }
        let Some(_popup) = ui.begin_modal_popup_config(REPLACE_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        ui.text_wrapped("The mesh has weight edits that were not exported.");
        let mut keep = None;
        if ui.button("Discard edits and continue") {
            keep = Some(true);
        }
        ui.same_line();
        if ui.button("Cancel##weight_replace") {
            keep = Some(false);
        }
        let Some(proceed) = keep else { return };
        ui.close_current_popup();
        let command = self.pending_replace.take();
        if let (true, Some(command)) = (proceed, command) {
            self.run_replace(command);
        }
    }
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = WeightPainterWorkspace::default();
    let pending = ws.pending_preset.clone();
    ws.ref_body = Some(ReferenceBodyPanel::new(
        Box::new(move |load: &PresetLoad| {
            *pending.borrow_mut() = Some(load.clone());
            Ok(())
        }),
        None,
    ));
    ws.settings = Some(settings.clone());
    ws.apply_settings(&settings.get_workspace_settings("weight_painter"));
    Box::new(ws)
}

impl WeightPainterWorkspace {
    /// Import/export pickers and the reference popup, run inside the viewport window.
    fn draw_dialogs(&mut self, ui: &Ui) {
        let app = &mut self.app;
        if std::mem::take(&mut app.show_import_dialog) {
            self.request_replace(Replace::Import);
        }
        if std::mem::take(&mut self.close_requested) {
            self.request_replace(Replace::Close);
        }
        self.draw_replace_popup(ui);
        let app = &mut self.app;
        if std::mem::take(&mut app.show_import_pick)
            && let Some(path) = ui_kit::dialogs::pick_file("Import Mesh", &MESH_FILTERS, "")
        {
            app.import_mesh(&path);
        }
        if std::mem::take(&mut app.show_export_dialog) {
            let initial = app.default_export_path();
            let file = initial
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let dir = initial
                .as_ref()
                .and_then(|p| p.parent())
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Some(path) = ui_kit::dialogs::pick_save_file("Export NIF", &NIF_FILTERS, "nif", &file, &dir) {
                app.export_nif(&path);
            }
        }
        if std::mem::take(&mut app.show_reference_dialog) {
            if self.ref_body.is_some() && self.settings.is_some() {
                ui.open_popup(REFERENCE_POPUP);
            } else if let Some(path) = ui_kit::dialogs::pick_file("Load Reference Body", &NIF_FILTERS, "") {
                app.load_reference(&path);
            }
        }
        if let (Some(panel), Some(settings)) = (self.ref_body.as_mut(), self.settings.as_ref())
            && let Some(_popup) = ui.begin_popup(REFERENCE_POPUP)
        {
            panel.draw(ui, settings);
            ui.spacing();
            ui.separator();
            ui.spacing();
            if ui.button_with_size("Browse Custom NIF...", [-1.0, 0.0])
                && let Some(path) = ui_kit::dialogs::pick_file("Load Reference Body", &NIF_FILTERS, "")
            {
                self.app.load_reference(&path);
                ui.close_current_popup();
            }
        }
        if let Some(load) = self.pending_preset.borrow_mut().take() {
            let body: Vec<PathBuf> = load.body_nifs.iter().map(PathBuf::from).collect();
            self.app.load_reference_preset(&body);
        }
    }

    fn draw_viewport(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>) {
        self.viewport.draw(ui, gpu, &mut self.app);
        self.draw_dialogs(ui);
    }
}

fn toggle_mode(app: &mut WeightPainterApp, mode: DisplayMode, other: DisplayMode) {
    app.set_display_mode(if app.display_mode == mode { other } else { mode });
}

impl Workspace for WeightPainterWorkspace {
    fn id(&self) -> &str {
        "weight_painter"
    }
    fn name(&self) -> &str {
        "Weights"
    }
    fn icon(&self) -> &str {
        "WGT"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        let w = |label: &str, slot| DockWindow {
            label: label.into(),
            slot,
            visible_by_default: true,
        };
        vec![
            w(VIEWPORT, DockSlot::Main),
            w(BONES, DockSlot::Left),
            w(BRUSH, DockSlot::Right),
            w(SEGMENTS, DockSlot::LeftBottom),
        ]
    }
    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        let io = ui.io();
        if !io.want_text_input() {
            handle_undo_keys(&mut self.app, io.key_ctrl(), io.key_shift(), |k| {
                ui.is_key_pressed_with_repeat(k, true)
            });
        }
        Ok(())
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
        match label {
            BONES => self.bones.draw(ui, &mut self.app),
            BRUSH => self.brush.draw(ui, &mut self.app),
            SEGMENTS => self.segments.draw(ui, &mut self.app),
            VIEWPORT => ui.text_disabled("Viewport unavailable"),
            _ => {}
        }
        Ok(())
    }
    fn draw_window_gpu(&mut self, ui: &Ui, label: &str, gpu: &mut GpuApi<'_>) -> anyhow::Result<()> {
        if label == VIEWPORT {
            self.draw_viewport(ui, gpu);
            return Ok(());
        }
        self.draw_window(ui, label)
    }
    fn exit_state(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        (self.app.modified && self.app.skin_data.is_some(), self.app.undo.can_undo(), self.app.undo.can_redo()).hash(&mut hasher);
        self.app.file_path.hash(&mut hasher);
        Some(hasher.finish())
    }

    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        let unsaved = self.app.modified && self.app.skin_data.is_some();
        if !self.exit_popup {
            let (vote, _) = exit_vote(unsaved, None, || Ok(()));
            if vote != ExitVote::Waiting {
                return vote;
            }
            self.exit_popup = true;
            ui.open_popup(EXIT_POPUP);
        }
        let can_save = self.app.nif_file.is_some();
        let item = match self.app.default_export_path() {
            Some(path) if can_save => format!("{} (Save exports to {})", self.app.file_path, path.display()),
            _ => self.app.file_path.clone(),
        };
        let mut error = self.exit_error.take();
        let app = &mut self.app;
        let vote = draw_exit_modal(ui, EXIT_POPUP, "Export your weight edits before quitting?", &[item], &mut error, can_save, |choice| {
            exit_vote(unsaved, choice, || save_for_guard(app))
        });
        self.exit_error = error;
        if vote != ExitVote::Waiting {
            self.exit_popup = false;
        }
        vote
    }

    fn reset_exit_confirmation(&mut self) {
        self.exit_popup = false;
    }

    fn draw_menu(&mut self, ui: &Ui) {
        let app = &mut self.app;
        let has_mesh = app.skin_data.is_some();
        if let Some(_m) = ui.begin_menu("File") {
            if ui.menu_item_enabled_selected("Import Mesh...", Some("Ctrl+I"), false, true) {
                app.show_import_dialog = true;
            }
            if ui.menu_item("Load Reference Body...") {
                app.show_reference_dialog = true;
            }
            ui.separator();
            if ui.menu_item_enabled_selected("Export NIF...", Some("Ctrl+E"), false, has_mesh) {
                app.show_export_dialog = true;
            }
            ui.separator();
            if ui.menu_item_enabled_selected_no_shortcut("Transfer Weights...", false, has_mesh) {
                app.show_transfer_dialog = true;
            }
            ui.separator();
            if ui.menu_item_enabled_selected_no_shortcut("Close", false, has_mesh) {
                self.close_requested = true;
            }
        }
        if let Some(_m) = ui.begin_menu("Edit") {
            if ui.menu_item_enabled_selected("Undo", Some("Ctrl+Z"), false, app.undo.can_undo()) {
                app.undo();
            }
            if ui.menu_item_enabled_selected("Redo", Some("Ctrl+Y"), false, app.undo.can_redo()) {
                app.redo();
            }
        }
        if let Some(_m) = ui.begin_menu("View") {
            let dm = app.display_mode;
            if ui.menu_item_enabled_selected("Weights Mode", Some("W"), dm == DisplayMode::Weights, true) {
                toggle_mode(app, DisplayMode::Weights, DisplayMode::Shaded);
            }
            if ui.menu_item_enabled_selected("All Bones Mode", Some("A"), dm == DisplayMode::AllWeights, true) {
                toggle_mode(app, DisplayMode::AllWeights, DisplayMode::Weights);
            }
            if ui.menu_item_enabled_selected("Segment Mode", Some("P"), dm == DisplayMode::Segments, true) {
                toggle_mode(app, DisplayMode::Segments, DisplayMode::Weights);
            }
            let has_vc = app.skin_data.as_ref().is_some_and(|sd| sd.vertex_colors.is_some());
            if ui.menu_item_enabled_selected("Vertex Colors", Some("V"), dm == DisplayMode::VertexColors, has_vc) {
                toggle_mode(app, DisplayMode::VertexColors, DisplayMode::Weights);
            }
            ui.separator();
            for (label, key, flag) in [
                ("Wireframe", "F", &mut app.show_wireframe),
                ("Segment Edges", "B", &mut app.show_segment_edges),
                ("Show Mask", "M", &mut app.show_mask),
            ] {
                if ui.menu_item_enabled_selected(label, Some(key), *flag, true) {
                    *flag = !*flag;
                }
            }
            ui.separator();
            for (label, key, flag) in [
                ("Mirror X", "X", &mut app.mirror_x),
                ("Auto-normalize", "N", &mut app.auto_normalize),
            ] {
                if ui.menu_item_enabled_selected(label, Some(key), *flag, true) {
                    *flag = !*flag;
                }
            }
        }
    }
    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        let font = Some(icon_font);
        let app = &mut self.app;
        if toolbar_button(ui, font, ICON_FOLDER) {
            app.show_import_dialog = true;
        }
        ui.set_item_tooltip("Import Mesh (.nif, .obj)");
        ui.same_line();
        let reference_verts = app.reference_skin.as_ref().map(|r| r.num_vertices());
        {
            let _active = reference_verts.map(|_| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
            if toolbar_button(ui, font, ICON_PERSON) {
                app.show_reference_dialog = true;
            }
        }
        ui.set_item_tooltip(match reference_verts {
            Some(n) => format!("Reference: {n}v"),
            None => "Load Reference Body (.nif)".into(),
        });
        ui.same_line();
        let has_mesh = app.skin_data.is_some();
        {
            let _d = ui.begin_disabled_with_cond(!(has_mesh && reference_verts.is_some()));
            if toolbar_button(ui, font, ICON_WAND) {
                app.auto_skin("hybrid");
            }
        }
        ui.set_item_tooltip("Auto-Skin (requires reference body)");
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!has_mesh);
            if toolbar_button(ui, font, ICON_SAVE) {
                app.show_export_dialog = true;
            }
        }
        ui.set_item_tooltip("Export NIF");
        ui.same_line();
        ui.text("|");
        ui.same_line();
        for (mode, id, icon, tip) in MODES {
            {
                let _c = (app.display_mode == mode).then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
                if toolbar_button(ui, font, &format!("{icon}##{id}")) {
                    app.set_display_mode(mode);
                }
            }
            ui.set_item_tooltip(tip);
            ui.same_line();
        }
        true
    }
    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide {
            title: "Weight Painter User Guide".into(),
            body: GUIDE.into(),
            window_id: "weight_painter_user_guide".into(),
        })
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "brush_radius": 5.0,
            "brush_strength": 0.5,
            "brush_falloff": 0.5,
            "auto_normalize": true,
            "last_import_path": "",
            "last_export_path": "",
        }) else {
            unreachable!()
        };
        map
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.settings = Some(settings.clone());
        false
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        let num = |key: &str, default: f64| settings.get(key).and_then(Value::as_f64).unwrap_or(default);
        self.app.brush_radius = num("brush_radius", 5.0);
        self.app.brush_strength = num("brush_strength", 0.5);
        self.app.brush_falloff = num("brush_falloff", 0.5);
        self.app.auto_normalize = settings
            .get("auto_normalize")
            .and_then(Value::as_bool)
            .unwrap_or(true);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "brush_radius": self.app.brush_radius,
            "brush_strength": self.app.brush_strength,
            "brush_falloff": self.app.brush_falloff,
            "auto_normalize": self.app.auto_normalize,
            "last_import_path": self.app.file_path,
            "last_export_path": "",
        }) else {
            unreachable!()
        };
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_settings_delivers_live_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
        let mut ws = WeightPainterWorkspace::default();
        settings.set_game_root_dir("fo4", "C:/FO4").unwrap();
        assert!(!ws.sync_settings(&mut settings));
        assert_eq!(ws.settings.as_ref().unwrap().get_game_paths("fo4")["root_dir"], "C:/FO4");
    }
}
