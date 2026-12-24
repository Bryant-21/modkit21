use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};
use swf_native::svg_io::{shape_to_svg, svg_to_shapes};
use swf_native::trace::{TraceSettings, trace_image_file};
use ui_kit::dear_app::imgui::{Ui, WindowFlags};

use crate::app::SwfEditorApp;
use crate::document::{JobOutcome, Mode, SwfEditingDocument, atomic_write};
use crate::movie::Movie;
use crate::scene::{AffineTransform, EditorDisplayEntry};
use crate::tools::Tools;

pub const UNSAVED_POPUP: &str = "Unsaved SWF edits##swf";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAction {
    New { menu: bool },
    Open(PathBuf),
    Exit,
}

pub enum JobValue {
    Bytes(Vec<u8>),
    /// A recovered method: `{class, method, body, parameters, returns}`.
    MethodSource(Value),
}

pub struct Preview {
    dir: tempfile::TempDir,
    child: Child,
    log: PathBuf,
    failure_reported: bool,
}

pub fn default_save_dialog() -> Option<PathBuf> {
    ui_kit::dialogs::pick_save_file("Save SWF editing project", &[("SWF project", "*.swfproj")], ".swfproj", "", "")
}

pub fn find_ruffle() -> String {
    let exe = if cfg!(windows) { "ruffle.exe" } else { "ruffle" };
    std::env::var_os("PATH")
        .and_then(|paths| std::env::split_paths(&paths).map(|p| p.join(exe)).find(|p| p.is_file()))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Ruffle with its config, cache and storage kept in the disposable preview directory, and no file, network or URL access.
pub fn ruffle_args(directory: &Path) -> Vec<String> {
    let d = |name: &str| directory.join(name).to_string_lossy().into_owned();
    vec![
        "--storage".into(),
        "memory".into(),
        "--config".into(),
        d("config"),
        "--cache-directory".into(),
        d("cache"),
        "--filesystem-access-mode".into(),
        "deny".into(),
        "--tcp-connections".into(),
        "deny".into(),
        "--open-url-mode".into(),
        "deny".into(),
        d("preview.swf"),
    ]
}

impl SwfEditorApp {
    pub fn request_action(&mut self, action: PendingAction) {
        if self.pending.is_some() {
            return;
        }
        if self.core.document.dirty() || self.jobs.busy() {
            self.pending = Some(action);
        } else {
            self.run_action(action);
        }
    }

    fn run_action(&mut self, action: PendingAction) {
        match action {
            PendingAction::New { menu } => {
                self.replace_document(if menu { SwfEditingDocument::menu() } else { SwfEditingDocument::default() });
                self.core.status_text = if menu { "New AS3 menu" } else { "New vector artwork" }.into();
            }
            PendingAction::Open(path) => match SwfEditingDocument::open(&path) {
                Ok(doc) => {
                    let mode = doc.mode.as_str();
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.replace_document(doc);
                    self.core.status_text = format!("Opened {name} ({mode})");
                }
                Err(e) => self.core.report_error(e),
            },
            PendingAction::Exit => self.exit_ready = true,
        }
    }

    pub fn replace_document(&mut self, document: SwfEditingDocument) {
        self.jobs.cancel();
        self.core.document = document;
        self.core.compiled = None;
        self.core.undo_stack.clear();
        self.canvas.captured = None;
        self.tools = Tools::new();
        let (w, h) = (self.core.scene().canvas_width as f64, self.core.scene().canvas_height as f64);
        self.core.camera.canvas_width = w;
        self.core.camera.canvas_height = h;
        self.core.camera.fit_canvas();
        self.canvas.fit_on_next_viewport = true;
        self.canvas.cache.clear();
        self.core.document_changed = true;
        self.generation += 1;
    }

    pub fn new_document(&mut self, menu: bool) {
        self.request_action(PendingAction::New { menu });
    }

    pub fn open_document(&mut self, path: &Path) {
        self.request_action(PendingAction::Open(path.to_path_buf()));
    }

    pub fn choose_open(&mut self) {
        let filters = [("SWF / projects", "*.swf;*.swfproj"), ("All files", "*.*")];
        if let Some(path) = ui_kit::dialogs::pick_file("Open SWF or project", &filters, "") {
            self.open_document(&path);
        }
    }

    pub fn save_document(&mut self, save_as: bool) -> bool {
        let target = match (&self.core.document.path, save_as) {
            (Some(p), false) => Some(p.clone()),
            _ => (self.save_dialog)(),
        };
        let Some(target) = target else { return false };
        match self.core.document.save(&target) {
            Ok(()) => {
                let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.core.status_text = format!("Saved {name}");
                true
            }
            Err(e) => {
                self.core.report_error(e);
                false
            }
        }
    }

    pub fn start_build(&mut self, export_path: Option<&Path>, preview: bool) {
        if let Some(p) = export_path {
            if let Err(e) = self.core.document.check_export_target(p) {
                self.core.report_error(e);
                return;
            }
        }
        let kind = if preview {
            "preview".to_string()
        } else {
            export_path.map_or("build".to_string(), |p| format!("export:{}", p.display()))
        };
        let started = self.jobs.start(&self.core.document, &kind, |snapshot, cancel| {
            snapshot.build(Some(&cancel)).map(JobValue::Bytes)
        });
        match started {
            Ok(()) => self.core.status_text = "Compiling current revision...".into(),
            Err(e) => self.core.report_error(e),
        }
    }

    pub fn choose_export(&mut self) {
        if let Some(path) = ui_kit::dialogs::pick_save_file("Export compiled SWF", &[("SWF movie", "*.swf")], ".swf", "", "") {
            self.start_build(Some(&path), false);
        }
    }

    /// Runs a movie edit off the UI thread; the result commits as one undo step labelled `label`.
    pub fn start_binary_edit<F>(&mut self, label: &str, operation: F)
    where
        F: FnOnce(SwfEditingDocument) -> Result<Vec<u8>, String> + Send + 'static,
    {
        match self.jobs.start(&self.core.document, &format!("edit:{label}"), |doc, _| operation(doc).map(JobValue::Bytes)) {
            Ok(()) => self.core.status_text = format!("{label}..."),
            Err(e) => self.core.report_error(e),
        }
    }

    pub fn poll(&mut self) {
        if let Some(p) = &mut self.preview {
            if !p.failure_reported {
                if let Ok(Some(status)) = p.child.try_wait() {
                    if !status.success() {
                        p.failure_reported = true;
                        let code = status.code().unwrap_or(-1);
                        let output = self.preview_output();
                        self.core.report_error(format!("Ruffle exited with code {code}. {output}"));
                    }
                }
            }
        }
        let Some(outcome) = self.jobs.poll(&self.core.document) else { return };
        let (kind, value) = match outcome {
            JobOutcome::Error(e) => return self.core.report_error(e),
            JobOutcome::Stale(message) => {
                self.core.status_text = message;
                return;
            }
            JobOutcome::Done(kind, value) => (kind, value),
        };
        if let Err(e) = self.commit_job(&kind, value) {
            self.core.report_error(e);
        }
    }

    fn commit_job(&mut self, kind: &str, value: JobValue) -> Result<(), String> {
        match value {
            JobValue::MethodSource(v) => {
                let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
                let name = format!("{}::{}", s("class"), s("method"));
                if self.core.document.sources.contains_key(&name) {
                    return Err("This method already has a source buffer; select it in AS3 Sources".into());
                }
                self.core.push_undo("Recover existing method AS3");
                let doc = &mut self.core.document;
                doc.sources.insert(name.clone(), s("body"));
                let methods = doc.manifest.entry("native_method_sources").or_insert_with(|| json!({}));
                methods[&name] = json!({"class": s("class"), "method": s("method"), "baseline": s("body"),
                    "parameters": v.get("parameters").cloned().unwrap_or(Value::Null),
                    "returns": v.get("returns").cloned().unwrap_or(Value::Null)});
                self.core.focus_source = Some(name);
                self.core.status_text =
                    "Existing method recovered; edit its body and Build / Export to compile that method".into();
            }
            JobValue::Bytes(bytes) if kind.starts_with("edit:") => {
                Movie::new(&bytes)?;
                let label = &kind[5..];
                self.core.push_undo(label);
                self.core.document.movie = Some(bytes);
                self.core.compiled = None;
                self.core.status_text = format!("{label} complete; save the project or export a new SWF");
                self.core.refresh_structure = true;
            }
            JobValue::Bytes(bytes) => {
                self.core.compiled = Some((bytes.clone(), self.core.document.state_key()));
                let missing = swf_native::unbacked_symbol_classes(&bytes)?;
                self.core.document.diagnostics = if missing.is_empty() {
                    "Build completed. All SymbolClass exports are backed by AS3 classes.\nScaleform acceptance still requires testing in game."
                        .into()
                } else {
                    format!("Unbacked SymbolClass bindings: {missing:?}")
                };
                if let Some(path) = kind.strip_prefix("export:") {
                    atomic_write(Path::new(path), &bytes).map_err(|e| e.to_string())?;
                    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    self.core.status_text = format!("Exported {name} ({} bytes)", group_digits(bytes.len()));
                } else if kind == "preview" {
                    self.launch_preview(&bytes)?;
                } else {
                    self.core.status_text = format!("Built {} bytes", group_digits(bytes.len()));
                }
                self.core.refresh_structure = true;
            }
        }
        Ok(())
    }

    pub fn launch_preview(&mut self, data: &[u8]) -> Result<(), String> {
        if self.preview_player.is_empty() || !Path::new(&self.preview_player).is_file() {
            return Err("Choose a Ruffle desktop executable in Build & Preview".into());
        }
        self.close_preview();
        let dir = tempfile::Builder::new().prefix("modbox-swf-preview-").tempdir().map_err(|e| e.to_string())?;
        std::fs::write(dir.path().join("preview.swf"), data).map_err(|e| e.to_string())?;
        let log = dir.path().join("ruffle.log");
        let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        // An explicitly requested interactive player window.
        let child = Command::new(&self.preview_player)
            .args(ruffle_args(dir.path()))
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()
            .map_err(|e| e.to_string())?;
        self.preview = Some(Preview { dir, child, log, failure_reported: false });
        self.core.status_text = "Ruffle preview opened for the compiled revision".into();
        Ok(())
    }

    pub fn preview_output(&self) -> String {
        let Some(p) = &self.preview else { return String::new() };
        let Ok(bytes) = std::fs::read(&p.log) else { return String::new() };
        String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(8192)..]).into_owned()
    }

    pub fn close_preview(&mut self) {
        if let Some(mut p) = self.preview.take() {
            if let Ok(None) = p.child.try_wait() {
                let _ = p.child.kill();
                let _ = p.child.wait();
            }
            drop(p.dir);
        }
    }

    pub fn preview_running(&self) -> bool {
        self.preview.is_some()
    }

    pub fn exit_confirmation_state(&mut self) -> String {
        self.poll();
        self.exit_state_key()
    }

    /// Identity of what an exit approval covered: document object, revision, save state, path, busy job.
    pub fn exit_state_key(&self) -> String {
        let doc = &self.core.document;
        json!([self.generation, doc.state_key(), doc.saved_state, doc.path.as_ref().map(|p| p.display().to_string()), self.jobs.busy()])
            .to_string()
    }

    pub fn reset_exit_confirmation(&mut self) {
        if self.pending_for_exit {
            self.pending = None;
            self.pending_for_exit = false;
        }
        self.exit_cancelled = false;
        self.exit_ready = false;
        self.exit_ready_state = None;
    }

    /// `Some(true)` ready to quit, `Some(false)` cancelled, `None` still asking.
    pub fn confirm_exit(&mut self, ui: Option<&Ui>) -> Option<bool> {
        if self.exit_cancelled {
            self.exit_cancelled = false;
            return Some(false);
        }
        if self.exit_ready {
            self.exit_ready = false;
            let approved = self.exit_ready_state.take();
            if approved.as_deref() == Some(self.exit_confirmation_state().as_str()) {
                return Some(true);
            }
        }
        if !self.core.document.dirty() && !self.jobs.busy() {
            return Some(true);
        }
        if self.pending.is_none() {
            self.pending_for_exit = true;
            self.pending = Some(PendingAction::Exit);
        }
        if let Some(ui) = ui {
            self.draw_pending_dialog(ui);
        }
        None
    }

    /// `choice` is `save`, `discard` or `cancel`; false when nothing was resolved.
    pub fn resolve_pending(&mut self, choice: &str) -> bool {
        if self.pending.is_none() {
            return false;
        }
        match choice {
            "cancel" => {
                self.pending = None;
                self.exit_cancelled = self.pending_for_exit;
                self.pending_for_exit = false;
                return true;
            }
            "save" => {
                if !self.save_document(false) {
                    return false;
                }
            }
            "discard" => {}
            _ => return false,
        }
        let action = self.pending.take().unwrap();
        let for_exit = std::mem::take(&mut self.pending_for_exit);
        self.jobs.cancel();
        if for_exit {
            // Quit-time discard is approval, not a reset: a later workspace can still cancel the quit.
            self.exit_ready_state = Some(self.exit_confirmation_state());
        }
        self.run_action(action);
        true
    }

    pub fn pending(&self) -> Option<&PendingAction> {
        self.pending.as_ref()
    }

    pub fn draw_pending_dialog(&mut self, ui: &Ui) {
        if self.pending.is_none() {
            return;
        }
        if !ui.is_popup_open(UNSAVED_POPUP) {
            ui.open_popup(UNSAVED_POPUP);
        }
        let Some(_popup) = ui.begin_modal_popup_config(UNSAVED_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
            return;
        };
        ui.text_wrapped("Save this editing project before continuing? Exporting a SWF does not save the source project.");
        if self.jobs.busy() {
            ui.text_wrapped("A build is running. Continuing will discard its result.");
        }
        for (label, choice) in [("Save project", "save"), ("Discard edits", "discard"), ("Cancel", "cancel")] {
            if ui.button(label) && self.resolve_pending(choice) {
                ui.close_current_popup();
            }
            ui.same_line();
        }
        ui.new_line();
        if self.core.document.diagnostics.starts_with("Error") || self.core.status_text.starts_with("Error") {
            ui.text_wrapped(&self.core.status_text);
        }
    }

    pub fn import_art(&mut self, path: &Path, threshold: u8) -> Result<(), String> {
        if self.core.document.mode != Mode::Visual {
            return Err(
                "Use Replace vector shape in Structure for binary movies; source projects name SVG assets in their manifest".into(),
            );
        }
        let is_svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let shapes = if is_svg {
            svg_to_shapes(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)?
        } else {
            trace_image_file(path, &TraceSettings { threshold, ..TraceSettings::default() })?
        };
        if shapes.is_empty() {
            return Err("Import produced no drawable paths".into());
        }
        if self.core.active_layer_locked() {
            return Err("The active layer is locked".into());
        }
        self.core.push_undo("Import artwork");
        let count = shapes.len();
        for mut shape in shapes {
            let id = self.core.next_shape_id() as u16;
            shape.shape_id = id;
            self.core.scene_mut().library_symbols.insert(id, shape);
            self.core.active_keyframe().display_list.push(EditorDisplayEntry::new(id, AffineTransform::default()));
        }
        self.core.status_text = format!("Imported {count} vector shapes");
        Ok(())
    }

    pub fn choose_import(&mut self) {
        let filters = [("Artwork", "*.svg;*.png;*.jpg;*.jpeg;*.bmp;*.dds")];
        if let Some(path) = ui_kit::dialogs::pick_file("Import SVG or trace raster", &filters, "") {
            if let Err(e) = self.import_art(&path, self.trace_threshold) {
                self.core.report_error(e);
            }
        }
    }

    /// SVG of the single selected shape; a stale selection (e.g. after a blank keyframe) is an error.
    pub fn selected_shape_svg(&self) -> Result<String, String> {
        let scene = self.core.scene();
        if scene.selection.len() != 1 {
            return Err("Select one vector shape to export as SVG".into());
        }
        let (li, ei) = scene.selection[0];
        let entry = scene
            .layers
            .get(li)
            .and_then(|l| l.keyframe_at(scene.current_frame))
            .and_then(|k| k.display_list.get(ei))
            .ok_or("The selected shape no longer exists")?;
        let shape = scene.library_symbols.get(&entry.shape_id).ok_or("The selected shape no longer exists")?;
        Ok(shape_to_svg(shape, swf_native::svg_io::DEFAULT_SCALE, None))
    }

    pub fn export_svg(&mut self) {
        let result = (|| -> Result<(), String> {
            let svg = self.selected_shape_svg()?;
            let Some(path) = ui_kit::dialogs::pick_save_file("Export selected vector shape", &[("SVG", "*.svg")], ".svg", "", "")
            else {
                return Ok(());
            };
            atomic_write(&path, svg.as_bytes()).map_err(|e| e.to_string())?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.core.status_text = format!("Exported {name}");
            Ok(())
        })();
        if let Err(e) = result {
            self.core.report_error(e);
        }
    }

    pub fn cleanup(&mut self) {
        self.jobs.cancel();
        self.close_preview();
    }
}

pub fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
