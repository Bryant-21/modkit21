//! Transactional SWF editing independent of the UI. Visual and AS3 projects use the CLI's `.swfproj`
//! schema; binary sessions keep the actual movie. Builds never write the source `.as` files or the input SWF.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use swf_native::parser::parse_swf;
use swf_native::project::build_document;
use swf_native::tags::SwfTag;
use swf_native::types::{BitReader, Rect, Rgba};
use swf_native::writer::write_swf;

use crate::movie::{Movie, artwork_metadata_supported, simple_alpha};
use crate::scene::SwfScene;

const VISUAL_TAGS: [u16; 11] = [0, 1, 2, 9, 22, 26, 28, 32, 43, 69, 83];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Visual,
    /// AS3 menu project.
    Source,
    Binary,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Visual => "visual",
            Self::Source => "source",
            Self::Binary => "binary",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Visual => "Visual",
            Self::Source => "Source",
            Self::Binary => "Binary",
        }
    }
}

/// Stage metadata read without asking the artwork parser to decode assets.
pub fn binary_scene(movie: &Movie) -> Result<SwfScene, String> {
    let mut r = BitReader::new(&movie.header);
    let rect = Rect::parse(&mut r)?;
    r.align();
    let mut scene = SwfScene::new(rect.width_px(), rect.height_px(), r.read_ui16()? as f64 / 256.0, SwfScene::default().background);
    scene.timeline_length = r.read_ui16()? as usize;
    for tag in &movie.tags {
        if tag.code == 9 && tag.payload.len() == 3 {
            scene.background = Rgba::new(tag.payload[0], tag.payload[1], tag.payload[2], 255);
        }
    }
    Ok(scene)
}

