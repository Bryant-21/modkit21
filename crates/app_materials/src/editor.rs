use ui_kit::dear_app::imgui::{Key, Ui};
use ui_kit::dialogs::{pick_file, pick_save_file};
use ui_kit::widgets::{begin_form, scaled, semantic_color, toolbar_button};

use toolkit_shell::exit_prompt::{ExitChoice, exit_vote};
use toolkit_shell::workspace::ExitVote;

use crate::document::{FileType, MaterialDocument};
use crate::registry::{EFFECT_FIELDS, FieldDef, GENERAL_FIELDS, MATERIAL_FIELDS};
use crate::widgets::draw_field;

const GAME_PRESETS: [(&str, i32); 2] = [("Fallout 4", 2), ("Fallout 76", 21)];
const TYPE_ITEMS: [&str; 2] = ["BGSM", "BGEM"];
const MATERIAL_FILTERS: &[(&str, &str)] = &[
    ("Material Files", "*.bgsm *.bgem"),
    ("BGSM", "*.bgsm"),
    ("BGEM", "*.bgem"),
    ("All", "*.*"),
];

const ICON_FILE: &str = "\u{f15b}";
const ICON_FOLDER_OPEN: &str = "\u{f07c}";
const ICON_FLOPPY_DISK: &str = "\u{f0c7}";
const ICON_ROTATE_LEFT: &str = "\u{f2ea}";
const ICON_ROTATE_RIGHT: &str = "\u{f2f9}";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replace {
    New,
    SetType(FileType),
    OpenDialog,
    OpenPath(String),
    ImportJson,
}

#[derive(Default)]
pub struct MaterialEditor {
    pub doc: MaterialDocument,
    pending_replace: Option<Replace>,
    open_replace_popup: bool,
    save_error: Option<String>,
}

impl MaterialEditor {
    /// Runs `command` now, or after the author decides about the unsaved document.
    pub fn request_replace(&mut self, command: Replace) {
        if self.doc.dirty {
            self.pending_replace = Some(command);
            self.open_replace_popup = true;
        } else {
            self.run_replace(command);
        }
    }

    fn run_replace(&mut self, command: Replace) {
        match command {
            Replace::New => {
                let file_type = self.doc.file_type;
                self.doc.new_material(file_type, None);
            }
            Replace::SetType(file_type) => self.doc.new_material(file_type, None),
            Replace::OpenDialog => {
                if let Some(path) = pick_file("Open Material", MATERIAL_FILTERS, "") {
                    self.open_file_now(&path.to_string_lossy());
                }
            }
            Replace::OpenPath(path) => self.open_file_now(&path),
            Replace::ImportJson => self.import_json_now(),
        }
    }

    /// Saves, asking for a path when there is none. `Err` when the document is still unsaved.
    pub fn save_for_guard(&mut self) -> Result<(), String> {
        if self.doc.file_path.is_none() {
            self.save_file_as();
        } else {
            self.save_file();
        }
        if self.doc.dirty { Err(self.save_error.take().unwrap_or_else(|| "Material was not saved".into())) } else { Ok(()) }
    }

