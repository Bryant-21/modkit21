//! Editable animation model of the Animation Editor: per-component channels read from a
//! NiControllerSequence and rebuilt into undoable field edits.

use std::collections::{BTreeSet, HashMap};

use indexmap::IndexMap;
use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{array, field, num, ref_id};
use nif_core::operations::actions::{NifAction, SetFieldAction};
use nif_core::schema::SCHEMA;

use crate::anim::authoring::{ControllerRegistryEntry, KeyValue, LinkContext, ValueKind};
use crate::anim::effects::EffectChannel;
use crate::anim::manager::{AnimationManager, PROPERTY_CONTROLLERS_SEQUENCE};
use crate::anim::sound_events::{format_sound_text_key, parse_sound_text_key};
use crate::panels::properties::{field_def, is_nif_float_sentinel};

pub const KEY_LINEAR: i64 = 1;
pub const KEY_QUADRATIC: i64 = 2;
pub const KEY_TBC: i64 = 3;
pub const KEY_CONST: i64 = 5;
pub const CURVE_SAMPLES: usize = 200;

pub fn key_type_name(key_type: i64) -> Option<&'static str> {
    match key_type {
        KEY_LINEAR => Some("Linear"),
        KEY_QUADRATIC => Some("Quadratic"),
        KEY_TBC => Some("TBC"),
        KEY_CONST => Some("Constant"),
        _ => None,
    }
}

pub fn component_color(component: &str) -> [f32; 4] {
    match component {
        "pos_x" => [1.0, 0.2, 0.2, 1.0],
        "pos_y" => [0.2, 1.0, 0.2, 1.0],
        "pos_z" => [0.3, 0.3, 1.0, 1.0],
        "rot_w" => [1.0, 1.0, 1.0, 1.0],
        "rot_x" => [1.0, 0.5, 0.5, 1.0],
        "rot_y" => [0.5, 1.0, 0.5, 1.0],
        "rot_z" => [0.5, 0.5, 1.0, 1.0],
        "scale" => [1.0, 1.0, 0.2, 1.0],
        "float" => [0.2, 1.0, 1.0, 1.0],
        "color_r" | "point_x" => [1.0, 0.35, 0.35, 1.0],
        "color_g" | "point_y" => [0.35, 1.0, 0.35, 1.0],
        "color_b" | "point_z" => [0.45, 0.55, 1.0, 1.0],
        "bool" => [1.0, 0.7, 0.2, 1.0],
        _ => [1.0, 1.0, 1.0, 1.0],
    }
}