/// Replace `path` only after the whole output is written and synced; the original survives a failure.
pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut file = tempfile::Builder::new().prefix(&format!(".{name}.")).suffix(".tmp").tempfile_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn resolve(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn digest(text: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn read_text_sig(path: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(path)?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct SwfEditingDocument {
    pub mode: Mode,
    pub scene: SwfScene,
    pub path: Option<PathBuf>,
    pub base_dir: PathBuf,
    pub manifest: Map<String, Value>,
    pub sources: IndexMap<String, String>,
    pub movie: Option<Vec<u8>>,
    pub saved_state: String,
    pub diagnostics: String,
    pub manifest_buffer: String,
    pub original_scene: String,
}

impl Default for SwfEditingDocument {
    fn default() -> Self {
        Self::create(Mode::Visual, SwfScene::default(), Map::new(), IndexMap::new())
    }
}

impl SwfEditingDocument {
    fn create(mode: Mode, scene: SwfScene, manifest: Map<String, Value>, sources: IndexMap<String, String>) -> Self {
        let mut doc = Self {
            mode,
            scene,
            path: None,
            base_dir: std::env::current_dir().unwrap_or_default(),
            manifest,
            sources,
            movie: None,
            saved_state: String::new(),
            diagnostics: String::new(),
            manifest_buffer: String::new(),
            original_scene: String::new(),
        };
        doc.finish_init();
        doc
    }

    /// A source project without a buffer gets one; a fresh document starts saved.
    fn finish_init(&mut self) {
        if self.mode == Mode::Source && self.manifest_buffer.is_empty() {
            let shown: Map<String, Value> = self
                .manifest
                .iter()
                .filter(|(k, _)| *k != "script_sources" && *k != "editor_manifest_buffer")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            self.manifest_buffer = pretty(&Value::Object(shown));
        }
        if self.saved_state.is_empty() {
            self.mark_saved();
        }
    }

    pub fn menu() -> Self {
        let source = r#"package {
    import flash.display.MovieClip;
    import flash.text.TextField;
    import flash.text.TextFormat;
    public class DocumentMenu extends MovieClip {
        public function DocumentMenu() {
            var title:TextField = new TextField();
            title.defaultTextFormat = new TextFormat("$MAIN_Font", 28, 0xFFFFFF);
            title.width = 800;
            title.text = "New Scaleform menu";
            title.x = 32;
            title.y = 32;
            title.selectable = false;
            addChild(title);
        }
    }
}
"#;
        let manifest = json!({"canvas": [1280, 720], "version": 14, "fps": 30,
            "background": "#000000", "scripts": ["DocumentMenu.as"],
            "exports": [{"character": 0, "class": "DocumentMenu"}]});
        let Value::Object(manifest) = manifest else { unreachable!() };
        let mut sources = IndexMap::new();
        sources.insert("DocumentMenu.as".to_string(), source.to_string());
        Self::create(Mode::Source, SwfScene::new(1280, 720, 30.0, Rgba::new(0, 0, 0, 255)), manifest, sources)
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let path = resolve(path);
        let base_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let is_swf = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("swf"));
        if is_swf {
            let data = std::fs::read(&path).map_err(|e| e.to_string())?;
            let movie = Movie::new(&data)?;
            // Only flat vector timelines are freely authored; everything else stays opaque in binary mode.
            let mut visual = movie.tags.iter().all(|t| VISUAL_TAGS.contains(&t.code))
                && artwork_metadata_supported(&movie)?
                && !movie.tags.iter().any(|t| t.code == 69 && t.payload.len() >= 4 && t.payload[0] & 8 != 0);
            if visual {
                for tag in &parse_swf(&data)?.tags {
                    if let SwfTag::PlaceObject2(p) = tag {
                        visual = visual
                            && simple_alpha(p.color_transform.as_deref()).is_ok()
                            && p.clip_depth.is_none()
                            && p.clip_actions.is_none()
                            && p.ratio.is_none();
                    }
                }
            }
            let scene = if visual { SwfScene::from_swf_document(&parse_swf(&data)?)? } else { binary_scene(&movie)? };
            let mut manifest = Map::new();
            manifest.insert("version".into(), json!(movie.version));
            let mut doc = Self::create(if visual { Mode::Visual } else { Mode::Binary }, scene, manifest, IndexMap::new());
            doc.movie = Some(data);
            doc.base_dir = base_dir;
            // Binary originals are never the implicit Save target.
            doc.scene.file_path = path.to_string_lossy().into_owned();
            doc.original_scene = doc.state_key();
            doc.mark_saved();
            return Ok(doc);
        }
        let text = read_text_sig(&path).map_err(|e| e.to_string())?;
        let data: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let Value::Object(map) = &data else { return Err("A SWF project must be a JSON object".into()) };
        let str_map = |key: &str| -> IndexMap<String, String> {
            map.get(key)
                .and_then(Value::as_object)
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
                .unwrap_or_default()
        };
        if map.get("editor_mode").and_then(Value::as_str) == Some("binary") {
            let movie = STANDARD
                .decode(map.get("base_movie").and_then(Value::as_str).unwrap_or_default())
                .map_err(|e| e.to_string())?;
            let mut scene = binary_scene(&Movie::new(&movie)?)?;
            scene.file_path = map.get("original_path").and_then(Value::as_str).unwrap_or_default().to_string();
            let manifest = map.get("binary_options").and_then(Value::as_object).cloned().unwrap_or_default();
            let mut doc = Self::create(Mode::Binary, scene, manifest, str_map("script_sources"));
            doc.path = Some(path);
            doc.base_dir = base_dir;
            doc.movie = Some(movie);
            doc.mark_saved();
            return Ok(doc);
        }
        if map.contains_key("editor_scene") || map.contains_key("layers") {
            let mut scene = SwfScene::from_project(&data)?;
            scene.file_path = map.get("original_path").and_then(Value::as_str).unwrap_or_default().to_string();
            let mut doc = Self::create(Mode::Visual, scene, map.clone(), str_map("script_sources"));
            doc.path = Some(path);
            doc.base_dir = base_dir;
            doc.mark_saved();
            return Ok(doc);
        }
        // Invalid AS3 still opens: it must stay editable before Build.
        let inline = str_map("script_sources");
        let mut sources = IndexMap::new();
        let mut warnings = Vec::new();
        for name in map.get("scripts").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if let Some(text) = inline.get(name) {
                sources.insert(name.to_string(), text.clone());
            } else {
                match read_text_sig(&base_dir.join(name)) {
                    Ok(text) => {
                        sources.insert(name.to_string(), text);
                    }
                    Err(e) => warnings.push(format!("{name}: {e}")),
                }
            }
        }
        let canvas = map.get("canvas").and_then(Value::as_array);
        let dim = |i: usize, d: i64| canvas.and_then(|c| c.get(i)).and_then(Value::as_i64).unwrap_or(d);
        let scene = SwfScene::new(
            dim(0, 550),
            dim(1, 400),
            map.get("fps").and_then(Value::as_f64).unwrap_or(30.0),
            Rgba::from_hex(map.get("background").and_then(Value::as_str).unwrap_or("#333333"), 255)?,
        );
        let mut doc = Self {
            mode: Mode::Source,
            scene,
            path: Some(path),
            base_dir,
            manifest: map.clone(),
            sources,
            movie: None,
            saved_state: String::new(),
            diagnostics: warnings.join("\n"),
            manifest_buffer: map.get("editor_manifest_buffer").and_then(Value::as_str).unwrap_or_default().to_string(),
            original_scene: String::new(),
        };
        doc.finish_init();
        Ok(doc)
    }

    fn sources_json(&self) -> Value {
        Value::Object(self.sources.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
    }

    pub fn project(&self) -> Result<Value, String> {
        let mut project = match self.mode {
            Mode::Binary => {
                return Ok(json!({"editor_mode": "binary", "editor_version": 2,
                    "base_movie": STANDARD.encode(self.movie.as_deref().unwrap_or_default()),
                    "original_path": self.scene.file_path,
                    "script_sources": self.sources_json(),
                    "binary_options": self.manifest}));
            }
            Mode::Visual => {
                let version = self.manifest.get("version").and_then(Value::as_u64).unwrap_or(17);
                let mut p = self.scene.to_authoring_project(version)?;
                p["scripts"] = json!(self.sources.keys().collect::<Vec<_>>());
                p["exports"] = self.manifest.get("exports").cloned().unwrap_or(json!([]));
                p["original_path"] = json!(self.scene.file_path);
                p
            }
            Mode::Source => {
                let p: Value = serde_json::from_str(&self.manifest_buffer).map_err(|e| e.to_string())?;
                if !p.is_object() {
                    return Err("Project manifest must be a JSON object".into());
                }
                p
            }
        };
        project["script_sources"] = self.sources_json();
        Ok(project)
    }

    pub fn state_key(&self) -> String {
        // Editor metadata saves even when a tween cannot be exported.
        let scene = if self.mode == Mode::Visual {
            self.scene.to_project().unwrap_or_else(|e| json!(e))
        } else {
            Value::Null
        };
        let sigs = |values: Vec<(&String, &str)>| -> Value {
            Value::Object(values.into_iter().map(|(k, v)| (k.clone(), json!(digest(v.as_bytes())))).collect())
        };
        let manifest: Map<String, Value> =
            self.manifest.iter().filter(|(k, _)| *k != "embedded_sources").map(|(k, v)| (k.clone(), v.clone())).collect();
        let baseline = sigs(
            self.manifest
                .get("embedded_sources")
                .and_then(Value::as_object)
                .map(|m| m.iter().map(|(k, v)| (k, v.as_str().unwrap_or_default())).collect())
                .unwrap_or_default(),
        );
        let sources = sigs(self.sources.iter().map(|(k, v)| (k, v.as_str())).collect());
        let movie = match (&self.movie, self.mode) {
            (Some(m), Mode::Binary) => json!(digest(m)),
            _ => Value::Null,
        };
        json!([self.mode.as_str(), scene, manifest, baseline, self.manifest_buffer, sources, movie]).to_string()
    }

    pub fn dirty(&self) -> bool {
        self.state_key() != self.saved_state
    }

    pub fn mark_saved(&mut self) {
        self.saved_state = self.state_key();
        self.scene.dirty = false;
    }

    pub fn save(&mut self, path: &Path) -> Result<(), String> {
        let target = resolve(path);
        if !target.extension().is_some_and(|e| e.eq_ignore_ascii_case("swfproj")) {
            return Err("Save an editing project as .swfproj; use Export for .swf".into());
        }
        let mut project = match self.project() {
            Ok(p) => p,
            Err(e) => {
                let buffer_broken = serde_json::from_str::<Value>(&self.manifest_buffer).is_err();
                if self.mode != Mode::Source || !buffer_broken {
                    return Err(e);
                }
                let mut p = self.manifest.clone();
                p.insert("script_sources".into(), self.sources_json());
                p.insert("editor_manifest_buffer".into(), json!(self.manifest_buffer));
                Value::Object(p)
            }
        };
        // Keep asset lookup after Save As without touching external assets.
        if self.mode == Mode::Source {
            if let Some(shapes) = project.get_mut("shapes").and_then(Value::as_array_mut) {
                for shape in shapes {
                    if let Some(svg) = shape.get("svg").and_then(Value::as_str) {
                        let abs = resolve(&self.base_dir.join(svg));
                        shape["svg"] = json!(abs.to_string_lossy());
                    }
                }
            }
            for name in project.get("scripts").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                if !self.sources.contains_key(name) {
                    return Err(format!("Missing source {name}; add it before saving"));
                }
            }
        }
        atomic_write(&target, pretty(&project).as_bytes()).map_err(|e| e.to_string())?;
        self.base_dir = target.parent().map(Path::to_path_buf).unwrap_or_default();
        self.path = Some(target);
        if self.mode == Mode::Source {
            if let Value::Object(m) = project {
                self.manifest = m;
            }
        }
        self.mark_saved();
        Ok(())
    }

    pub fn build(&self, cancel: Option<&AtomicBool>) -> Result<Vec<u8>, String> {
        if self.mode == Mode::Binary {
            let movie = self.movie.clone().ok_or("No movie loaded")?;
            Movie::new(&movie)?;
            if let Some(baseline) = self.manifest.get("embedded_sources").and_then(Value::as_object) {
                if baseline.iter().any(|(name, text)| self.sources.get(name).map(String::as_str) != text.as_str()) {
                    return Err("External recovered-source compilation is unavailable; use native method editing".into());
                }
            }
            let mut result = movie;
            for (name, method) in self.manifest.get("native_method_sources").and_then(Value::as_object).into_iter().flatten() {
                let source = self.sources.get(name).ok_or_else(|| format!("Missing method source {name}"))?;
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Err("Method compilation cancelled".into());
                }
                if Some(source.as_str()) != method.get("baseline").and_then(Value::as_str) {
                    let class = method.get("class").and_then(Value::as_str).unwrap_or_default();
                    let name = method.get("method").and_then(Value::as_str).unwrap_or_default();
                    result = swf_native::replace_as3_method_source(&result, class, name, source)?;
                }
            }
            return Ok(result);
        }
        let project = self.project()?;
        if self.mode == Mode::Visual {
            if let Some(movie) = &self.movie {
                if self.state_key() == self.original_scene {
                    return Ok(movie.clone());
                }
            }
        }
        write_swf(&build_document(&project, &self.base_dir)?, None)
    }

    pub fn export(&self, path: &Path) -> Result<Vec<u8>, String> {
        self.check_export_target(path)?;
        let data = self.build(None)?;
        Movie::new(&data)?;
        atomic_write(path, &data).map_err(|e| e.to_string())?;
        Ok(data)
    }

    pub fn check_export_target(&self, path: &Path) -> Result<(), String> {
        if !self.scene.file_path.is_empty() && resolve(path) == resolve(Path::new(&self.scene.file_path)) {
            return Err("Choose a new SWF output path to preserve the opened original".into());
        }
        Ok(())
    }

    pub fn apply_sources(
        &mut self,
        targets: &BTreeMap<String, String>,
        augment: bool,
        dependencies: &[Vec<u8>],
    ) -> Result<Vec<u8>, String> {
        let movie = match (&self.movie, self.mode) {
            (Some(m), Mode::Binary) => m,
            _ => return Err("Class replacement applies to an opened binary SWF".into()),
        };
        if targets.is_empty() {
            return Err("Select a class and attach its AS3 source first".into());
        }
        let result = if augment {
            swf_native::augment_as3_classes(movie, targets, dependencies)?
        } else {
            swf_native::replace_as3_classes(movie, targets, dependencies)?
        };
        Movie::new(&result)?;
        self.movie = Some(result.clone());
        Ok(result)
    }

    /// `view` is `outline`, `disassembly` or `dependencies`.
    pub fn inspect_class(&self, name: &str, view: &str, method: Option<&str>) -> Result<String, String> {
        let data = self.build(None)?;
        match view {
            "disassembly" => swf_native::abc_disassemble(&data, name, method.filter(|m| !m.is_empty())),
            "dependencies" => swf_native::abc_class_references(&data, name, true),
            _ => swf_native::abc_class_outline(&data, name),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum JobOutcome<T> {
    /// The document changed while the job ran; the result is discarded.
    Stale(String),
    Done(String, T),
    Error(String),
}

/// One build or edit at a time; cancelled or stale results never commit.
pub struct RevisionJob<T> {
    rx: Option<Receiver<Result<T, String>>>,
    key: String,
    pub kind: String,
    cancel: Arc<AtomicBool>,
}

impl<T: Send + 'static> Default for RevisionJob<T> {
    fn default() -> Self {
        Self { rx: None, key: String::new(), kind: String::new(), cancel: Arc::default() }
    }
}

impl<T: Send + 'static> RevisionJob<T> {
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    pub fn start<F>(&mut self, document: &SwfEditingDocument, kind: &str, operation: F) -> Result<(), String>
    where
        F: FnOnce(SwfEditingDocument, Arc<AtomicBool>) -> Result<T, String> + Send + 'static,
    {
        if self.busy() {
            return Err("A SWF operation is already running".into());
        }
        let snapshot = document.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.key = document.state_key();
        self.kind = kind.to_string();
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("swf-build".into())
            .spawn(move || {
                let _ = tx.send(operation(snapshot, cancel));
            })
            .map_err(|e| e.to_string())?;
        self.rx = Some(rx);
        Ok(())
    }

    /// Abandons the running job; its thread finishes on its own and its result is dropped.
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.rx = None;
    }

    pub fn poll(&mut self, document: &SwfEditingDocument) -> Option<JobOutcome<T>> {
        let result = match self.rx.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("SWF operation stopped without a result".into()),
        };
        self.rx = None;
        if self.key != document.state_key() {
            return Some(JobOutcome::Stale("Document changed; discarded the previous result".into()));
        }
        Some(match result {
            Ok(v) => JobOutcome::Done(self.kind.clone(), v),
            Err(e) => JobOutcome::Error(e),
        })
    }
}
