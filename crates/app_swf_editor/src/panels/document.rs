use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use dear_imgui_cte::{CteUiExt, Language, TextEditor};
use serde_json::Value;
use swf_native::project::merge_shapes;
use swf_native::svg_io::{DEFAULT_SCALE, shape_to_svg, svg_to_shapes};
use swf_native::tags::DefineShapeTag;
use ui_kit::dear_app::imgui::{ChildFlags, InputTextMultilineFlags, TabItemFlags, TreeNodeFlags, Ui};

use ui_kit::widgets::scaled;

use crate::app::SwfEditorApp;
use crate::commands::{JobValue, group_digits};
use crate::core::Core;
use crate::document::{Mode, atomic_write, binary_scene};
use crate::movie::{Movie, MovieTag, split_tags};

const NO_MOVIE: &str = "Build a source project or open a binary SWF to inspect compiled classes.";
const SHAPE_CODES: [u16; 4] = [2, 22, 32, 83];

pub fn tag_name(code: u16) -> &'static str {
    match code {
        0 => "End",
        1 => "ShowFrame",
        2 => "DefineShape",
        4 => "PlaceObject",
        6 => "DefineBits",
        9 => "Background",
        10 => "DefineFont",
        11 => "DefineText",
        12 => "DoAction (AS1/2)",
        14 => "DefineSound",
        20 => "DefineBitsLossless",
        21 => "DefineBitsJPEG2",
        22 => "DefineShape2",
        26 => "PlaceObject2",
        28 => "RemoveObject2",
        32 => "DefineShape3",
        33 => "DefineText2",
        35 => "DefineBitsJPEG3",
        36 => "DefineBitsLossless2",
        37 => "DefineEditText",
        39 => "DefineSprite",
        43 => "FrameLabel",
        48 => "DefineFont2",
        69 => "FileAttributes",
        70 => "PlaceObject3",
        72 | 82 => "DoABC",
        75 => "DefineFont3",
        76 => "SymbolClass",
        77 => "Metadata",
        83 => "DefineShape4",
        87 => "DefineBinaryData",
        91 => "DefineFont4",
        _ => "Unknown",
    }
}

/// One ColorTextEdit buffer view; `shown` is the buffer key and text it last displayed.
pub struct CodeEditor {
    editor: TextEditor,
    shown: Option<(String, String)>,
}

impl CodeEditor {
    pub fn new(mut editor: TextEditor, language: Language) -> Self {
        editor.set_language(Some(language));
        Self { editor, shown: None }
    }

    /// Shows `text` (reloading it when `key` or the text changed elsewhere) and writes edits back.
    pub fn edit(&mut self, ui: &Ui, id: &str, key: &str, text: &mut String, size: [f32; 2]) {
        if self.shown.as_ref().is_none_or(|(k, t)| k != key || t != text) {
            let _ = self.editor.set_text(text);
        }
        let before = self.editor.text().unwrap_or_default();
        if let Err(e) = ui.text_editor(&mut self.editor, id).size(size).build() {
            log::warn!("Text editor {id}: {e}");
        }
        let value = self.editor.text().unwrap_or_default();
        if value != before {
            *text = value;
        }
        self.shown = Some((key.to_string(), text.clone()));
    }
}

pub struct CodeEditors {
    pub as3: CodeEditor,
    pub manifest: CodeEditor,
}

impl CodeEditors {
    pub fn new(make: &mut dyn FnMut() -> anyhow::Result<TextEditor>) -> anyhow::Result<Self> {
        let mut as3 = make()?;
        // ImGuiColorTextEdit has no AS3 lexer, so C++ colouring is used; paired-glyph completion is off
        // because a queued input burst can leave an extra ')'.
        as3.set_complete_paired_glyphs(false);
        Ok(Self { as3: CodeEditor::new(as3, Language::Cpp), manifest: CodeEditor::new(make()?, Language::Json) })
    }
}

/// Signature, version, width, height, fps, frames.
pub type MovieInfo = (String, u8, i64, i64, f64, usize);

pub struct DocumentPanel {
    pub source_name: String,
    pub new_source_name: String,
    pub classes: Vec<String>,
    pub symbols: Vec<(u16, String)>,
    pub tags: Vec<MovieTag>,
    pub movie_info: Option<MovieInfo>,
    pub class_name: String,
    pub method: String,
    pub inspection: String,
    pub tag_index: usize,
    pub patch_pattern: String,
    pub patch_replacement: String,
    pub prefix: String,
    pub dependencies: Vec<Vec<u8>>,
    pub preview_symbol: String,
    pub preview_frame: i32,
    pub bindings_buffer: Option<String>,
    select_source_tab: bool,
    select_inspector_tab: bool,
    pub focus_next: bool,
    structure_gen: u64,
    method_choices: Option<((u64, String), Vec<String>)>,
    donor: Option<(Vec<u8>, Vec<String>, BTreeSet<String>)>,
}