pub fn component_label(component: &str) -> &str {
    match component {
        "pos_x" => "Pos X",
        "pos_y" => "Pos Y",
        "pos_z" => "Pos Z",
        "rot_w" => "Rot W",
        "rot_x" => "Rot X",
        "rot_y" => "Rot Y",
        "rot_z" => "Rot Z",
        "scale" => "Scale",
        "float" => "Float",
        "color_r" => "Color R",
        "color_g" => "Color G",
        "color_b" => "Color B",
        "point_x" => "Point X",
        "point_y" => "Point Y",
        "point_z" => "Point Z",
        "bool" => "Bool",
        other => other,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditableKey {
    pub time: f64,
    pub value: f64,
    pub key_type: i64,
    pub forward: f64,
    pub backward: f64,
    pub source_key_index: i64,
}

impl EditableKey {
    pub fn new(time: f64, value: f64) -> Self {
        Self { time, value, key_type: KEY_LINEAR, forward: 0.0, backward: 0.0, source_key_index: -1 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditableChannel {
    pub label: String,
    pub node_name: String,
    pub component: String,
    pub keys: Vec<EditableKey>,
    pub data_block_id: i64,
    pub interp_block_id: i64,
    pub color: [f32; 4],
    pub visible: bool,
    pub controller_type: String,
    pub controller_block_id: i64,
    pub controlled_field: String,
    pub property_type: String,
    pub target_property: String,
    pub interpolator_type: String,
    pub is_particle: bool,
    pub start_time: f64,
    pub stop_time: f64,
    pub frequency: f64,
    pub phase: f64,
}

impl EditableChannel {
    pub fn new(node_name: &str, component: &str, keys: Vec<EditableKey>, data_block_id: i64, interp_block_id: i64) -> Self {
        Self {
            label: format!("{node_name} : {}", component_label(component)),
            node_name: node_name.to_owned(),
            component: component.to_owned(),
            keys,
            data_block_id,
            interp_block_id,
            color: component_color(component),
            visible: true,
            controller_type: String::new(),
            controller_block_id: -1,
            controlled_field: String::new(),
            property_type: String::new(),
            target_property: String::new(),
            interpolator_type: String::new(),
            is_particle: false,
            start_time: 0.0,
            stop_time: 0.0,
            frequency: 1.0,
            phase: 0.0,
        }
    }

    pub fn value_at(&self, t: f64) -> f64 {
        lerp_keys(&self.keys, t)
    }
}

impl EffectChannel for EditableChannel {
    fn node_name(&self) -> &str {
        &self.node_name
    }
    fn component(&self) -> &str {
        &self.component
    }
    fn target_property(&self) -> &str {
        &self.target_property
    }
    fn controller_type(&self) -> &str {
        &self.controller_type
    }
    fn key_values(&self) -> Vec<f64> {
        self.keys.iter().map(|k| k.value).collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditableSoundEvent {
    pub time: f64,
    pub cue: String,
    pub source_key_index: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EditableSequence {
    pub name: String,
    pub block_id: i64,
    pub start_time: f64,
    pub stop_time: f64,
    pub cycle_type: i64,
    pub channels: Vec<EditableChannel>,
    pub text_keys_block_id: i64,
    pub sound_events: Vec<EditableSoundEvent>,
}

impl EditableSequence {
    pub fn empty(name: &str, stop_time: f64) -> Self {
        Self { name: name.to_owned(), block_id: -1, start_time: 0.0, stop_time, cycle_type: 0, channels: Vec::new(), text_keys_block_id: -1, sound_events: Vec::new() }
    }
}

/// Linear (or constant) value at `t` from time-sorted keys.
pub fn lerp_keys(keys: &[EditableKey], t: f64) -> f64 {
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return 0.0 };
    if keys.len() == 1 || t <= first.time {
        return first.value;
    }
    if t >= last.time {
        return last.value;
    }
    for pair in keys.windows(2) {
        let (k0, k1) = (&pair[0], &pair[1]);
        if k0.time <= t && t <= k1.time {
            let dt = k1.time - k0.time;
            if dt < 1e-9 || k0.key_type == KEY_CONST {
                return k0.value;
            }
            return k0.value + (t - k0.time) / dt * (k1.value - k0.value);
        }
    }
    last.value
}

/// `(times, values)` sampled across the sequence for the curve plot; `None` without keys or range.
pub fn sample_channel(seq: &EditableSequence, ch: &EditableChannel) -> Option<(Vec<f64>, Vec<f64>)> {
    let range = seq.stop_time - seq.start_time;
    if ch.keys.is_empty() || range <= 0.0 {
        return None;
    }
    let xs: Vec<f64> = (0..CURVE_SAMPLES).map(|i| seq.start_time + range * i as f64 / (CURVE_SAMPLES - 1) as f64).collect();
    let ys = xs.iter().map(|&t| lerp_keys(&ch.keys, t)).collect();
    Some((xs, ys))
}

const IMGUI_SLIDER_FLOAT_ABS_LIMIT: f64 = 1.7e38;

/// Slider range for an effect channel's min/max; `None` when the values fall outside it.
pub fn effect_channel_slider_bounds(current_min: f64, current_max: f64, property_label: &str) -> Option<(f64, f64)> {
    let values = [current_min, current_max];
    if values.iter().any(|v| !v.is_finite() || is_nif_float_sentinel(*v) || v.abs() >= IMGUI_SLIDER_FLOAT_ABS_LIMIT) {
        return None;
    }
    let (lo, hi) = match property_label {
        "U Scale" | "V Scale" | "EmissiveMultiple" | "Emissive Multiple" | "Dimmer" | "Radius" => (0.0, 10.0),
        "Alpha" | "Alpha Transparency" => (0.0, 1.0),
        _ => (-10.0, 10.0),
    };
    let (low, high) = (current_min.min(current_max), current_min.max(current_max));
    (low >= lo && high <= hi).then_some((lo, hi))
}

/// `{value:.4g}` formatting, with sentinels spelled out.
pub fn format_effect_channel_range_value(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if is_nif_float_sentinel(value) {
        return if value > 0.0 { "FLT_MAX" } else { "-FLT_MAX" }.into();
    }
    format_g4(value)
}

fn format_g4(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let exp = value.abs().log10().floor() as i32;
    if !(-4..4).contains(&exp) {
        let s = format!("{:.3e}", value);
        let (mantissa, e) = s.split_once('e').unwrap_or((&s, "0"));
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{mantissa}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let decimals = (3 - exp).max(0) as usize;
    let s = format!("{value:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

pub const CONTROLLED_CONTROLLER_FIELDS: [&str; 4] = ["Controlled Variable", "Controlled Color", "Controlled Float", "Controlled U Short"];

/// `(start, stop, frequency, phase)` of a controller block with the default values.
pub fn controller_timing(controller: Option<&NifBlock>) -> [f64; 4] {
    let get = |name: &str, default: f64| controller.and_then(|c| c.get_field(name)).and_then(num).unwrap_or(default);
    [get("Start Time", 0.0), get("Stop Time", 0.0), get("Frequency", 1.0), get("Phase", 0.0)]
}

pub const TIMING_FIELDS: [&str; 4] = ["Start Time", "Stop Time", "Frequency", "Phase"];

pub fn advanced_effect_template_rejection(entry: &ControllerRegistryEntry, link_context: LinkContext) -> &'static str {
    if entry.interpolator_type.is_empty() || entry.data_type.is_empty() {
        "Controller does not expose key data"
    } else if !entry.link_contexts.contains(&link_context) {
        "Controller cannot be added to this animation context"
    } else if link_context == LinkContext::Standalone && !matches!(entry.target_kind, "effect_shader_property" | "shader_property") {
        "Controller does not target shader effects"
    } else {
        ""
    }
}

pub fn default_template_value(kind: ValueKind) -> KeyValue {
    match kind {
        ValueKind::Point3 => KeyValue::Point3([1.0; 3]),
        ValueKind::Transform => KeyValue::Transform { translation: [0.0; 3], rotation: [0.0; 3], scale: 1.0 },
        ValueKind::Bool => KeyValue::Bool(true),
        _ => KeyValue::Float(0.0),
    }
}

fn effect_float_property(id: &str) -> Option<&'static str> {
    Some(match id {
        "0" => "EmissiveMultiple",
        "1" => "Falloff Start Angle",
        "2" => "Falloff Stop Angle",
        "3" => "Falloff Start Opacity",
        "4" => "Falloff Stop Opacity",
        "5" => "Alpha Transparency",
        "6" => "U Offset",
        "7" => "U Scale",
        "8" => "V Offset",
        "9" => "V Scale",
        _ => return None,
    })
}

fn lighting_float_property(id: &str) -> Option<&'static str> {
    Some(match id {
        "0" => "Refraction Strength",
        "1" => "Emissive Multiple",
        "2" => "Environment Map Scale",
        "3" => "Glossiness",
        "4" => "Specular Strength",
        "5" => "Alpha",
        "6" => "U Offset",
        "7" => "U Scale",
        "8" => "V Offset",
        "9" => "V Scale",
        _ => return None,
    })
}

fn controller_default_property(controller_type: &str) -> Option<&'static str> {
    Some(match controller_type {
        "NiAlphaController" => "Alpha",
        "NiLightDimmerController" => "Dimmer",
        "NiLightRadiusController" => "Radius",
        "NiLightColorController" => "Diffuse Color",
        "NiVisController" => "Visibility",
        "BSMaterialEmittanceMultController" => "Emissive Multiple",
        "BSRefractionStrengthController" => "Refraction Strength",
        _ => return None,
    })
}

fn value_text(value: &NifValue) -> String {
    match value {
        NifValue::String(s) | NifValue::Char(s) => s.clone(),
        NifValue::Float(f) => crate::panels::properties_header::py_float(*f),
        other => num(other).map_or_else(|| format!("{other:?}"), |n| (n as i64).to_string()),
    }
}

fn is_empty_value(value: &NifValue) -> bool {
    matches!(value, NifValue::Null) || matches!(value, NifValue::String(s) | NifValue::Char(s) if s.is_empty())
}

/// An enum-typed controller field shown by option name (`EmissiveMultiple`, not `0`).
pub fn controller_field_display_value(controller: &NifBlock, field_name: &str, raw: &NifValue) -> String {
    let defs = SCHEMA.get_all_fields(&controller.type_name);
    let Some(e) = field_def(&defs, field_name).and_then(|f| SCHEMA.get_enum(f.type_name)) else { return value_text(raw) };
    let as_int = match raw {
        NifValue::String(s) | NifValue::Char(s) => {
            if e.options.iter().any(|o| o.name == s) {
                return s.clone();
            }
            s.trim().parse::<i64>().ok()
        }
        other => num(other).map(|n| n as i64),
    };
    as_int.and_then(|v| e.options.iter().find(|o| o.value == v)).map_or_else(|| value_text(raw), |o| o.name.to_owned())
}

pub fn resolve_controller_property(controller_type: &str, controller_id: Option<&NifValue>, controller: Option<&NifBlock>) -> String {
    if let Some(c) = controller {
        for name in CONTROLLED_CONTROLLER_FIELDS {
            if let Some(raw) = c.get_field(name).filter(|v| !is_empty_value(v)) {
                return controller_field_display_value(c, name, raw);
            }
        }
    }
    if let Some(p) = controller_default_property(controller_type) {
        return p.into();
    }
    let id = controller_id.map(value_text).unwrap_or_default();
    let table: Option<fn(&str) -> Option<&'static str>> = match controller_type {
        "BSEffectShaderPropertyFloatController" => Some(effect_float_property),
        "BSEffectShaderPropertyColorController" => Some(|id| (id == "0").then_some("Emissive Color")),
        "BSLightingShaderPropertyFloatController" => Some(lighting_float_property),
        "BSLightingShaderPropertyColorController" => Some(|id| match id {
            "0" => Some("Specular Color"),
            "1" => Some("Emissive Color"),
            _ => None,
        }),
        _ => None,
    };
    table.map_or_else(String::new, |t| t(&id).map_or_else(|| format!("Controller ID {id}"), str::to_owned))
}

pub fn controlled_field_for_controller(controller_type: &str, controller: Option<&NifBlock>) -> String {
    if let Some(c) = controller
        && let Some(name) = CONTROLLED_CONTROLLER_FIELDS.iter().find(|n| c.get_field(n).is_some())
    {
        return (*name).to_owned();
    }
    if controller_type.is_empty() {
        return String::new();
    }
    let defs = SCHEMA.get_all_fields(controller_type);
    CONTROLLED_CONTROLLER_FIELDS.iter().find(|n| defs.iter().any(|d| d.name == **n)).map_or_else(String::new, |n| (*n).to_owned())
}

pub fn channel_label(ch: &EditableChannel) -> String {
    let component = component_label(&ch.component);
    let label = if ch.target_property.is_empty() {
        component.to_owned()
    } else if matches!(ch.component.as_str(), "color_r" | "color_g" | "color_b" | "point_x" | "point_y" | "point_z") {
        format!("{} {}", ch.target_property, component.rsplit(' ').next().unwrap_or(component))
    } else {
        ch.target_property.clone()
    };
    format!("{} : {label}", ch.node_name)
}

fn fnum(v: &NifValue, k: &str, default: f64) -> f64 {
    field(v, k).and_then(num).unwrap_or(default)
}

fn inum(v: &NifValue, k: &str, default: i64) -> i64 {
    field(v, k).and_then(num).map_or(default, |n| n as i64)
}

fn axis(value: Option<&NifValue>, name: &str, default: f64) -> f64 {
    let index = |order: &[&str]| order.iter().position(|a| *a == name);
    match value {
        Some(NifValue::Vec3(v) | NifValue::Color3(v)) => index(&["x", "y", "z"]).map_or(default, |i| f64::from(v[i])),
        Some(NifValue::Vec4(v)) => index(&["x", "y", "z", "w"]).map_or(default, |i| f64::from(v[i])),
        Some(NifValue::Quaternion(q)) => index(&["w", "x", "y", "z"]).map_or(default, |i| f64::from(q[i])),
        Some(v @ NifValue::Struct(_)) => fnum(v, name, default),
        _ => default,
    }
}

fn is_struct(v: Option<&NifValue>) -> bool {
    matches!(v, Some(NifValue::Struct(_)))
}

fn resolve_string(nif: &NifFile, value: Option<&NifValue>) -> String {
    match value {
        Some(NifValue::String(s) | NifValue::Char(s)) => s.clone(),
        Some(NifValue::Array(parts)) => parts.iter().map(|p| resolve_string(nif, Some(p))).collect(),
        Some(v) => num(v).and_then(|i| usize::try_from(i as i64).ok()).and_then(|i| nif.header.strings.get(i).cloned()).unwrap_or_default(),
        None => String::new(),
    }
}

fn block_ref(block: &NifBlock, name: &str) -> i64 {
    block.get_field(name).map_or(-1, |v| i64::from(ref_id(v)))
}

fn get_block(nif: &NifFile, id: i64) -> Option<&NifBlock> {
    usize::try_from(id).ok().and_then(|i| nif.get_block(i))
}

fn group_keys<'a>(group: &'a NifValue, names: &[&str]) -> &'a [NifValue] {
    names.iter().map(|n| array(field(group, n))).find(|a| !a.is_empty()).unwrap_or(&[])
}

pub fn parse_sound_events(nif: &NifFile, text_keys_block_id: i64) -> Vec<EditableSoundEvent> {
    let Some(block) = get_block(nif, text_keys_block_id).filter(|b| b.type_name == "NiTextKeyExtraData") else { return Vec::new() };
    let mut events: Vec<EditableSoundEvent> = array(block.get_field("Text Keys"))
        .iter()
        .enumerate()
        .filter(|(_, e)| is_struct(Some(e)))
        .filter_map(|(i, e)| {
            let cue = parse_sound_text_key(&resolve_string(nif, field(e, "Value")))?;
            Some(EditableSoundEvent { time: fnum(e, "Time", 0.0), cue, source_key_index: i as i64 })
        })
        .collect();
    events.sort_by(|a, b| a.time.total_cmp(&b.time));
    events
}

fn vector_key_channels(node: &str, key_list: &[NifValue], comps: &[(&str, &str)], default: impl Fn(&str) -> f64, tangents: bool, data_id: i64, interp_id: i64) -> Vec<EditableChannel> {
    comps
        .iter()
        .filter_map(|(comp, ax)| {
            let keys: Vec<EditableKey> = key_list
                .iter()
                .enumerate()
                .filter(|(_, k)| is_struct(Some(k)))
                .map(|(i, k)| {
                    let value = field(k, "Value");
                    EditableKey {
                        time: fnum(k, "Time", 0.0),
                        value: if is_struct(value) || !matches!(value, Some(NifValue::Struct(_)) | None) { axis(value, ax, default(ax)) } else { default(ax) },
                        key_type: inum(k, "Interpolation", KEY_LINEAR),
                        forward: if tangents && is_struct(field(k, "Forward")) { axis(field(k, "Forward"), ax, 0.0) } else { 0.0 },
                        backward: if tangents && is_struct(field(k, "Backward")) { axis(field(k, "Backward"), ax, 0.0) } else { 0.0 },
                        source_key_index: i as i64,
                    }
                })
                .collect();
            (!keys.is_empty()).then(|| EditableChannel::new(node, comp, keys, data_id, interp_id))
        })
        .collect()
}

fn parse_transform_channels(nif: &NifFile, interp: &NifBlock, node: &str) -> Vec<EditableChannel> {
    let interp_id = interp.block_id as i64;
    let data_ref = block_ref(interp, "Data");
    if data_ref < 0 {
        return parse_static_transform_channels(interp, node);
    }
    let Some(data) = get_block(nif, data_ref) else { return Vec::new() };
    let data_id = data.block_id as i64;
    let mut channels = Vec::new();
    if let Some(t) = data.get_field("Translations").filter(|t| is_struct(Some(t))) {
        channels.extend(vector_key_channels(node, group_keys(t, &["Keys"]), &[("pos_x", "x"), ("pos_y", "y"), ("pos_z", "z")], |_| 0.0, true, data_id, interp_id));
    }
    if let Some(r) = data.get_field("Rotations").filter(|r| is_struct(Some(r))) {
        let quat = [("rot_w", "w"), ("rot_x", "x"), ("rot_y", "y"), ("rot_z", "z")];
        channels.extend(vector_key_channels(node, group_keys(r, &["Keys", "Quaternion Keys"]), &quat, |a| if a == "w" { 1.0 } else { 0.0 }, false, data_id, interp_id));
    } else {
        for (axis_index, comp) in ["rot_x", "rot_y", "rot_z"].into_iter().enumerate() {
            let Some(group) = array(data.get_field("XYZ Rotations")).get(axis_index).filter(|g| is_struct(Some(g))) else { continue };
            let key_type = inum(group, "Interpolation", KEY_LINEAR);
            let keys: Vec<EditableKey> = array(field(group, "Keys"))
                .iter()
                .enumerate()
                .filter(|(_, k)| is_struct(Some(k)))
                .map(|(i, k)| EditableKey {
                    time: fnum(k, "Time", 0.0),
                    value: fnum(k, "Value", 0.0),
                    key_type,
                    forward: fnum(k, "Forward", 0.0),
                    backward: fnum(k, "Backward", 0.0),
                    source_key_index: i as i64,
                })
                .collect();
            if !keys.is_empty() {
                channels.push(EditableChannel::new(node, comp, keys, data_id, interp_id));
            }
        }
    }
    if let Some(s) = data.get_field("Scales").filter(|s| is_struct(Some(s))) {
        let keys: Vec<EditableKey> = group_keys(s, &["Keys"])
            .iter()
            .enumerate()
            .filter(|(_, k)| is_struct(Some(k)))
            .map(|(i, k)| EditableKey { key_type: inum(k, "Interpolation", KEY_LINEAR), source_key_index: i as i64, ..EditableKey::new(fnum(k, "Time", 0.0), fnum(k, "Value", 1.0)) })
            .collect();
        if !keys.is_empty() {
            channels.push(EditableChannel::new(node, "scale", keys, data_id, interp_id));
        }
    }
    channels
}

fn parse_static_transform_channels(interp: &NifBlock, node: &str) -> Vec<EditableChannel> {
    let interp_id = interp.block_id as i64;
    let single = |comp: &str, v: f64| EditableChannel::new(node, comp, vec![EditableKey::new(0.0, v)], -1, interp_id);
    let mut channels = Vec::new();
    if let Some(t) = interp.get_field("Translation").filter(|t| is_struct(Some(t))) {
        for (comp, ax) in [("pos_x", "x"), ("pos_y", "y"), ("pos_z", "z")] {
            let v = fnum(t, ax, 0.0);
            if v != 0.0 {
                channels.push(single(comp, v));
            }
        }
    }
    if let Some(r) = interp.get_field("Rotation").filter(|r| is_struct(Some(r))) {
        for (comp, ax) in [("rot_w", "w"), ("rot_x", "x"), ("rot_y", "y"), ("rot_z", "z")] {
            channels.push(single(comp, fnum(r, ax, if ax == "w" { 1.0 } else { 0.0 })));
        }
    }
    if let Some(s) = interp.get_field("Scale").and_then(num).filter(|s| *s != 1.0) {
        channels.push(single("scale", s));
    }
    channels
}

fn parse_float_channels(nif: &NifFile, interp: &NifBlock, node: &str) -> Vec<EditableChannel> {
    let interp_id = interp.block_id as i64;
    let data_ref = block_ref(interp, "Data");
    if data_ref < 0 {
        return interp.get_field("Value").and_then(num).map(|v| EditableChannel::new(node, "float", vec![EditableKey::new(0.0, v)], -1, interp_id)).into_iter().collect();
    }
    let Some(data_block) = get_block(nif, data_ref) else { return Vec::new() };
    let Some(data) = data_block.get_field("Data").filter(|d| is_struct(Some(d))) else { return Vec::new() };
    let keys: Vec<EditableKey> = array(field(data, "Keys"))
        .iter()
        .enumerate()
        .filter(|(_, k)| is_struct(Some(k)))
        .map(|(i, k)| EditableKey {
            time: fnum(k, "Time", 0.0),
            value: fnum(k, "Value", 0.0),
            key_type: inum(k, "Interpolation", KEY_LINEAR),
            forward: fnum(k, "Forward", 0.0),
            backward: fnum(k, "Backward", 0.0),
            source_key_index: i as i64,
        })
        .collect();
    if keys.is_empty() {
        return Vec::new();
    }
    vec![EditableChannel::new(node, "float", keys, data_block.block_id as i64, interp_id)]
}

fn parse_point3_channels(nif: &NifFile, interp: &NifBlock, node: &str, target_property: &str) -> Vec<EditableChannel> {
    let interp_id = interp.block_id as i64;
    let comps: [(&str, &str); 3] = if target_property.to_lowercase().ends_with("color") {
        [("color_r", "x"), ("color_g", "y"), ("color_b", "z")]
    } else {
        [("point_x", "x"), ("point_y", "y"), ("point_z", "z")]
    };
    let data_ref = block_ref(interp, "Data");
    if data_ref < 0 {
        let Some(value) = interp.get_field("Value").filter(|v| is_struct(Some(v)) || matches!(v, NifValue::Vec3(_) | NifValue::Color3(_))) else { return Vec::new() };
        return comps
            .iter()
            .filter_map(|(comp, ax)| {
                let v = axis(Some(value), ax, 0.0);
                (v >= -3.0e38).then(|| EditableChannel::new(node, comp, vec![EditableKey::new(0.0, v)], -1, interp_id))
            })
            .collect();
    }
    let Some(data_block) = get_block(nif, data_ref) else { return Vec::new() };
    let Some(data) = data_block.get_field("Data").filter(|d| is_struct(Some(d))) else { return Vec::new() };
    let group_type = inum(data, "Interpolation", KEY_LINEAR);
    comps
        .iter()
        .filter_map(|(comp, ax)| {
            let keys: Vec<EditableKey> = array(field(data, "Keys"))
                .iter()
                .enumerate()
                .filter(|(_, k)| is_struct(Some(k)) && field(k, "Value").is_some_and(|v| is_struct(Some(v)) || matches!(v, NifValue::Vec3(_) | NifValue::Color3(_))))
                .map(|(i, k)| EditableKey {
                    time: fnum(k, "Time", 0.0),
                    value: axis(field(k, "Value"), ax, 0.0),
                    key_type: inum(k, "Interpolation", group_type),
                    forward: axis(field(k, "Forward"), ax, 0.0),
                    backward: axis(field(k, "Backward"), ax, 0.0),
                    source_key_index: i as i64,
                })
                .collect();
            (!keys.is_empty()).then(|| EditableChannel::new(node, comp, keys, data_block.block_id as i64, interp_id))
        })
        .collect()
}

fn truthy(v: Option<&NifValue>) -> bool {
    match v {
        Some(NifValue::Bool(b)) => *b,
        Some(other) => num(other).is_some_and(|n| n != 0.0),
        None => false,
    }
}

fn parse_bool_channels(nif: &NifFile, interp: &NifBlock, node: &str) -> Vec<EditableChannel> {
    let interp_id = interp.block_id as i64;
    let data_ref = block_ref(interp, "Data");
    if data_ref < 0 {
        let Some(value) = interp.get_field("Value") else { return Vec::new() };
        return vec![EditableChannel::new(node, "bool", vec![EditableKey::new(0.0, if truthy(Some(value)) { 1.0 } else { 0.0 })], -1, interp_id)];
    }
    let Some(data_block) = get_block(nif, data_ref) else { return Vec::new() };
    let Some(data) = data_block.get_field("Data").filter(|d| is_struct(Some(d))) else { return Vec::new() };
    let group_type = inum(data, "Interpolation", KEY_CONST);
    let keys: Vec<EditableKey> = array(field(data, "Keys"))
        .iter()
        .enumerate()
        .filter(|(_, k)| is_struct(Some(k)))
        .map(|(i, k)| EditableKey {
            key_type: inum(k, "Interpolation", group_type),
            source_key_index: i as i64,
            ..EditableKey::new(fnum(k, "Time", 0.0), if truthy(field(k, "Value")) { 1.0 } else { 0.0 })
        })
        .collect();
    if keys.is_empty() {
        return Vec::new();
    }
    vec![EditableChannel::new(node, "bool", keys, data_block.block_id as i64, interp_id)]
}

pub fn parse_controlled_block(nif: &NifFile, cb: &NifValue) -> Vec<EditableChannel> {
    let mut node = resolve_string(nif, field(cb, "Node Name"));
    if node.is_empty() {
        node = resolve_string(nif, field(cb, "Target Name"));
    }
    if node.is_empty() {
        return Vec::new();
    }
    let interp_ref = field(cb, "Interpolator").map_or(-1, |v| i64::from(ref_id(v)));
    let Some(interp) = get_block(nif, interp_ref) else { return Vec::new() };
    let controller_ref = field(cb, "Controller").map_or(-1, |v| i64::from(ref_id(v)));
    let controller = get_block(nif, controller_ref);
    let controller_type = controller.map_or_else(|| resolve_string(nif, field(cb, "Controller Type")), |c| c.type_name.clone());
    let timing = controller_timing(controller);
    let property_type = resolve_string(nif, field(cb, "Property Type"));
    let controlled_field = controlled_field_for_controller(&controller_type, controller);
    let target_property = resolve_controller_property(&controller_type, field(cb, "Controller ID"), controller);

    let t = interp.type_name.as_str();
    let mut channels = if SCHEMA.is_subtype_of(t, "NiTransformInterpolator") {
        parse_transform_channels(nif, interp, &node)
    } else if SCHEMA.is_subtype_of(t, "NiFloatInterpolator") {
        parse_float_channels(nif, interp, &node)
    } else if SCHEMA.is_subtype_of(t, "NiPoint3Interpolator") {
        parse_point3_channels(nif, interp, &node, &target_property)
    } else if SCHEMA.is_subtype_of(t, "NiBoolInterpolator") {
        parse_bool_channels(nif, interp, &node)
    } else {
        Vec::new()
    };
    for ch in &mut channels {
        ch.controller_type = controller_type.clone();
        ch.controller_block_id = controller_ref;
        ch.controlled_field = controlled_field.clone();
        ch.property_type = property_type.clone();
        ch.target_property = target_property.clone();
        ch.interpolator_type = interp.type_name.clone();
        ch.is_particle = ["NiPSys", "BSPSys", "NiPS"].iter().any(|p| controller_type.starts_with(p));
        [ch.start_time, ch.stop_time, ch.frequency, ch.phase] = timing;
        ch.label = channel_label(ch);
    }
    channels
}

pub fn load_sequence(nif: &NifFile, seq_block_id: usize) -> Option<EditableSequence> {
    let block = nif.get_block(seq_block_id)?;
    let name = resolve_string(nif, block.get_field("Name"));
    let text_keys_block_id = block_ref(block, "Text Keys");
    Some(EditableSequence {
        name: if name.is_empty() { format!("Sequence_{seq_block_id}") } else { name },
        block_id: seq_block_id as i64,
        start_time: block.get_field("Start Time").and_then(num).unwrap_or(0.0),
        stop_time: block.get_field("Stop Time").and_then(num).unwrap_or(0.0),
        cycle_type: block.get_field("Cycle Type").and_then(num).map_or(0, |n| n as i64),
        channels: array(block.get_field("Controlled Blocks")).iter().filter(|cb| is_struct(Some(cb))).flat_map(|cb| parse_controlled_block(nif, cb)).collect(),
        text_keys_block_id,
        sound_events: parse_sound_events(nif, text_keys_block_id),
    })
}

pub fn find_sequence_by_name(nif: &NifFile, name: &str) -> Option<usize> {
    nif.blocks.iter().find(|b| b.type_name == "NiControllerSequence" && resolve_string(nif, b.get_field("Name")) == name).map(|b| b.block_id)
}

pub fn resolve_owning_sequence(nif: &NifFile, block_id: usize) -> Option<usize> {
    let block = nif.get_block(block_id)?;
    match block.type_name.as_str() {
        "NiControllerSequence" => return Some(block_id),
        "NiControllerManager" => return array(block.get_field("Controller Sequences")).iter().find_map(|r| usize::try_from(ref_id(r)).ok()),
        _ => {}
    }
    let interps: BTreeSet<i64> = if block.type_name.contains("Data") {
        nif.blocks.iter().filter(|b| block_ref(b, "Data") == block_id as i64).map(|b| b.block_id as i64).collect()
    } else {
        BTreeSet::from([block_id as i64])
    };
    nif.blocks.iter().filter(|b| b.type_name == "NiControllerSequence").find_map(|b| {
        array(b.get_field("Controlled Blocks"))
            .iter()
            .filter(|cb| is_struct(Some(cb)))
            .any(|cb| interps.contains(&field(cb, "Interpolator").map_or(-1, |v| i64::from(ref_id(v)))))
            .then_some(b.block_id)
    })
}

/// The synthetic `[Property Controllers]` sequence from standalone shader controllers.
pub fn property_controllers_sequence(mgr: &AnimationManager, nif: Option<&NifFile>) -> Option<EditableSequence> {
    let pcs = mgr.property_channels();
    if pcs.is_empty() {
        return None;
    }
    let max_stop = pcs.iter().map(|p| p.stop_time).fold(f64::NEG_INFINITY, f64::max);
    let mut seq = EditableSequence::empty(PROPERTY_CONTROLLERS_SEQUENCE, max_stop.max(0.001));
    for pc in pcs {
        let keys = pc.float_keys.iter().enumerate().map(|(i, k)| EditableKey { source_key_index: i as i64, ..EditableKey::new(k.time, k.value) }).collect();
        let mut label = format!("{} : {}", pc.node_name, pc.material_var);
        if pc.frequency != 1.0 {
            label.push_str(&format!(" (x{:.2})", pc.frequency));
        }
        let controller_type = if pc.controller_type.is_empty() { "BSEffectShaderPropertyFloatController".to_owned() } else { pc.controller_type.clone() };
        let controller = nif.and_then(|n| get_block(n, i64::from(pc.controller_block_id)));
        let mut ch = EditableChannel::new(&pc.node_name, "float", keys, i64::from(pc.data_block_id), i64::from(pc.interpolator_block_id));
        ch.label = label;
        ch.color = match pc.material_var.as_str() {
            "U Offset" => [0.2, 0.8, 1.0, 1.0],
            "V Offset" => [1.0, 0.4, 0.8, 1.0],
            "U Scale" => [0.2, 1.0, 0.6, 1.0],
            "V Scale" => [1.0, 0.8, 0.2, 1.0],
            "EmissiveMultiple" => [1.0, 1.0, 0.4, 1.0],
            _ => [0.8, 0.8, 0.8, 1.0],
        };
        ch.controlled_field = controlled_field_for_controller(&controller_type, controller);
        ch.controller_type = controller_type;
        ch.controller_block_id = i64::from(pc.controller_block_id);
        ch.property_type = if pc.property_type.is_empty() { "BSEffectShaderProperty".into() } else { pc.property_type.clone() };
        ch.target_property = pc.material_var.clone();
        (ch.start_time, ch.stop_time, ch.frequency, ch.phase) = (pc.start_time, pc.stop_time, pc.frequency, pc.phase);
        seq.channels.push(ch);
    }
    Some(seq)
}

/// Adds an interpolated key at `t` unless one exists there; returns the new key's index.
pub fn add_key_at(ch: &mut EditableChannel, t: f64) -> Option<usize> {
    if ch.keys.iter().any(|k| (k.time - t).abs() < 1e-6) {
        return None;
    }
    let value = lerp_keys(&ch.keys, t);
    let index = ch.keys.partition_point(|k| k.time <= t);
    ch.keys.insert(index, EditableKey::new(t, value));
    Some(index)
}

/// Removes key `index` unless it is the channel's last; returns the index to select next.
pub fn delete_key(ch: &mut EditableChannel, index: usize) -> Option<usize> {
    if index >= ch.keys.len() || ch.keys.len() <= 1 {
        return None;
    }
    ch.keys.remove(index);
    Some(index.min(ch.keys.len() - 1))
}

/// Normalizes the quaternion keys of the selected rotation channel's node; returns a channel index
/// to write back (the four share one data block).
pub fn normalize_quaternion(seq: &mut EditableSequence, selected: usize) -> Option<usize> {
    let ch = seq.channels.get(selected)?;
    if !ch.component.starts_with("rot_") {
        return None;
    }
    let (node, data) = (ch.node_name.clone(), ch.data_block_id);
    let find = |seq: &EditableSequence, comp: &str| seq.channels.iter().position(|c| c.node_name == node && c.data_block_id == data && c.component == comp);
    let [w, x, y, z] = ["rot_w", "rot_x", "rot_y", "rot_z"].map(|c| find(seq, c));
    let (w, x, y, z) = (w?, x?, y?, z?);
    let n = [w, x, y, z].iter().map(|&i| seq.channels[i].keys.len()).min().unwrap_or(0);
    for j in 0..n {
        let v = [w, x, y, z].map(|i| seq.channels[i].keys[j].value);
        let mag = v.iter().map(|c| c * c).sum::<f64>().sqrt();
        if mag > 1e-9 {
            for (i, c) in [w, x, y, z].into_iter().zip(v) {
                seq.channels[i].keys[j].value = c / mag;
            }
        }
    }
    seq.channels.iter().position(|c| c.node_name == node && c.data_block_id == data && c.component.starts_with("rot_"))
}

fn st(entries: Vec<(&str, NifValue)>) -> NifValue {
    NifValue::Struct(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<IndexMap<_, _>>())
}

fn xyz(v: [f64; 3]) -> NifValue {
    st(vec![("x", NifValue::Float(v[0])), ("y", NifValue::Float(v[1])), ("z", NifValue::Float(v[2]))])
}

fn with_keys(old: &NifValue, key_field: &str, keys: Vec<NifValue>) -> NifValue {
    let mut new = old.clone();
    if let NifValue::Struct(fields) = &mut new {
        fields.insert("Num Keys".into(), NifValue::UInt(keys.len() as u64));
        fields.insert(key_field.into(), NifValue::Array(keys));
    }
    new
}

fn set(block: &NifBlock, name: &str, new: NifValue) -> Box<dyn NifAction> {
    Box::new(SetFieldAction::new(block.block_id, name, block.get_field(name).cloned().unwrap_or(NifValue::Null), new))
}

fn sibling_channels<'a>(seq: &'a EditableSequence, data_block_id: i64, prefix: &str) -> HashMap<&'a str, &'a EditableChannel> {
    seq.channels.iter().filter(|c| c.data_block_id == data_block_id && c.component.starts_with(prefix)).map(|c| (c.component.as_str(), c)).collect()
}

fn component_at(chs: &HashMap<&str, &EditableChannel>, comp: &str, i: usize, default: f64, part: fn(&EditableKey) -> f64) -> f64 {
    chs.get(comp).and_then(|c| c.keys.get(i)).map_or(default, part)
}

fn position_write_back(seq: &EditableSequence, data: &NifBlock, ch: &EditableChannel) -> Vec<Box<dyn NifAction>> {
    let Some(old) = data.get_field("Translations").filter(|t| is_struct(Some(t))) else { return Vec::new() };
    let chs = sibling_channels(seq, ch.data_block_id, "pos_");
    let Some(reference) = ["pos_x", "pos_y", "pos_z"].iter().find_map(|c| chs.get(c)) else { return Vec::new() };
    let keys = reference
        .keys
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let get = |part: fn(&EditableKey) -> f64| ["pos_x", "pos_y", "pos_z"].map(|c| component_at(&chs, c, i, 0.0, part));
            let mut entries = vec![("Time", NifValue::Float(k.time)), ("Value", xyz(get(|k| k.value))), ("Interpolation", NifValue::UInt(k.key_type as u64))];
            if k.key_type == KEY_QUADRATIC {
                entries.push(("Forward", xyz(get(|k| k.forward))));
                entries.push(("Backward", xyz(get(|k| k.backward))));
            }
            st(entries)
        })
        .collect();
    vec![set(data, "Translations", with_keys(old, "Keys", keys))]
}

