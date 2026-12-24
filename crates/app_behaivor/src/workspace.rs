use std::path::{Path, PathBuf};

use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::addons::Addons;
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::exit_prompt::{ExitChoice, draw_exit_modal, exit_vote};
use toolkit_shell::workspace::{ExitVote, Workspace};
use ui_kit::dear_app::imgui::{FontId, Ui, WindowFlags};
use ui_kit::dialogs::{pick_file, pick_save_file};
use ui_kit::widgets::{scaled, semantic_color};

use crate::canvas::GraphCanvas;
use crate::dialogs::{GlobalDataDialog, center_next_window};
use crate::global_state::field;
use crate::graph::GraphModel;
use crate::palette::NodePalette;
use crate::presets;
use crate::properties::PropertyEditor;

pub const PALETTE_LABEL: &str = "Node Palette##behavior";
pub const CANVAS_LABEL: &str = "Graph Canvas##behavior";
pub const PROPERTIES_LABEL: &str = "Properties##behavior";
const ABOUT_ID: &str = "About##about";
const EXIT_POPUP: &str = "Unsaved graph##behavior_quit";
const REPLACE_POPUP: &str = "Unsaved graph##behavior_replace";
const SETTINGS_ID: &str = "Settings##behavior_settings";
const ICON_FILE: &str = "\u{f15b}";
const ICON_FOLDER_OPEN: &str = "\u{f07c}";
const ICON_FLOPPY_DISK: &str = "\u{f0c7}";

pub const GUIDE: &str = include_str!("user_guide.md");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceGraph {
    New,
    Open,
    ImportXml,
    ImportHkx,
}

pub struct BehaviorWorkspace {
    pub model: GraphModel,
    pub canvas: GraphCanvas,
    pub palette: NodePalette,
    pub properties: PropertyEditor,
    pub dialogs: GlobalDataDialog,
    pub current_file: Option<PathBuf>,
    pub status: String,
    pub auto_layout_on_import: bool,
    show_about: bool,
    show_settings: bool,
    saved_json: String,
    pending_replace: Option<ReplaceGraph>,
    open_replace_popup: bool,
    exit_popup: bool,
    exit_error: Option<String>,
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = BehaviorWorkspace::new();
    ws.apply_settings(&settings.get_workspace_settings("behavior"));
    Box::new(ws)
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())
}

fn name_of(item: &Value, key: &str) -> String {
    field(item, key).or_else(|| field(item, "name")).map_or(String::new(), mk_core::py_json::py_str)
}

impl BehaviorWorkspace {
    pub fn new() -> Self {
        let mut model = GraphModel::default();
        model.create_initial_nodes();
        Self {
            model,
            canvas: GraphCanvas::default(),
            palette: NodePalette::default(),
            properties: PropertyEditor::default(),
            dialogs: GlobalDataDialog::default(),
            current_file: None,
            status: String::new(),
            auto_layout_on_import: true,
            show_about: false,
            show_settings: false,
            saved_json: String::new(),
            pending_replace: None,
            open_replace_popup: false,
            exit_popup: false,
            exit_error: None,
        }
        .with_saved_snapshot()
    }

    fn with_saved_snapshot(mut self) -> Self {
        self.mark_saved();
        self
    }

    fn mark_saved(&mut self) {
        self.saved_json = self.model.to_json_string();
    }

    /// True when the graph differs from the last new/loaded/saved state (imports count as unsaved).
    pub fn is_dirty(&self) -> bool {
        self.model.to_json_string() != self.saved_json
    }

    fn save_for_guard(&mut self) -> Result<(), String> {
        match self.current_file.clone() {
            Some(path) => self.model.save_json(&path).map_err(|e| format!("{e:#}"))?,
            None => {
                let path = pick_save_file("Save Graph", &[("JSON", "*.json")], ".json", "", "").ok_or("Save cancelled")?;
                self.model.save_json(&path).map_err(|e| format!("{e:#}"))?;
                self.current_file = Some(path);
            }
        }
        self.mark_saved();
        Ok(())
    }

