use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use mk_core::game_profiles::PROFILES;
use serde_json::{Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::{ChildFlags, Ui, WindowFlags};
use ui_kit::dialogs::{pick_file, pick_save_file};
use ui_kit::widgets::{begin_form, combo_field, path_row, scaled};

use crate::common::{Batch, Outcome, collect_files, folder_or_file_row, folder_row, has_ext, run_or_cancel};

fn native_hkx_to_xml(data: &[u8]) -> Result<String, String> {
    havok_native::api::havok_hkx_to_xml(data).map_err(|e| e.to_string())
}

fn native_xml_to_hkx(xml: &str) -> Result<Vec<u8>, String> {
    havok_native::api::havok_xml_to_hkx(xml).map_err(|e| e.to_string())
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Annotation texts of `hkaSplineCompressedAnimation` tracks and `hkbBehaviorGraphStringData` event names.
pub fn extract_annotations(xml: &str) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    let (mut annotations, mut events) = (BTreeSet::new(), BTreeSet::new());
    fn param<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
        node.children().find(|c| c.has_tag_name("hkparam") && c.attribute("name") == Some(name))
    }
    fn objects<'a, 'i>(node: roxmltree::Node<'a, 'i>) -> Vec<roxmltree::Node<'a, 'i>> {
        node.children().filter(|c| c.has_tag_name("hkobject")).collect()
    }
    for obj in doc.descendants().filter(|n| n.has_tag_name("hkobject")) {
        match obj.attribute("class") {
            Some("hkaSplineCompressedAnimation") => {
                let Some(tracks) = param(obj, "annotationTracks") else { continue };
                for track in objects(tracks) {
                    let Some(annots) = param(track, "annotations") else { continue };
                    for annot in objects(annots) {
                        if let Some(text) = param(annot, "text").and_then(|t| t.text()).filter(|t| !t.is_empty()) {
                            annotations.insert(text.trim().to_owned());
                        }
                    }
                }
            }
            Some("hkbBehaviorGraphStringData") => {
                let Some(names) = param(obj, "eventNames") else { continue };
                for s in names.children().filter(|c| c.has_tag_name("hkcstring")) {
                    if let Some(text) = s.text().filter(|t| !t.is_empty()) {
                        events.insert(text.trim().to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    Ok((annotations, events))
}

pub struct AnnotationExtractorTool {
    input: String,
    output_dir: String,
    include_subdirs: bool,
    batch: Batch,
}

impl Default for AnnotationExtractorTool {
    fn default() -> Self {
        Self { input: String::new(), output_dir: String::new(), include_subdirs: true, batch: Batch::default() }
    }
}

impl AnnotationExtractorTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        if self.input.is_empty() {
            self.batch.error = "Please select an input path.".into();
            return;
        }
        if self.output_dir.is_empty() {
            self.batch.error = "Please select an output folder.".into();
            return;
        }
        let (input, out, subdirs) = (PathBuf::from(&self.input), self.output_dir.clone(), self.include_subdirs);
        self.batch.start("Annotation extract", move |ctx| {
            let tasks = collect_files(&input, |p| has_ext(p, &["xml"]), subdirs);
            let total = tasks.len();
            if total == 0 {
                return Ok(Outcome::result("No XML files found."));
            }
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            let (mut annotations, mut events) = (BTreeSet::new(), BTreeSet::new());
            for (i, (src, _)) in tasks.iter().enumerate() {
                if ctx.is_cancelled() {
                    break;
                }
                ctx.report(i as u64, total as u64, &format!("Processing: {}", file_name(src)));
                match std::fs::read_to_string(src).map_err(|e| e.to_string()).and_then(|x| extract_annotations(&x)) {
                    Ok((a, e)) => {
                        annotations.extend(a);
                        events.extend(e);
                    }
                    Err(e) => log::warn!("Failed to parse {}: {e}", src.display()),
                }
            }
            let write = |name: &str, set: &BTreeSet<String>| {
                let body: String = set.iter().map(|s| format!("{s}\n")).collect();
                std::fs::write(Path::new(&out).join(name), body).map_err(|e| e.to_string())
            };
            write("annotations.txt", &annotations)?;
            write("eventNames.txt", &events)?;
            ctx.report(total as u64, total as u64, "Done");
            Ok(Outcome::result(format!(
                "Processed {total} files.\nAnnotations: {}\nEvent names: {}\nOutput: {out}",
                annotations.len(),
                events.len()
            )))
        });
    }
}

impl ToolWindow for AnnotationExtractorTool {
    fn id(&self) -> &'static str {
        "annotation_extractor"
    }
    fn title(&self) -> &str {
        "Annotation Extractor"
    }
    fn description(&self) -> &str {
        "Extract annotations from HKX XMLs"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##annotation_extractor", 160.0, || {
            folder_or_file_row(ui, "Input", &mut self.input, "Select folder with XML files", &[("XML", "*.xml"), ("All", "*.*")]);
            folder_row(ui, "Output", &mut self.output_dir, "Select output folder");
        });
        ui.separator();
        ui.checkbox("Include subdirectories", &mut self.include_subdirs);
        ui.spacing();
        ui.separator();
        if run_or_cancel(ui, &self.batch) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn default_settings(&self) -> Value {
        json!({"include_subdirs": true})
    }
    fn apply_settings(&mut self, s: &Value) {
        self.include_subdirs = s["include_subdirs"].as_bool().unwrap_or(true);
    }
    fn settings(&self) -> Value {
        json!({"include_subdirs": self.include_subdirs})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

pub const VERBOSITY_OPTIONS: [&str; 3] = ["Normal", "Quiet (-q)", "Verbose (-v)"];

/// Returns `(processed, failed)`; outputs go next to each source or mirrored under `output_dir`.
pub fn hkx_pack_batch(
    tasks: &[(PathBuf, Option<String>)],
    output_dir: Option<&Path>,
    pack: bool,
    mut each: impl FnMut(usize, usize, &Path) -> bool,
) -> (usize, usize) {
    let (mut processed, mut failed) = (0, 0);
    for (i, (src, rel)) in tasks.iter().enumerate() {
        if !each(i, tasks.len(), src) {
            break;
        }
        let out_dir = output_dir.map(|out| {
            let dir = out.join(rel.as_deref().unwrap_or(""));
            let _ = std::fs::create_dir_all(&dir);
            dir
        });
        let dest_dir = out_dir.unwrap_or_else(|| src.parent().unwrap_or(Path::new("")).to_path_buf());
        let stem = src.file_stem().unwrap_or_default().to_string_lossy();
        let result = if pack {
            std::fs::read_to_string(src)
                .map_err(|e| e.to_string())
                .and_then(|xml| native_xml_to_hkx(&xml))
                .and_then(|bytes| std::fs::write(dest_dir.join(format!("{stem}.hkx")), bytes).map_err(|e| e.to_string()))
        } else {
            std::fs::read(src)
                .map_err(|e| e.to_string())
                .and_then(|data| native_hkx_to_xml(&data))
                .and_then(|xml| std::fs::write(dest_dir.join(format!("{stem}.xml")), xml).map_err(|e| e.to_string()))
        };
        match result {
            Ok(()) => processed += 1,
            Err(e) => {
                log::error!("HKXPack {} failed for {}: {e}", if pack { "pack" } else { "unpack" }, src.display());
                failed += 1;
            }
        }
    }
    (processed, failed)
}

pub struct HkxPackerTool {
    input: String,
    output_dir: String,
    pack_mode: bool,
    include_subdirs: bool,
    verbosity_idx: usize,
    batch: Batch,
}

impl Default for HkxPackerTool {
    fn default() -> Self {
        Self { input: String::new(), output_dir: String::new(), pack_mode: true, include_subdirs: false, verbosity_idx: 0, batch: Batch::default() }
    }
}

impl HkxPackerTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        if self.input.is_empty() {
            self.batch.error = "Please select an input path.".into();
            return;
        }
        let (input, pack, subdirs) = (PathBuf::from(&self.input), self.pack_mode, self.include_subdirs);
        let out = Some(PathBuf::from(&self.output_dir)).filter(|_| !self.output_dir.is_empty());
        self.batch.start("HKX pack", move |ctx| {
            let tasks = collect_files(&input, |p| has_ext(p, &[if pack { "xml" } else { "hkx" }]), subdirs);
            if tasks.is_empty() {
                return Ok(Outcome::result("No matching files to process."));
            }
            let op = if pack { "pack" } else { "unpack" };
            let (processed, failed) = hkx_pack_batch(&tasks, out.as_deref(), pack, |i, n, src| {
                ctx.report(i as u64, n as u64, &format!("{op}: {}", file_name(src)));
                !ctx.is_cancelled()
            });
            ctx.report(1, 1, "Done");
            Ok(Outcome::result(if failed > 0 {
                format!("Done: {processed} OK, {failed} failed")
            } else {
                format!("Done: {processed} files processed")
            }))
        });
    }
}

impl ToolWindow for HkxPackerTool {
    fn id(&self) -> &'static str {
        "hkx_packer"
    }
    fn title(&self) -> &str {
        "HKX Packer"
    }
    fn description(&self) -> &str {
        "Bulk pack/unpack HKX files"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let ext = if self.pack_mode { "*.xml" } else { "*.hkx" };
        begin_form(ui, "##hkx_packer", 160.0, || {
            folder_or_file_row(ui, "Input", &mut self.input, "Select folder with HKX/XML files", &[("HKX/XML", ext), ("All", "*.*")]);
            folder_row(ui, "Output", &mut self.output_dir, "Select output folder (optional)");
            combo_field(ui, "Verbosity", &VERBOSITY_OPTIONS, &mut self.verbosity_idx);
        });
        ui.text_disabled("Leave empty to output next to source");
        ui.separator();
        ui.checkbox("Pack mode (XML -> HKX)", &mut self.pack_mode);
        ui.checkbox("Include subdirectories", &mut self.include_subdirs);
        ui.spacing();
        ui.separator();
        if run_or_cancel(ui, &self.batch) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn default_settings(&self) -> Value {
        json!({"pack_mode": true, "include_subdirs": false, "verbosity_idx": 0})
    }
    fn apply_settings(&mut self, s: &Value) {
        self.pack_mode = s["pack_mode"].as_bool().unwrap_or(true);
        self.include_subdirs = s["include_subdirs"].as_bool().unwrap_or(false);
        self.verbosity_idx = s["verbosity_idx"].as_u64().map_or(0, |v| (v as usize).min(2));
    }
    fn settings(&self) -> Value {
        json!({"pack_mode": self.pack_mode, "include_subdirs": self.include_subdirs, "verbosity_idx": self.verbosity_idx})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[derive(Default)]
pub struct HkxViewerTool {
    input: String,
    xml_text: String,
    has_source: bool,
    dirty: bool,
    error: String,
    result: String,
}

impl HkxViewerTool {
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn input_path(&self) -> &str {
        &self.input
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_document(&self) -> bool {
        !self.xml_text.is_empty()
    }

    pub fn open_file(&mut self, path: &Path) {
        self.open_file_with(path, native_hkx_to_xml);
    }

    fn open_file_with(&mut self, path: &Path, hkx_to_xml: impl Fn(&[u8]) -> Result<String, String>) {
        self.input = path.display().to_string();
        self.xml_text.clear();
        self.has_source = false;
        self.error.clear();
        self.result.clear();
        self.dirty = false;
        let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
        let name = file_name(path);
        match ext.as_str() {
            ".xml" => match std::fs::read(path) {
                Ok(bytes) => {
                    self.xml_text = String::from_utf8_lossy(&bytes).into_owned();
                    self.has_source = true;
                    self.result = format!("Loaded XML: {name}");
                }
                Err(e) => self.error = format!("Failed to read XML: {e}"),
            },
            ".hkx" => match std::fs::read(path).map_err(|e| e.to_string()).and_then(|d| hkx_to_xml(&d)) {
                Ok(xml) => {
                    self.xml_text = xml;
                    self.has_source = true;
                    self.result = format!("Loaded HKX: {name}");
                }
                Err(e) => self.error = format!("Failed to read unpacked XML: {e}"),
            },
            _ => self.error = format!("Unsupported file type: {}", if ext.is_empty() { "[no extension]" } else { &ext }),
        }
    }

    pub fn open_file_dialog(&self) -> Option<PathBuf> {
        pick_file("Select HKX/XML file", &[("HKX/XML", "*.hkx *.xml"), ("All", "*.*")], &self.input)
    }

    pub fn save_file_dialog(&self) -> Option<PathBuf> {
        pick_save_file("Save HKX/XML", &[("HKX", "*.hkx"), ("XML", "*.xml"), ("All", "*.*")], "", "", "")
    }

    /// Saves as XML or repacked HKX by extension; no extension means `.xml`.
    pub fn save_file(&mut self, path: &Path) {
        self.save_file_with(path, native_xml_to_hkx);
    }

    fn save_file_with(&mut self, path: &Path, xml_to_hkx: impl Fn(&str) -> Result<Vec<u8>, String>) {
        let mut path = path.to_path_buf();
        if path.extension().is_none() {
            path.set_extension("xml");
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let name = file_name(&path);
        self.error.clear();
        self.result.clear();
        match ext.as_str() {
            "xml" => match std::fs::write(&path, &self.xml_text) {
                Ok(()) => {
                    self.dirty = false;
                    self.result = format!("Saved XML: {name}");
                }
                Err(e) => self.error = format!("Failed to save XML: {e}"),
            },
            "hkx" => match xml_to_hkx(&self.xml_text).and_then(|b| std::fs::write(&path, b).map_err(|e| e.to_string())) {
                Ok(()) => {
                    self.dirty = false;
                    self.result = format!("Saved HKX: {name}");
                }
                Err(e) => self.error = format!("Failed to save HKX: {e}"),
            },
            _ => self.error = format!("Unsupported save format: .{ext}"),
        }
    }
}

impl ToolWindow for HkxViewerTool {
    fn id(&self) -> &'static str {
        "hkx_viewer"
    }
    fn title(&self) -> &str {
        "HKX Viewer"
    }
    fn description(&self) -> &str {
        "Unpack HKX to XML and inspect the converted text"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        let mut open = None;
        begin_form(ui, "##hkx_viewer_form", 160.0, || {
            let before = self.input.clone();
            let clicked = path_row(ui, "HKX File", &mut self.input);
            if self.input != before && Path::new(&self.input).is_file() {
                open = Some(PathBuf::from(&self.input));
            }
            if clicked && let Some(p) = self.open_file_dialog() {
                open = Some(p);
            }
        });
        if let Some(p) = open {
            self.open_file(&p);
        }
        ui.spacing();
        if ui.button_with_size("Refresh", [scaled(ui, 120.0), 0.0]) {
            if self.input.is_empty() {
                self.error = "Please select an HKX file.".into();
            } else {
                self.open_file(&PathBuf::from(&self.input));
            }
        }
        if !self.input.is_empty() {
            ui.same_line();
            let label = file_name(Path::new(&self.input)) + if self.dirty { " [Modified]" } else { "" };
            ui.text_disabled(label);
        }
        ui.spacing();
        ui.separator();
        ui.spacing();
        if self.xml_text.is_empty() {
            ui.text_disabled("Select an HKX file to inspect its unpacked XML.");
            return;
        }
        if self.has_source {
            ui.text(format!("Source: {}", self.input));
            ui.spacing();
        }
        if ui.input_text_multiline("##hkx_xml_text", &mut self.xml_text, [-1.0, -1.0]).build() {
            self.dirty = true;
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        tool_window::chrome::draw_footer::<()>(ui, &mut self.error, &self.result, None);
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {}
}

pub const PS4_WORKERS: usize = 16;
const PS4_EXTS: [&str; 3] = ["hkx", "nif", "bto"];

pub fn ps4_output_dir(input: &str) -> String {
    if input.is_empty() { String::new() } else { Path::new(input).join("ps4").display().to_string() }
}

pub fn ps4_destination_dir(input: &str, replace_source: bool) -> String {
    if input.is_empty() {
        String::new()
    } else if replace_source {
        input.to_owned()
    } else {
        ps4_output_dir(input)
    }
}

/// `(hkx, nif, bto)` counts under `input`, skipping the `excluded` subtree.
pub fn count_source_ps4_assets(input: &str, excluded: &str) -> (usize, usize, usize) {
    let root = Path::new(input);
    if input.is_empty() || !root.is_dir() {
        return (0, 0, 0);
    }
    let excluded = (!excluded.is_empty()).then(|| std::path::absolute(excluded).unwrap_or_default());
    let mut counts = (0, 0, 0);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                let abs = std::path::absolute(&path).unwrap_or_default();
                if excluded.as_ref().is_none_or(|ex| !abs.as_os_str().eq_ignore_ascii_case(ex.as_os_str())) {
                    stack.push(path);
                }
            } else if has_ext(&path, &["hkx"]) {
                counts.0 += 1;
            } else if has_ext(&path, &["nif"]) {
                counts.1 += 1;
            } else if has_ext(&path, &["bto"]) {
                counts.2 += 1;
            }
        }
    }
    counts
}

#[derive(Debug, Default, PartialEq)]
pub struct Ps4BatchResult {
    pub converted: usize,
    pub skipped: usize,
    /// `(path, error)`, sorted by lower-cased path.
    pub errors: Vec<(String, String)>,
    pub workers: usize,
    pub files: usize,
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

pub type HkxConvert<'a> = dyn Fn(&[u8]) -> Result<Vec<u8>, String> + Sync + 'a;
pub type NifConvert<'a> = dyn Fn(&Path, &Path) -> Result<(), String> + Sync + 'a;

/// Every `.hkx/.nif/.bto` under `source` converted to the same relative path under `output` on `workers` threads.
/// When `output == source` the files are replaced and `<source>/ps4` is skipped; otherwise the output tree is
/// skipped. One bad asset never stops the batch.
pub fn run_ps4_asset_batch_with(
    source: &Path,
    output: &Path,
    skip_existing: bool,
    workers: usize,
    havok: &HkxConvert<'_>,
    nif: &NifConvert<'_>,
) -> Ps4BatchResult {
    let source = std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf());
    let output = std::path::absolute(output).unwrap_or_else(|_| output.to_path_buf());
    let replacing = source.as_os_str().eq_ignore_ascii_case(output.as_os_str());
    let excluded = if replacing { source.join("ps4") } else { output.clone() };
    let mut files = Vec::new();
    walk_files(&source, &mut files);
    files.retain(|p| has_ext(p, &PS4_EXTS) && !p.starts_with(&excluded));
    files.sort_by_key(|p| p.to_string_lossy().to_lowercase());

    let next = AtomicUsize::new(0);
    let tally = Mutex::new(Ps4BatchResult { workers, files: files.len(), ..Default::default() });
    let convert = |src: &Path| -> Result<bool, String> {
        let dest = output.join(src.strip_prefix(&source).unwrap_or(src));
        if !replacing && skip_existing && dest.exists() {
            return Ok(false);
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if has_ext(src, &["hkx"]) {
            let converted = havok(&std::fs::read(src).map_err(|e| e.to_string())?)?;
            let tmp = dest.with_file_name(format!(".{}.ps4.tmp", file_name(&dest)));
            std::fs::write(&tmp, converted).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
        } else {
            nif(src, &dest)?;
        }
        Ok(true)
    };
    std::thread::scope(|scope| {
        for _ in 0..workers.max(1).min(files.len()) {
            scope.spawn(|| {
                while let Some(src) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let outcome = convert(src);
                    let mut t = tally.lock().unwrap();
                    match outcome {
                        Ok(true) => t.converted += 1,
                        Ok(false) => t.skipped += 1,
                        Err(e) => t.errors.push((src.display().to_string(), e)),
                    }
                }
            });
        }
    });
    let mut result = tally.into_inner().unwrap();
    result.errors.sort_by_key(|(p, _)| p.to_lowercase());
    result
}

pub fn run_ps4_asset_batch(source: &Path, output: &Path, skip_existing: bool) -> Ps4BatchResult {
    let havok = |data: &[u8]| havok_native::api::havok_convert_ps4_bytes(data).map_err(|e| e.to_string());
    let nif = |src: &Path, dst: &Path| nif_core_native::processors::process_nif_file(src, dst, "ps4-converter", "{}").map(drop);
    run_ps4_asset_batch_with(source, output, skip_existing, PS4_WORKERS, &havok, &nif)
}

/// Games with a Havok version id, `(display name, version)`, in profile order.
pub fn havok_games() -> Vec<(&'static str, String)> {
    PROFILES.iter().filter_map(|p| p.havok_version_id.map(|v| (p.display_name, v.to_string()))).collect()
}

fn result_text(converted: usize, skipped: usize, errors: &[(String, String)], output: &str) -> (String, Vec<String>) {
    (
        format!("Done: {converted} converted, {skipped} skipped, {} errors. Output: {output}", errors.len()),
        errors.iter().map(|(p, e)| format!("ERROR {p}: {e}")).collect(),
    )
}

#[derive(Debug, PartialEq)]
enum ConvertJob {
    Ps4 { source: PathBuf, destination: PathBuf, skip_existing: bool },
    Version { source: PathBuf, output: PathBuf, target: String, preserve: bool },
}

pub struct HavokConverterTool {
    input: String,
    output_dir: String,
    ps4_mode: bool,
    replace_source: bool,
    source_idx: usize,
    target_idx: usize,
    preserve_structure: bool,
    skip_existing: bool,
    verbose: bool,
    log_lines: std::sync::Arc<Mutex<Vec<String>>>,
    counts_key: Option<(String, bool)>,
    counts: (usize, usize, usize),
    batch: Batch,
}

impl Default for HavokConverterTool {
    fn default() -> Self {
        let mut tool = Self {
            input: String::new(),
            output_dir: String::new(),
            ps4_mode: true,
            replace_source: false,
            source_idx: 0,
            target_idx: 0,
            preserve_structure: true,
            skip_existing: true,
            verbose: false,
            log_lines: Default::default(),
            counts_key: None,
            counts: (0, 0, 0),
            batch: Batch::default(),
        };
        tool.apply_settings(&json!({}));
        tool
    }
}

impl HavokConverterTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn job(&self) -> ConvertJob {
        if self.ps4_mode {
            ConvertJob::Ps4 {
                source: PathBuf::from(&self.input),
                destination: PathBuf::from(ps4_destination_dir(&self.input, self.replace_source)),
                skip_existing: self.skip_existing && !self.replace_source,
            }
        } else {
            let games = havok_games();
            ConvertJob::Version {
                source: PathBuf::from(&self.input),
                output: PathBuf::from(&self.output_dir),
                target: games.get(self.target_idx).map(|g| g.1.clone()).unwrap_or_default(),
                preserve: self.preserve_structure,
            }
        }
    }

    pub fn start(&mut self) {
        self.log_lines.lock().unwrap().clear();
        let (job, log_lines) = (self.job(), self.log_lines.clone());
        self.batch.start("HKX convert", move |_ctx| {
            let (text, lines) = match job {
                ConvertJob::Ps4 { source, destination, skip_existing } => {
                    let r = run_ps4_asset_batch(&source, &destination, skip_existing);
                    result_text(r.converted, r.skipped, &r.errors, &destination.display().to_string())
                }
                ConvertJob::Version { source, output, target, preserve } => {
                    let r = havok_native::api::havok_convert_batch(&source, &output, &target, preserve).map_err(|e| e.to_string())?;
                    let errors: Vec<_> = r.errors.into_iter().map(|e| (e.path, e.error)).collect();
                    result_text(r.converted, r.skipped, &errors, &output.display().to_string())
                }
            };
            *log_lines.lock().unwrap() = lines;
            Ok(Outcome::result(text))
        });
    }

    fn refresh_counts(&mut self) {
        let key = (self.input.clone(), self.ps4_mode);
        if self.counts_key.as_ref() == Some(&key) {
            return;
        }
        let excluded = if self.ps4_mode { ps4_output_dir(&self.input) } else { String::new() };
        let (h, n, b) = count_source_ps4_assets(&self.input, &excluded);
        self.counts = if self.ps4_mode { (h, n, b) } else { (h, 0, 0) };
        self.counts_key = Some(key);
    }

    fn draw_replace_confirmation(&mut self, ui: &Ui) {
        let Some(_popup) = ui.begin_modal_popup_config("Replace source files?##havok_converter").flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
            return;
        };
        let (h, n, b) = self.counts;
        ui.text_wrapped(format!("Replace {} source asset(s) with their PS4 versions?", h + n + b));
        ui.text_wrapped("No backups will be created. This cannot be undone from the tool.");
        ui.spacing();
        if ui.button_with_size("Replace and Convert", [scaled(ui, 150.0), 0.0]) {
            ui.close_current_popup();
            self.start();
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [scaled(ui, 100.0), 0.0]) {
            ui.close_current_popup();
        }
    }
}

impl ToolWindow for HavokConverterTool {
    fn id(&self) -> &'static str {
        "havok_converter"
    }
    fn title(&self) -> &str {
        "PS4 / HKX Converter"
    }
    fn description(&self) -> &str {
        "Recursively convert FO4 HKX, NIF, and BTO assets to PS4, or change HKX versions"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        ui.checkbox("Fallout 4 PS4 (64-bit generic layout)", &mut self.ps4_mode);
        if self.ps4_mode {
            ui.text_wrapped(if self.replace_source {
                "Converts every HKX, NIF, and BTO under the selected folder in place. The original files will be replaced."
            } else {
                "Converts every HKX, NIF, and BTO under the selected folder and preserves its relative path. Original files are not modified."
            });
        } else {
            let names: Vec<&str> = havok_games().iter().map(|g| g.0).collect();
            ui.combo_simple_string("Source Game", &mut self.source_idx, &names);
            ui.combo_simple_string("Target Game", &mut self.target_idx, &names);
        }
        ui.separator();
        begin_form(ui, "##havok_converter", 160.0, || {
            folder_row(ui, "Input", &mut self.input, "Select folder with HKX, NIF, and BTO files");
            if !self.ps4_mode {
                folder_row(ui, "Output", &mut self.output_dir, "Select output folder");
            }
        });
        if self.ps4_mode {
            let destination = ps4_destination_dir(&self.input, self.replace_source);
            let label = if self.replace_source { "Replacing files in" } else { "Output" };
            ui.text_wrapped(format!("{label}: {}", if destination.is_empty() { "[select an input folder]" } else { &destination }));
        }
        ui.separator();
        if self.ps4_mode {
            ui.checkbox("Replace source files", &mut self.replace_source);
            if self.replace_source {
                ui.text_wrapped("Warning: conversion will overwrite the source files without backups.");
            } else {
                ui.checkbox("Skip already converted", &mut self.skip_existing);
            }
        } else {
            ui.checkbox("Preserve directory structure", &mut self.preserve_structure);
            ui.checkbox("Skip already converted", &mut self.skip_existing);
        }
        ui.checkbox("Verbose logging", &mut self.verbose);
        ui.separator();
        self.refresh_counts();
        let can_convert = !self.input.is_empty()
            && (self.ps4_mode || !self.output_dir.is_empty())
            && (self.ps4_mode || self.source_idx != self.target_idx)
            && !self.batch.running();
        let label = match (self.ps4_mode, self.replace_source) {
            (true, true) => "Replace Source Assets with PS4",
            (true, false) => "Convert All to PS4",
            _ => "Convert All",
        };
        let clicked = {
            let _disabled = ui.begin_disabled_with_cond(!can_convert);
            ui.button(label)
        };
        if clicked {
            if self.ps4_mode && self.replace_source {
                ui.open_popup("Replace source files?##havok_converter");
            } else {
                self.start();
            }
        }
        ui.same_line();
        let (h, n, b) = self.counts;
        if self.ps4_mode {
            ui.text_disabled(format!("Found: {h} HKX, {n} NIF, {b} BTO (16 threads)"));
        } else {
            ui.text_disabled(format!("Found: {h} .hkx files"));
        }
        self.draw_replace_confirmation(ui);
        let lines = self.log_lines.lock().unwrap().clone();
        if !lines.is_empty() {
            ui.separator();
            ui.child_window("log").size([0.0, scaled(ui, 150.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
                for line in &lines[lines.len().saturating_sub(100)..] {
                    ui.text_wrapped(line);
                }
            });
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn default_settings(&self) -> Value {
        json!({
            "ps4_mode": true,
            "replace_source": false,
            "source_idx": 0,
            "target_idx": 0,
            "preserve_structure": true,
            "skip_existing": true,
            "verbose": false,
        })
    }
    fn apply_settings(&mut self, s: &Value) {
        self.ps4_mode = s["ps4_mode"].as_bool().unwrap_or(true);
        self.replace_source = s["replace_source"].as_bool().unwrap_or(false);
        self.source_idx = s["source_idx"].as_u64().unwrap_or(0) as usize;
        self.target_idx = s["target_idx"].as_u64().unwrap_or(0) as usize;
        self.preserve_structure = s["preserve_structure"].as_bool().unwrap_or(true);
        self.skip_existing = s["skip_existing"].as_bool().unwrap_or(true);
        self.verbose = s["verbose"].as_bool().unwrap_or(false);
    }
    fn settings(&self) -> Value {
        json!({
            "ps4_mode": self.ps4_mode,
            "replace_source": self.replace_source,
            "source_idx": self.source_idx,
            "target_idx": self.target_idx,
            "preserve_structure": self.preserve_structure,
            "skip_existing": self.skip_existing,
            "verbose": self.verbose,
        })
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotations_and_event_names() {
        let xml = r#"<hkpackfile><hksection>
            <hkobject class="hkaSplineCompressedAnimation"><hkparam name="annotationTracks">
              <hkobject><hkparam name="annotations">
                <hkobject><hkparam name="text"> Hit </hkparam></hkobject>
                <hkobject><hkparam name="text">Attack</hkparam></hkobject>
              </hkparam></hkobject></hkparam></hkobject>
            <hkobject class="hkbBehaviorGraphStringData"><hkparam name="eventNames">
              <hkcstring>weaponFire</hkcstring><hkcstring>Hit</hkcstring></hkparam></hkobject>
            </hksection></hkpackfile>"#;
        let (a, e) = extract_annotations(xml).unwrap();
        assert_eq!(a.into_iter().collect::<Vec<_>>(), ["Attack", "Hit"]);
        assert_eq!(e.into_iter().collect::<Vec<_>>(), ["Hit", "weaponFire"]);

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.xml"), xml).unwrap();
        std::fs::write(dir.path().join("bad.xml"), "<x").unwrap();
        let mut tool = AnnotationExtractorTool::new();
        tool.input = dir.path().display().to_string();
        tool.output_dir = dir.path().join("out").display().to_string();
        tool.start();
        tool.batch.wait();
        assert!(tool.batch.result.starts_with("Processed 2 files.\nAnnotations: 2\nEvent names: 2\nOutput: "), "{}", tool.batch.result);
        assert_eq!(std::fs::read_to_string(dir.path().join("out/annotations.txt")).unwrap(), "Attack\nHit\n");
    }

    #[test]
    fn ps4_paths_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display().to_string();
        assert_eq!(PathBuf::from(ps4_output_dir(&root)), dir.path().join("ps4"));
        assert_eq!(PathBuf::from(ps4_destination_dir(&root, true)), dir.path());
        assert_eq!(PathBuf::from(ps4_destination_dir(&root, false)), dir.path().join("ps4"));
        std::fs::create_dir_all(dir.path().join("nested")).unwrap();
        std::fs::create_dir_all(dir.path().join("ps4")).unwrap();
        for f in ["nested/walk.hkx", "idle.HKX", "ignore.txt", "ps4/old.hkx", "nested/body.NIF", "world.bto"] {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        assert_eq!(count_source_ps4_assets(&root, &ps4_output_dir(&root)), (2, 1, 1));
        assert_eq!(count_source_ps4_assets(&root, "").0, 3);
    }

    #[test]
    fn ps4_batch_routes_all_formats_with_16_workers() {
        let dir = tempfile::tempdir().unwrap();
        let (source, output) = (dir.path().join("source"), dir.path().join("source/ps4"));
        std::fs::create_dir_all(source.join("nested")).unwrap();
        std::fs::write(source.join("nested/idle.hkx"), b"hkx").unwrap();
        std::fs::write(source.join("nested/body.nif"), b"nif").unwrap();
        std::fs::write(source.join("terrain.bto"), b"bto").unwrap();
        let nif_calls = Mutex::new(Vec::new());
        let havok = |d: &[u8]| Ok([d, b"-ps4"].concat());
        let nif = |src: &Path, dst: &Path| {
            let rel = dst.strip_prefix(&output).unwrap_or(dst).to_string_lossy().replace('\\', "/");
            nif_calls.lock().unwrap().push((src.extension().unwrap().to_string_lossy().into_owned(), rel));
            std::fs::write(dst, [std::fs::read(src).unwrap(), b"-ps4".to_vec()].concat()).map_err(|e| e.to_string())
        };
        let r = run_ps4_asset_batch_with(&source, &output, false, PS4_WORKERS, &havok, &nif);
        assert_eq!(r, Ps4BatchResult { converted: 3, skipped: 0, errors: vec![], workers: 16, files: 3 });
        assert_eq!(std::fs::read(output.join("nested/idle.hkx")).unwrap(), b"hkx-ps4");
        let mut calls = std::mem::take(&mut *nif_calls.lock().unwrap());
        calls.sort();
        assert_eq!(calls, [("bto".to_string(), "terrain.bto".to_string()), ("nif".into(), "nested/body.nif".into())]);

        // Re-run skips existing outputs; a failing converter is reported, not fatal.
        let fail = |_: &[u8]| Err::<Vec<u8>, _>("bad packfile".to_string());
        let r = run_ps4_asset_batch_with(&source, &output, true, 4, &fail, &nif);
        assert_eq!((r.converted, r.skipped), (0, 3));
        let r = run_ps4_asset_batch_with(&source, &source, true, 4, &fail, &nif);
        assert_eq!((r.converted, r.skipped, r.errors.len()), (2, 0, 1));
        assert_eq!(r.errors[0].1, "bad packfile");
    }

    #[test]
    fn viewer_open_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let hkx = dir.path().join("idle.hkx");
        std::fs::write(&hkx, b"binary").unwrap();
        let mut tool = HkxViewerTool::new();
        tool.open_file_with(&hkx, |_| Ok("<hkpackfile />".into()));
        assert_eq!((tool.input.as_str(), tool.xml_text.as_str(), tool.result.as_str()), (hkx.to_str().unwrap(), "<hkpackfile />", "Loaded HKX: idle.hkx"));

        tool.dirty = true;
        tool.save_file_with(&dir.path().join("idle"), |_| unreachable!());
        assert_eq!((tool.result.as_str(), tool.dirty), ("Saved XML: idle.xml", false));
        assert_eq!(std::fs::read_to_string(dir.path().join("idle.xml")).unwrap(), "<hkpackfile />");

        let calls = std::cell::Cell::new(0);
        tool.save_file_with(&dir.path().join("out.hkx"), |xml| {
            calls.set(calls.get() + 1);
            Ok(xml.as_bytes().to_vec())
        });
        assert_eq!((calls.get(), tool.result.as_str()), (1, "Saved HKX: out.hkx"));
        assert_eq!(std::fs::read(dir.path().join("out.hkx")).unwrap(), b"<hkpackfile />");

        tool.save_file_with(&dir.path().join("x.txt"), |_| unreachable!());
        assert_eq!(tool.error, "Unsupported save format: .txt");
        tool.open_file(&dir.path().join("x.dds"));
        assert_eq!(tool.error, "Unsupported file type: .dds");
        tool.open_file(&dir.path().join("idle.xml"));
        assert_eq!(tool.result, "Loaded XML: idle.xml");
    }
}