fn rotation_write_back(seq: &EditableSequence, data: &NifBlock, ch: &EditableChannel) -> Vec<Box<dyn NifAction>> {
    if let Some(NifValue::Array(groups)) = data.get_field("XYZ Rotations").filter(|g| !array(Some(g)).is_empty()) {
        let chs = sibling_channels(seq, ch.data_block_id, "rot_");
        if !["rot_x", "rot_y", "rot_z"].iter().any(|c| chs.contains_key(c)) {
            return Vec::new();
        }
        let mut new_groups = groups.clone();
        for (axis_index, comp) in ["rot_x", "rot_y", "rot_z"].into_iter().enumerate() {
            let (Some(group), Some(axis_ch)) = (new_groups.get_mut(axis_index).filter(|g| is_struct(Some(g))), chs.get(comp)) else { continue };
            let keys = axis_ch
                .keys
                .iter()
                .map(|k| {
                    let mut entries = vec![("Time", NifValue::Float(k.time)), ("Value", NifValue::Float(k.value))];
                    if inum(group, "Interpolation", k.key_type) == KEY_QUADRATIC {
                        entries.push(("Forward", NifValue::Float(k.forward)));
                        entries.push(("Backward", NifValue::Float(k.backward)));
                    }
                    st(entries)
                })
                .collect();
            *group = with_keys(group, "Keys", keys);
        }
        return vec![set(data, "XYZ Rotations", NifValue::Array(new_groups))];
    }
    let Some(old) = data.get_field("Rotations").filter(|r| is_struct(Some(r))) else { return Vec::new() };
    let chs = sibling_channels(seq, ch.data_block_id, "rot_");
    let Some(reference) = chs.get("rot_w").or_else(|| chs.get("rot_x")) else { return Vec::new() };
    let keys = reference
        .keys
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let [w, x, y, z] = [("rot_w", 1.0), ("rot_x", 0.0), ("rot_y", 0.0), ("rot_z", 0.0)].map(|(c, d)| component_at(&chs, c, i, d, |k| k.value));
            st(vec![
                ("Time", NifValue::Float(k.time)),
                ("Value", st(vec![("w", NifValue::Float(w)), ("x", NifValue::Float(x)), ("y", NifValue::Float(y)), ("z", NifValue::Float(z))])),
                ("Interpolation", NifValue::UInt(k.key_type as u64)),
            ])
        })
        .collect();
    let key_field = if field(old, "Keys").is_some() { "Keys" } else { "Quaternion Keys" };
    vec![set(data, "Rotations", with_keys(old, key_field, keys))]
}