    pub fn request_replace(&mut self, command: ReplaceGraph) {
        if self.is_dirty() {
            self.pending_replace = Some(command);
            self.open_replace_popup = true;
        } else {
            self.run_replace(command);
        }
    }

    fn run_replace(&mut self, command: ReplaceGraph) {
        match command {
            ReplaceGraph::New => self.new_graph(),
            ReplaceGraph::Open => self.open_graph(),
            ReplaceGraph::ImportXml => {
                if let Some(path) = pick_file("Import XML", &[("XML", "*.xml"), ("All", "*.*")], "") {
                    self.import_xml_path(&path);
                }
            }
            ReplaceGraph::ImportHkx => {
                if let Some(path) = pick_file("Import HKX", &[("HKX", "*.hkx"), ("All", "*.*")], "")
                    && let Err(e) = self.import_hkx_path(&path)
                {
                    log::error!("HKX import failed: {e:#}");
                    self.status = format!("HKX import error: {e}");
                }
            }
        }
    }

    fn draw_replace_popup(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.open_replace_popup) {
            ui.open_popup(REPLACE_POPUP);
        }
        let Some(_popup) = ui.begin_modal_popup_config(REPLACE_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        ui.text("The graph has unsaved changes.");
        if let Some(error) = &self.exit_error {
            ui.text_colored(semantic_color(ui, "error"), error);
        }
        let mut choice = None;
        if ui.button("Save and continue") {
            choice = Some(ExitChoice::SaveAll);
        }
        ui.same_line();
        if ui.button("Discard and continue") {
            choice = Some(ExitChoice::Discard);
        }
        ui.same_line();
        if ui.button("Cancel##behavior_replace") {
            choice = Some(ExitChoice::Cancel);
        }
        let Some(choice) = choice else { return };
        let (vote, error) = exit_vote(true, Some(choice), || self.save_for_guard());
        self.exit_error = error;
        match vote {
            ExitVote::Waiting => {}
            ExitVote::Cancel => {
                self.pending_replace = None;
                ui.close_current_popup();
            }
            ExitVote::Ready => {
                ui.close_current_popup();
                if let Some(command) = self.pending_replace.take() {
                    self.run_replace(command);
                }
            }
        }
    }

    pub fn new_graph(&mut self) {
        self.model.create_initial_nodes();
        self.current_file = None;
        self.mark_saved();
        self.status = "New graph".into();
        self.properties.selected_node_id = None;
    }

    pub fn load_graph(&mut self, path: &Path) {
        match self.model.load_json(path) {
            Ok(()) => {
                self.current_file = Some(path.to_path_buf());
                self.mark_saved();
                self.status = file_name(path);
                self.properties.selected_node_id = None;
            }
            Err(e) => {
                log::error!("Load failed: {e:#}");
                self.status = format!("Load error: {e}");
            }
        }
    }

    pub fn save_to(&mut self, path: &Path) {
        match self.model.save_json(path) {
            Ok(()) => {
                self.current_file = Some(path.to_path_buf());
                self.mark_saved();
                self.status = format!("Saved: {}", file_name(path));
            }
            Err(e) => {
                log::error!("Save failed: {e:#}");
                self.status = format!("Save error: {e}");
            }
        }
    }

    fn open_graph(&mut self) {
        if let Some(path) = pick_file("Open Graph", &[("JSON", "*.json"), ("All", "*.*")], "") {
            self.load_graph(&path);
        }
    }

    fn save_graph(&mut self) {
        match self.current_file.clone() {
            Some(path) => self.save_to(&path),
            None => self.save_graph_as(),
        }
    }

    fn save_graph_as(&mut self) {
        if let Some(path) = pick_save_file("Save Graph", &[("JSON", "*.json")], ".json", "", "") {
            self.save_to(&path);
        }
    }

