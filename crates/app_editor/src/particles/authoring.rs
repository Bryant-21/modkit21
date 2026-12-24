//! Draft ↔ NIF: import a particle system as a builder draft, validate drafts, write NiParticleSystem block graphs,
//! add/remove modifiers. The `*_session` wrappers (undo push, dirty flag, rebuild, select, status) are app glue;
//! `undoable` gives the snapshot and the app does the rest.

use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{ref_id, ref_list, vec4_value};
use nif_core::operations::actions::{NifAction, SnapshotAction};
use nif_core::schema::SCHEMA;
use serde_json::{Map, Value, json};

use super::builder_model::{EmissionShape, ModifierKind, ParticleEffectDraft, ParticleModifierDraft, ParticleSystemDraft};
use super::catalog::modifier_draft;
use super::model::ParticleSystemModel;

const SKIPPED_MODIFIER_TYPES: [&str; 6] = [
    "NiPSysAgeDeathModifier", "NiPSysPositionModifier", "NiPSysBoundUpdateModifier", "NiPSysUpdateCtlr", "NiPSysEmitterCtlr", "BSPSysLODModifier",
];

fn emitter_shape(emitter_type: &str) -> Option<EmissionShape> {
    match emitter_type {
        "NiPSysSphereEmitter" => Some(EmissionShape::Sphere),
        "NiPSysCylinderEmitter" => Some(EmissionShape::Cylinder),
        "NiPSysBoxEmitter" => Some(EmissionShape::Box),
        _ => None,
    }
}

fn imported_modifier_kind(type_name: &str) -> Option<ModifierKind> {
    use ModifierKind::*;
    Some(match type_name {
        "NiPSysGravityModifier" => Gravity,
        "NiPSysDragModifier" => Drag,
        "BSWindModifier" => Wind,
        "NiPSysRotationModifier" => Rotation,
        "BSPSysScaleModifier" | "NiPSysGrowFadeModifier" => SizeOverLife,
        "BSPSysSimpleColorModifier" | "NiPSysColorModifier" => ColorOverLife,
        "NiPSysColliderManager" => Collision,
        "NiPSysSpawnModifier" => SpawnRate,
        _ => return None,
    })
}