fn scale_write_back(data: &NifBlock, ch: &EditableChannel) -> Vec<Box<dyn NifAction>> {
    let Some(old) = data.get_field("Scales").filter(|s| is_struct(Some(s))) else { return Vec::new() };
    let keys = ch.keys.iter().map(|k| st(vec![("Time", NifValue::Float(k.time)), ("Value", NifValue::Float(k.value)), ("Interpolation", NifValue::UInt(k.key_type as u64))])).collect();
    vec![set(data, "Scales", with_keys(old, "Keys", keys))]
}

/// The `Data` key group of a NiFloatData built from a channel (`template` keeps its other fields).
pub fn float_data_from_channel(ch: &EditableChannel, template: Option<&NifValue>) -> NifValue {
    let keys = ch
        .keys
        .iter()
        .map(|k| {
            let mut entries = vec![("Time", NifValue::Float(k.time)), ("Value", NifValue::Float(k.value)), ("Interpolation", NifValue::UInt(k.key_type as u64))];
            if k.key_type == KEY_QUADRATIC {
                entries.push(("Forward", NifValue::Float(k.forward)));
                entries.push(("Backward", NifValue::Float(k.backward)));
            }
            st(entries)
        })
        .collect();
    let mut base = template.filter(|t| is_struct(Some(t))).cloned().unwrap_or_else(|| st(Vec::new()));
    if let NifValue::Struct(fields) = &mut base {
        fields.entry("Interpolation".into()).or_insert(NifValue::UInt(KEY_LINEAR as u64));
    }
    with_keys(&base, "Keys", keys)
}

