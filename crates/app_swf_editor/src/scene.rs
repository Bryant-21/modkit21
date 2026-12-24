use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use swf_native::parser::SwfDocument;
use swf_native::shapes::ShapeDef;
use swf_native::tags::{DefineShapeTag, SHAPE_TAG_FOR_VERSION};
use swf_native::timeline::DisplayEntry;
use swf_native::types::{BitWriter, Matrix, Rgba};

use crate::movie::simple_alpha;

/// Rounds half to even.
pub fn py_round(v: f64) -> f64 {
    v.round_ties_even()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TweenType {
    #[default]
    None,
    Motion,
    Shape,
}

impl TweenType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Motion => "motion",
            Self::Shape => "shape",
        }
    }
    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "none" => Ok(Self::None),
            "motion" => Ok(Self::Motion),
            "shape" => Ok(Self::Shape),
            other => Err(format!("'{other}' is not a valid TweenType")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayerType {
    #[default]
    Normal,
    Guide,
}

impl LayerType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Guide => "guide",
        }
    }
    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "normal" => Ok(Self::Normal),
            "guide" => Ok(Self::Guide),
            other => Err(format!("'{other}' is not a valid LayerType")),
        }
    }
}

/// Editor-friendly transform decomposed from a SWF MATRIX; x/y in pixels, rotation in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AffineTransform {
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub rotation: f64,
    pub skew_x: f64,
    pub skew_y: f64,
}

impl Default for AffineTransform {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, scale_x: 1.0, scale_y: 1.0, rotation: 0.0, skew_x: 0.0, skew_y: 0.0 }
    }
}

