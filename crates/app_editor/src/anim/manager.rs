//! NIF animation playback on the scene tree: NiControllerSequence channels, legacy NiTransformController chains
//! and always-on shader property controllers. Quadratic and TBC keys are approximated as linear.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::{Mat4, Quat, Vec3};
use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{array, field, num, ref_id};
use nif_core::schema::SCHEMA;
use renderer::{Material, SceneNode};

use super::sound_events::parse_sound_text_key;
use crate::particles::runtime::PARTICLE_PREVIEW_SEQUENCE;

pub const LEGACY_TRANSFORM_SEQUENCE: &str = "[Legacy Transform Controllers]";
pub const PROPERTY_CONTROLLERS_SEQUENCE: &str = "[Property Controllers]";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TransformKey {
    pub time: f64,
    pub pos: Option<[f64; 3]>,
    /// `(w, x, y, z)`.
    pub rot: Option<[f64; 4]>,
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloatKey {
    pub time: f64,
    pub value: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorKey {
    pub time: f64,
    pub value: [f64; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SoundEvent {
    pub time: f64,
    pub cue: String,
    pub raw_value: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ControlledChannel {
    pub node_name: String,
    pub transform_keys: Vec<TransformKey>,
    pub float_keys: Vec<FloatKey>,
    pub color_keys: Vec<ColorKey>,
    pub material_var: Option<String>,
    pub material_color_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimSequence {
    pub name: String,
    pub start_time: f64,
    pub stop_time: f64,
    /// 0 loop, 1 reverse, 2 clamp.
    pub cycle_type: i64,
    pub channels: Vec<ControlledChannel>,
    pub sound_events: Vec<SoundEvent>,
}

impl AnimSequence {
    fn new(name: impl Into<String>, start_time: f64, stop_time: f64, cycle_type: i64) -> Self {
        Self { name: name.into(), start_time, stop_time, cycle_type, channels: Vec::new(), sound_events: Vec::new() }
    }

    pub fn duration(&self) -> f64 {
        (self.stop_time - self.start_time).max(0.0001)
    }
}

/// A shader property controller outside any sequence (UV scroll, emissive pulse...).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PropertyController {
    pub node_name: String,
    pub material_var: String,
    pub float_keys: Vec<FloatKey>,
    pub frequency: f64,
    pub phase: f64,
    pub start_time: f64,
    pub stop_time: f64,
    pub cycle_loop: bool,
    pub controller_block_id: i32,
    pub interpolator_block_id: i32,
    pub data_block_id: i32,
    pub target_block_id: i32,
    pub controller_type: String,
    pub property_type: String,
}

fn effect_float_var(id: i64) -> &'static str {
    match id {
        0 => "EmissiveMultiple",
        1 => "Falloff Start Angle",
        2 => "Falloff Stop Angle",
        3 => "Falloff Start Opacity",
        4 => "Falloff Stop Opacity",
        5 => "Alpha Transparency",
        6 => "U Offset",
        7 => "U Scale",
        8 => "V Offset",
        9 => "V Scale",
        _ => "",
    }
}

fn lighting_float_var(id: i64) -> &'static str {
    match id {
        0 => "Refraction Strength",
        1 => "Emissive Multiple",
        2 => "Environment Map Scale",
        3 => "Glossiness",
        4 => "Specular Strength",
        5 => "Alpha",
        6 => "U Offset",
        7 => "U Scale",
        8 => "V Offset",
        9 => "V Scale",
        _ => "",
    }
}

fn is_material_var(var: &str) -> bool {
    material_var(&mut Material::default(), var).is_some()
}

fn material_var<'a>(mat: &'a mut Material, var: &str) -> Option<&'a mut f32> {
    Some(match var {
        "U Offset" => &mut mat.uv_scale_offset[2],
        "V Offset" => &mut mat.uv_scale_offset[3],
        "U Scale" => &mut mat.uv_scale_offset[0],
        "V Scale" => &mut mat.uv_scale_offset[1],
        "EmissiveMultiple" => &mut mat.emissive_mult,
        "Emissive Multiple" => &mut mat.glow_mult,
        "Alpha Transparency" | "Alpha" => &mut mat.emissive_color[3],
        "Environment Map Scale" => &mut mat.env_map_scale,
        "Glossiness" => &mut mat.glossiness,
        "Specular Strength" => &mut mat.spec_strength,
        _ => return None,
    })
}

trait Timed {
    fn time(&self) -> f64;
}
impl Timed for TransformKey {
    fn time(&self) -> f64 {
        self.time
    }
}
impl Timed for FloatKey {
    fn time(&self) -> f64 {
        self.time
    }
}
impl Timed for ColorKey {
    fn time(&self) -> f64 {
        self.time
    }
}

fn bounding_keys<K: Timed>(keys: &[K], t: f64) -> (&K, &K, f64) {
    let (first, last) = (&keys[0], &keys[keys.len() - 1]);
    if keys.len() == 1 || t <= first.time() {
        return (first, first, 0.0);
    }
    if t >= last.time() {
        return (last, last, 0.0);
    }
    let (mut lo, mut hi) = (0, keys.len() - 1);
    while lo < hi - 1 {
        let mid = (lo + hi) / 2;
        if keys[mid].time() <= t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let dt = keys[hi].time() - keys[lo].time();
    (&keys[lo], &keys[hi], if dt > 0.0 { (t - keys[lo].time()) / dt } else { 0.0 })
}

pub fn interpolate_float_keys(keys: &[FloatKey], t: f64) -> f64 {
    if keys.is_empty() {
        return 0.0;
    }
    let (k0, k1, f) = bounding_keys(keys, t);
    k0.value + (k1.value - k0.value) * f
}

fn interpolate_color_keys(keys: &[ColorKey], t: f64) -> [f64; 3] {
    if keys.is_empty() {
        return [1.0; 3];
    }
    let (k0, k1, f) = bounding_keys(keys, t);
    std::array::from_fn(|i| k0.value[i] + (k1.value[i] - k0.value[i]) * f)
}

fn quat(wxyz: [f64; 4]) -> Quat {
    Quat::from_xyzw(wxyz[1] as f32, wxyz[2] as f32, wxyz[3] as f32, wxyz[0] as f32)
}

/// Slerp: shortest path, nlerp when nearly parallel.
fn slerp(q0: Quat, mut q1: Quat, t: f32) -> Quat {
    let mut dot = q0.dot(q1);
    if dot < 0.0 {
        q1 = -q1;
        dot = -dot;
    }
    if dot > 0.9995 {
        return (q0 + (q1 - q0) * t).normalize();
    }
    let theta = dot.min(1.0).acos();
    let s = theta.sin();
    (q0 * (((1.0 - t) * theta).sin() / s) + q1 * ((t * theta).sin() / s)).normalize()
}

fn decompose(m: Mat4) -> (Vec3, Quat, f32) {
    let axes = [m.x_axis.truncate(), m.y_axis.truncate(), m.z_axis.truncate()];
    let lens = axes.map(|a| a.length());
    let units = [Vec3::X, Vec3::Y, Vec3::Z];
    let cols: [Vec3; 3] = std::array::from_fn(|i| if lens[i] > 0.0 { axes[i] / lens[i] } else { units[i] });
    let rot = Quat::from_mat3(&glam::Mat3::from_cols(cols[0], cols[1], cols[2]));
    (m.w_axis.truncate(), rot, (lens[0] + lens[1] + lens[2]) / 3.0)
}

fn compose(pos: Vec3, rot: Quat, scale: f32) -> Mat4 {
    Mat4::from_translation(pos) * Mat4::from_quat(rot) * Mat4::from_scale(Vec3::splat(scale))
}

fn euler_xyz_to_quat(rx: f64, ry: f64, rz: f64) -> [f64; 4] {
    let (cx, sx) = ((rx / 2.0).cos(), (rx / 2.0).sin());
    let (cy, sy) = ((ry / 2.0).cos(), (ry / 2.0).sin());
    let (cz, sz) = ((rz / 2.0).cos(), (rz / 2.0).sin());
    [
        cx * cy * cz + sx * sy * sz,
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
    ]
}

fn sample_pairs(pairs: &[(f64, f64)], t: f64) -> f64 {
    match pairs {
        [] => 0.0,
        [(_, v)] => *v,
        _ if t <= pairs[0].0 => pairs[0].1,
        _ if t >= pairs[pairs.len() - 1].0 => pairs[pairs.len() - 1].1,
        _ => pairs
            .windows(2)
            .find(|w| w[0].0 <= t && t <= w[1].0)
            .map(|w| {
                let dt = w[1].0 - w[0].0;
                w[0].1 + (w[1].1 - w[0].1) * if dt > 0.0 { (t - w[0].0) / dt } else { 0.0 }
            })
            .unwrap_or(pairs[pairs.len() - 1].1),
    }
}

fn block_ref_of(block: &NifBlock, name: &str) -> i32 {
    block.get_field(name).map_or(-1, ref_id)
}

fn string_of(value: &NifValue) -> Option<String> {
    match value {
        NifValue::String(s) | NifValue::Char(s) => (!s.is_empty()).then(|| s.clone()),
        NifValue::Array(parts) => {
            let s: String = parts.iter().filter_map(string_of).collect();
            (!s.is_empty()).then_some(s)
        }
        other => num(other).map(|n| n.to_string()),
    }
}

fn block_string(block: &NifBlock, name: &str) -> Option<String> {
    block.get_field(name).and_then(string_of)
}

fn keys_of<'a>(group: Option<&'a NifValue>) -> &'a [NifValue] {
    group.map_or(&[], |g| array(field(g, "Keys")))
}