impl Default for DocumentPanel {
    fn default() -> Self {
        Self {
            source_name: String::new(),
            new_source_name: "B21_NewClass.as".into(),
            classes: Vec::new(),
            symbols: Vec::new(),
            tags: Vec::new(),
            movie_info: None,
            class_name: String::new(),
            method: String::new(),
            inspection: NO_MOVIE.into(),
            tag_index: 0,
            patch_pattern: r#"[["getlex", "Example"]]"#.into(),
            patch_replacement: r#"[["getlex", "Replacement"]]"#.into(),
            prefix: String::new(),
            dependencies: Vec::new(),
            preview_symbol: String::new(),
            preview_frame: 1,
            bindings_buffer: None,
            select_source_tab: false,
            select_inspector_tab: false,
            focus_next: false,
            structure_gen: 0,
            method_choices: None,
            donor: None,
        }
    }
}

/// The last build when it matches the current revision, else a binary document's movie.
pub fn available_movie(core: &Core) -> Option<&[u8]> {
    if let Some((bytes, key)) = &core.compiled {
        if !bytes.is_empty() && *key == core.document.state_key() {
            return Some(bytes);
        }
    }
    (core.document.mode == Mode::Binary).then_some(core.document.movie.as_deref()).flatten()
}

fn pretty(json: &str) -> String {
    serde_json::from_str::<Value>(json).and_then(|v| serde_json::to_string_pretty(&v)).unwrap_or_else(|_| json.to_string())
}

fn is_class_filename(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".as") else { return false };
    let mut chars = stem.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn manifest_scripts(core: &Core, edit: impl FnOnce(&mut Vec<Value>)) -> Result<String, String> {
    let mut project: Value = serde_json::from_str(&core.document.manifest_buffer).map_err(|e| e.to_string())?;
    let obj = project.as_object_mut().ok_or("The project manifest must be a JSON object")?;
    let scripts = obj.entry("scripts").or_insert_with(|| Value::Array(Vec::new()));
    edit(scripts.as_array_mut().ok_or("Manifest scripts must be a JSON array")?);
    serde_json::to_string_pretty(&project).map_err(|e| e.to_string())
}

impl DocumentPanel {
    pub fn reset(&mut self, core: &mut Core) {
        *self = Self::default();
        self.refresh_structure(core);
    }

    pub fn refresh_structure(&mut self, core: &mut Core) {
        (self.classes, self.symbols, self.tags, self.movie_info) = (Vec::new(), Vec::new(), Vec::new(), None);
        self.structure_gen += 1;
        let Some(data) = available_movie(core).map(<[u8]>::to_vec) else { return };
        let result = (|| -> Result<(), String> {
            let movie = Movie::new(&data)?;
            let stage = binary_scene(&movie)?;
            self.movie_info = Some((
                String::from_utf8_lossy(&data[..3]).into_owned(),
                movie.version,
                stage.canvas_width,
                stage.canvas_height,
                stage.fps,
                stage.total_frames(),
            ));
            self.tags = movie.tags;
            self.classes = swf_native::abc_class_names(&data)?;
            self.symbols = swf_native::list_symbols(&data)?;
            if !self.classes.contains(&self.class_name) {
                self.class_name = self.classes.first().cloned().unwrap_or_default();
            }
            Ok(())
        })();
        if let Err(e) = result {
            core.report_error(e);
        }
    }

    /// Selects `class` in the ABC Inspector and focuses the Document window.
    pub fn inspect(&mut self, class: &str) {
        self.class_name = class.to_string();
        self.method.clear();
        self.select_inspector_tab = true;
        self.focus_next = true;
    }

    pub fn add_source(&mut self, core: &mut Core, name: &str, text: &str) -> Result<(), String> {
        if core.document.sources.contains_key(name) {
            return Err(format!("Source {name} is already attached; edit it or remove it first"));
        }
        let manifest = match core.document.mode {
            Mode::Source => Some(manifest_scripts(core, |s| s.push(Value::String(name.into())))?),
            _ => None,
        };
        core.push_undo("Add AS3 source");
        if let Some(m) = manifest {
            core.document.manifest_buffer = m;
        }
        core.document.sources.insert(name.to_string(), text.to_string());
        self.source_name = name.to_string();
        Ok(())
    }