pub fn emitter_type_for(shape: EmissionShape) -> &'static str {
    match shape {
        EmissionShape::Sphere => "NiPSysSphereEmitter",
        EmissionShape::Cylinder | EmissionShape::Disc | EmissionShape::Cone => "NiPSysCylinderEmitter",
        EmissionShape::Point | EmissionShape::Box => "NiPSysBoxEmitter",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftValidationIssue {
    pub message: String,
    pub severity: &'static str,
    pub system_index: Option<usize>,
}

impl DraftValidationIssue {
    pub fn error(message: impl Into<String>, system_index: Option<usize>) -> Self {
        Self { message: message.into(), severity: "error", system_index }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuthoringResult {
    pub system_block_ids: Vec<usize>,
    pub issues: Vec<DraftValidationIssue>,
}

fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// `(rows, columns, index)` from UV rectangles.
fn infer_atlas_selection(offsets: &[[f64; 4]]) -> (u32, u32, u32) {
    match offsets {
        [] => (1, 1, 0),
        [[left, right, top, bottom]] => {
            let (w, h) = (round6(right - left), round6(bottom - top));
            if w <= 0.0 || h <= 0.0 {
                return (1, 1, 0);
            }
            let columns = ((1.0 / w).round() as i64).max(1);
            let rows = ((1.0 / h).round() as i64).max(1);
            let column = ((round6(*left) / w).round() as i64).clamp(0, columns - 1);
            let row = ((round6(*top) / h).round() as i64).clamp(0, rows - 1);
            (rows as u32, columns as u32, (row * columns + column) as u32)
        }
        _ => {
            let distinct = |f: &dyn Fn(&[f64; 4]) -> f64| {
                let mut v: Vec<i64> = offsets.iter().map(|o| (round6(f(o)) * 1e6).round() as i64).collect();
                v.sort_unstable();
                v.dedup();
                v.len()
            };
            let (widths, heights) = (distinct(&|o| o[1] - o[0]), distinct(&|o| o[3] - o[2]));
            let (columns, rows) = (distinct(&|o| o[0]), distinct(&|o| o[2]));
            if widths == 1 && heights == 1 && offsets.len() == columns * rows {
                (rows as u32, columns as u32, 0)
            } else {
                (1, offsets.len() as u32, 0)
            }
        }
    }
}

pub fn draft_from_particle_model(model: &ParticleSystemModel) -> ParticleEffectDraft {
    let mut source = Map::new();
    source.insert("nif_id".into(), json!(model.nif_id));
    source.insert("system_block_id".into(), json!(model.system_block_id));
    if let Some(e) = model.emitter_block_id {
        source.insert("emitter_block_id".into(), json!(e));
    }
    if let Some(e) = model.emitter_object_block_id {
        source.insert("emitter_object_block_id".into(), json!(e));
    }
    let mut raw = Map::new();
    raw.insert("source".into(), Value::Object(source));

    let emitter_type = model.emitter_type.as_deref();
    let shape = emitter_type.and_then(emitter_shape).unwrap_or(EmissionShape::Point);
    if shape == EmissionShape::Point && !matches!(emitter_type, None | Some("NiPSysBoxEmitter")) {
        raw.insert("raw_emitter_type".into(), json!(emitter_type));
    }
    let mut emitter = Map::new();
    for (key, value) in [
        ("speed_variation", model.emitter_speed_variation),
        ("lifetime_variation", model.emitter_lifetime_variation),
        ("radius_variation", model.emitter_radius_variation),
    ] {
        if let Some(v) = value {
            emitter.insert(key.into(), json!(v));
        }
    }
    if !emitter.is_empty() {
        raw.insert("emitter".into(), Value::Object(emitter));
    }

    let mut unknown = Vec::new();
    let mut modifiers = Vec::new();
    for t in &model.modifier_types {
        if Some(t.as_str()) == emitter_type || t.ends_with("Emitter") || SKIPPED_MODIFIER_TYPES.contains(&t.as_str()) {
            continue;
        }
        match imported_modifier_kind(t) {
            Some(kind) => modifiers.push(modifier_draft(kind)),
            None => unknown.push(t.clone()),
        }
    }
    if !unknown.is_empty() {
        raw.insert("raw_modifier_types".into(), json!(unknown));
    }

    let color = model.base_color.or(model.emitter_initial_color).unwrap_or([1.0; 4]);
    let (atlas_rows, atlas_columns, subtexture_index) = infer_atlas_selection(&model.atlas_offsets);
    let spread = model.emitter_declination_variation.unwrap_or(0.0).max(model.emitter_planar_angle_variation.unwrap_or(0.0));
    let system = ParticleSystemDraft {
        display_name: model.name.clone(),
        emission_shape: shape,
        texture_path: model.source_texture.clone(),
        atlas_rows,
        atlas_columns,
        subtexture_index,
        lifetime: model.emitter_lifetime.unwrap_or(1.0),
        speed: model.emitter_speed.unwrap_or(1.0),
        spread_degrees: spread.to_degrees(),
        particle_size: model.emitter_initial_radius.or(model.emitter_radius).unwrap_or(1.0),
        color_rgba: color,
        alpha: color[3],
        modifiers,
        raw_overrides: raw,
        ..ParticleSystemDraft::default()
    };
    ParticleEffectDraft { effect_name: model.name.clone(), systems: vec![system], active_system_index: Some(0), ..ParticleEffectDraft::default() }
}

pub fn validate_draft(draft: &ParticleEffectDraft) -> Vec<DraftValidationIssue> {
    let mut issues = Vec::new();
    if draft.effect_name.trim().is_empty() {
        issues.push(DraftValidationIssue::error("Particle effect name is required.", None));
    }
    if draft.systems.is_empty() {
        issues.push(DraftValidationIssue::error("Effect has no particle systems.", None));
        return issues;
    }
    for (i, s) in draft.systems.iter().enumerate() {
        let mut add = |m: &str| issues.push(DraftValidationIssue::error(m, Some(i)));
        if s.display_name.trim().is_empty() {
            add("Particle system display name is required.");
        }
        if s.atlas_rows < 1 {
            add("Particle system atlas_rows must be at least 1.");
        }
        if s.atlas_columns < 1 {
            add("Particle system atlas_columns must be at least 1.");
        }
        if s.lifetime < 0.0 {
            add("Particle system lifetime cannot be negative.");
        }
        if s.emission_rate < 0.0 {
            add("Particle system emission_rate cannot be negative.");
        }
        if s.speed < 0.0 {
            add("Particle system speed cannot be negative.");
        }
        if s.particle_size <= 0.0 {
            add("Particle system particle_size must be greater than 0.");
        }
        for m in &s.modifiers {
            if m.enabled && m.display_name.trim().is_empty() {
                add("Particle modifier display name is required.");
            }
        }
    }
    issues
}

/// JSON shaped like field dicts, typed after the block's current (default) value:
/// numbers keep Int/UInt/Ref/Bool/Float, arrays fill vector structs positionally, objects merge
/// into structs.
fn json_to_nif(template: Option<&NifValue>, value: &Value) -> NifValue {
    match (template, value) {
        (Some(NifValue::Struct(t)), Value::Object(o)) => {
            let mut merged = t.clone();
            for (k, v) in o {
                merged.insert(k.clone(), json_to_nif(t.get(k), v));
            }
            NifValue::Struct(merged)
        }
        (Some(NifValue::Struct(t)), Value::Array(a)) if t.len() == a.len() => {
            NifValue::Struct(t.iter().zip(a).map(|((k, tv), v)| (k.clone(), json_to_nif(Some(tv), v))).collect())
        }
        (Some(NifValue::Array(t)), Value::Array(a)) => NifValue::Array(a.iter().map(|v| json_to_nif(t.first(), v)).collect()),
        (Some(t), Value::Number(n)) => {
            let f = n.as_f64().unwrap_or(0.0);
            match t {
                NifValue::Int(_) => NifValue::Int(f as i64),
                NifValue::UInt(_) => NifValue::UInt(f.max(0.0) as u64),
                NifValue::Ref(_) => NifValue::Ref(f as i32),
                NifValue::Bool(_) => NifValue::Bool(f != 0.0),
                _ => NifValue::Float(f),
            }
        }
        (Some(NifValue::Int(_)), Value::Bool(b)) => NifValue::Int(*b as i64),
        (Some(NifValue::UInt(_)), Value::Bool(b)) => NifValue::UInt(*b as u64),
        (_, Value::Bool(b)) => NifValue::Bool(*b),
        (_, Value::String(s)) => NifValue::String(s.clone()),
        (_, Value::Number(n)) => n.as_i64().map_or_else(|| NifValue::Float(n.as_f64().unwrap_or(0.0)), NifValue::Int),
        (_, Value::Array(a)) => NifValue::Array(a.iter().map(|v| json_to_nif(None, v)).collect()),
        (_, Value::Object(o)) => NifValue::Struct(o.iter().map(|(k, v)| (k.clone(), json_to_nif(None, v))).collect()),
        (_, Value::Null) => NifValue::Null,
    }
}

fn set_json(block: &mut NifBlock, name: &str, value: Value) {
    let typed = json_to_nif(block.get_field(name), &value);
    block.set_field(name, typed);
}

fn add_block(nif: &mut NifFile, type_name: &str, fields: Value) -> usize {
    let id = nif.add_block(type_name, None);
    if let Value::Object(fields) = fields {
        for (k, v) in fields {
            set_json(&mut nif.blocks[id], &k, v);
        }
    }
    id
}

/// Overrides only touch fields the block has, so unknown keys (e.g. the imported `speed_variation` note)
/// do not add junk fields.
fn apply_overrides(block: &mut NifBlock, overrides: Option<&Value>) {
    let Some(Value::Object(o)) = overrides else { return };
    for (k, v) in o {
        if block.get_field(k).is_some() {
            set_json(block, k, v.clone());
        }
    }
}

fn color_json(c: [f64; 4]) -> Value {
    json!({"r": c[0], "g": c[1], "b": c[2], "a": c[3]})
}

fn draft_color(s: &ParticleSystemDraft) -> [f64; 4] {
    [s.color_rgba[0], s.color_rgba[1], s.color_rgba[2], s.alpha]
}

fn modifier_fields(name: &str, system: usize) -> Map<String, Value> {
    let Value::Object(m) = json!({"Name": name, "Target": system, "Active": 1}) else { unreachable!() };
    m
}

fn float_override(s: &ParticleSystemDraft, name: &str) -> f64 {
    s.raw_overrides.get("emitter").and_then(|e| e.get(name)).and_then(Value::as_f64).unwrap_or(0.0)
}

fn setting_f64(m: &ParticleModifierDraft, key: &str, default: f64) -> f64 {
    m.settings.get(key).and_then(Value::as_f64).unwrap_or(default)
}

fn float_seq(v: Option<&Value>, default: &[f64]) -> Vec<f64> {
    let seq: Vec<f64> = match v {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_f64).collect(),
        Some(v) => v.as_f64().into_iter().collect(),
        None => default.to_vec(),
    };
    if seq.is_empty() { vec![1.0] } else { seq }
}

fn color_setting(v: Option<&Value>, default: [f64; 4]) -> [f64; 4] {
    match v {
        Some(Value::Array(a)) if a.len() == 4 => std::array::from_fn(|i| a[i].as_f64().unwrap_or(1.0)),
        Some(Value::Object(o)) => {
            let get = |k: &[&str]| k.iter().find_map(|k| o.get(*k).and_then(Value::as_f64)).unwrap_or(1.0);
            [get(&["r", "R", "x", "X"]), get(&["g", "G", "y", "Y"]), get(&["b", "B", "z", "Z"]), get(&["a", "A", "w", "W"])]
        }
        _ => default,
    }
}

fn simple_color_fields(name: &str, system: usize, colors: [[f64; 4]; 3]) -> Value {
    let mut f = modifier_fields(name, system);
    for (k, v) in [
        ("Fade In Percent", 0.0),
        ("Fade Out Percent", 1.0),
        ("Color 1 End Percent", 0.0),
        ("Color 1 Start Percent", 0.5),
        ("Color 2 End Percent", 0.5),
        ("Color 2 Start Percent", 1.0),
    ] {
        f.insert(k.into(), json!(v));
    }
    f.insert("Colors".into(), Value::Array(colors.iter().map(|c| color_json(*c)).collect()));
    Value::Object(f)
}

fn explicit_modifier_fields(m: &ParticleModifierDraft, system_id: usize, s: &ParticleSystemDraft) -> Value {
    let mut f = modifier_fields(&m.display_name, system_id);
    let positive_ref = |key: &str| m.settings.get(key).and_then(Value::as_i64).filter(|&r| r >= 0).unwrap_or(-1);
    match m.kind {
        ModifierKind::Gravity => {
            f.insert("Strength".into(), json!(setting_f64(m, "strength", 1.0)));
            f.insert("Gravity Axis".into(), m.settings.get("direction").cloned().unwrap_or(json!([0.0, 0.0, -1.0])));
            f.insert("Gravity Object".into(), json!(positive_ref("object")));
        }
        ModifierKind::Drag => {
            f.insert("Percentage".into(), json!(setting_f64(m, "amount", 0.2)));
            f.insert("Drag Object".into(), json!(positive_ref("object")));
        }
        ModifierKind::Wind => {
            f.insert("Strength".into(), json!(setting_f64(m, "strength", 0.5)));
        }
        ModifierKind::Rotation => {
            f.insert("Rotation Speed".into(), json!(setting_f64(m, "degrees_per_second", 90.0).to_radians()));
        }
        ModifierKind::SpawnRate => {
            f.insert("Num Spawn Generations".into(), json!(setting_f64(m, "generations", 0.0) as i64));
            f.insert("Percentage Spawned".into(), json!(setting_f64(m, "percentage_spawned", 1.0)));
            f.insert("Min Num to Spawn".into(), json!(setting_f64(m, "min_spawn", 1.0) as i64));
            f.insert("Max Num to Spawn".into(), json!(setting_f64(m, "max_spawn", 1.0) as i64));
            f.insert("Spawn Speed Variation".into(), json!(setting_f64(m, "speed_variation", 0.0)));
            f.insert("Spawn Dir Variation".into(), json!(setting_f64(m, "direction_variation_degrees", 0.0).to_radians()));
            f.insert("Life Span".into(), json!(s.lifetime));
            f.insert("Life Span Variation".into(), json!(0.0));
        }
        _ => {}
    }
    Value::Object(f)
}

fn explicit_modifier_type(kind: ModifierKind) -> &'static str {
    use ModifierKind::*;
    match kind {
        Gravity => "NiPSysGravityModifier",
        Drag => "NiPSysDragModifier",
        Wind => "BSWindModifier",
        Rotation => "NiPSysRotationModifier",
        SizeOverLife | AlphaOverLife => "NiPSysGrowFadeModifier",
        ColorOverLife => "NiPSysColorModifier",
        Collision => "NiPSysColliderManager",
        SpawnRate => "NiPSysSpawnModifier",
    }
}

fn add_explicit_modifier(nif: &mut NifFile, m: &ParticleModifierDraft, system_id: usize, emitter_object: i64, s: &ParticleSystemDraft) -> usize {
    match m.kind {
        ModifierKind::SizeOverLife => {
            let curve = float_seq(m.settings.get("curve"), &[1.0, 1.0]);
            let mut f = modifier_fields(&m.display_name, system_id);
            f.insert("Num Scales".into(), json!(curve.len()));
            f.insert("Scales".into(), json!(curve));
            add_block(nif, "BSPSysScaleModifier", Value::Object(f))
        }
        ModifierKind::ColorOverLife => {
            let c = s.color_rgba;
            let start = color_setting(m.settings.get("start_color"), c);
            let end = color_setting(m.settings.get("end_color"), [c[0], c[1], c[2], 0.0]);
            let mid = std::array::from_fn(|i| (start[i] + end[i]) * 0.5);
            add_block(nif, "BSPSysSimpleColorModifier", simple_color_fields(&m.display_name, system_id, [start, mid, end]))
        }
        ModifierKind::AlphaOverLife => {
            let curve = float_seq(m.settings.get("curve"), &[0.0, s.alpha, 0.0]);
            let curve = match curve.as_slice() {
                [a] => [*a; 3],
                [a, b] => [*a, *b, *b],
                [a, b, c, ..] => [*a, *b, *c],
                [] => unreachable!(),
            };
            let base = s.color_rgba;
            let colors = curve.map(|v| [base[0], base[1], base[2], v.clamp(0.0, 1.0)]);
            add_block(nif, "BSPSysSimpleColorModifier", simple_color_fields(&m.display_name, system_id, colors))
        }
        ModifierKind::Collision => {
            let manager = add_block(nif, "NiPSysColliderManager", Value::Object(modifier_fields(&m.display_name, system_id)));
            let collider = add_block(
                nif,
                "NiPSysSphericalCollider",
                json!({
                    "Bounce": setting_f64(m, "bounce", 0.25),
                    "Spawn on Collide": 0,
                    "Die on Collide": 0,
                    "Spawn Modifier": -1,
                    "Parent": manager,
                    "Next Collider": -1,
                    "Collider Object": emitter_object,
                    "Radius": setting_f64(m, "radius", s.particle_size),
                }),
            );
            set_json(&mut nif.blocks[manager], "Collider", json!(collider));
            manager
        }
        kind => add_block(nif, explicit_modifier_type(kind), explicit_modifier_fields(m, system_id, s)),
    }
}

fn is_node(nif: &NifFile, id: usize) -> bool {
    nif.get_block(id).is_some_and(|b| SCHEMA.is_subtype_of(&b.type_name, "NiNode"))
}

fn add_controller_chain(nif: &mut NifFile, s: &ParticleSystemDraft, system_id: usize, emitter_name: &str) -> usize {
    let stop_time = s.lifetime.max(0.01);
    let bool_data = add_block(
        nif,
        "NiBoolData",
        json!({"Data": {"Num Keys": 2, "Interpolation": 5, "Keys": [{"Time": 0.0, "Value": 1}, {"Time": stop_time, "Value": 1}]}}),
    );
    let visibility = add_block(nif, "NiBoolInterpolator", json!({"Value": 1, "Data": bool_data}));
    let birth_rate = add_block(nif, "NiFloatInterpolator", json!({"Value": s.emission_rate, "Data": -1}));
    let update = add_block(
        nif,
        "NiPSysUpdateCtlr",
        json!({"Next Controller": -1, "Flags": 76, "Frequency": 1.0, "Phase": 0.0, "Start Time": 0.0, "Stop Time": 0.0, "Target": system_id}),
    );
    add_block(
        nif,
        "NiPSysEmitterCtlr",
        json!({
            "Next Controller": update, "Flags": 72, "Frequency": 1.0, "Phase": 0.0, "Start Time": 0.0, "Stop Time": stop_time,
            "Target": system_id, "Interpolator": birth_rate, "Modifier Name": emitter_name, "Visibility Interpolator": visibility,
        }),
    )
}

fn subtexture_offset(s: &ParticleSystemDraft) -> [f64; 4] {
    let (rows, cols) = (s.atlas_rows.max(1), s.atlas_columns.max(1));
    let index = s.subtexture_index.min(rows * cols - 1);
    let (column, row) = (index % cols, index / cols);
    let (w, h) = (1.0 / cols as f64, 1.0 / rows as f64);
    [column as f64 * w, w, row as f64 * h, h]
}

fn write_system(nif: &mut NifFile, s: &ParticleSystemDraft, attach_to: Option<usize>) -> usize {
    let attach_to = attach_to.filter(|&p| is_node(nif, p));
    let emitter_object = attach_to.map_or(-1, |p| p as i64);
    let max_vertices = 64f64.max((s.emission_rate * s.lifetime).ceil()) as u64;
    let data = add_block(nif, "NiPSysData", json!({"BS Max Vertices": max_vertices, "Has Texture Indices": 1, "Num Subtexture Offsets": 1}));
    nif.blocks[data].set_field("Subtexture Offsets", NifValue::Array(vec![vec4_value(subtexture_offset(s))]));
    let shader = add_block(
        nif,
        "BSEffectShaderProperty",
        json!({"Source Texture": s.texture_path.clone().unwrap_or_default(), "Base Color": color_json(draft_color(s))}),
    );
    let alpha = add_block(nif, "NiAlphaProperty", json!({"Flags": 4845, "Threshold": 0}));
    let system = add_block(
        nif,
        "NiParticleSystem",
        json!({
            "Name": s.display_name, "Data": data, "Shader Property": shader, "Alpha Property": alpha,
            "World Space": 1, "Controller": -1, "Num Modifiers": 0, "Modifiers": [],
        }),
    );

    let spread = s.spread_degrees.to_radians();
    let mut ef = modifier_fields("Emitter", system);
    for (k, v) in [
        ("Speed", json!(s.speed)),
        ("Speed Variation", json!(float_override(s, "speed_variation"))),
        ("Declination", json!(0.0)),
        ("Declination Variation", json!(spread)),
        ("Planar Angle", json!(0.0)),
        ("Planar Angle Variation", json!(spread)),
        ("Life Span", json!(s.lifetime)),
        ("Life Span Variation", json!(float_override(s, "lifetime_variation"))),
        ("Initial Radius", json!(s.particle_size)),
        ("Radius Variation", json!(float_override(s, "radius_variation"))),
        ("Initial Color", color_json(draft_color(s))),
        ("Emitter Object", json!(emitter_object)),
    ] {
        ef.insert(k.into(), v);
    }
    let size = json!(s.particle_size);
    let sized: &[&str] = match s.emission_shape {
        EmissionShape::Box | EmissionShape::Point => &["Width", "Height", "Depth"],
        EmissionShape::Cylinder | EmissionShape::Disc | EmissionShape::Cone => &["Radius", "Height"],
        EmissionShape::Sphere => &["Radius"],
    };
    for k in sized {
        ef.insert((*k).into(), size.clone());
    }
    let emitter = add_block(nif, emitter_type_for(s.emission_shape), Value::Object(ef));
    let controller = add_controller_chain(nif, s, system, "Emitter");
    set_json(&mut nif.blocks[system], "Controller", json!(controller));

    let mut modifiers = vec![emitter];
    for name in [("NiPSysAgeDeathModifier", "Age Death"), ("NiPSysPositionModifier", "Position"), ("NiPSysBoundUpdateModifier", "Bounds")] {
        modifiers.push(add_block(nif, name.0, Value::Object(modifier_fields(name.1, system))));
    }
    for m in s.modifiers.iter().filter(|m| m.enabled) {
        modifiers.push(add_explicit_modifier(nif, m, system, emitter_object, s));
    }
    set_json(&mut nif.blocks[system], "Modifiers", json!(modifiers));
    set_json(&mut nif.blocks[system], "Num Modifiers", json!(modifiers.len()));

    for (key, id) in [("system", system), ("data", data), ("shader", shader), ("alpha", alpha), ("emitter", emitter)] {
        apply_overrides(&mut nif.blocks[id], s.raw_overrides.get(key));
    }
    if let Some(parent) = attach_to {
        let block = &mut nif.blocks[parent];
        let mut children = match block.get_field("Children") {
            Some(NifValue::Array(c)) => c.clone(),
            _ => Vec::new(),
        };
        children.push(NifValue::Ref(system as i32));
        let n = children.len();
        block.set_field("Children", NifValue::Array(children));
        if block.get_field("Num Children").is_some() {
            set_json(block, "Num Children", json!(n));
        }
    }
    system
}

pub fn apply_draft_to_nif(nif: &mut NifFile, draft: &ParticleEffectDraft, attach_to: Option<usize>) -> AuthoringResult {
    let issues = validate_draft(draft);
    if !issues.is_empty() {
        return AuthoringResult { system_block_ids: Vec::new(), issues };
    }
    AuthoringResult { system_block_ids: draft.systems.iter().map(|s| write_system(nif, s, attach_to)).collect(), issues: Vec::new() }
}

/// Runs `edit` between snapshot captures; on `Err` the file is restored and no action is returned.
pub fn undoable<T>(nif: &mut NifFile, description: String, edit: impl FnOnce(&mut NifFile) -> Result<T, String>) -> Result<(T, SnapshotAction), String> {
    let mut action = SnapshotAction::new(description);
    action.capture_before(nif);
    match edit(nif) {
        Ok(value) => {
            action.capture_after(nif);
            Ok((value, action))
        }
        Err(e) => {
            action.undo(nif);
            Err(e)
        }
    }
}

fn append_modifier(block: &mut NifBlock, id: usize) {
    let mut mods = ref_list(block.get_field("Modifiers"));
    if !mods.contains(&(id as i32)) {
        mods.push(id as i32);
        set_json(block, "Modifiers", json!(mods));
    }
    if block.get_field("Num Modifiers").is_some() {
        set_json(block, "Num Modifiers", json!(mods.len()));
    }
}

pub fn add_modifier_to_particle_system(nif: &mut NifFile, model: &ParticleSystemModel, kind: ModifierKind) -> Result<usize, String> {
    if nif.get_block(model.system_block_id).is_none() {
        return Err(format!("Particle system block {} was not found.", model.system_block_id));
    }
    let system = draft_from_particle_model(model).systems.remove(0);
    let modifier = modifier_draft(kind);
    if kind == ModifierKind::SpawnRate {
        let age_death = match model.modifier_block_ids.iter().copied().find(|&b| nif.blocks.get(b).is_some_and(|x| x.type_name == "NiPSysAgeDeathModifier")) {
            Some(b) => b,
            None => {
                let b = add_block(nif, "NiPSysAgeDeathModifier", Value::Object(modifier_fields("Age Death", model.system_block_id)));
                append_modifier(&mut nif.blocks[model.system_block_id], b);
                b
            }
        };
        let existing = nif.blocks[age_death].get_field("Spawn Modifier").map_or(-1, ref_id);
        if existing >= 0 {
            return Ok(existing as usize);
        }
        let spawn = add_block(nif, "NiPSysSpawnModifier", explicit_modifier_fields(&modifier, model.system_block_id, &system));
        set_json(&mut nif.blocks[age_death], "Spawn Modifier", json!(spawn));
        return Ok(spawn);
    }
    let emitter_object = model.emitter_object_block_id.map_or(-1, |e| e as i64);
    let id = add_explicit_modifier(nif, &modifier, model.system_block_id, emitter_object, &system);
    append_modifier(&mut nif.blocks[model.system_block_id], id);
    Ok(id)
}

pub fn remove_modifier_from_particle_system(nif: &mut NifFile, model: &ParticleSystemModel, modifier_id: usize) -> Result<usize, String> {
    if nif.get_block(model.system_block_id).is_none() {
        return Err(format!("Particle system block {} was not found.", model.system_block_id));
    }
    let Some(index) = model.modifier_block_ids.iter().position(|&b| b == modifier_id) else {
        return Err(format!("Particle modifier block {modifier_id} is not part of this system."));
    };
    match model.modifier_parent_block_ids.get(index).copied().flatten() {
        None => {
            let block = &mut nif.blocks[model.system_block_id];
            let mods: Vec<i32> = ref_list(block.get_field("Modifiers")).into_iter().filter(|&b| b != modifier_id as i32).collect();
            let n = mods.len();
            set_json(block, "Modifiers", json!(mods));
            if block.get_field("Num Modifiers").is_some() {
                set_json(block, "Num Modifiers", json!(n));
            }
        }
        Some(parent) => {
            let Some(block) = nif.blocks.get_mut(parent) else {
                return Err(format!("Parent modifier block {parent} was not found."));
            };
            let key = block.fields.iter().find(|(k, v)| k.as_str() != "Target" && matches!(v, NifValue::Ref(r) if *r == modifier_id as i32)).map(|(k, _)| k.clone());
            let Some(key) = key else {
                return Err(format!("Parent modifier block {parent} does not reference {modifier_id}."));
            };
            block.fields.insert(key, NifValue::Ref(-1));
        }
    }
    Ok(modifier_id)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::super::builder_model::ParticleModifierDraft as Mod;
    use super::super::catalog::build_preset;
    use super::super::model::{ParticleSupportLevel, build_particle_models};
    use super::*;

    fn new_nif() -> NifFile {
        let mut nif = NifFile::new("fo4");
        nif.blocks[0].set_field("Name", NifValue::String("Root".into()));
        nif
    }

    fn representative() -> ParticleSystemModel {
        ParticleSystemModel {
            nif_id: "main".into(),
            system_block_id: 10,
            name: "Imported Sparks".into(),
            data_block_id: Some(11),
            emitter_block_id: Some(15),
            emitter_type: Some("NiPSysSphereEmitter".into()),
            modifier_block_ids: vec![15, 16],
            modifier_types: vec!["NiPSysSphereEmitter".into(), "NiPSysAgeDeathModifier".into()],
            source_texture: Some(r"textures\effects\sparks.dds".into()),
            base_color: Some([0.25, 0.5, 0.75, 0.6]),
            emitter_initial_color: Some([0.9, 0.8, 0.7, 0.4]),
            emitter_speed: Some(4.5),
            emitter_declination_variation: Some(10f64.to_radians()),
            emitter_planar_angle_variation: Some(35f64.to_radians()),
            emitter_lifetime: Some(2.25),
            emitter_initial_radius: Some(0.35),
            emitter_radius: Some(0.75),
            emitter_object_block_id: Some(2),
            atlas_offsets: vec![[0.0, 0.5, 0.0, 0.5], [0.5, 1.0, 0.0, 0.5], [0.0, 0.5, 0.5, 1.0], [0.5, 1.0, 0.5, 1.0]],
            support_level: ParticleSupportLevel::Supported,
            ..Default::default()
        }
    }

    fn effect(systems: Vec<ParticleSystemDraft>) -> ParticleEffectDraft {
        ParticleEffectDraft::new("Particle Effect", systems, None).unwrap()
    }

    fn modifier_blocks(nif: &NifFile, system: usize) -> Vec<&NifBlock> {
        ref_list(nif.blocks[system].get_field("Modifiers")).into_iter().map(|b| &nif.blocks[b as usize]).collect()
    }

    #[test]
    fn draft_from_model_preserves_guided_fields() {
        let draft = draft_from_particle_model(&representative());
        let s = &draft.systems[0];
        assert_eq!((draft.effect_name.as_str(), draft.active_system_index), ("Imported Sparks", Some(0)));
        assert_eq!(s.color_rgba, [0.25, 0.5, 0.75, 0.6]);
        assert_eq!((s.alpha, s.speed, s.lifetime, s.particle_size), (0.6, 4.5, 2.25, 0.35));
        assert!((s.spread_degrees - 35.0).abs() < 1e-9);
        assert_eq!(s.emission_shape, EmissionShape::Sphere);
        assert_eq!((s.atlas_rows, s.atlas_columns, s.subtexture_index), (2, 2, 0));
        assert_eq!(s.raw_overrides["source"], json!({"nif_id": "main", "system_block_id": 10, "emitter_block_id": 15, "emitter_object_block_id": 2}));
        let one = draft_from_particle_model(&ParticleSystemModel { atlas_offsets: vec![[0.5, 1.0, 0.0, 0.5]], ..representative() });
        let s = &one.systems[0];
        assert_eq!((s.atlas_rows, s.atlas_columns, s.subtexture_index), (2, 2, 1));
    }

    #[test]
    fn draft_from_model_emitter_variations_and_modifiers() {
        let model = ParticleSystemModel {
            emitter_speed_variation: Some(1.5),
            emitter_lifetime_variation: Some(0.25),
            emitter_radius_variation: Some(0.125),
            emitter_type: Some("NiPSysBombEmitter".into()),
            modifier_types: [
                "NiPSysBombEmitter", "NiPSysAgeDeathModifier", "NiPSysPositionModifier", "NiPSysBoundUpdateModifier", "NiPSysGravityModifier",
                "NiPSysDragModifier", "BSWindModifier", "NiPSysRotationModifier", "BSPSysScaleModifier", "NiPSysGrowFadeModifier",
                "BSPSysSimpleColorModifier", "NiPSysColorModifier", "NiPSysColliderManager", "NiPSysSpawnModifier", "BSPSysLODModifier",
                "NiPSysBombModifier",
            ]
            .map(String::from)
            .into(),
            ..representative()
        };
        let s = draft_from_particle_model(&model).systems.remove(0);
        assert_eq!(s.raw_overrides["emitter"], json!({"speed_variation": 1.5, "lifetime_variation": 0.25, "radius_variation": 0.125}));
        assert_eq!(s.emission_shape, EmissionShape::Point);
        assert_eq!(s.raw_overrides["raw_emitter_type"], "NiPSysBombEmitter");
        use ModifierKind::*;
        assert_eq!(
            s.modifiers.iter().map(|m| m.kind).collect::<Vec<_>>(),
            [Gravity, Drag, Wind, Rotation, SizeOverLife, SizeOverLife, ColorOverLife, ColorOverLife, Collision, SpawnRate]
        );
        assert_eq!(s.raw_overrides["raw_modifier_types"], json!(["NiPSysBombModifier"]));
    }

    #[test]
    fn validation_messages() {
        let bad = ParticleSystemDraft {
            display_name: " ".into(),
            atlas_rows: 0,
            atlas_columns: 0,
            lifetime: -1.0,
            emission_rate: -2.0,
            speed: -3.0,
            particle_size: 0.0,
            ..Default::default()
        };
        let msgs: Vec<_> = validate_draft(&effect(vec![bad])).into_iter().map(|i| (i.system_index, i.message)).collect();
        assert_eq!(msgs.len(), 7);
        assert_eq!(msgs[0], (Some(0), "Particle system display name is required.".into()));
        assert_eq!(msgs[6].1, "Particle system particle_size must be greater than 0.");
        let blank_mod = ParticleSystemDraft { modifiers: vec![Mod::new(ModifierKind::Gravity, "")], ..Default::default() };
        let mut nif = new_nif();
        let r = apply_draft_to_nif(&mut nif, &ParticleEffectDraft { effect_name: " ".into(), ..effect(vec![blank_mod]) }, Some(0));
        assert_eq!(r.issues.iter().map(|i| i.message.as_str()).collect::<Vec<_>>(), ["Particle effect name is required.", "Particle modifier display name is required."]);
        assert_eq!(nif.blocks.len(), 1);
    }

    fn smoke_draft() -> ParticleEffectDraft {
        let system = ParticleSystemDraft { atlas_rows: 2, atlas_columns: 2, subtexture_index: 1, ..build_preset("smoke_puff").unwrap() };
        ParticleEffectDraft::new("Smoke", vec![system], None).unwrap()
    }

    #[test]
    fn smoke_puff_preset_writes_supported_system() {
        let mut nif = new_nif();
        let result = apply_draft_to_nif(&mut nif, &smoke_draft(), Some(0));
        assert!(result.issues.is_empty());
        assert_eq!(ref_list(nif.blocks[0].get_field("Children")), [result.system_block_ids[0] as i32]);
        assert_eq!(nif.blocks[0].get_field("Num Children"), Some(&NifValue::UInt(1)));
        let [m] = build_particle_models(&nif, "main").try_into().unwrap();
        assert_eq!(m.support_level, ParticleSupportLevel::Supported);
        assert_eq!(m.name, "Smoke Puff");
        assert_eq!(m.base_color, Some([0.55, 0.55, 0.55, 0.75]));
        assert_eq!(m.atlas_offsets, [[0.5, 1.0, 0.0, 0.5]]);
        assert_eq!(m.emitter_type.as_deref(), Some("NiPSysSphereEmitter"));
        assert_eq!((m.emitter_speed, m.emitter_lifetime, m.emitter_radius), (Some(0.35), Some(2.5), Some(1.4)));
        assert_eq!((m.emitter_object_block_id, m.max_particles), (Some(0), Some(64)));
        let ctl = &nif.blocks[m.controller_block_id.unwrap()];
        assert_eq!(ctl.type_name, "NiPSysEmitterCtlr");
        assert_eq!(ctl.get_field("Target"), Some(&NifValue::Ref(m.system_block_id as i32)));
        let update = &nif.blocks[ref_id(ctl.get_field("Next Controller").unwrap()) as usize];
        assert_eq!(update.type_name, "NiPSysUpdateCtlr");
        let birth = &nif.blocks[ref_id(ctl.get_field("Interpolator").unwrap()) as usize];
        assert_eq!(birth.get_field("Value"), Some(&NifValue::Float(18.0)));
        let vis = &nif.blocks[ref_id(ctl.get_field("Visibility Interpolator").unwrap()) as usize];
        assert_eq!(nif.blocks[ref_id(vis.get_field("Data").unwrap()) as usize].type_name, "NiBoolData");
    }

    #[test]
    fn authored_system_survives_save_reload() {
        let mut nif = new_nif();
        apply_draft_to_nif(&mut nif, &smoke_draft(), Some(0));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("authored_particles.nif");
        nif.save(Some(path.clone())).unwrap();
        let reloaded = NifFile::load(&path).unwrap();
        let [m] = build_particle_models(&reloaded, "reloaded").try_into().unwrap();
        assert_eq!(m.name, "Smoke Puff");
        assert_eq!(m.source_texture.as_deref(), Some(r"textures\effects\smoke.dds"));
        assert_eq!(m.atlas_offsets, [[0.5, 1.0, 0.0, 0.5]]);
        assert!((m.emitter_speed.unwrap() - 0.35).abs() < 1e-6);
        assert!((m.emitter_radius.unwrap() - 1.4).abs() < 1e-6);
        assert_eq!(m.modifier_types[..4], ["NiPSysSphereEmitter", "NiPSysAgeDeathModifier", "NiPSysPositionModifier", "NiPSysBoundUpdateModifier"]);
    }

    #[test]
    fn emission_shapes_and_explicit_modifiers() {
        for (shape, expected) in [(EmissionShape::Box, "NiPSysBoxEmitter"), (EmissionShape::Cylinder, "NiPSysCylinderEmitter"), (EmissionShape::Sphere, "NiPSysSphereEmitter")] {
            let mut nif = new_nif();
            let r = apply_draft_to_nif(&mut nif, &effect(vec![ParticleSystemDraft { emission_shape: shape, ..ParticleSystemDraft::named(shape.value()) }]), Some(0));
            let m = &build_particle_models(&nif, "main")[0];
            assert_eq!(r.system_block_ids, [m.system_block_id]);
            assert_eq!(m.emitter_type.as_deref(), Some(expected));
        }
        let set = |v: Value| v.as_object().unwrap().clone();
        let mods = vec![
            Mod::new(ModifierKind::Gravity, "Gravity").with_settings(set(json!({"strength": 2.0}))),
            Mod::new(ModifierKind::Drag, "Drag").with_settings(set(json!({"amount": 0.25}))),
            Mod::new(ModifierKind::Wind, "Wind").with_settings(set(json!({"strength": 0.75}))),
            Mod::new(ModifierKind::Rotation, "Spin").with_settings(set(json!({"degrees_per_second": 180.0}))),
        ];
        let mut nif = new_nif();
        let r = apply_draft_to_nif(&mut nif, &effect(vec![ParticleSystemDraft { modifiers: mods, ..ParticleSystemDraft::named("With Modifiers") }]), Some(0));
        let sys = r.system_block_ids[0];
        let blocks = modifier_blocks(&nif, sys);
        let types: Vec<&str> = blocks.iter().map(|b| b.type_name.as_str()).collect();
        assert_eq!(types[..4], ["NiPSysBoxEmitter", "NiPSysAgeDeathModifier", "NiPSysPositionModifier", "NiPSysBoundUpdateModifier"]);
        assert!(blocks.iter().all(|b| b.get_field("Target") == Some(&NifValue::Ref(sys as i32))));
        let by = |t: &str| blocks.iter().find(|b| b.type_name == t).unwrap();
        assert_eq!(by("NiPSysGravityModifier").get_field("Strength"), Some(&NifValue::Float(2.0)));
        assert_eq!(by("NiPSysDragModifier").get_field("Percentage"), Some(&NifValue::Float(0.25)));
        assert_eq!(by("BSWindModifier").get_field("Strength"), Some(&NifValue::Float(0.75)));
        assert_eq!(by("NiPSysRotationModifier").get_field("Rotation Speed"), Some(&NifValue::Float(PI)));
    }

    #[test]
    fn advanced_modifiers_use_schema_fields_and_companions() {
        let set = |v: Value| v.as_object().unwrap().clone();
        let mods = vec![
            Mod::new(ModifierKind::SizeOverLife, "Size").with_settings(set(json!({"curve": [1.0, 0.5, 0.0]}))),
            Mod::new(ModifierKind::ColorOverLife, "Color").with_settings(set(json!({"start_color": [1.0, 0.0, 0.0, 1.0], "end_color": [0.0, 0.0, 1.0, 0.25]}))),
            Mod::new(ModifierKind::AlphaOverLife, "Fade").with_settings(set(json!({"curve": [0.0, 1.0, 0.0]}))),
            Mod::new(ModifierKind::SpawnRate, "Spawn").with_settings(set(json!({"percentage_spawned": 0.75}))),
            Mod::new(ModifierKind::Collision, "Bounce").with_settings(set(json!({"bounce": 0.5, "radius": 2.0}))),
        ];
        let mut nif = new_nif();
        let sys = apply_draft_to_nif(&mut nif, &effect(vec![ParticleSystemDraft { modifiers: mods, ..ParticleSystemDraft::named("Advanced") }]), Some(0)).system_block_ids[0];
        let blocks = modifier_blocks(&nif, sys);
        let types: Vec<&str> = blocks.iter().map(|b| b.type_name.as_str()).collect();
        assert!(types.contains(&"BSPSysScaleModifier") && types.contains(&"NiPSysSpawnModifier"));
        assert_eq!(types.iter().filter(|t| **t == "BSPSysSimpleColorModifier").count(), 2);
        for b in &blocks {
            let mut fresh = NifFile::new("fo4");
            let id = fresh.add_block(&b.type_name, None);
            assert!(b.fields.keys().all(|k| fresh.blocks[id].fields.contains_key(k)), "{} has non-schema fields", b.type_name);
        }
        let manager = blocks.iter().find(|b| b.type_name == "NiPSysColliderManager").unwrap();
        let collider = &nif.blocks[ref_id(manager.get_field("Collider").unwrap()) as usize];
        assert_eq!(collider.type_name, "NiPSysSphericalCollider");
        assert_eq!(collider.get_field("Parent"), Some(&NifValue::Ref(manager.block_id as i32)));
        assert_eq!(collider.get_field("Collider Object"), Some(&NifValue::Ref(0)));
        assert_eq!((collider.get_field("Bounce"), collider.get_field("Radius")), (Some(&NifValue::Float(0.5)), Some(&NifValue::Float(2.0))));
    }

    #[test]
    fn raw_overrides_apply_after_defaults() {
        let mut raw = Map::new();
        raw.insert("emitter".into(), json!({"Radius": 3.0, "not_a_field": 1}));
        let s = ParticleSystemDraft { emission_shape: EmissionShape::Sphere, raw_overrides: raw, ..ParticleSystemDraft::named("Override") };
        let mut nif = new_nif();
        apply_draft_to_nif(&mut nif, &effect(vec![s]), Some(0));
        let m = &build_particle_models(&nif, "main")[0];
        assert_eq!(m.emitter_radius, Some(3.0));
        assert!(nif.blocks[m.emitter_block_id.unwrap()].get_field("not_a_field").is_none());
    }

    #[test]
    fn add_and_remove_modifiers() {
        let mut nif = new_nif();
        let sys = apply_draft_to_nif(&mut nif, &effect(vec![ParticleSystemDraft::named("S")]), Some(0)).system_block_ids[0];
        let model = build_particle_models(&nif, "main").remove(0);
        let direct_before = ref_list(nif.blocks[sys].get_field("Modifiers"));
        let spawn = add_modifier_to_particle_system(&mut nif, &model, ModifierKind::SpawnRate).unwrap();
        let age_death = model.modifier_block_ids[1];
        assert_eq!(nif.blocks[age_death].get_field("Spawn Modifier"), Some(&NifValue::Ref(spawn as i32)));
        assert_eq!(ref_list(nif.blocks[sys].get_field("Modifiers")), direct_before);
        let updated = build_particle_models(&nif, "main").remove(0);
        let i = updated.modifier_block_ids.iter().position(|&b| b == spawn).unwrap();
        assert_eq!(updated.modifier_parent_block_ids[i], Some(age_death));

        let ((gravity, _), _action) = undoable(&mut nif, "add".into(), |n| add_modifier_to_particle_system(n, &updated, ModifierKind::Gravity).map(|g| (g, ()))).unwrap();
        let with_gravity = build_particle_models(&nif, "main").remove(0);
        remove_modifier_from_particle_system(&mut nif, &with_gravity, gravity).unwrap();
        let mods = ref_list(nif.blocks[sys].get_field("Modifiers"));
        assert!(!mods.contains(&(gravity as i32)));
        assert_eq!(nif.blocks[sys].get_field("Num Modifiers"), Some(&NifValue::UInt(mods.len() as u64)));
        remove_modifier_from_particle_system(&mut nif, &with_gravity, spawn).unwrap();
        assert_eq!(nif.blocks[age_death].get_field("Spawn Modifier"), Some(&NifValue::Ref(-1)));
        assert!(remove_modifier_from_particle_system(&mut nif, &with_gravity, 9999).is_err());
        let before = nif.blocks.len();
        assert!(undoable(&mut nif, "x".into(), |n| -> Result<(), String> {
            n.add_block("NiNode", None);
            Err("boom".into())
        })
        .is_err());
        assert_eq!(nif.blocks.len(), before);
    }
}