    fn after_import(&mut self, prefix: &str) {
        self.current_file = None;
        self.status = format!("{prefix}: {} nodes, {} connections", self.model.nodes.len(), self.model.connections.len());
        self.properties.selected_node_id = None;
        if self.auto_layout_on_import {
            self.canvas.request_layout();
        }
    }

    pub fn import_xml_path(&mut self, path: &Path) {
        match self.model.import_xml(path) {
            Ok(stats) => {
                self.after_import("Imported");
                if !stats.unhandled.is_empty() {
                    log::warn!("Unhandled nodes: {}", mk_core::py_json::py_repr(&Value::Array(stats.unhandled)));
                }
            }
            Err(e) => {
                log::error!("XML import failed: {e:#}");
                self.status = format!("Import error: {e}");
            }
        }
    }

    pub fn import_hkx_path(&mut self, path: &Path) -> anyhow::Result<()> {
        self.model.import_hkx(path)?;
        self.after_import("Imported HKX");
        Ok(())
    }

    fn export(&mut self, hkx: bool) {
        let (title, filter, ext) = if hkx { ("Export HKX", ("HKX", "*.hkx"), ".hkx") } else { ("Export XML", ("XML", "*.xml"), ".xml") };
        let Some(path) = pick_save_file(title, &[filter], ext, "", "") else { return };
        let result = if hkx { self.model.export_hkx(&path) } else { self.model.export_xml(&path) };
        let kind = if hkx { "HKX" } else { "XML" };
        self.status = match result {
            Ok(()) => format!("Exported {kind}: {}", file_name(&path)),
            Err(e) => {
                log::error!("{kind} export failed: {e:#}");
                if hkx { format!("HKX export error: {e}") } else { format!("Export error: {e}") }
            }
        };
    }

    pub fn delete_selected(&mut self) {
        if let Some(id) = self.canvas.selected_node_id {
            self.model.delete_node(id);
            self.properties.selected_node_id = None;
        }
    }

    pub fn validate_graph(&mut self) -> Vec<String> {
        let warnings = self.model.validate();
        if warnings.is_empty() {
            self.status = "Validation: OK".into();
        } else {
            self.status = format!("Validation: {} warning(s)", warnings.len());
            for w in warnings.iter().take(10) {
                log::warn!("Validation: {w}");
            }
        }
        warnings
    }

    pub fn add_weapon_toggle_vars(&mut self) {
        let vars = &mut self.model.global_state.variables;
        let existing: Vec<String> = vars.iter().map(|v| name_of(v, "variableName")).collect();
        let mut added = 0;
        for mut preset in presets::weapon_toggle_variables() {
            if existing.iter().any(|n| Some(n.as_str()) == preset["variableName"].as_str()) {
                continue;
            }
            preset["variableID"] = json!(vars.len());
            preset["variableQuadValues"] = json!("(0.0 0.0 0.0 0.0)");
            vars.push(preset);
            added += 1;
        }
        self.status = if added > 0 { format!("Added {added} weapon toggle variables") } else { "All already exist".into() };
    }

    pub fn add_common_events(&mut self) {
        let events = &mut self.model.global_state.events;
        let existing: Vec<String> = events.iter().map(|e| name_of(e, "eventName")).collect();
        let mut added = 0;
        for name in presets::WEAPON_TOGGLE_EVENTS {
            if !existing.iter().any(|n| n == name) {
                events.push(json!({"eventID": events.len(), "eventName": name, "eventFlags": 0}));
                added += 1;
            }
        }
        self.status = if added > 0 { format!("Added {added} common events") } else { "All already exist".into() };
    }

    pub fn add_standard_transitions(&mut self) {
        let transitions = &mut self.model.global_state.transitions;
        let existing: Vec<String> = transitions.iter().map(|t| field(t, "transitionName").map_or(String::new(), mk_core::py_json::py_str)).collect();
        let mut added = 0;
        for mut preset in presets::standard_transitions() {
            if existing.iter().any(|n| Some(n.as_str()) == preset["transitionName"].as_str()) {
                continue;
            }
            // Numbered from 1, unlike the dialog's Add Transition.
            preset["transitionID"] = json!(transitions.len() + 1);
            transitions.push(preset);
            added += 1;
        }
        self.status = if added > 0 { format!("Added {added} standard transitions") } else { "All already exist".into() };
    }