fn vec3_of(v: Option<&NifValue>, default: f64) -> [f64; 3] {
    let get = |k| v.and_then(|v| field(v, k)).and_then(num).unwrap_or(default);
    [get("x"), get("y"), get("z")]
}

pub fn extract_position_keys(data: &NifBlock, keys: &mut BTreeMap<OrdF64, TransformKey>) {
    for k in keys_of(data.get_field("Translations")) {
        let t = field(k, "Time").and_then(num).unwrap_or(0.0);
        let Some(value @ NifValue::Struct(_)) = field(k, "Value") else { continue };
        keys.entry(OrdF64(t)).or_insert_with(|| TransformKey { time: t, ..Default::default() }).pos = Some(vec3_of(Some(value), 0.0));
    }
}

/// Quaternion keys from `Rotations`, or the three Euler axes of `XYZ Rotations`.
pub fn extract_rotation_keys(data: &NifBlock, keys: &mut BTreeMap<OrdF64, TransformKey>) {
    let rotations = data.get_field("Rotations").filter(|r| matches!(r, NifValue::Struct(_)));
    let Some(rotations) = rotations else {
        extract_xyz_rotation_keys(data, keys);
        return;
    };
    let list = field(rotations, "Keys").or_else(|| field(rotations, "Quaternion Keys"));
    for k in array(list) {
        let t = field(k, "Time").and_then(num).unwrap_or(0.0);
        let Some(v @ NifValue::Struct(_)) = field(k, "Value") else { continue };
        let get = |n, d| field(v, n).and_then(num).unwrap_or(d);
        keys.entry(OrdF64(t)).or_insert_with(|| TransformKey { time: t, ..Default::default() }).rot =
            Some([get("w", 1.0), get("x", 0.0), get("y", 0.0), get("z", 0.0)]);
    }
}

fn extract_xyz_rotation_keys(data: &NifBlock, keys: &mut BTreeMap<OrdF64, TransformKey>) {
    let groups = array(data.get_field("XYZ Rotations"));
    if groups.is_empty() {
        return;
    }
    let mut axes: Vec<Vec<(f64, f64)>> = groups
        .iter()
        .take(3)
        .map(|g| {
            let mut pairs: Vec<(f64, f64)> = array(field(g, "Keys"))
                .iter()
                .map(|k| (field(k, "Time").and_then(num).unwrap_or(0.0), field(k, "Value").and_then(num).unwrap_or(0.0)))
                .collect();
            pairs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            pairs
        })
        .collect();
    axes.resize(3, Vec::new());
    let mut times: Vec<f64> = axes.iter().flatten().map(|(t, _)| *t).collect();
    times.sort_by(f64::total_cmp);
    times.dedup();
    for t in times {
        let rot = euler_xyz_to_quat(sample_pairs(&axes[0], t), sample_pairs(&axes[1], t), sample_pairs(&axes[2], t));
        keys.entry(OrdF64(t)).or_insert_with(|| TransformKey { time: t, ..Default::default() }).rot = Some(rot);
    }
}