    pub fn new_source(&mut self, core: &mut Core) -> Result<(), String> {
        let name = self.new_source_name.trim().to_string();
        if !is_class_filename(&name) {
            return Err("Use a class filename such as B21_NewClass.as".into());
        }
        let class = &name[..name.len() - 3];
        let text = format!("package {{\n    public class {class} {{\n        public function {class}() {{}}\n    }}\n}}\n");
        self.add_source(core, &name, &text)
    }

    pub fn remove_source(&mut self, core: &mut Core) -> Result<(), String> {
        if self.source_name.is_empty() {
            return Ok(());
        }
        let name = self.source_name.clone();
        if core.document.manifest.get("embedded_sources").and_then(Value::as_object).is_some_and(|m| m.contains_key(&name)) {
            return Err("Removing embedded classes is not supported; revert the source buffer to undo its edits".into());
        }
        let manifest = match core.document.mode {
            Mode::Source => Some(manifest_scripts(core, |s| s.retain(|v| v.as_str() != Some(&name)))?),
            _ => None,
        };
        core.push_undo("Remove AS3 source");
        if let Some(m) = manifest {
            core.document.manifest_buffer = m;
        }
        core.document.sources.shift_remove(&name);
        if let Some(methods) = core.document.manifest.get_mut("native_method_sources").and_then(Value::as_object_mut) {
            methods.remove(&name);
        }
        self.source_name.clear();
        Ok(())
    }

    /// Visual projects: SymbolClass bindings typed as a JSON array.
    pub fn apply_bindings(core: &mut Core, text: &str) -> Result<(), String> {
        let bindings: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if !bindings.is_array() {
            return Err("Class bindings must be a JSON array".into());
        }
        core.document.manifest.insert("exports".into(), bindings);
        Ok(())
    }

    pub fn run_inspection(&mut self, core: &Core, view: &str) -> Result<(), String> {
        let data = available_movie(core).ok_or("Build the current revision first.")?;
        let report = match view {
            "disassembly" => swf_native::abc_disassemble(data, &self.class_name, Some(self.method.as_str()).filter(|m| !m.is_empty())),
            "dependencies" => swf_native::abc_class_references(data, &self.class_name, true),
            _ => swf_native::abc_class_outline(data, &self.class_name),
        }?;
        self.inspection = pretty(&report);
        Ok(())
    }

    fn method_choices(&mut self, core: &Core) -> Result<Vec<String>, String> {
        let key = (self.structure_gen, self.class_name.clone());
        if self.method_choices.as_ref().map(|(k, _)| k) != Some(&key) {
            let data = available_movie(core).ok_or("Build the current revision first.")?;
            let outline: Value = serde_json::from_str(&swf_native::abc_class_outline(data, &self.class_name)?).map_err(|e| e.to_string())?;
            let traits = outline.get("instance_traits").and_then(Value::as_array).cloned().unwrap_or_default();
            let choices = traits
                .iter()
                .filter_map(|t| {
                    let name = t.get("name")?.as_str()?;
                    match t.get("kind")?.as_str()? {
                        "method" => Some(name.to_string()),
                        "getter" => Some(format!("get {name}")),
                        "setter" => Some(format!("set {name}")),
                        _ => None,
                    }
                })
                .collect();
            self.method_choices = Some((key, choices));
        }
        Ok(self.method_choices.as_ref().unwrap().1.clone())
    }

    pub fn render_symbol(&self, core: &Core) -> Result<Vec<u8>, String> {
        let data = available_movie(core).ok_or("Build the current revision before rendering a symbol")?;
        if self.preview_symbol.is_empty() || !self.symbols.iter().any(|(id, n)| *id != 0 && *n == self.preview_symbol) {
            return Err("Choose an exported artwork character (document class 0 has no static symbol preview)".into());
        }
        swf_native::render_symbol_png(data, &self.preview_symbol, self.preview_frame.clamp(1, 1000) as u16, 1.0)
    }

    fn selected_shape(&self) -> Result<swf_native::shapes::ShapeDef, String> {
        let tag = &self.tags[self.tag_index];
        Ok(DefineShapeTag::parse(&tag.payload, tag.code)?.shape)
    }
}

fn attempt(app: &mut SwfEditorApp, action: impl FnOnce(&mut SwfEditorApp) -> Result<(), String>) {
    if let Err(e) = action(app) {
        app.core.report_error(e);
    }
}

fn panel(app: &mut SwfEditorApp) -> (&mut DocumentPanel, &mut Core) {
    (&mut app.panels.document, &mut app.core)
}