impl AffineTransform {
    pub fn at(x: f64, y: f64) -> Self {
        Self { x, y, ..Self::default() }
    }

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let m = self.to_matrix();
        (m.scale_x * x + m.rotate_skew_1 * y + self.x, m.rotate_skew_0 * x + m.scale_y * y + self.y)
    }

    pub fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let m = self.to_matrix();
        let det = m.scale_x * m.scale_y - m.rotate_skew_0 * m.rotate_skew_1;
        if det.abs() < 1e-10 {
            return (f64::INFINITY, f64::INFINITY);
        }
        let (x, y) = (x - self.x, y - self.y);
        ((m.scale_y * x - m.rotate_skew_1 * y) / det, (m.scale_x * y - m.rotate_skew_0 * x) / det)
    }

    pub fn to_matrix(&self) -> Matrix {
        let (sin_r, cos_r) = self.rotation.to_radians().sin_cos();
        Matrix {
            scale_x: self.scale_x * cos_r,
            scale_y: self.scale_y * (cos_r + sin_r * self.skew_x),
            rotate_skew_0: self.scale_x * sin_r,
            // skew_x shears the local y axis; decomposition keeps reflections without moving placement.
            rotate_skew_1: self.scale_y * (cos_r * self.skew_x - sin_r),
            translate_x: (self.x * 20.0) as i64,
            translate_y: (self.y * 20.0) as i64,
        }
    }

    pub fn from_matrix(m: &Matrix) -> Self {
        let rotation = m.rotate_skew_0.atan2(m.scale_x).to_degrees();
        let sx = (m.scale_x.powi(2) + m.rotate_skew_0.powi(2)).sqrt();
        let sy = if sx != 0.0 {
            (m.scale_x * m.scale_y - m.rotate_skew_0 * m.rotate_skew_1) / sx
        } else {
            (m.scale_y.powi(2) + m.rotate_skew_1.powi(2)).sqrt()
        };
        let shear = if sx != 0.0 && sy != 0.0 {
            (m.scale_x * m.rotate_skew_1 + m.rotate_skew_0 * m.scale_y) / (sx * sy)
        } else {
            0.0
        };
        Self {
            x: m.translate_x as f64 / 20.0,
            y: m.translate_y as f64 / 20.0,
            scale_x: sx,
            scale_y: sy,
            rotation,
            skew_x: shear,
            skew_y: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditorDisplayEntry {
    pub shape_id: u16,
    pub transform: AffineTransform,
    /// 0..=255; fractional when decoded from a CXFORM multiplier.
    pub color_alpha: f64,
    pub instance_name: String,
}

impl EditorDisplayEntry {
    pub fn new(shape_id: u16, transform: AffineTransform) -> Self {
        Self { shape_id, transform, color_alpha: 255.0, instance_name: String::new() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    pub frame: usize,
    pub duration: usize,
    pub display_list: Vec<EditorDisplayEntry>,
    pub tween: TweenType,
    pub label: String,
}

impl Keyframe {
    pub fn new(frame: usize) -> Self {
        Self { frame, duration: 1, display_list: Vec::new(), tween: TweenType::None, label: String::new() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f64,
    pub layer_type: LayerType,
    pub keyframes: Vec<Keyframe>,
}

impl Layer {
    pub fn new(name: impl Into<String>, keyframes: Vec<Keyframe>) -> Self {
        Self { name: name.into(), visible: true, locked: false, opacity: 1.0, layer_type: LayerType::Normal, keyframes }
    }

    /// Index of the keyframe active at `frame` (keyframes are sorted by `frame`).
    pub fn keyframe_index_at(&self, frame: usize) -> Option<usize> {
        for (i, kf) in self.keyframes.iter().enumerate() {
            if kf.frame <= frame && frame < kf.frame + kf.duration {
                return Some(i);
            }
            if kf.frame > frame {
                break;
            }
        }
        None
    }

    pub fn keyframe_at(&self, frame: usize) -> Option<&Keyframe> {
        self.keyframe_index_at(frame).map(|i| &self.keyframes[i])
    }

    pub fn keyframe_at_mut(&mut self, frame: usize) -> Option<&mut Keyframe> {
        self.keyframe_index_at(frame).map(|i| &mut self.keyframes[i])
    }

    pub fn total_frames(&self) -> usize {
        self.keyframes.last().map_or(0, |k| k.frame + k.duration)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SwfScene {
    pub canvas_width: i64,
    pub canvas_height: i64,
    pub fps: f64,
    pub background: Rgba,
    pub layers: Vec<Layer>,
    pub library_symbols: BTreeMap<u16, ShapeDef>,
    // Editor state, not saved.
    pub active_layer_index: usize,
    pub current_frame: usize,
    /// `(layer index, display-list index)` pairs.
    pub selection: Vec<(usize, usize)>,
    pub playing: bool,
    pub file_path: String,
    pub dirty: bool,
    pub timeline_length: usize,
    pub frame_labels: BTreeMap<String, String>,
}

impl Default for SwfScene {
    fn default() -> Self {
        Self::new(550, 400, 30.0, Rgba::new(0x33, 0x33, 0x33, 255))
    }
}

pub struct RenderEntry<'a> {
    pub shape: &'a ShapeDef,
    pub transform: AffineTransform,
    pub opacity: f64,
}

fn shape_ref(shape: &ShapeDef) -> Result<Map<String, Value>, String> {
    let code = *SHAPE_TAG_FOR_VERSION
        .get(shape.shape_version as usize)
        .filter(|&&c| c != 0)
        .ok_or("unsupported shape version")?;
    let bytes = DefineShapeTag { shape: shape.clone(), tag_id: code }.to_bytes()?;
    let mut m = Map::new();
    m.insert("shape_id".into(), json!(shape.shape_id));
    m.insert("tag_code".into(), json!(code));
    m.insert("tag_data".into(), json!(STANDARD.encode(bytes)));
    Ok(m)
}

fn matrix_json(m: &Matrix) -> Value {
    json!({"scale_x": m.scale_x, "scale_y": m.scale_y, "rotate_skew_0": m.rotate_skew_0,
           "rotate_skew_1": m.rotate_skew_1, "translate_x": m.translate_x, "translate_y": m.translate_y})
}

fn f(v: &Value, key: &str, default: f64) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(default)
}

fn u(v: &Value, key: &str, default: usize) -> usize {
    v.get(key).and_then(Value::as_u64).map_or(default, |n| n as usize)
}

fn s<'a>(v: &'a Value, key: &str, default: &'a str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn b(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

impl SwfScene {
    pub fn new(canvas_width: i64, canvas_height: i64, fps: f64, background: Rgba) -> Self {
        Self {
            canvas_width,
            canvas_height,
            fps,
            background,
            layers: vec![Layer::new("Layer 1", vec![Keyframe::new(0)])],
            library_symbols: BTreeMap::new(),
            active_layer_index: 0,
            current_frame: 0,
            selection: Vec::new(),
            playing: false,
            file_path: String::new(),
            dirty: false,
            timeline_length: 1,
            frame_labels: BTreeMap::new(),
        }
    }

    /// Cumulative display-list import: one layer per depth, identical consecutive states merged.
    pub fn from_swf_document(doc: &SwfDocument) -> Result<Self, String> {
        let mut scene = Self::new(
            doc.header.frame_size.width_px(),
            doc.header.frame_size.height_px(),
            doc.header.fps.trunc(),
            doc.background_color,
        );
        scene.timeline_length = doc.header.frame_count as usize;
        scene.library_symbols = doc.shapes.clone();
        scene.layers.clear();
        let tl = &doc.main_timeline;
        scene.frame_labels = tl
            .frames
            .iter()
            .enumerate()
            .filter_map(|(i, fr)| fr.label.as_ref().filter(|l| !l.is_empty()).map(|l| (i.to_string(), l.clone())))
            .collect();
        if tl.frames.is_empty() {
            scene.layers.push(Layer::new("Layer 1", Vec::new()));
            return Ok(scene);
        }
        let frame_dls: Vec<BTreeMap<u16, DisplayEntry>> = (0..tl.frames.len()).map(|i| tl.display_list_at(i)).collect();
        let depths: BTreeSet<u16> = frame_dls.iter().flat_map(|dl| dl.keys().copied()).collect();
        let label_at = |fi: usize| tl.frames[fi].label.clone().unwrap_or_default();
        let make_kf = |start: usize, end: usize, e: &DisplayEntry| -> Result<Keyframe, String> {
            Ok(Keyframe {
                frame: start,
                label: label_at(start),
                duration: end - start,
                tween: TweenType::None,
                display_list: vec![EditorDisplayEntry {
                    shape_id: e.character_id,
                    transform: AffineTransform::from_matrix(&e.matrix),
                    instance_name: e.name.clone().unwrap_or_default(),
                    color_alpha: simple_alpha(e.color_transform.as_deref())?,
                }],
            })
        };
        for (i, &depth) in depths.iter().enumerate() {
            let mut layer = Layer::new(format!("Layer {}", i + 1), Vec::new());
            let mut kf_start: Option<usize> = None;
            let mut prev: Option<&DisplayEntry> = None;
            for fi in 0..frame_dls.len() {
                let entry = frame_dls[fi].get(&depth);
                let same = matches!((entry, prev), (Some(e), Some(p))
                    if e.character_id == p.character_id && e.matrix == p.matrix
                        && e.color_transform == p.color_transform && e.name == p.name);
                if same && label_at(fi).is_empty() {
                    continue;
                }
                if let (Some(p), Some(start)) = (prev, kf_start) {
                    layer.keyframes.push(make_kf(start, fi, p)?);
                }
                kf_start = entry.map(|_| fi);
                prev = entry;
            }
            if let (Some(p), Some(start)) = (prev, kf_start) {
                layer.keyframes.push(make_kf(start, frame_dls.len(), p)?);
            }
            scene.layers.push(layer);
        }
        if scene.layers.is_empty() {
            scene.layers.push(Layer::new("Layer 1", Vec::new()));
        }
        Ok(scene)
    }

    pub fn total_frames(&self) -> usize {
        self.timeline_length.max(self.layers.iter().map(Layer::total_frames).max().unwrap_or(1))
    }

    pub fn render_entries(&self) -> Vec<RenderEntry<'_>> {
        let mut out = Vec::new();
        for layer in &self.layers {
            if !layer.visible || layer.layer_type == LayerType::Guide {
                continue;
            }
            let Some(kf) = layer.keyframe_at(self.current_frame) else { continue };
            for entry in &kf.display_list {
                if let Some(shape) = self.library_symbols.get(&entry.shape_id) {
                    out.push(RenderEntry {
                        shape,
                        transform: entry.transform,
                        opacity: layer.opacity * entry.color_alpha / 255.0,
                    });
                }
            }
        }
        out
    }

    pub fn add_layer(&mut self, name: Option<String>) -> usize {
        let name = name.unwrap_or_else(|| format!("Layer {}", self.layers.len() + 1));
        let mut kf = Keyframe::new(0);
        kf.duration = self.total_frames().max(1);
        let at = self.active_layer_index.min(self.layers.len());
        self.layers.insert(at, Layer::new(name, vec![kf]));
        self.dirty = true;
        at
    }

    pub fn remove_layer(&mut self, index: usize) {
        if self.layers.len() <= 1 {
            return;
        }
        self.layers.remove(index);
        self.selection.clear();
        if self.active_layer_index >= self.layers.len() {
            self.active_layer_index = self.layers.len() - 1;
        }
        self.dirty = true;
    }

    pub fn insert_keyframe(&mut self, frame: usize, blank: bool) -> Result<usize, String> {
        let layer = &mut self.layers[self.active_layer_index];
        if layer.locked {
            return Err("The active layer is locked".into());
        }
        let mut previous = layer.keyframe_index_at(frame);
        if let Some(i) = previous {
            if layer.keyframes[i].frame == frame {
                if blank {
                    layer.keyframes[i].display_list.clear();
                }
                return Ok(i);
            }
        } else {
            previous = layer.keyframe_index_at(frame.saturating_sub(1));
        }
        let (entries, duration) = match previous {
            Some(i) => {
                let p = &mut layer.keyframes[i];
                let entries = if blank { Vec::new() } else { p.display_list.clone() };
                let duration = (p.frame + p.duration) as i64 - frame as i64;
                p.duration = frame - p.frame;
                (entries, duration)
            }
            None => (Vec::new(), 1),
        };
        let mut kf = Keyframe::new(frame);
        kf.duration = duration.max(1) as usize;
        kf.display_list = entries;
        layer.keyframes.push(kf);
        layer.keyframes.sort_by_key(|k| k.frame);
        let index = layer.keyframes.iter().position(|k| k.frame == frame).unwrap_or(0);
        self.selection.clear();
        self.dirty = true;
        Ok(index)
    }

    pub fn to_project(&self) -> Result<Value, String> {
        let layers: Vec<Value> = self.layers.iter().map(layer_json).collect();
        let mut symbols = Map::new();
        for (id, shape) in &self.library_symbols {
            symbols.insert(id.to_string(), Value::Object(shape_ref(shape)?));
        }
        Ok(json!({
            "editor_version": 2,
            "canvas": [self.canvas_width, self.canvas_height],
            "fps": self.fps,
            "background": self.background.to_hex(),
            "timeline_length": self.timeline_length,
            "frame_labels": self.frame_labels,
            "layers": layers,
            "symbols": symbols,
            "metadata": {"author": "B21"},
        }))
    }

    pub fn from_project(data: &Value) -> Result<Self, String> {
        let canvas = data.get("canvas").and_then(Value::as_array);
        let dim = |i: usize, d: i64| canvas.and_then(|c| c.get(i)).and_then(Value::as_i64).unwrap_or(d);
        let mut scene = Self::new(
            dim(0, 550),
            dim(1, 400),
            f(data, "fps", 30.0),
            Rgba::from_hex(s(data, "background", "#333333"), 255)?,
        );
        scene.layers.clear();
        let data = data.get("editor_scene").unwrap_or(data);
        scene.timeline_length = u(data, "timeline_length", 1);
        if let Some(labels) = data.get("frame_labels").and_then(Value::as_object) {
            scene.frame_labels =
                labels.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect();
        }
        for layer in data.get("layers").and_then(Value::as_array).into_iter().flatten() {
            scene.layers.push(layer_from_json(layer)?);
        }
        if scene.layers.is_empty() {
            scene.layers.push(Layer::new("Layer 1", vec![Keyframe::new(0)]));
        }
        for (sid, shape) in data.get("symbols").and_then(Value::as_object).into_iter().flatten() {
            let Some(tag_data) = shape.get("tag_data").and_then(Value::as_str) else {
                return Err("Legacy project contains shape references without geometry; reopen its source SWF".into());
            };
            let bytes = STANDARD.decode(tag_data).map_err(|e| e.to_string())?;
            let code = shape.get("tag_code").and_then(Value::as_u64).unwrap_or(32) as u16;
            let tag = DefineShapeTag::parse(&bytes, code)?;
            scene.library_symbols.insert(sid.parse().map_err(|_| format!("bad symbol id {sid}"))?, tag.shape);
        }
        Ok(scene)
    }

    /// A CLI-packable project plus the exact editor layers and shape geometry.
    pub fn to_authoring_project(&self, version: u64) -> Result<Value, String> {
        let mut stage = Vec::new();
        let mut previous: BTreeSet<usize> = BTreeSet::new();
        let slots: Vec<(usize, usize)> = self
            .layers
            .iter()
            .enumerate()
            .flat_map(|(li, l)| {
                let n = l.keyframes.iter().map(|k| k.display_list.len()).max().unwrap_or(0);
                (0..n).map(move |ei| (li, ei))
            })
            .collect();
        for frame in 0..self.total_frames().max(1) {
            let mut places = Vec::new();
            let mut label = self.frame_labels.get(&frame.to_string()).cloned().unwrap_or_default();
            for (depth0, &(li, ei)) in slots.iter().enumerate() {
                let depth = depth0 + 1;
                let layer = &self.layers[li];
                if !layer.visible || layer.layer_type == LayerType::Guide {
                    continue;
                }
                let Some(kf) = layer.keyframe_at(frame) else { continue };
                let Some(entry) = kf.display_list.get(ei) else { continue };
                if kf.frame == frame && !kf.label.is_empty() {
                    label = kf.label.clone();
                }
                if kf.tween != TweenType::None {
                    return Err("Tween export is not implemented; use explicit keyframes".into());
                }
                if !self.library_symbols.contains_key(&entry.shape_id) {
                    return Err(format!(
                        "Missing vector character {}; use the binary workspace for nested movies",
                        entry.shape_id
                    ));
                }
                let alpha = py_round(entry.color_alpha * layer.opacity);
                let mut place = Map::new();
                place.insert("depth".into(), json!(depth));
                place.insert("character".into(), json!(entry.shape_id));
                place.insert("matrix".into(), matrix_json(&entry.transform.to_matrix()));
                place.insert(
                    "name".into(),
                    if entry.instance_name.is_empty() { Value::Null } else { json!(entry.instance_name) },
                );
                if alpha != 255.0 {
                    // CXFORMWITHALPHA: multiplier terms only, 10-bit fields.
                    let mut w = BitWriter::new();
                    w.write_ubits(1, 0);
                    w.write_ubits(1, 1);
                    w.write_ubits(4, 10);
                    for v in [256.0, 256.0, 256.0, py_round(alpha * 256.0 / 255.0)] {
                        w.write_sbits(10, v as i64);
                    }
                    w.align();
                    place.insert("color_transform".into(), json!(hex(&w.into_bytes())));
                }
                places.push(Value::Object(place));
            }
            let occupied: BTreeSet<usize> =
                places.iter().filter_map(|p| p["depth"].as_u64().map(|d| d as usize)).collect();
            let remove: Vec<usize> = previous.difference(&occupied).copied().collect();
            stage.push(json!({"place": places, "remove": remove, "label": label}));
            previous = occupied;
        }
        let mut shapes = Vec::new();
        for (id, shape) in &self.library_symbols {
            let mut m = Map::new();
            m.insert("id".into(), json!(id));
            m.extend(shape_ref(shape)?);
            shapes.push(Value::Object(m));
        }
        Ok(json!({
            "version": version,
            "canvas": [self.canvas_width, self.canvas_height],
            "fps": self.fps,
            "background": self.background.to_hex(),
            "shapes": shapes,
            "stage": stage,
            "editor_scene": self.to_project()?,
        }))
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn layer_json(layer: &Layer) -> Value {
    json!({
        "name": layer.name,
        "visible": layer.visible,
        "locked": layer.locked,
        "opacity": layer.opacity,
        "type": layer.layer_type.as_str(),
        "keyframes": layer.keyframes.iter().map(|kf| json!({
            "frame": kf.frame,
            "duration": kf.duration,
            "tween": kf.tween.as_str(),
            "label": kf.label,
            "display_list": kf.display_list.iter().map(|de| json!({
                "shape_id": de.shape_id,
                "x": de.transform.x, "y": de.transform.y,
                "scale_x": de.transform.scale_x, "scale_y": de.transform.scale_y,
                "rotation": de.transform.rotation,
                "skew_x": de.transform.skew_x,
                "alpha": de.color_alpha,
                "name": de.instance_name,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn layer_from_json(data: &Value) -> Result<Layer, String> {
    let mut keyframes = Vec::new();
    for kf in data.get("keyframes").and_then(Value::as_array).into_iter().flatten() {
        let display_list = kf
            .get("display_list")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|de| EditorDisplayEntry {
                shape_id: u(de, "shape_id", 0) as u16,
                transform: AffineTransform {
                    x: f(de, "x", 0.0),
                    y: f(de, "y", 0.0),
                    scale_x: f(de, "scale_x", 1.0),
                    scale_y: f(de, "scale_y", 1.0),
                    rotation: f(de, "rotation", 0.0),
                    skew_x: f(de, "skew_x", 0.0),
                    skew_y: 0.0,
                },
                color_alpha: f(de, "alpha", 255.0),
                instance_name: s(de, "name", "").to_string(),
            })
            .collect();
        keyframes.push(Keyframe {
            frame: u(kf, "frame", 0),
            duration: u(kf, "duration", 1),
            tween: TweenType::parse(s(kf, "tween", "none"))?,
            label: s(kf, "label", "").to_string(),
            display_list,
        });
    }
    Ok(Layer {
        name: s(data, "name", "Layer").to_string(),
        visible: b(data, "visible", true),
        locked: b(data, "locked", false),
        opacity: f(data, "opacity", 1.0),
        layer_type: LayerType::parse(s(data, "type", "normal"))?,
        keyframes,
    })
}