fn float_write_back(data: &NifBlock, ch: &EditableChannel) -> Vec<Box<dyn NifAction>> {
    let Some(old) = data.get_field("Data").filter(|d| is_struct(Some(d))) else { return Vec::new() };
    vec![set(data, "Data", float_data_from_channel(ch, Some(old)))]
}

fn bool_write_back(data: &NifBlock, ch: &EditableChannel) -> Vec<Box<dyn NifAction>> {
    let Some(old) = data.get_field("Data").filter(|d| is_struct(Some(d))) else { return Vec::new() };
    let keys = ch.keys.iter().map(|k| st(vec![("Time", NifValue::Float(k.time)), ("Value", NifValue::Bool(k.value != 0.0)), ("Interpolation", NifValue::UInt(k.key_type as u64))])).collect();
    vec![set(data, "Data", with_keys(old, "Keys", keys))]
}

/// Field edits that write channel `index` (and its sibling components) back into its data block.
pub fn channel_write_back(seq: &EditableSequence, nif: &NifFile, index: usize) -> Vec<Box<dyn NifAction>> {
    let Some(ch) = seq.channels.get(index) else { return Vec::new() };
    let Some(data) = get_block(nif, ch.data_block_id) else { return Vec::new() };
    match ch.component.as_str() {
        c if c.starts_with("pos_") => position_write_back(seq, data, ch),
        c if c.starts_with("rot_") => rotation_write_back(seq, data, ch),
        "scale" => scale_write_back(data, ch),
        "float" => float_write_back(data, ch),
        "bool" => bool_write_back(data, ch),
        _ => Vec::new(),
    }
}