fn extract_scale_keys(data: &NifBlock, keys: &mut BTreeMap<OrdF64, TransformKey>) {
    for k in keys_of(data.get_field("Scales")) {
        let t = field(k, "Time").and_then(num).unwrap_or(0.0);
        let v = field(k, "Value").and_then(num).unwrap_or(1.0);
        keys.entry(OrdF64(t)).or_insert_with(|| TransformKey { time: t, ..Default::default() }).scale = Some(v);
    }
}

/// `f64` with a total order, for key maps keyed by time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrdF64(pub f64);
impl Eq for OrdF64 {}
impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrdF64 {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

pub fn parse_transform_interpolator(nif: &NifFile, block: &NifBlock) -> Vec<TransformKey> {
    let data_ref = block_ref_of(block, "Data");
    if data_ref < 0 {
        return parse_static_transform(block);
    }
    let Some(data) = nif.get_block(data_ref as usize) else { return Vec::new() };
    let mut keys = BTreeMap::new();
    extract_position_keys(data, &mut keys);
    extract_rotation_keys(data, &mut keys);
    extract_scale_keys(data, &mut keys);
    keys.into_values().collect()
}

/// Reads top-level Translation/Rotation/Scale on the interpolator (FO4 nests them in
/// `Transform`, so this finds nothing there).
fn parse_static_transform(block: &NifBlock) -> Vec<TransformKey> {
    let mut key = TransformKey::default();
    if let Some(t @ NifValue::Struct(_)) = block.get_field("Translation") {
        let p = vec3_of(Some(t), 0.0);
        if p != [0.0; 3] {
            key.pos = Some(p);
        }
    }
    if let Some(r @ NifValue::Struct(_)) = block.get_field("Rotation") {
        let get = |n, d| field(r, n).and_then(num).unwrap_or(d);
        key.rot = Some([get("w", 1.0), get("x", 0.0), get("y", 0.0), get("z", 0.0)]);
    }
    if let Some(s) = block.get_field("Scale").and_then(num).filter(|s| *s != 1.0) {
        key.scale = Some(s);
    }
    if key.pos.is_some() || key.rot.is_some() || key.scale.is_some() { vec![key] } else { Vec::new() }
}

pub fn parse_float_interpolator(nif: &NifFile, block: &NifBlock) -> Vec<FloatKey> {
    let data_ref = block_ref_of(block, "Data");
    if data_ref < 0 {
        return block.get_field("Value").and_then(num).map(|v| vec![FloatKey { time: 0.0, value: v }]).unwrap_or_default();
    }
    let Some(data) = nif.get_block(data_ref as usize) else { return Vec::new() };
    let mut out: Vec<FloatKey> = keys_of(data.get_field("Data"))
        .iter()
        .map(|k| FloatKey { time: field(k, "Time").and_then(num).unwrap_or(0.0), value: field(k, "Value").and_then(num).unwrap_or(0.0) })
        .collect();
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    out
}

fn parse_point3_interpolator(nif: &NifFile, block: &NifBlock) -> Vec<ColorKey> {
    let data_ref = block_ref_of(block, "Data");
    if data_ref < 0 {
        return match block.get_field("Value") {
            Some(v @ NifValue::Struct(_)) if field(v, "x").and_then(num).unwrap_or(0.0) > -3.0e38 => {
                vec![ColorKey { time: 0.0, value: vec3_of(Some(v), 1.0) }]
            }
            _ => Vec::new(),
        };
    }
    let Some(data) = nif.get_block(data_ref as usize) else { return Vec::new() };
    let mut out: Vec<ColorKey> = keys_of(data.get_field("Data"))
        .iter()
        .filter_map(|k| {
            let v = field(k, "Value").filter(|v| matches!(v, NifValue::Struct(_)))?;
            Some(ColorKey { time: field(k, "Time").and_then(num).unwrap_or(0.0), value: vec3_of(Some(v), 1.0) })
        })
        .collect();
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    out
}

fn property_type_for(controller_type: &str) -> &'static str {
    if controller_type.contains("EffectShaderProperty") {
        "BSEffectShaderProperty"
    } else if controller_type.contains("LightingShaderProperty") {
        "BSLightingShaderProperty"
    } else {
        ""
    }
}

#[derive(Default)]
pub struct AnimationManager {
    sequences: Vec<AnimSequence>,
    playing: bool,
    paused: bool,
    current: Option<AnimSequence>,
    elapsed: f64,
    /// Node name → child-index path from the scene root.
    node_paths: HashMap<String, Vec<usize>>,
    rest_transforms: HashMap<String, (Vec3, Quat, f32)>,
    speed: f64,
    pub loop_playback: bool,
    /// Set by `update`/`set_time` when node transforms or materials changed this frame.
    pub dirty: bool,
    pub sound_muted: bool,
    property_channels: Vec<PropertyController>,
    prop_elapsed: f64,
    prop_playing: bool,
    rest_materials: HashMap<String, HashMap<String, [f32; 4]>>,
}

impl AnimationManager {
    pub fn new() -> Self {
        Self { speed: 1.0, loop_playback: true, ..Default::default() }
    }

    pub fn sequence(&self, name: &str) -> Option<&AnimSequence> {
        self.sequences.iter().find(|s| s.name == name)
    }

    pub fn property_channels(&self) -> &[PropertyController] {
        &self.property_channels
    }

    /// Rescans after a load or edit; keeps the selected sequence, time and play state when it still exists.
    pub fn scan(&mut self, nif: Option<&NifFile>) {
        let current_name = self.current.as_ref().map(|s| s.name.clone());
        let (elapsed, was_playing, was_paused) = (self.elapsed, self.playing, self.paused);
        self.sequences.clear();
        self.property_channels.clear();
        let Some(nif) = nif else {
            self.current = None;
            self.playing = false;
            self.paused = false;
            self.prop_playing = false;
            self.elapsed = 0.0;
            return;
        };
        for id in nif.find_blocks("NiControllerSequence") {
            let seq = parse_sequence(nif, &nif.blocks[id]);
            if let Some(i) = self.sequences.iter().position(|s| s.name == seq.name) {
                self.sequences[i] = seq;
            } else {
                self.sequences.push(seq);
            }
        }
        if let Some(seq) = scan_legacy_transform_controllers(nif) {
            self.sequences.push(seq);
        }
        self.property_channels = scan_property_controllers(nif);

        match current_name.as_deref() {
            Some(PROPERTY_CONTROLLERS_SEQUENCE) if !self.property_channels.is_empty() => {
                let seq = self.make_property_sequence();
                self.elapsed = elapsed.min(seq.duration());
                self.current = Some(seq);
                (self.playing, self.paused, self.prop_playing) = (was_playing, was_paused, was_playing);
            }
            Some(name) if self.sequence(name).is_some() => {
                let seq = self.sequence(name).cloned().unwrap();
                self.elapsed = elapsed.min(seq.duration());
                self.current = Some(seq);
                (self.playing, self.paused, self.prop_playing) = (was_playing, was_paused, false);
            }
            _ => {
                self.current = None;
                (self.playing, self.paused, self.prop_playing) = (false, false, false);
                self.elapsed = 0.0;
            }
        }
    }