    pub fn draw_replace_popup(&mut self, ui: &Ui) {
        const ID: &str = "Unsaved material##material_replace";
        if std::mem::take(&mut self.open_replace_popup) {
            ui.open_popup(ID);
        }
        let Some(_popup) = ui.begin_modal_popup_config(ID).flags(ui_kit::dear_app::imgui::WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        ui.text("The material has unsaved changes.");
        if let Some(error) = &self.save_error {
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
        if ui.button("Cancel##material_replace") {
            choice = Some(ExitChoice::Cancel);
        }
        let Some(choice) = choice else { return };
        let (vote, error) = exit_vote(true, Some(choice), || self.save_for_guard());
        self.save_error = error;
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

    pub fn open_file(&mut self, path: &str) {
        self.request_replace(Replace::OpenPath(path.to_owned()));
    }

    fn open_file_now(&mut self, path: &str) {
        if let Err(err) = self.doc.open_file(path) {
            log::error!("Failed to open {path}: {err:#}");
        }
    }

    pub fn open_file_dialog(&mut self) {
        self.request_replace(Replace::OpenDialog);
    }

    pub fn save_file(&mut self) {
        match self.doc.file_path.clone() {
            Some(path) => self.save_to(&path),
            None => self.save_file_as(),
        }
    }

    fn save_to(&mut self, path: &str) {
        if let Err(err) = self.doc.save_file(path) {
            log::error!("Failed to save {path}: {err:#}");
            self.save_error = Some(format!("{err:#}"));
        }
    }

    pub fn save_file_as(&mut self) {
        let ext = self.doc.file_type.as_str();
        let label = if self.doc.file_type == FileType::Bgsm {
            "BGSM Files"
        } else {
            "BGEM Files"
        };
        let pattern = format!("*.{ext}");
        if let Some(path) = pick_save_file(
            "Save Material As",
            &[(label, &pattern), ("All", "*.*")],
            ext,
            "",
            "",
        ) {
            self.save_to(&path.to_string_lossy());
        }
    }

    pub fn import_json(&mut self) {
        self.request_replace(Replace::ImportJson);
    }

    fn import_json_now(&mut self) {
        let Some(path) = pick_file(
            "Import JSON Material",
            &[("JSON", "*.json"), ("All", "*.*")],
            "",
        ) else {
            return;
        };
        if let Err(err) = self.doc.import_json(&path) {
            log::error!("Failed to import JSON {}: {err:#}", path.display());
        }
    }

    pub fn export_json(&mut self) {
        let Some(path) = pick_save_file(
            "Export JSON Material",
            &[("JSON", "*.json"), ("All", "*.*")],
            "json",
            "",
            "",
        ) else {
            return;
        };
        if let Err(err) = self.doc.export_json(&path) {
            log::error!("Failed to export JSON {}: {err:#}", path.display());
        }
    }

    pub fn new_material(&mut self) {
        self.request_replace(Replace::New);
    }

    /// The version row and the tab bar (the preview panel is drawn by the caller when it has one).
    pub fn draw_version_row(&mut self, ui: &Ui) {
        let mut retype = None;
        let doc = &mut self.doc;
        ui.text("Version:");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 130.0));
        let mut version = doc.version;
        if ui.input_int("##version", &mut version) && version >= 0 {
            doc.set_field("version", version.into(), false);
            doc.version = version;
        }
        ui.same_line();
        ui.text("Game:");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 140.0));
        let current = GAME_PRESETS
            .iter()
            .find(|(_, v)| *v == doc.version)
            .map_or("Custom", |(l, _)| l);
        if let Some(_combo) = ui.begin_combo("##game_preset", current) {
            for (label, preset) in GAME_PRESETS {
                if ui
                    .selectable_config(format!("{label} (v{preset})"))
                    .selected(doc.version == preset)
                    .build()
                {
                    doc.version = preset;
                    doc.fields.insert("version".into(), preset.into());
                }
            }
        }
        ui.same_line();
        ui.text("Type:");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 100.0));
        let mut type_idx = usize::from(doc.file_type == FileType::Bgem);
        if ui.combo_simple_string("##file_type", &mut type_idx, &TYPE_ITEMS) {
            let file_type = if type_idx == 0 {
                FileType::Bgsm
            } else {
                FileType::Bgem
            };
            retype = Some(file_type);
        }
        if doc.dirty {
            ui.same_line();
            ui.text_colored(semantic_color(ui, "warning"), " [Modified]");
        }
        if let Some(path) = &doc.file_path {
            ui.text_disabled(path);
        }
        if let Some(file_type) = retype {
            self.request_replace(Replace::SetType(file_type));
        }
    }

    pub fn draw_tabs(&mut self, ui: &Ui) {
        let Some(_bar) = ui.tab_bar("material_tabs") else {
            return;
        };
        let file_type = self.doc.file_type;
        let mut tab = |ui: &Ui, title: &str, child: &str, form: &str, fields: &[FieldDef]| {
            if let Some(_t) = ui.tab_item(title) {
                ui.child_window(child).build(ui, || {
                    begin_form(ui, form, 210.0, || self.draw_fields(ui, fields));
                });
            }
        };
        tab(
            ui,
            "General",
            "general_scroll",
            "general_fields",
            GENERAL_FIELDS,
        );
        match file_type {
            FileType::Bgsm => tab(
                ui,
                "Material",
                "material_scroll",
                "material_fields",
                MATERIAL_FIELDS,
            ),
            FileType::Bgem => tab(
                ui,
                "Effect",
                "effect_scroll",
                "effect_fields",
                EFFECT_FIELDS,
            ),
        }
    }

    fn draw_fields(&mut self, ui: &Ui, fields: &[FieldDef]) {
        for field in fields {
            let doc = &self.doc;
            if let Some(value) = draw_field(
                ui,
                field,
                doc.fields.get(field.attr),
                doc.version,
                &doc.fields,
            ) {
                self.doc.set_field(field.attr, value, true);
            }
        }
    }

    pub fn draw_menu(&mut self, ui: &Ui) {
        if let Some(_m) = ui.begin_menu("File") {
            if ui.menu_item_with_shortcut("New", "Ctrl+N") {
                self.new_material();
            }
            if ui.menu_item_with_shortcut("Open...", "Ctrl+O") {
                self.open_file_dialog();
            }
            if ui.menu_item_enabled_selected(
                "Save",
                Some("Ctrl+S"),
                false,
                self.doc.file_path.is_some(),
            ) {
                self.save_file();
            }
            if ui.menu_item("Save As...") {
                self.save_file_as();
            }
            ui.separator();
            if ui.menu_item("Import JSON...") {
                self.import_json();
            }
            if ui.menu_item_enabled_selected(
                "Export JSON...",
                None::<&str>,
                false,
                !self.doc.fields.is_empty(),
            ) {
                self.export_json();
            }
            ui.separator();
            if !self.doc.recent_files.is_empty()
                && let Some(_r) = ui.begin_menu("Recent Files")
            {
                for path in self.doc.recent_files.clone() {
                    if ui.menu_item(&path) {
                        self.open_file(&path);
                    }
                }
            }
        }
        if let Some(_m) = ui.begin_menu("Edit") {
            if ui.menu_item_enabled_selected(
                "Undo",
                Some("Ctrl+Z"),
                false,
                !self.doc.undo_stack.is_empty(),
            ) {
                self.doc.undo();
            }
            if ui.menu_item_enabled_selected(
                "Redo",
                Some("Ctrl+Y"),
                false,
                !self.doc.redo_stack.is_empty(),
            ) {
                self.doc.redo();
            }
        }
    }

    pub fn process_shortcuts(&mut self, ui: &Ui) {
        if !ui.io().key_ctrl() {
            return;
        }
        if ui.is_key_pressed(Key::N) {
            self.new_material();
        } else if ui.is_key_pressed(Key::O) {
            self.open_file_dialog();
        } else if ui.is_key_pressed(Key::S) {
            self.save_file();
        } else if ui.is_key_pressed(Key::Z) {
            self.doc.undo();
        } else if ui.is_key_pressed(Key::Y) {
            self.doc.redo();
        }
    }

    pub fn draw_toolbar(&mut self, ui: &Ui, icon_font: ui_kit::dear_app::imgui::FontId) {
        let font = Some(icon_font);
        if toolbar_button(ui, font, ICON_FILE) {
            self.new_material();
        }
        ui.set_item_tooltip(format!(
            "New {} Material",
            self.doc.file_type.as_str().to_uppercase()
        ));
        ui.same_line();
        if toolbar_button(ui, font, ICON_FOLDER_OPEN) {
            self.open_file_dialog();
        }
        ui.set_item_tooltip("Open Material");
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(self.doc.file_path.is_none());
            if toolbar_button(ui, font, ICON_FLOPPY_DISK) {
                self.save_file();
            }
            ui.set_item_tooltip("Save (Ctrl+S)");
        }
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(self.doc.undo_stack.is_empty());
            if toolbar_button(ui, font, ICON_ROTATE_LEFT) {
                self.doc.undo();
            }
            ui.set_item_tooltip("Undo");
        }
        ui.same_line();
        let _d = ui.begin_disabled_with_cond(self.doc.redo_stack.is_empty());
        if toolbar_button(ui, font, ICON_ROTATE_RIGHT) {
            self.doc.redo();
        }
        ui.set_item_tooltip("Redo");
    }
}