/// Text keys with the sound cues replaced by `events` (other keys kept), sorted by time.
pub fn sound_text_keys(nif: &NifFile, old_keys: &[NifValue], events: &[EditableSoundEvent]) -> Vec<NifValue> {
    let mut keys: Vec<NifValue> = old_keys.iter().filter(|e| !(is_struct(Some(e)) && parse_sound_text_key(&resolve_string(nif, field(e, "Value"))).is_some())).cloned().collect();
    keys.extend(events.iter().filter(|e| !e.cue.trim().is_empty()).map(|e| st(vec![("Time", NifValue::Float(e.time)), ("Value", NifValue::String(format_sound_text_key(&e.cue)))])));
    keys.sort_by(|a, b| fnum(a, "Time", 0.0).total_cmp(&fnum(b, "Time", 0.0)));
    keys
}

pub fn sound_events_write_back(nif: &NifFile, seq: &EditableSequence) -> Vec<Box<dyn NifAction>> {
    let Some(block) = get_block(nif, seq.text_keys_block_id).filter(|b| b.type_name == "NiTextKeyExtraData") else { return Vec::new() };
    let keys = sound_text_keys(nif, array(block.get_field("Text Keys")), &seq.sound_events);
    vec![set(block, "Num Text Keys", NifValue::UInt(keys.len() as u64)), set(block, "Text Keys", NifValue::Array(keys))]
}