    pub fn sequence_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.sequences.iter().map(|s| s.name.clone()).collect();
        if !self.property_channels.is_empty() {
            names.push(PROPERTY_CONTROLLERS_SEQUENCE.into());
        }
        names
    }

    pub fn has_sequence(&self, name: &str) -> bool {
        match name {
            PARTICLE_PREVIEW_SEQUENCE => false,
            PROPERTY_CONTROLLERS_SEQUENCE => !self.property_channels.is_empty(),
            _ => self.sequence(name).is_some(),
        }
    }

    pub fn play(&mut self, name: &str, root: Option<&mut SceneNode>) {
        match name {
            PARTICLE_PREVIEW_SEQUENCE => return,
            PROPERTY_CONTROLLERS_SEQUENCE => return self.start_property_playback(root),
            _ => {}
        }
        let Some(seq) = self.sequence(name).cloned() else { return };
        if self.paused && self.current.as_ref().is_some_and(|c| c.name == name) {
            self.resume();
            return;
        }
        // Forget the cache first so stop() does not restore stale rest poses over the user's edits.
        self.node_paths.clear();
        self.rest_transforms.clear();
        self.rest_materials.clear();
        self.stop(root);
        self.current = Some(seq);
        self.elapsed = 0.0;
        self.playing = true;
        self.paused = false;
    }

    pub fn pause(&mut self) {
        if self.playing {
            self.playing = false;
            self.paused = true;
            self.prop_playing = false;
        }
    }

    pub fn resume(&mut self) {
        if self.paused && self.current.is_some() {
            self.playing = true;
            self.paused = false;
            if !self.property_channels.is_empty() && self.current.as_ref().is_some_and(|c| c.name == PROPERTY_CONTROLLERS_SEQUENCE) {
                self.prop_playing = true;
            }
        }
    }

    pub fn stop(&mut self, mut root: Option<&mut SceneNode>) {
        if let Some(root) = root.as_deref_mut()
            && !self.rest_transforms.is_empty()
            && !self.node_paths.is_empty()
        {
            for (name, (pos, rot, scale)) in &self.rest_transforms {
                if let Some(node) = self.node_paths.get(name).and_then(|p| node_at(root, p)) {
                    node.transform = compose(*pos, *rot, *scale);
                }
            }
            self.dirty = true;
        }
        if self.prop_playing {
            self.prop_playing = false;
            self.prop_elapsed = 0.0;
        }
        self.restore_materials(root);
        self.playing = false;
        self.paused = false;
        self.current = None;
        self.elapsed = 0.0;
    }

    pub fn select_sequence(&mut self, name: &str) {
        match name {
            PARTICLE_PREVIEW_SEQUENCE => {
                self.current = None;
                self.elapsed = 0.0;
                (self.paused, self.playing) = (false, false);
            }
            PROPERTY_CONTROLLERS_SEQUENCE => {
                if !self.property_channels.is_empty() {
                    self.current = Some(self.make_property_sequence());
                    self.elapsed = 0.0;
                    (self.paused, self.playing) = (true, false);
                }
            }
            _ => {
                if let Some(seq) = self.sequence(name).cloned() {
                    self.current = Some(seq);
                    self.elapsed = 0.0;
                    (self.paused, self.playing) = (true, false);
                }
            }
        }
    }

    /// Scrubs to `t` (clamped to the sequence) and applies that frame.
    pub fn set_time(&mut self, t: f64, root: Option<&mut SceneNode>) {
        let Some(seq) = self.current.as_ref() else { return };
        let t = t.clamp(seq.start_time, seq.stop_time.max(seq.start_time));
        self.elapsed = t - seq.start_time;
        let is_prop = seq.name == PROPERTY_CONTROLLERS_SEQUENCE;
        let Some(root) = root else { return };
        if self.node_paths.is_empty() {
            self.rebuild_node_cache(root);
        }
        if !self.node_paths.is_empty() {
            self.apply_frame(t, root);
            if self.prop_playing || is_prop {
                self.prop_elapsed = t;
                self.apply_property_controllers(t, root);
            }
            self.dirty = true;
        }
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }
    pub fn set_speed(&mut self, value: f64) {
        self.speed = value.max(0.01);
    }
    pub fn is_playing(&self) -> bool {
        self.playing
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    pub fn current_time(&self) -> f64 {
        self.current.as_ref().map_or(0.0, |s| s.start_time + self.elapsed)
    }
    pub fn current_sequence(&self) -> Option<&AnimSequence> {
        self.current.as_ref()
    }
    pub fn invalidate_node_cache(&mut self) {
        self.node_paths.clear();
        self.rest_transforms.clear();
        self.rest_materials.clear();
    }

    /// Advances by `dt`; returns the sound events crossed this frame (none when muted).
    pub fn update(&mut self, dt: f64, root: Option<&mut SceneNode>) -> Vec<SoundEvent> {
        self.dirty = false;
        let Some(root) = root else { return Vec::new() };
        if self.node_paths.is_empty() {
            self.rebuild_node_cache(root);
        }
        if self.prop_playing && !self.property_channels.is_empty() && !self.node_paths.is_empty() {
            self.prop_elapsed += dt * self.speed;
            self.apply_property_controllers(self.prop_elapsed, root);
            self.dirty = true;
        }
        if !self.playing {
            return Vec::new();
        }
        let Some(seq) = self.current.clone() else { return Vec::new() };
        let duration = seq.duration();
        let prev_t = seq.start_time + self.elapsed.min(duration);
        self.elapsed += dt * self.speed;
        let cycle = if self.loop_playback { 0 } else { seq.cycle_type };
        let mut wrapped = false;
        match cycle {
            0 => {
                while self.elapsed >= duration {
                    self.elapsed -= duration;
                    wrapped = true;
                }
            }
            1 => {
                let period = duration * 2.0;
                wrapped = self.elapsed >= period;
                self.elapsed %= period;
            }
            _ if self.elapsed >= duration => {
                self.elapsed = duration;
                self.apply_frame(seq.stop_time, root);
                self.dirty = true;
                self.playing = false;
                self.paused = false;
                return self.sound_events_between(&seq, prev_t, seq.stop_time, false);
            }
            _ => {}
        }
        let local_t = if cycle == 1 && self.elapsed > duration { seq.start_time + (duration * 2.0 - self.elapsed) } else { seq.start_time + self.elapsed };
        self.apply_frame(local_t, root);
        self.dirty = true;
        self.sound_events_between(&seq, prev_t, local_t, wrapped)
    }

    fn sound_events_between(&self, seq: &AnimSequence, prev_t: f64, t: f64, wrapped: bool) -> Vec<SoundEvent> {
        if self.sound_muted {
            return Vec::new();
        }
        seq.sound_events
            .iter()
            .filter(|e| if wrapped { e.time > prev_t || e.time <= t } else { prev_t < e.time && e.time <= t })
            .cloned()
            .collect()
    }

    fn apply_frame(&mut self, t: f64, root: &mut SceneNode) {
        let Some(seq) = self.current.clone() else { return };
        for channel in &seq.channels {
            let Some(path) = self.node_paths.get(&channel.node_name).cloned() else { continue };
            let Some(node) = node_at(root, &path) else { continue };
            if !channel.transform_keys.is_empty() {
                let rest = self.rest_transforms.get(&node.name).copied();
                node.transform = transform_at(&channel.transform_keys, t, rest);
            }
            if let Some(var) = channel.material_var.as_deref().filter(|_| !channel.float_keys.is_empty()) {
                if is_material_var(var) && !node.meshes.is_empty() {
                    let value = interpolate_float_keys(&channel.float_keys, t) as f32;
                    let rest = self.rest_materials.entry(node.name.clone()).or_default();
                    for mesh in &mut node.meshes {
                        let slot = material_var(&mut mesh.material, var).unwrap();
                        rest.entry(var.to_owned()).or_insert([*slot, 0.0, 0.0, 0.0]);
                        *slot = value;
                    }
                }
            }
            if channel.material_color_var.as_deref() == Some("Emissive Color") && !channel.color_keys.is_empty() && !node.meshes.is_empty() {
                let [r, g, b] = interpolate_color_keys(&channel.color_keys, t).map(|v| v as f32);
                let rest = self.rest_materials.entry(node.name.clone()).or_default();
                for mesh in &mut node.meshes {
                    apply_emissive_color(&mut mesh.material, [r, g, b], rest);
                }
            }
        }
    }

    fn restore_materials(&mut self, root: Option<&mut SceneNode>) {
        if let Some(root) = root {
            for (name, vars) in &self.rest_materials {
                let Some(node) = self.node_paths.get(name).and_then(|p| node_at(root, p)) else { continue };
                for mesh in &mut node.meshes {
                    for (var, value) in vars {
                        if var == "Emissive Color" {
                            mesh.material.emissive_color = *value;
                        } else if let Some(slot) = material_var(&mut mesh.material, var) {
                            *slot = value[0];
                        }
                    }
                }
            }
        }
        self.rest_materials.clear();
    }

    fn rebuild_node_cache(&mut self, root: &SceneNode) {
        self.node_paths.clear();
        self.rest_transforms.clear();
        self.rest_materials.clear();
        let mut path = Vec::new();
        walk(root, &mut path, &mut self.node_paths, &mut self.rest_transforms);
    }

    fn make_property_sequence(&self) -> AnimSequence {
        let stop = self.property_channels.iter().map(|p| p.stop_time).fold(f64::MIN, f64::max);
        let stop = if self.property_channels.is_empty() { 1.0 } else { stop };
        AnimSequence::new(PROPERTY_CONTROLLERS_SEQUENCE, 0.0, stop.max(0.001), 0)
    }

    fn start_property_playback(&mut self, _root: Option<&mut SceneNode>) {
        if self.property_channels.is_empty() {
            log::warn!("_start_property_playback: no property channels");
            return;
        }
        self.invalidate_node_cache();
        self.prop_playing = true;
        self.prop_elapsed = 0.0;
        self.current = Some(self.make_property_sequence());
        self.playing = true;
        self.paused = false;
    }

    fn apply_property_controllers(&mut self, elapsed: f64, root: &mut SceneNode) {
        for pc in &self.property_channels {
            let Some(node) = self.node_paths.get(&pc.node_name).and_then(|p| node_at(root, p)) else { continue };
            if node.meshes.is_empty() {
                continue;
            }
            // NifSkope ctrlTime(): frequency * elapsed + phase, wrapped into [start, stop] when cyclic.
            let mut t = elapsed * pc.frequency + pc.phase;
            let delta = pc.stop_time - pc.start_time;
            if !(pc.start_time <= t && t <= pc.stop_time) {
                if delta > 0.0 && pc.cycle_loop {
                    let x = (t - pc.start_time) / delta;
                    t = pc.start_time + (x - x.floor()) * delta;
                } else {
                    t = t.clamp(pc.start_time, pc.stop_time.max(pc.start_time));
                }
            }
            let rest = self.rest_materials.entry(pc.node_name.clone()).or_default();
            for mesh in &mut node.meshes {
                if let Some(slot) = material_var(&mut mesh.material, &pc.material_var) {
                    rest.entry(pc.material_var.clone()).or_insert([*slot, 0.0, 0.0, 0.0]);
                    if !pc.float_keys.is_empty() {
                        *slot = interpolate_float_keys(&pc.float_keys, t) as f32;
                    }
                }
            }
        }
    }
}