    fn file_menu(&mut self, ui: &Ui) {
        let Some(_menu) = ui.begin_menu("File") else { return };
        let item = |label: &str, shortcut: &str| ui.menu_item_enabled_selected(label, (!shortcut.is_empty()).then_some(shortcut), false, true);
        if item("New", "Ctrl+N") {
            self.request_replace(ReplaceGraph::New);
        }
        ui.separator();
        if item("Open...", "Ctrl+O") {
            self.request_replace(ReplaceGraph::Open);
        }
        if item("Save", "Ctrl+S") {
            self.save_graph();
        }
        if item("Save As...", "Ctrl+Shift+S") {
            self.save_graph_as();
        }
        ui.separator();
        if item("Import XML...", "") {
            self.request_replace(ReplaceGraph::ImportXml);
        }
        if item("Export XML...", "") {
            self.export(false);
        }
        ui.separator();
        if item("Import HKX...", "") {
            self.request_replace(ReplaceGraph::ImportHkx);
        }
        if item("Export HKX...", "") {
            self.export(true);
        }
    }

    fn data_menu(&mut self, ui: &Ui) {
        let Some(_menu) = ui.begin_menu("Data") else { return };
        for (key, label) in crate::dialogs::TABS {
            if ui.menu_item(format!("{label}...")) {
                self.dialogs.open(key);
            }
        }
        ui.separator();
        if let Some(_presets) = ui.begin_menu("Presets") {
            if ui.menu_item("Add Weapon Toggle Variables") {
                self.add_weapon_toggle_vars();
            }
            if ui.menu_item("Add Common Events") {
                self.add_common_events();
            }
            if ui.menu_item("Add Standard Transitions") {
                self.add_standard_transitions();
            }
        }
    }

    fn draw_popups(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.show_settings) {
            ui.open_popup(SETTINGS_ID);
        }
        center_next_window(ui, [0.0, 0.0]);
        if let Some(_popup) = ui.begin_modal_popup_config(SETTINGS_ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() {
            ui.text("Behavior Graph Editor Settings");
            ui.separator();
            ui.checkbox("Auto-layout on import", &mut self.auto_layout_on_import);
            ui.separator();
            if ui.button_with_size("Close", [scaled(ui, 120.0), 0.0]) {
                ui.close_current_popup();
            }
        }
        if std::mem::take(&mut self.show_about) {
            ui.open_popup(ABOUT_ID);
        }
        if let Some(_popup) = ui.begin_modal_popup_config(ABOUT_ID).begin() {
            ui.text("Behavior Graph Editor");
            ui.text("Fallout 4 MCP Project");
            ui.separator();
            if ui.button("OK") {
                ui.close_current_popup();
            }
        }
    }
}

impl Workspace for BehaviorWorkspace {
    fn id(&self) -> &str {
        "behavior"
    }
    fn name(&self) -> &str {
        "Behavior Graph"
    }
    fn icon(&self) -> &str {
        "BHV"
    }

    fn dock_windows(&self) -> Vec<DockWindow> {
        [(PALETTE_LABEL, DockSlot::Left), (CANVAS_LABEL, DockSlot::Main), (PROPERTIES_LABEL, DockSlot::LeftBottom)]
            .into_iter()
            .map(|(label, slot)| DockWindow { label: label.into(), slot, visible_by_default: true })
            .collect()
    }

    fn required_addons(&self) -> Addons {
        Addons::NODE_EDITOR
    }

    fn attach_node_editor(&mut self, editor: dear_node_editor::EditorContext) {
        self.canvas.attach(editor);
    }