/// Controller timing edits; the sequence range grows to cover the new start/stop.
pub fn timing_write_back(nif: &NifFile, seq: &EditableSequence, ch: &EditableChannel, timing: [f64; 4]) -> Vec<Box<dyn NifAction>> {
    let Some(controller) = get_block(nif, ch.controller_block_id) else { return Vec::new() };
    let mut actions: Vec<Box<dyn NifAction>> = TIMING_FIELDS
        .iter()
        .zip(timing)
        .filter(|(name, v)| controller.get_field(name) != Some(&NifValue::Float(*v)))
        .map(|(name, v)| set(controller, name, NifValue::Float(v)))
        .collect();
    if let Some(seq_block) = get_block(nif, seq.block_id) {
        let start = seq_block.get_field("Start Time").and_then(num).unwrap_or(0.0).min(timing[0]);
        let stop = seq_block.get_field("Stop Time").and_then(num).unwrap_or(0.0).max(timing[1]);
        for (name, v) in [("Start Time", start), ("Stop Time", stop)] {
            if seq_block.get_field(name) != Some(&NifValue::Float(v)) {
                actions.push(set(seq_block, name, NifValue::Float(v)));
            }
        }
    }
    actions
}

pub fn channel_range(ch: &EditableChannel) -> (f64, f64) {
    if ch.keys.is_empty() {
        return (0.0, 0.0);
    }
    ch.keys.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), k| (lo.min(k.value), hi.max(k.value)))
}

/// The controller's active time window, else the sequence's, else the keys'.
pub fn effect_channel_time_bounds(seq: &EditableSequence, ch: &EditableChannel) -> (f64, f64) {
    let (mut start, mut stop) = (ch.start_time, ch.stop_time);
    if stop <= start {
        (start, stop) = (seq.start_time, seq.stop_time);
    }
    if stop <= start && !ch.keys.is_empty() {
        start = ch.keys.iter().map(|k| k.time).fold(f64::INFINITY, f64::min);
        stop = ch.keys.iter().map(|k| k.time).fold(f64::NEG_INFINITY, f64::max);
    }
    if stop <= start {
        stop = start + 1.0;
    }
    (start, stop)
}