/// Sets a material's emissive RGB; the rest colour is stored on the first call.
pub fn apply_emissive_color(mat: &mut Material, rgb: [f32; 3], rest: &mut HashMap<String, [f32; 4]>) {
    rest.entry("Emissive Color".into()).or_insert(mat.emissive_color);
    mat.emissive_color = [rgb[0], rgb[1], rgb[2], mat.emissive_color[3]];
}

/// Sets one animated material variable; `false` when the name is not a playable variable.
pub fn set_material_var(mat: &mut Material, var: &str, value: f64) -> bool {
    material_var(mat, var).map(|slot| *slot = value as f32).is_some()
}

/// The node pose at `t`: unkeyed components keep the rest pose.
pub fn transform_at(keys: &[TransformKey], t: f64, rest: Option<(Vec3, Quat, f32)>) -> Mat4 {
    let (k0, k1, frac) = bounding_keys(keys, t);
    let (mut pos, mut rot, mut scale) = rest.unwrap_or((Vec3::ZERO, Quat::IDENTITY, 1.0));
    if let Some(p0) = k0.pos {
        let p0 = Vec3::new(p0[0] as f32, p0[1] as f32, p0[2] as f32);
        pos = k1.pos.map_or(p0, |p1| p0.lerp(Vec3::new(p1[0] as f32, p1[1] as f32, p1[2] as f32), frac as f32));
    }
    if let Some(r0) = k0.rot {
        rot = k1.rot.map_or(quat(r0), |r1| slerp(quat(r0), quat(r1), frac as f32));
    }
    if let Some(s0) = k0.scale {
        scale = k1.scale.map_or(s0, |s1| s0 + (s1 - s0) * frac) as f32;
    }
    compose(pos, rot, scale)
}