pub fn recover_method(app: &mut SwfEditorApp) -> Result<(), String> {
    let (class, method) = (app.panels.document.class_name.clone(), app.panels.document.method.trim().to_string());
    let name = format!("{class}::{method}");
    if app.core.document.sources.contains_key(&name) {
        let p = &mut app.panels.document;
        p.source_name = name;
        (p.select_source_tab, p.focus_next) = (true, true);
        app.core.status_text = "Opened the existing method source buffer".into();
        return Ok(());
    }
    app.jobs.start(&app.core.document, "native_method_source", move |doc, _| {
        let movie = doc.movie.ok_or("No movie loaded")?;
        let json = swf_native::recover_as3_method_source(&movie, &class, &method)?;
        serde_json::from_str(&json).map(JobValue::MethodSource).map_err(|e| e.to_string())
    })?;
    app.core.status_text = "Recovering existing method AS3 with the native backend...".into();
    Ok(())
}

pub fn apply_class(app: &mut SwfEditorApp, augment: bool) {
    let p = &app.panels.document;
    let Some(text) = app.core.document.sources.get(&p.source_name).cloned() else { return };
    let targets = BTreeMap::from([(p.class_name.clone(), text)]);
    let dependencies = p.dependencies.clone();
    let label = if augment { "Merge AS3 members" } else { "Replace AS3 class" };
    app.start_binary_edit(label, move |mut doc| doc.apply_sources(&targets, augment, &dependencies));
}

pub fn patch_method(app: &mut SwfEditorApp) -> Result<(), String> {
    let p = &app.panels.document;
    for json in [&p.patch_pattern, &p.patch_replacement] {
        serde_json::from_str::<Value>(json).map_err(|e| e.to_string())?;
    }
    if p.class_name.is_empty() || p.method.is_empty() {
        return Err("Choose a class and a specific method for patching".into());
    }
    let (class, method, pattern, replacement) = (p.class_name.clone(), p.method.clone(), p.patch_pattern.clone(), p.patch_replacement.clone());
    app.start_binary_edit("Patch AS3 method", move |doc| {
        swf_native::patch_as3_method(&doc.movie.ok_or("No movie loaded")?, &class, &method, &pattern, &replacement, 1)
    });
    Ok(())
}

pub fn rename_classes(app: &mut SwfEditorApp) {
    let prefix = app.panels.document.prefix.trim().to_string();
    if !prefix.is_empty() {
        app.start_binary_edit("Rename AS3 classes", move |doc| {
            swf_native::rename_as3_classes(&doc.movie.ok_or("No movie loaded")?, &prefix, &[])
        });
    }
}

pub fn replace_tag(app: &mut SwfEditorApp, payload: Vec<u8>) {
    let index = app.panels.document.tag_index;
    app.start_binary_edit("Replace tag", move |doc| Movie::new(&doc.movie.ok_or("No movie loaded")?)?.replace_tag(index, &payload));
}

pub fn replace_shape(app: &mut SwfEditorApp, svg: &str) -> Result<(), String> {
    let shapes = svg_to_shapes(svg)?;
    if shapes.is_empty() {
        return Err("SVG contains no vector paths".into());
    }
    let tag = &app.panels.document.tags[app.panels.document.tag_index];
    let id = tag.character_id().ok_or("The selected tag has no character id")?;
    let shape = merge_shapes(&shapes, id);
    app.start_binary_edit("Replace vector shape", move |doc| Movie::new(&doc.movie.ok_or("No movie loaded")?)?.replace_shape(id, &shape));
    Ok(())
}

pub fn inject_selected(app: &mut SwfEditorApp) {
    let Some((data, _, selected)) = &app.panels.document.donor else { return };
    let (data, names): (Vec<u8>, Vec<String>) = (data.clone(), selected.iter().cloned().collect());
    if !names.is_empty() {
        app.start_binary_edit("Inject donor symbols", move |doc| swf_native::inject_symbols_into(&data, &doc.movie.ok_or("No movie loaded")?, &names));
    }
}

fn pick(title: &str, filter: (&str, &str)) -> Option<std::path::PathBuf> {
    ui_kit::dialogs::pick_file(title, &[filter], "")
}