/// The value range a Ramp/Pulse spans; a flat channel gets a unit span inside its slider bounds.
pub fn effect_shape_range(ch: &EditableChannel) -> (f64, f64) {
    let (low, high) = channel_range(ch);
    if (high - low).abs() >= 1e-9 {
        return (low, high);
    }
    let Some((slider_min, slider_max)) = effect_channel_slider_bounds(low, high, &ch.target_property) else { return (low, high) };
    if low < slider_max { (low, slider_max.min(low + 1.0)) } else { (slider_min.max(high - 1.0), high) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectShape {
    Ramp,
    Pulse,
}

/// Replaces a float channel's keys with a ramp or pulse; returns whether it changed.
pub fn apply_effect_shape(seq: &mut EditableSequence, index: usize, shape: EffectShape) -> bool {
    let Some(ch) = seq.channels.get(index).filter(|c| c.component == "float") else { return false };
    let (start, stop) = effect_channel_time_bounds(seq, ch);
    let (low, high) = effect_shape_range(ch);
    let specs: &[(f64, f64)] = match shape {
        EffectShape::Ramp => &[(start, low), (stop, high)],
        EffectShape::Pulse => &[(start, low), ((start + stop) * 0.5, high), (stop, low)],
    };
    seq.channels[index].keys = specs.iter().map(|&(t, v)| EditableKey::new(t, v)).collect();
    true
}

/// Rescales a channel's key values into `[new_min, new_max]`; a flat channel is spread out.
pub fn set_channel_range(seq: &mut EditableSequence, index: usize, new_min: f64, new_max: f64) {
    let Some(ch) = seq.channels.get(index).filter(|c| !c.keys.is_empty()) else { return };
    let (old_min, old_max) = channel_range(ch);
    let old_span = old_max - old_min;
    let new_span = new_max - new_min;
    if old_span.abs() < 1e-9 && new_span.abs() >= 1e-9 && ch.keys.len() == 1 {
        let (start, stop) = effect_channel_time_bounds(seq, ch);
        let key_type = ch.keys[0].key_type;
        seq.channels[index].keys = vec![EditableKey { key_type, ..EditableKey::new(start, new_min) }, EditableKey { key_type, ..EditableKey::new(stop, new_max) }];
        return;
    }
    let keys = &mut seq.channels[index].keys;
    let last = (keys.len() - 1).max(1) as f64;
    for (i, key) in keys.iter_mut().enumerate() {
        key.value = if old_span.abs() >= 1e-9 {
            new_min + (key.value - old_min) / old_span * new_span
        } else if new_span.abs() < 1e-9 {
            new_min
        } else {
            new_min + i as f64 / last * new_span
        };
    }
}

/// `(channel, key)` nearest the plot mouse position (time counts more than value); `None` when far.
pub fn pick_nearest_key(seq: &EditableSequence, mouse_t: f64, mouse_v: f64) -> Option<(usize, usize)> {
    let t_range = (seq.stop_time - seq.start_time).max(1e-6);
    let mut best = (f64::INFINITY, None);
    for (i, ch) in seq.channels.iter().enumerate().filter(|(_, c)| c.visible) {
        for (j, k) in ch.keys.iter().enumerate() {
            let dt = (k.time - mouse_t) / t_range;
            let dv = k.value - mouse_v;
            let dist = dt * dt + dv * dv * 0.01;
            if dist < best.0 {
                best = (dist, Some((i, j)));
            }
        }
    }
    best.1.filter(|_| best.0 < 0.05)
}

/// Gives an inline-value float channel its own NiFloatData; returns the new data block id.
pub fn materialize_float_data(nif: &mut NifFile, ch: &EditableChannel) -> Option<usize> {
    let interp = usize::try_from(ch.interp_block_id).ok().filter(|&i| nif.get_block(i).is_some_and(|b| b.type_name.contains("FloatInterpolator")))?;
    let data = nif.add_block("NiFloatData", None);
    nif.blocks[data].set_field("Data", float_data_from_channel(ch, None));
    nif.blocks[interp].set_field("Data", NifValue::Ref(data as i32));
    Some(data)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn key(t: f64, v: NifValue) -> NifValue {
        st(vec![("Time", NifValue::Float(t)), ("Value", v), ("Interpolation", NifValue::UInt(1))])
    }

    /// Sequence "Idle" animating node "Gear" with translation + quaternion + scale keys and a text key.
    pub(crate) fn transform_nif() -> (NifFile, usize, usize) {
        let mut nif = NifFile::new("fo4");
        let data = nif.add_block("NiTransformData", None);
        let group = |keys: Vec<NifValue>| st(vec![("Num Keys", NifValue::UInt(keys.len() as u64)), ("Interpolation", NifValue::UInt(1)), ("Keys", NifValue::Array(keys))]);
        let quat = |w: f64, z: f64| st(vec![("w", NifValue::Float(w)), ("x", NifValue::Float(0.0)), ("y", NifValue::Float(0.0)), ("z", NifValue::Float(z))]);
        nif.blocks[data].set_field("Translations", group(vec![key(0.0, xyz([0.0, 0.0, 0.0])), key(1.0, xyz([2.0, 0.0, 4.0]))]));
        nif.blocks[data].set_field("Rotations", group(vec![key(0.0, quat(1.0, 0.0)), key(1.0, quat(2.0, 2.0))]));
        nif.blocks[data].set_field("Scales", group(vec![key(0.0, NifValue::Float(1.0))]));
        let interp = nif.add_block("NiTransformInterpolator", None);
        nif.blocks[interp].set_field("Data", NifValue::Ref(data as i32));
        let text = nif.add_block("NiTextKeyExtraData", None);
        nif.blocks[text].set_field("Text Keys", NifValue::Array(vec![key(0.5, NifValue::String("sound: WPNFire".into())), key(0.0, NifValue::String("start".into()))]));
        let seq = nif.add_block("NiControllerSequence", None);
        let cb = st(vec![("Node Name", NifValue::String("Gear".into())), ("Interpolator", NifValue::Ref(interp as i32)), ("Controller", NifValue::Ref(-1))]);
        for (k, v) in [
            ("Name", NifValue::String("Idle".into())),
            ("Start Time", NifValue::Float(0.0)),
            ("Stop Time", NifValue::Float(1.0)),
            ("Text Keys", NifValue::Ref(text as i32)),
            ("Controlled Blocks", NifValue::Array(vec![cb])),
        ] {
            nif.blocks[seq].set_field(k, v);
        }
        (nif, seq, data)
    }

    #[test]
    fn parses_transform_channels_and_sound_events() {
        let (nif, seq_id, data) = transform_nif();
        let seq = load_sequence(&nif, seq_id).unwrap();
        let comps: Vec<&str> = seq.channels.iter().map(|c| c.component.as_str()).collect();
        assert_eq!(comps, ["pos_x", "pos_y", "pos_z", "rot_w", "rot_x", "rot_y", "rot_z", "scale"]);
        assert_eq!(seq.channels[2].keys[1].value, 4.0);
        assert_eq!(seq.channels[0].label, "Gear : Pos X");
        assert_eq!(seq.sound_events, [EditableSoundEvent { time: 0.5, cue: "WPNFire".into(), source_key_index: 0 }]);
        assert_eq!(resolve_owning_sequence(&nif, data), Some(seq_id));
        assert_eq!(resolve_owning_sequence(&nif, data + 1), Some(seq_id));
        assert_eq!(find_sequence_by_name(&nif, "Idle"), Some(seq_id));
    }

    #[test]
    fn key_edits_write_back_all_components() {
        let (nif, seq_id, data) = transform_nif();
        let mut seq = load_sequence(&nif, seq_id).unwrap();
        assert_eq!(add_key_at(&mut seq.channels[0], 0.5), Some(1));
        assert_eq!(seq.channels[0].keys[1].value, 1.0);
        assert_eq!(add_key_at(&mut seq.channels[0], 0.5), None);
        let actions = channel_write_back(&seq, &nif, 0);
        assert_eq!(actions.len(), 1);
        let mut edited = nif.clone();
        for mut a in actions {
            a.execute(&mut edited);
        }
        let reread = load_sequence(&edited, seq_id).unwrap();
        assert_eq!(reread.channels[0].keys.len(), 3);
        assert_eq!(reread.channels[2].keys.iter().map(|k| k.value).collect::<Vec<_>>(), [0.0, 4.0, 0.0]);
        assert_eq!(edited.blocks[data].get_field("Translations").and_then(|t| field(t, "Num Keys")), Some(&NifValue::UInt(3)));

        assert_eq!(normalize_quaternion(&mut seq, 3), Some(3));
        let h = std::f64::consts::FRAC_1_SQRT_2;
        assert!((seq.channels[3].keys[1].value - h).abs() < 1e-12 && (seq.channels[6].keys[1].value - h).abs() < 1e-12);
        assert_eq!(delete_key(&mut seq.channels[7], 0), None);
    }

    #[test]
    fn sound_events_replace_only_sound_keys() {
        let (nif, seq_id, _) = transform_nif();
        let mut seq = load_sequence(&nif, seq_id).unwrap();
        seq.sound_events = vec![EditableSoundEvent { time: 0.25, cue: "Click".into(), source_key_index: -1 }, EditableSoundEvent { time: 0.1, cue: " ".into(), source_key_index: -1 }];
        let mut edited = nif.clone();
        for mut a in sound_events_write_back(&nif, &seq) {
            a.execute(&mut edited);
        }
        let reread = load_sequence(&edited, seq_id).unwrap();
        assert_eq!(reread.sound_events.iter().map(|e| (e.time, e.cue.as_str())).collect::<Vec<_>>(), [(0.25, "Click")]);
        let text = &edited.blocks[reread.text_keys_block_id as usize];
        assert_eq!(text.get_field("Num Text Keys"), Some(&NifValue::UInt(2)));
    }

    #[test]
    fn lerp_honours_constant_keys_and_slider_bounds_reject_overflow() {
        let keys = vec![EditableKey::new(0.0, 0.0), EditableKey { key_type: KEY_CONST, ..EditableKey::new(1.0, 10.0) }, EditableKey::new(2.0, 20.0)];
        assert_eq!(lerp_keys(&keys, 0.5), 5.0);
        assert_eq!(lerp_keys(&keys, 1.5), 10.0);
        assert_eq!(lerp_keys(&keys, 9.0), 20.0);
        assert_eq!(effect_channel_slider_bounds(0.0, 2.0, "Alpha"), None);
        assert_eq!(effect_channel_slider_bounds(0.0, f64::from(f32::MAX), ""), None);
    }

    #[test]
    fn ranges_shapes_and_picking() {
        let mut seq = EditableSequence::empty("FX", 2.0);
        let mut ch = EditableChannel::new("Glow", "float", vec![EditableKey::new(0.0, 0.5)], -1, -1);
        ch.target_property = "Alpha".into();
        seq.channels.push(ch);
        assert_eq!(effect_shape_range(&seq.channels[0]), (0.5, 1.0));
        assert_eq!(effect_channel_time_bounds(&seq, &seq.channels[0]), (0.0, 2.0));
        set_channel_range(&mut seq, 0, 0.2, 0.8);
        assert_eq!(seq.channels[0].keys.iter().map(|k| (k.time, k.value)).collect::<Vec<_>>(), [(0.0, 0.2), (2.0, 0.8)]);
        set_channel_range(&mut seq, 0, 0.0, 0.3);
        assert!((seq.channels[0].keys[1].value - 0.3).abs() < 1e-12);
        assert!(apply_effect_shape(&mut seq, 0, EffectShape::Pulse));
        assert_eq!(seq.channels[0].keys.iter().map(|k| (k.time, k.value)).collect::<Vec<_>>(), [(0.0, 0.0), (1.0, 0.3), (2.0, 0.0)]);
        assert_eq!(pick_nearest_key(&seq, 1.02, 0.3), Some((0, 1)));
        assert_eq!(pick_nearest_key(&seq, 1.5, 0.3), None);

        let mut nif = NifFile::new("fo4");
        let interp = nif.add_block("NiFloatInterpolator", None);
        let mut inline = EditableChannel::new("Glow", "float", vec![EditableKey::new(0.0, 1.0)], -1, interp as i64);
        let data = materialize_float_data(&mut nif, &inline).unwrap();
        inline.data_block_id = data as i64;
        assert_eq!(nif.blocks[interp].get_field("Data"), Some(&NifValue::Ref(data as i32)));
        assert!(channel_write_back(&EditableSequence { channels: vec![inline], ..EditableSequence::empty("x", 1.0) }, &nif, 0).len() == 1);
    }
}