fn walk(node: &SceneNode, path: &mut Vec<usize>, paths: &mut HashMap<String, Vec<usize>>, rest: &mut HashMap<String, (Vec3, Quat, f32)>) {
    if !node.name.is_empty() && node.name != "nif_root" {
        paths.insert(node.name.clone(), path.clone());
        rest.insert(node.name.clone(), decompose(node.transform));
    }
    for (i, child) in node.children.iter().enumerate() {
        path.push(i);
        walk(child, path, paths, rest);
        path.pop();
    }
}

fn node_at<'a>(root: &'a mut SceneNode, path: &[usize]) -> Option<&'a mut SceneNode> {
    path.iter().try_fold(root, |node, &i| node.children.get_mut(i))
}

fn parse_sequence(nif: &NifFile, block: &NifBlock) -> AnimSequence {
    let name = block_string(block, "Name").unwrap_or_else(|| format!("Sequence_{}", block.block_id));
    let f = |n| block.get_field(n).and_then(num).unwrap_or(0.0);
    let mut seq = AnimSequence::new(name, f("Start Time"), f("Stop Time"), f("Cycle Type") as i64);
    seq.sound_events = parse_sequence_sound_events(nif, block);
    for cb in array(block.get_field("Controlled Blocks")) {
        if let Some(channel) = parse_controlled_block(nif, cb) {
            seq.channels.push(channel);
        }
    }
    seq
}

fn parse_sequence_sound_events(nif: &NifFile, block: &NifBlock) -> Vec<SoundEvent> {
    let text_ref = block_ref_of(block, "Text Keys");
    let Some(text) = (text_ref >= 0).then(|| nif.get_block(text_ref as usize)).flatten().filter(|b| b.type_name == "NiTextKeyExtraData") else {
        return Vec::new();
    };
    let mut out: Vec<SoundEvent> = array(text.get_field("Text Keys"))
        .iter()
        .filter_map(|entry| {
            let raw = field(entry, "Value").and_then(string_of).unwrap_or_default();
            let cue = parse_sound_text_key(&raw)?;
            Some(SoundEvent { time: field(entry, "Time").and_then(num).unwrap_or(0.0), cue, raw_value: raw })
        })
        .collect();
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    out
}

fn resolve_name(nif: &NifFile, value: Option<&NifValue>) -> Option<String> {
    match value? {
        NifValue::String(s) | NifValue::Char(s) => (!s.is_empty()).then(|| s.clone()),
        v => {
            let index = num(v)? as i64;
            nif.header.strings.get(usize::try_from(index).ok()?).filter(|s| !s.is_empty()).cloned()
        }
    }
}

fn safe_int(value: &NifValue) -> Option<i64> {
    match value {
        NifValue::String(s) | NifValue::Char(s) => s.trim().parse().ok(),
        v => num(v).map(|n| n as i64),
    }
}

fn parse_controlled_block(nif: &NifFile, cb: &NifValue) -> Option<ControlledChannel> {
    let NifValue::Struct(_) = cb else { return None };
    let node_name = resolve_name(nif, field(cb, "Node Name")).or_else(|| resolve_name(nif, field(cb, "Target Name")))?;
    let mut channel = ControlledChannel { node_name, ..Default::default() };
    let controller_ref = field(cb, "Controller").map_or(-1, ref_id);
    let controller = (controller_ref >= 0).then(|| nif.get_block(controller_ref as usize)).flatten();
    let controller_type = controller.map(|c| c.type_name.clone()).or_else(|| resolve_name(nif, field(cb, "Controller Type"))).unwrap_or_default();
    let controller_id = field(cb, "Controller ID").and_then(safe_int).unwrap_or(-1);
    let target = resolve_controller_property(&controller_type, controller_id, controller);
    if is_material_var(&target) {
        channel.material_var = Some(target);
    } else if target == "Emissive Color" {
        channel.material_color_var = Some(target);
    }
    let interp_ref = field(cb, "Interpolator").map_or(-1, ref_id);
    let Some(interp) = (interp_ref >= 0).then(|| nif.get_block(interp_ref as usize)).flatten() else { return Some(channel) };
    if SCHEMA.is_subtype_of(&interp.type_name, "NiTransformInterpolator") {
        channel.transform_keys = parse_transform_interpolator(nif, interp);
    } else if SCHEMA.is_subtype_of(&interp.type_name, "NiFloatInterpolator") {
        channel.float_keys = parse_float_interpolator(nif, interp);
    } else if SCHEMA.is_subtype_of(&interp.type_name, "NiPoint3Interpolator") {
        channel.color_keys = parse_point3_interpolator(nif, interp);
    }
    Some(channel)
}

/// The reader returns Controlled Variable / Color as enum indices; `enum_var` maps them back to names.
fn resolve_controller_property(controller_type: &str, controller_id: i64, controller: Option<&NifBlock>) -> String {
    if let Some(c) = controller {
        for name in ["Controlled Variable", "Controlled Color"] {
            match c.get_field(name) {
                Some(NifValue::String(s)) if !s.is_empty() => return s.clone(),
                Some(v) if num(v).is_some() => return enum_var(&c.type_name, name, num(v).unwrap() as i64),
                _ => {}
            }
        }
    }
    match controller_type {
        "BSEffectShaderPropertyFloatController" => effect_float_var(controller_id).into(),
        "BSEffectShaderPropertyColorController" => if controller_id == 0 { "Emissive Color".into() } else { String::new() },
        "BSLightingShaderPropertyFloatController" => lighting_float_var(controller_id).into(),
        "BSLightingShaderPropertyColorController" => match controller_id {
            0 => "Specular Color".into(),
            1 => "Emissive Color".into(),
            _ => String::new(),
        },
        "NiLightDimmerController" => "Dimmer".into(),
        _ => String::new(),
    }
}