    /// The node editor fills the canvas and owns the wheel (zoom); window padding stays at the default.
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == CANVAS_LABEL { WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE } else { WindowFlags::empty() }
    }

    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            PALETTE_LABEL => {
                if let Some(type_id) = self.palette.draw(ui) {
                    self.canvas.request_create_node(type_id);
                }
            }
            CANVAS_LABEL => self.canvas.render(ui, &mut self.model, self.palette.dragged_type),
            PROPERTIES_LABEL => self.properties.draw(ui, &mut self.model),
            _ => {}
        }
        Ok(())
    }

    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        self.properties.selected_node_id = self.canvas.selected_node_id;
        self.dialogs.draw(ui, &mut self.model.global_state);
        self.draw_popups(ui);
        self.draw_replace_popup(ui);
        Ok(())
    }

    fn draw_menu(&mut self, ui: &Ui) {
        self.file_menu(ui);
        self.data_menu(ui);
        if let Some(_menu) = ui.begin_menu("Edit") {
            if ui.menu_item_enabled_selected("Delete Selected", Some("Del"), false, true) {
                self.delete_selected();
            }
            ui.separator();
            if ui.menu_item_enabled_selected("Validate Graph", Some("Ctrl+Shift+V"), false, true) {
                self.validate_graph();
            }
        }
        if let Some(_menu) = ui.begin_menu("View") {
            if ui.menu_item_enabled_selected("Auto Layout", Some("Ctrl+L"), false, true) {
                self.canvas.request_layout();
            }
            if ui.menu_item("Fit All Nodes") {
                self.canvas.navigate_to_content();
            }
            ui.separator();
            if ui.menu_item("Settings") {
                self.show_settings = true;
            }
        }
        if !self.status.is_empty() {
            let width = ui.calc_text_size(&self.status)[0];
            ui.same_line_with_pos(ui.content_region_avail()[0] - width);
            ui.text_disabled(&self.status);
        }
    }

    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        let button = |icon: &str, tooltip: &str| {
            let clicked = {
                let _font = ui.push_font(icon_font);
                ui.button(icon)
            };
            ui.set_item_tooltip(tooltip);
            clicked
        };
        if button(ICON_FILE, "New Graph") {
            self.request_replace(ReplaceGraph::New);
        }
        ui.same_line();
        if button(ICON_FOLDER_OPEN, "Open Graph") {
            self.request_replace(ReplaceGraph::Open);
        }
        ui.same_line();
        if button(ICON_FLOPPY_DISK, "Save Graph") {
            self.save_graph();
        }
        true
    }

    fn user_guide(&self) -> Option<UserGuide> {
        Some(UserGuide { title: "Behavior Graph Editor User Guide".into(), body: GUIDE.trim().into(), window_id: "behavior_user_guide".into() })
    }

    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        self.import_hkx_path(path)?;
        Ok(true)
    }

    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        for path in paths {
            match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
                Some("hkx") => {
                    if let Err(e) = self.import_hkx_path(path) {
                        log::error!("HKX import failed: {e:#}");
                        self.status = format!("HKX import error: {e}");
                    }
                    return true;
                }
                Some("xml") => {
                    self.import_xml_path(path);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn exit_state(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.model.to_json_string().hash(&mut hasher);
        Some(hasher.finish())
    }

    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        if !self.exit_popup {
            let (vote, _) = exit_vote(self.is_dirty(), None, || Ok(()));
            if vote != ExitVote::Waiting {
                return vote;
            }
            self.exit_popup = true;
            ui.open_popup(EXIT_POPUP);
        }
        let name = self.current_file.as_deref().map_or("Untitled graph".to_owned(), file_name);
        let mut error = self.exit_error.take();
        let dirty = self.is_dirty();
        let vote = draw_exit_modal(ui, EXIT_POPUP, "Save your changed behavior graph before quitting?", &[name], &mut error, true, |choice| {
            exit_vote(dirty, choice, || self.save_for_guard())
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

    fn settings_defaults(&self) -> Map<String, Value> {
        json!({"recent_files": []}).as_object().cloned().unwrap_or_default()
    }

}