fn pick_save(title: &str, filter: (&str, &str), ext: &str) -> Option<std::path::PathBuf> {
    ui_kit::dialogs::pick_save_file(title, &[filter], ext, "", "")
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn draw(ui: &Ui, app: &mut SwfEditorApp) {
    if std::mem::take(&mut app.core.document_changed) {
        let (p, core) = panel(app);
        p.reset(core);
    }
    if std::mem::take(&mut app.core.refresh_structure) {
        let (p, core) = panel(app);
        p.refresh_structure(core);
    }
    if let Some(name) = app.core.focus_source.take() {
        let p = &mut app.panels.document;
        p.source_name = name;
        (p.select_source_tab, p.focus_next) = (true, true);
    }
    let doc = &app.core.document;
    let name = doc
        .path
        .as_deref()
        .map(file_name)
        .or_else(|| (!doc.scene.file_path.is_empty()).then(|| file_name(Path::new(&doc.scene.file_path))))
        .unwrap_or_else(|| "Untitled".into());
    ui.text(format!("{name}{}  |  {}", if doc.dirty() { " *" } else { "" }, doc.mode.title()));
    ui.text_wrapped(&app.core.status_text);
    let Some(_bar) = ui.tab_bar("document_tabs##swf") else { return };
    let tabs: [(&str, fn(&Ui, &mut SwfEditorApp)); 4] =
        [("AS3 Sources", draw_sources), ("Structure", draw_structure), ("ABC Inspector", draw_inspector), ("Build & Preview", draw_build)];
    for (title, draw_tab) in tabs {
        let p = &app.panels.document;
        let wanted = (title == "AS3 Sources" && p.select_source_tab) || (title == "ABC Inspector" && p.select_inspector_tab);
        let flags = if wanted { TabItemFlags::SET_SELECTED } else { TabItemFlags::NONE };
        if let Some(_tab) = ui.tab_item_with_flags(title, None, flags) {
            let p = &mut app.panels.document;
            match title {
                "AS3 Sources" => p.select_source_tab = false,
                "ABC Inspector" => p.select_inspector_tab = false,
                _ => {}
            }
            draw_tab(ui, app);
        }
    }
}

fn draw_sources(ui: &Ui, app: &mut SwfEditorApp) {
    let mode = app.core.document.mode;
    if mode == Mode::Binary {
        ui.text_wrapped("Inspect existing embedded AS3 in ABC Inspector. Native method editing and supplied-source replacement preserve the rest of the movie. General class-source decompilation is not available.");
        if let Some(recovered) = app.core.document.manifest.get("embedded_sources").and_then(Value::as_object).filter(|m| !m.is_empty()) {
            let edited = recovered.iter().filter(|(n, t)| app.core.document.sources.get(*n).map(String::as_str) != t.as_str()).count();
            ui.text(format!("{} recovered files | {edited} changed", recovered.len()));
        }
    }
    if ui.button("Attach .as source") {
        attempt(app, |app| {
            let Some(path) = pick("Attach ActionScript source", ("AS3 source", "*.as")) else { return Ok(()) };
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let (p, core) = panel(app);
            p.add_source(core, &file_name(&path), text.trim_start_matches('\u{feff}'))
        });
    }
    ui.same_line();
    if ui.button("Remove source") {
        attempt(app, |app| {
            let (p, core) = panel(app);
            p.remove_source(core)
        });
    }
    ui.same_line();
    if ui.button("New class source") {
        attempt(app, |app| {
            let (p, core) = panel(app);
            p.new_source(core)
        });
    }
    ui.same_line();
    ui.set_next_item_width(scaled(ui, 220.0));
    ui.input_text("Filename##new_as3", &mut app.panels.document.new_source_name).build();

    let (p, core, editors) = (&mut app.panels.document, &mut app.core, &mut app.panels.editors);
    let names: Vec<String> = core.document.sources.keys().cloned().collect();
    if names.is_empty() {
        ui.text_wrapped("Attach source files to edit and compile AS3. New AS3 menu starts with a document class and game font setup.");
    } else {
        if !names.contains(&p.source_name) {
            p.source_name = names[0].clone();
        }
        let mut index = names.iter().position(|n| *n == p.source_name).unwrap_or(0);
        if ui.combo_simple_string("Source##swf", &mut index, &names) {
            p.source_name = names[index].clone();
        }
        if let Some(m) = core.document.manifest.get("native_method_sources").and_then(|m| m.get(&p.source_name)) {
            let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            let params: Vec<&str> = m.get("parameters").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            ui.text_wrapped(format!("{} | {}({}):{}", s("class"), s("method"), params.join(", "), s("returns")));
            ui.text_wrapped("Edit this method body. Build / Export compiles it with the original signature and preserves the other methods. Native recovery supports a subset of AVM2; inspect bytecode for unsupported methods.");
        }
        let height = (ui.content_region_avail()[1] * 0.55).max(scaled(ui, 100.0));
        let text = core.document.sources.get_mut(&p.source_name).unwrap();
        match editors.as_mut() {
            Some(e) => e.as3.edit(ui, "AS3##swf", &p.source_name, text, [-1.0, height]),
            None => {
                ui.input_text_multiline("AS3##swf", text, [-1.0, height]).flags(InputTextMultilineFlags::ALLOW_TAB_INPUT).build();
            }
        }
    }
    match mode {
        Mode::Source => {
            ui.separator();
            ui.text("Project manifest: stage, sprites, art, scripts and SymbolClass bindings");
            let height = ui.content_region_avail()[1].max(scaled(ui, 80.0));
            let buffer = &mut core.document.manifest_buffer;
            match editors.as_mut() {
                Some(e) => e.manifest.edit(ui, "Manifest##swf", "manifest", buffer, [-1.0, height]),
                None => {
                    ui.input_text_multiline("Manifest##swf", buffer, [-1.0, height]).flags(InputTextMultilineFlags::ALLOW_TAB_INPUT).build();
                }
            }
        }
        Mode::Visual => {
            ui.text_wrapped("Visual projects compile every attached source. Set class bindings below as JSON, for example [{\"character\":0,\"class\":\"MyMenu\"}].");
            let current = serde_json::to_string(core.document.manifest.get("exports").unwrap_or(&Value::Array(Vec::new()))).unwrap_or_default();
            // The typed text survives invalid JSON while the field is active, then resyncs from the manifest.
            let buffer = p.bindings_buffer.get_or_insert(current);
            if ui.input_text("Class bindings##swf", buffer).build() {
                let text = buffer.clone();
                if let Err(e) = DocumentPanel::apply_bindings(core, &text) {
                    core.report_error(e);
                }
            }
            if !ui.is_item_active() {
                p.bindings_buffer = None;
            }
        }
        Mode::Binary => {}
    }
}

fn draw_structure(ui: &Ui, app: &mut SwfEditorApp) {
    let Some(len) = available_movie(&app.core).map(<[u8]>::len) else {
        ui.text_wrapped("Build the current revision to view its compiled structure.");
        return;
    };
    let p = &mut app.panels.document;
    ui.text(format!("{} bytes | {} top-level tags | {} AS3 classes", group_digits(len), p.tags.len(), p.classes.len()));
    if let Some((sig, version, w, h, fps, frames)) = &p.movie_info {
        ui.text(format!("{sig} v{version} | {w} x {h} | {fps} FPS | {frames} frames"));
    }
    if !p.symbols.is_empty() && ui.collapsing_header("Exported symbols / class bindings", TreeNodeFlags::NONE) {
        for (character, name) in p.symbols.clone() {
            if ui.selectable(format!("{character}: {name}")) {
                p.class_name = name.clone();
                if character != 0 {
                    p.preview_symbol = name;
                }
            }
        }
    }
    if ui.button("Refresh structure") {
        let (p, core) = panel(app);
        p.refresh_structure(core);
    }
    let p = &mut app.panels.document;
    ui.child_window("tags##swf").size([-1.0, scaled(ui, 190.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
        for (index, tag) in p.tags.iter().enumerate() {
            let mut label = format!("{index:04}  {} ({})  {} bytes", tag_name(tag.code), tag.code, group_digits(tag.payload.len()));
            if let Some(id) = tag.character_id() {
                label += &format!("  character {id}");
            }
            if ui.selectable_config(label).selected(p.tag_index == index).build() {
                p.tag_index = index;
            }
        }
    });
    p.tag_index = p.tag_index.min(p.tags.len().saturating_sub(1));
    let Some(tag) = p.tags.get(p.tag_index).cloned() else { return };
    if tag.code == 39 {
        match split_tags(tag.payload.get(4..).unwrap_or_default()) {
            Ok(children) => {
                let codes: Vec<String> = children.iter().take(100).map(|t| t.code.to_string()).collect();
                ui.text_wrapped(format!("Sprite timeline: {} nested tags; {}", children.len(), codes.join(", ")));
            }
            Err(e) => app.core.report_error(e),
        }
    }
    if ui.button("Export tag payload") {
        attempt(app, |_| match pick_save("Export tag payload", ("Binary payload", "*.bin"), ".bin") {
            Some(path) => atomic_write(&path, &tag.payload).map_err(|e| e.to_string()),
            None => Ok(()),
        });
    }
    if app.core.document.mode != Mode::Binary {
        return;
    }
    ui.same_line();
    if ui.button("Replace tag payload...") {
        attempt(app, |app| {
            if let Some(path) = pick("Replace selected tag payload", ("Binary payload", "*.bin")) {
                replace_tag(app, std::fs::read(&path).map_err(|e| e.to_string())?);
            }
            Ok(())
        });
    }
    if SHAPE_CODES.contains(&tag.code) {
        if ui.button("Export vector SVG") {
            attempt(app, |app| {
                let shape = app.panels.document.selected_shape()?;
                match pick_save("Export shape SVG", ("SVG", "*.svg"), ".svg") {
                    Some(path) => atomic_write(&path, shape_to_svg(&shape, DEFAULT_SCALE, None).as_bytes()).map_err(|e| e.to_string()),
                    None => Ok(()),
                }
            });
        }
        ui.same_line();
        if ui.button("Replace vector from SVG...") {
            attempt(app, |app| match pick("Replace vector shape", ("SVG", "*.svg")) {
                Some(path) => replace_shape(app, &std::fs::read_to_string(&path).map_err(|e| e.to_string())?),
                None => Ok(()),
            });
        }
    }
    ui.text_wrapped("Raw replacement keeps the tag code and character ID. Payloads must use that tag's binary format. Text/font/bitmap/sound have raw editing only.");
    if ui.button("Inject exported symbols from donor SWF...") {
        attempt(app, |app| {
            let Some(path) = pick("Choose symbol donor", ("SWF", "*.swf")) else { return Ok(()) };
            let data = std::fs::read(&path).map_err(|e| e.to_string())?;
            let names: Vec<String> = swf_native::list_symbols(&data)?.into_iter().map(|(_, n)| n).collect();
            if names.is_empty() {
                return Err("Donor has no SymbolClass exports".into());
            }
            app.panels.document.donor = Some((data, names, BTreeSet::new()));
            Ok(())
        });
    }
    if let Some((_, names, selected)) = &mut app.panels.document.donor {
        for name in names.iter() {
            let mut on = selected.contains(name);
            if ui.checkbox(format!("{name}##donor"), &mut on) {
                if on { selected.insert(name.clone()) } else { selected.remove(name) };
            }
        }
        if ui.button("Inject selected symbols") {
            inject_selected(app);
        }
    }
}

fn draw_inspector(ui: &Ui, app: &mut SwfEditorApp) {
    if available_movie(&app.core).is_none() {
        ui.text_wrapped("Build the current revision first.");
        return;
    }
    let binary = app.core.document.mode == Mode::Binary;
    if app.panels.document.classes.is_empty() {
        ui.text("This movie defines no AS3 classes.");
    } else {
        let p = &mut app.panels.document;
        if !p.classes.contains(&p.class_name) {
            p.class_name = p.classes[0].clone();
        }
        let mut index = p.classes.iter().position(|c| *c == p.class_name).unwrap_or(0);
        if ui.combo_simple_string("Class##swf", &mut index, &p.classes) {
            p.class_name = p.classes[index].clone();
            p.method.clear();
        }
        ui.input_text("Method filter##swf", &mut p.method).build();
        if binary {
            match p.method_choices(&app.core) {
                Ok(choices) => {
                    let mut names = vec!["Select an existing method".to_string()];
                    names.extend(choices);
                    let mut current = names.iter().position(|n| *n == p.method).unwrap_or(0);
                    if ui.combo_simple_string("Existing method##swf", &mut current, &names) {
                        p.method = if current == 0 { String::new() } else { names[current].clone() };
                    }
                }
                Err(e) => app.core.report_error(e),
            }
            let disabled = app.jobs.busy() || app.panels.document.method.trim().is_empty();
            let _d = ui.begin_disabled_with_cond(disabled);
            if ui.button("Edit existing method as AS3") {
                attempt(app, recover_method);
            }
        }
        for (title, view) in [("Outline", "outline"), ("Disassemble", "disassembly"), ("Dependencies", "dependencies")] {
            if ui.button(title) {
                attempt(app, |app| {
                    let (p, core) = panel(app);
                    p.run_inspection(core, view)
                });
            }
            ui.same_line();
        }
        ui.new_line();
        let p = &app.panels.document;
        let doc = &app.core.document;
        let is_method_source = doc.manifest.get("native_method_sources").and_then(|m| m.get(&p.source_name)).is_some();
        if binary && doc.sources.contains_key(&p.source_name) && !is_method_source {
            ui.text_wrapped(format!(
                "Apply {} to {}. Replace requires a complete class; merge keeps existing members absent from the source.",
                p.source_name, p.class_name
            ));
            if ui.button("Replace class from source") {
                apply_class(app, false);
            }
            ui.same_line();
            if ui.button("Merge supplied members") {
                apply_class(app, true);
            }
            if ui.button("Add dependency SWF...") {
                attempt(app, |app| {
                    let Some(path) = pick("Compiler dependency movie", ("SWF", "*.swf")) else { return Ok(()) };
                    let data = std::fs::read(&path).map_err(|e| e.to_string())?;
                    Movie::new(&data)?;
                    app.panels.document.dependencies.push(data);
                    Ok(())
                });
            }
            ui.same_line();
            if ui.button("Clear dependencies") {
                app.panels.document.dependencies.clear();
            }
            ui.text(format!("{} compile dependency movies (not injected)", app.panels.document.dependencies.len()));
        }
    }
    ui.input_text_multiline("Inspection##swf", &mut app.panels.document.inspection, [-1.0, scaled(ui, 220.0)])
        .read_only(true)
        .build();
    if binary && ui.collapsing_header("Advanced ABC operations", TreeNodeFlags::NONE) {
        let p = &mut app.panels.document;
        ui.input_text("Class name prefix", &mut p.prefix).build();
        if ui.button("Rename movie classes") {
            rename_classes(app);
        }
        let p = &mut app.panels.document;
        ui.input_text("Opcode pattern JSON", &mut p.patch_pattern).build();
        ui.input_text("Opcode replacement JSON", &mut p.patch_replacement).build();
        if ui.button("Patch selected method (exactly one match)") {
            attempt(app, patch_method);
        }
    }
}

fn draw_build(ui: &Ui, app: &mut SwfEditorApp) {
    {
        let _d = ui.begin_disabled_with_cond(app.jobs.busy());
        if ui.button("Build / validate current revision") {
            app.start_build(None, false);
        }
        ui.same_line();
        if ui.button("Export SWF...") {
            app.choose_export();
        }
    }
    if app.jobs.busy() && ui.button("Cancel operation") {
        app.jobs.cancel();
        app.core.status_text = "Operation cancelled; its result will be discarded".into();
    }
    ui.input_text("Ruffle executable", &mut app.preview_player).build();
    if ui.button("Choose Ruffle...") {
        if let Some(path) = pick("Ruffle desktop player", ("Executable", "*.exe")) {
            app.preview_player = path.to_string_lossy().into_owned();
        }
    }
    ui.same_line();
    if ui.button("Compile & play in Ruffle") {
        app.start_build(None, true);
    }
    ui.same_line();
    if ui.button("Close preview") {
        app.close_preview();
    }
    ui.text_wrapped("Ruffle runs a disposable compiled copy. Game fonts, Scaleform input, native callbacks and item delivery require in-game verification. The canvas shows vector artwork and does not execute AS3.");
    if app.preview_running() && ui.collapsing_header("Player output", TreeNodeFlags::NONE) {
        let output = app.preview_output();
        ui.text_wrapped(if output.is_empty() { "Player is running; no output yet." } else { &output });
    }
    ui.separator();
    let diagnostics = &app.core.document.diagnostics;
    ui.text_wrapped(if diagnostics.is_empty() {
        "Compiler diagnostics will appear here. Builds use source buffers; external .as files remain untouched."
    } else {
        diagnostics
    });
    ui.separator();
    let p = &mut app.panels.document;
    ui.input_text("Exported artwork symbol", &mut p.preview_symbol).build();
    ui.slider("Symbol frame", 1, 1000, &mut p.preview_frame);
    if ui.button("Render symbol PNG...") {
        attempt(app, |app| {
            let png = app.panels.document.render_symbol(&app.core)?;
            if let Some(path) = pick_save("Export rendered symbol", ("PNG", "*.png"), ".png") {
                atomic_write(&path, &png).map_err(|e| e.to_string())?;
                app.core.status_text = format!("Rendered {}", file_name(&path));
            }
            Ok(())
        });
    }
    ui.text_wrapped("Symbol rendering supports vector/sprite art, gradients and supported bitmaps. Filters, masks, text and script-generated drawing may be unsupported; renderer errors are shown above.");
    let mut threshold = i32::from(app.trace_threshold);
    if ui.slider("Raster trace threshold", 0, 255, &mut threshold) {
        app.trace_threshold = threshold.clamp(0, 255) as u8;
    }
    if ui.button("Import SVG / trace raster...") {
        app.choose_import();
    }
    ui.same_line();
    if ui.button("Export selected SVG...") {
        app.export_svg();
    }
}