fn enum_var(controller_type: &str, field_name: &str, id: i64) -> String {
    let lighting = controller_type.contains("Lighting");
    match (field_name, lighting) {
        ("Controlled Variable", false) => effect_float_var(id).into(),
        ("Controlled Variable", true) => lighting_float_var(id).into(),
        ("Controlled Color", false) => if id == 0 { "Emissive Color".into() } else { String::new() },
        _ => match id {
            0 => "Specular Color".into(),
            1 => "Emissive Color".into(),
            _ => String::new(),
        },
    }
}

fn scan_legacy_transform_controllers(nif: &NifFile) -> Option<AnimSequence> {
    let (mut channels, mut start, mut stop) = (Vec::new(), None::<f64>, None::<f64>);
    for block in nif.blocks.iter().filter(|b| SCHEMA.is_subtype_of(&b.type_name, "NiAVObject")) {
        let Some(node_name) = block_string(block, "Name") else { continue };
        let mut ctrl_ref = block_ref_of(block, "Controller");
        let mut visited = HashSet::new();
        while ctrl_ref >= 0 && visited.insert(ctrl_ref) {
            let Some(ctrl) = nif.get_block(ctrl_ref as usize) else { break };
            if SCHEMA.is_subtype_of(&ctrl.type_name, "NiTransformController") {
                let target = block_ref_of(ctrl, "Target");
                let interp_ref = block_ref_of(ctrl, "Interpolator");
                let interp = (interp_ref >= 0).then(|| nif.get_block(interp_ref as usize)).flatten();
                if (target < 0 || target as usize == block.block_id)
                    && let Some(interp) = interp.filter(|i| SCHEMA.is_subtype_of(&i.type_name, "NiTransformInterpolator"))
                {
                    let keys = parse_transform_interpolator(nif, interp);
                    if let (Some(first), Some(last)) = (keys.first(), keys.last()) {
                        let s = ctrl.get_field("Start Time").and_then(num).unwrap_or(first.time);
                        let e = ctrl.get_field("Stop Time").and_then(num).unwrap_or(last.time).max(s).max(last.time);
                        start = Some(start.map_or(s, |v| v.min(s)));
                        stop = Some(stop.map_or(e, |v| v.max(e)));
                        channels.push(ControlledChannel { node_name: node_name.clone(), transform_keys: keys, ..Default::default() });
                    }
                }
            }
            ctrl_ref = block_ref_of(ctrl, "Next Controller");
        }
    }
    if channels.is_empty() {
        return None;
    }
    let mut seq = AnimSequence::new(LEGACY_TRANSFORM_SEQUENCE, start.unwrap_or(0.0), stop.unwrap_or(0.001), 2);
    seq.channels = channels;
    Some(seq)
}

fn scan_property_controllers(nif: &NifFile) -> Vec<PropertyController> {
    let mut out = Vec::new();
    for shape in nif.blocks.iter().filter(|b| SCHEMA.is_subtype_of(&b.type_name, "NiAVObject")) {
        let Some(name) = block_string(shape, "Name") else { continue };
        let shader_ref = shape.get_field("Shader Property").map_or(-1, ref_id);
        let props: Vec<i32> = if shader_ref >= 0 { vec![shader_ref] } else { array(shape.get_field("Properties")).iter().map(ref_id).filter(|&r| r >= 0).collect() };
        for prop in props.into_iter().filter_map(|r| nif.get_block(r as usize)) {
            if !SCHEMA.is_subtype_of(&prop.type_name, "BSShaderProperty") {
                continue;
            }
            let mut ctrl_ref = block_ref_of(prop, "Controller");
            let mut visited = HashSet::new();
            while ctrl_ref >= 0 && visited.insert(ctrl_ref) {
                let Some(ctrl) = nif.get_block(ctrl_ref as usize) else { break };
                if let Some(pc) = parse_property_controller(nif, ctrl, &name).filter(|pc| !pc.float_keys.is_empty()) {
                    out.push(pc);
                }
                ctrl_ref = block_ref_of(ctrl, "Next Controller");
            }
            if shader_ref >= 0 {
                break;
            }
        }
    }
    if !out.is_empty() {
        log::info!("Found {} property controllers", out.len());
    }
    out
}

fn parse_property_controller(nif: &NifFile, ctrl: &NifBlock, shape_name: &str) -> Option<PropertyController> {
    let var = match ctrl.get_field("Controlled Variable")? {
        NifValue::String(s) => s.clone(),
        v => effect_float_var(num(v)? as i64).to_owned(),
    };
    if var.is_empty() || !is_material_var(&var) {
        return None;
    }
    let f = |n, d: f64| ctrl.get_field(n).and_then(num).filter(|v| *v != 0.0).unwrap_or(d);
    let interp_ref = block_ref_of(ctrl, "Interpolator");
    let interp = (interp_ref >= 0).then(|| nif.get_block(interp_ref as usize)).flatten();
    let float_keys = interp.filter(|i| SCHEMA.is_subtype_of(&i.type_name, "NiFloatInterpolator")).map(|i| parse_float_interpolator(nif, i)).unwrap_or_default();
    Some(PropertyController {
        node_name: shape_name.into(),
        material_var: var,
        float_keys,
        frequency: f("Frequency", 1.0),
        phase: f("Phase", 0.0),
        start_time: f("Start Time", 0.0),
        stop_time: f("Stop Time", 0.0),
        cycle_loop: true,
        controller_block_id: ctrl.block_id as i32,
        interpolator_block_id: interp_ref,
        data_block_id: interp.map_or(-1, |i| block_ref_of(i, "Data")),
        target_block_id: block_ref_of(ctrl, "Target"),
        controller_type: ctrl.type_name.clone(),
        property_type: property_type_for(&ctrl.type_name).into(),
    })
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, SQRT_2};

    use indexmap::IndexMap;

    use super::*;

    fn st(entries: Vec<(&str, NifValue)>) -> NifValue {
        NifValue::Struct(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<IndexMap<_, _>>())
    }

    fn fkey(t: f64, v: f64) -> NifValue {
        st(vec![("Time", NifValue::Float(t)), ("Value", NifValue::Float(v))])
    }

    #[test]
    fn parses_xyz_rotation_keys() {
        let mut data = NifBlock::new(0, "NiTransformData");
        let axis = |keys: Vec<NifValue>| st(vec![("Keys", NifValue::Array(keys))]);
        data.set_field(
            "XYZ Rotations",
            NifValue::Array(vec![axis(vec![fkey(0.0, 0.0)]), axis(vec![fkey(0.0, 0.0)]), axis(vec![fkey(0.0, 0.0), fkey(1.0, FRAC_PI_2)])]),
        );
        let mut keys = BTreeMap::new();
        extract_rotation_keys(&data, &mut keys);
        assert_eq!(keys.keys().map(|k| k.0).collect::<Vec<_>>(), [0.0, 1.0]);
        let r = keys[&OrdF64(1.0)].rot.unwrap();
        let expect = [SQRT_2 / 2.0, 0.0, 0.0, SQRT_2 / 2.0];
        assert!(r.iter().zip(expect).all(|(a, b)| (a - b).abs() < 1e-9));
    }

    #[test]
    fn float_material_channel_updates_uv_offset_and_emissive_color() {
        let mut mat = Material::default();
        assert!(set_material_var(&mut mat, "V Offset", interpolate_float_keys(&[FloatKey { time: 0.0, value: 0.0 }, FloatKey { time: 1.0, value: 9.0 }], 1.0)));
        assert_eq!(mat.uv_scale_offset[3], 9.0);
        mat.emissive_color = [1.0; 4];
        let keys = [ColorKey { time: 0.0, value: [1.0; 3] }, ColorKey { time: 1.0, value: [0.2, 0.3, 0.4] }];
        let rgb = interpolate_color_keys(&keys, 1.0).map(|v| v as f32);
        let mut rest = HashMap::new();
        apply_emissive_color(&mut mat, rgb, &mut rest);
        assert_eq!(mat.emissive_color, [0.2, 0.3, 0.4, 1.0]);
        assert_eq!(rest["Emissive Color"], [1.0; 4]);
    }

    fn tree() -> SceneNode {
        let mut root = SceneNode::new("nif_root", None, "main");
        let mut door = SceneNode::new("Door", Some(1), "main");
        door.transform = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0));
        root.children.push(door);
        root
    }

    fn door_sequence(cycle: i64) -> AnimSequence {
        let mut seq = AnimSequence::new("Open", 0.0, 1.0, cycle);
        seq.channels.push(ControlledChannel {
            node_name: "Door".into(),
            transform_keys: vec![
                TransformKey { time: 0.0, pos: Some([0.0; 3]), ..Default::default() },
                TransformKey { time: 1.0, pos: Some([10.0, 0.0, 0.0]), ..Default::default() },
            ],
            ..Default::default()
        });
        seq.sound_events.push(SoundEvent { time: 0.5, cue: "DoorOpen".into(), raw_value: "Sound: DoorOpen".into() });
        seq
    }

    #[test]
    fn playback_interpolates_clamps_restores_and_fires_sounds() {
        let mut root = tree();
        let mut mgr = AnimationManager::new();
        mgr.sequences.push(door_sequence(2));
        mgr.loop_playback = false;
        mgr.play("Open", Some(&mut root));
        assert!(mgr.update(0.25, Some(&mut root)).is_empty());
        assert!((root.children[0].transform.w_axis.x - 2.5).abs() < 1e-5);
        assert_eq!(root.children[0].transform.w_axis.y, 0.0, "a keyed position replaces the rest position");
        let fired = mgr.update(0.5, Some(&mut root));
        assert_eq!(fired.len(), 1);
        mgr.update(1.0, Some(&mut root));
        assert!(!mgr.is_playing(), "clamp stops at the end");
        assert!((root.children[0].transform.w_axis.x - 10.0).abs() < 1e-5);
        mgr.stop(Some(&mut root));
        assert_eq!(root.children[0].transform.w_axis.truncate(), Vec3::new(1.0, 2.0, 3.0));
    }

    #[test]
    fn looping_wraps_and_fires_on_wrap() {
        let mut root = tree();
        let mut mgr = AnimationManager::new();
        mgr.sequences.push(door_sequence(0));
        mgr.play("Open", Some(&mut root));
        mgr.update(0.75, Some(&mut root));
        let fired = mgr.update(0.5, Some(&mut root));
        assert!(mgr.is_playing());
        assert!((mgr.current_time() - 0.25).abs() < 1e-9);
        assert!(fired.is_empty(), "0.75 -> 0.25 wrap does not cross 0.5");
        mgr.sound_muted = true;
        assert!(mgr.update(0.5, Some(&mut root)).is_empty());
        mgr.set_time(0.5, Some(&mut root));
        assert!((root.children[0].transform.w_axis.x - 5.0).abs() < 1e-5);
    }

    #[test]
    fn scan_reads_sequences_from_a_nif() {
        let mut nif = NifFile::new("fo4");
        let data = nif.add_block("NiFloatData", None);
        nif.blocks[data].set_field("Data", st(vec![("Num Keys", NifValue::UInt(2)), ("Keys", NifValue::Array(vec![fkey(1.0, 4.0), fkey(0.0, 2.0)]))]));
        let interp = nif.add_block("NiFloatInterpolator", None);
        nif.blocks[interp].set_field("Data", NifValue::Ref(data as i32));
        let seq = nif.add_block("NiControllerSequence", None);
        nif.blocks[seq].set_field("Name", NifValue::String("Glow".into()));
        nif.blocks[seq].set_field("Stop Time", NifValue::Float(1.0));
        nif.blocks[seq].set_field(
            "Controlled Blocks",
            NifValue::Array(vec![st(vec![
                ("Interpolator", NifValue::Ref(interp as i32)),
                ("Controller", NifValue::Ref(-1)),
                ("Node Name", NifValue::String("Plane".into())),
                ("Controller Type", NifValue::String("BSEffectShaderPropertyFloatController".into())),
                ("Controller ID", NifValue::String("8".into())),
            ])]),
        );
        let mut mgr = AnimationManager::new();
        mgr.scan(Some(&nif));
        assert_eq!(mgr.sequence_names(), ["Glow"]);
        let ch = &mgr.sequence("Glow").unwrap().channels[0];
        assert_eq!(ch.node_name, "Plane");
        assert_eq!(ch.float_keys, [FloatKey { time: 0.0, value: 2.0 }, FloatKey { time: 1.0, value: 4.0 }]);
        assert!(mgr.has_sequence("Glow") && !mgr.has_sequence(PARTICLE_PREVIEW_SEQUENCE));
    }
}
