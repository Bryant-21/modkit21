//! Controller-chain authoring: a schema-derived registry of concrete controllers, and add/remove of
//! controller → interpolator → data chains, standalone (target's controller list) or inside a NiControllerSequence.

use std::collections::{BTreeMap, HashSet};

use indexmap::IndexMap;
use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{array, ref_id};
use nif_core::schema::{SCHEMA, generated::NIOBJECT_TYPES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Float,
    Bool,
    Point3,
    Transform,
    Particle,
    Morph,
    ExtraData,
    Manager,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkContext {
    Standalone,
    Sequence,
    Manager,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportTier {
    Friendly,
    Advanced,
    ReadOnly,
    Blocked,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuthoringTarget {
    pub block_id: i32,
    pub display_name: String,
    pub target_kind: String,
    pub property_type: String,
}

impl AuthoringTarget {
    pub fn new(block_id: i32, display_name: &str, target_kind: &str, property_type: &str) -> Self {
        Self { block_id, display_name: display_name.into(), target_kind: target_kind.into(), property_type: property_type.into() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeyValue {
    Float(f64),
    Bool(bool),
    Point3([f64; 3]),
    Transform { translation: [f64; 3], rotation: [f64; 3], scale: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControllerChainSpec {
    pub controller_type: String,
    pub target: AuthoringTarget,
    pub value_kind: ValueKind,
    pub interpolator_type: String,
    pub data_type: String,
    pub link_context: LinkContext,
    pub keys: Vec<(f64, KeyValue)>,
    pub controlled_fields: IndexMap<String, NifValue>,
    pub start_time: f64,
    pub stop_time: f64,
    pub frequency: f64,
    pub phase: f64,
    pub flags: u64,
    pub sequence_block_id: i32,
    pub node_name: String,
}

impl ControllerChainSpec {
    pub fn new(controller_type: &str, target: AuthoringTarget, value_kind: ValueKind, interpolator_type: &str, data_type: &str, link_context: LinkContext, keys: Vec<(f64, KeyValue)>) -> Self {
        Self {
            controller_type: controller_type.into(),
            target,
            value_kind,
            interpolator_type: interpolator_type.into(),
            data_type: data_type.into(),
            link_context,
            keys,
            controlled_fields: IndexMap::new(),
            start_time: 0.0,
            stop_time: 1.0,
            frequency: 1.0,
            phase: 0.0,
            flags: 72,
            sequence_block_id: -1,
            node_name: String::new(),
        }
    }

    pub fn with_controlled(mut self, field: &str, value: &str) -> Self {
        self.controlled_fields.insert(field.into(), NifValue::String(value.into()));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControllerChainResult {
    pub controller_id: usize,
    pub interpolator_id: usize,
    pub data_id: usize,
    pub sequence_block_id: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveResult {
    /// Ids before removal (the NIF renumbers afterwards).
    pub removed_block_ids: Vec<usize>,
    pub detached_controller_id: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControllerRegistryEntry {
    pub controller_type: String,
    pub target_kind: &'static str,
    pub value_kind: ValueKind,
    pub interpolator_type: &'static str,
    pub data_type: &'static str,
    pub controlled_field: &'static str,
    pub link_contexts: Vec<LinkContext>,
    pub support_tier: SupportTier,
    pub friendly_name: &'static str,
    pub default_flags: u64,
    pub default_frequency: f64,
    pub default_phase: f64,
    pub unsupported_reason: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControllerTemplate {
    pub template_id: String,
    pub display_name: String,
    pub chain_specs: Vec<ControllerChainSpec>,
    pub friendly: bool,
    pub authorable: bool,
    pub unsupported_reason: String,
}

const CONTROLLED_FIELDS: [&str; 4] = ["Controlled Variable", "Controlled Color", "Controlled Float", "Controlled U Short"];
const NUMERIC_FLOAT_TOKENS: [&str; 7] = ["Float", "Dimmer", "Radius", "Strength", "FOV", "Period", "Intensity"];

fn default_types(kind: ValueKind) -> (&'static str, &'static str) {
    match kind {
        ValueKind::Float | ValueKind::Particle => ("NiFloatInterpolator", "NiFloatData"),
        ValueKind::Bool => ("NiBoolInterpolator", "NiBoolData"),
        ValueKind::Point3 => ("NiPoint3Interpolator", "NiPosData"),
        ValueKind::Transform => ("NiTransformInterpolator", "NiTransformData"),
        _ => ("", ""),
    }
}

fn is_schema_controller_type(type_name: &str) -> bool {
    type_name.ends_with("Controller")
        || type_name.ends_with("Ctlr")
        || matches!(type_name, "NiControllerManager" | "NiControllerSequence")
        || SCHEMA.is_subtype_of(type_name, "NiTimeController")
}

pub fn iter_schema_controller_types() -> Vec<&'static str> {
    let mut out: Vec<&str> = NIOBJECT_TYPES.iter().filter(|o| !o.abstract_ && is_schema_controller_type(o.name)).map(|o| o.name).collect();
    out.sort_unstable();
    out
}

pub fn build_controller_registry() -> BTreeMap<String, ControllerRegistryEntry> {
    let mut registry: BTreeMap<String, ControllerRegistryEntry> = iter_schema_controller_types().into_iter().map(|t| (t.to_owned(), inferred_entry(t))).collect();
    for entry in friendly_overrides() {
        if registry.contains_key(&entry.controller_type) {
            registry.insert(entry.controller_type.clone(), entry);
        }
    }
    registry
}

pub fn build_controller_templates(registry: &BTreeMap<String, ControllerRegistryEntry>) -> Vec<ControllerTemplate> {
    let dummy = AuthoringTarget::new(-1, "", "", "");
    let effect = &registry["BSEffectShaderPropertyFloatController"];
    let friendly = |id: &str, name: &str, vars: &[&str]| ControllerTemplate {
        template_id: id.into(),
        display_name: name.into(),
        chain_specs: vars.iter().map(|v| template_chain(effect, &dummy).with_controlled("Controlled Variable", v)).collect(),
        friendly: true,
        authorable: true,
        unsupported_reason: String::new(),
    };
    let mut templates = vec![
        friendly("texture_scroll", "Texture Scroll", &["U Offset", "V Offset"]),
        friendly("glow_pulse", "Glow Pulse", &["EmissiveMultiple"]),
        friendly("alpha_flicker", "Alpha Flicker", &["Alpha Transparency"]),
    ];
    let covered: HashSet<String> = templates.iter().flat_map(|t| t.chain_specs.iter().map(|c| c.controller_type.clone())).collect();
    for (controller_type, entry) in registry {
        if covered.contains(controller_type) || entry.value_kind == ValueKind::Manager {
            continue;
        }
        let (authorable, reason) = template_authorability(entry);
        templates.push(ControllerTemplate {
            template_id: format!("advanced:{controller_type}"),
            display_name: if entry.friendly_name.is_empty() { controller_type.clone() } else { entry.friendly_name.into() },
            chain_specs: vec![template_chain(entry, &dummy)],
            friendly: false,
            authorable,
            unsupported_reason: reason.into(),
        });
    }
    templates
}

fn template_chain(entry: &ControllerRegistryEntry, target: &AuthoringTarget) -> ControllerChainSpec {
    let value = match entry.value_kind {
        ValueKind::Point3 => KeyValue::Point3([1.0; 3]),
        ValueKind::Transform => KeyValue::Transform { translation: [0.0; 3], rotation: [0.0; 3], scale: 1.0 },
        ValueKind::Bool => KeyValue::Bool(true),
        _ => KeyValue::Float(0.0),
    };
    let mut spec = ControllerChainSpec::new(
        &entry.controller_type,
        target.clone(),
        entry.value_kind,
        entry.interpolator_type,
        entry.data_type,
        entry.link_contexts[0],
        vec![(0.0, value.clone()), (1.0, value)],
    );
    spec.flags = entry.default_flags;
    spec.frequency = entry.default_frequency;
    spec.phase = entry.default_phase;
    spec
}

fn template_authorability(entry: &ControllerRegistryEntry) -> (bool, &'static str) {
    let or = |reason: &'static str, fallback| if reason.is_empty() { fallback } else { reason };
    if entry.interpolator_type.is_empty() || entry.data_type.is_empty() {
        (false, "Controller does not expose key data")
    } else if entry.support_tier == SupportTier::ReadOnly {
        (false, or(entry.unsupported_reason, "Controller is read-only"))
    } else if entry.support_tier == SupportTier::Blocked {
        (false, or(entry.unsupported_reason, "Controller authoring is blocked"))
    } else {
        (true, "")
    }
}

pub fn add_controller_chain(nif: &mut NifFile, spec: &ControllerChainSpec) -> Result<ControllerChainResult, String> {
    if spec.controller_type.is_empty() {
        return Err("Controller chain spec is missing a controller type".into());
    }
    if spec.interpolator_type.is_empty() || spec.data_type.is_empty() {
        return Err(format!("{} does not expose key data", spec.controller_type));
    }
    if spec.link_context == LinkContext::Sequence && spec.sequence_block_id < 0 {
        return Err("Sequence controller chains require a sequence block".into());
    }
    match spec.link_context {
        LinkContext::Standalone => {
            let target = block(nif, spec.target.block_id).ok_or_else(|| format!("Target block not found: {}", spec.target.block_id))?;
            let data_fields = make_data_fields(spec.value_kind, &spec.keys)?;
            ensure_chain_appendable(nif, target)?;
            let (controller, interp, data) = add_chain_blocks(nif, spec, data_fields);
            append_controller_to_chain(nif, spec.target.block_id as usize, controller)?;
            Ok(ControllerChainResult { controller_id: controller, interpolator_id: interp, data_id: data, sequence_block_id: -1 })
        }
        LinkContext::Sequence => {
            block(nif, spec.sequence_block_id).ok_or_else(|| format!("Sequence block not found: {}", spec.sequence_block_id))?;
            block(nif, spec.target.block_id).ok_or_else(|| format!("Target block not found: {}", spec.target.block_id))?;
            let data_fields = make_data_fields(spec.value_kind, &spec.keys)?;
            let (controller, interp, data) = add_chain_blocks(nif, spec, data_fields);
            let seq = &mut nif.blocks[spec.sequence_block_id as usize];
            let mut controlled = array(seq.get_field("Controlled Blocks")).to_vec();
            controlled.push(controlled_block_entry(spec, controller, interp));
            let start = seq.get_field("Start Time").and_then(nif_core::operations::access::num).map_or(spec.start_time, |v| v.min(spec.start_time));
            let stop = seq.get_field("Stop Time").and_then(nif_core::operations::access::num).map_or(spec.stop_time, |v| v.max(spec.stop_time));
            seq.set_field("Num Controlled Blocks", NifValue::UInt(controlled.len() as u64));
            seq.set_field("Controlled Blocks", NifValue::Array(controlled));
            seq.set_field("Start Time", NifValue::Float(start));
            seq.set_field("Stop Time", NifValue::Float(stop));
            Ok(ControllerChainResult { controller_id: controller, interpolator_id: interp, data_id: data, sequence_block_id: spec.sequence_block_id })
        }
        LinkContext::Manager => Err("Unsupported link context: manager".into()),
    }
}

fn block(nif: &NifFile, id: i32) -> Option<&NifBlock> {
    usize::try_from(id).ok().and_then(|id| nif.get_block(id))
}

fn add_chain_blocks(nif: &mut NifFile, spec: &ControllerChainSpec, data_fields: IndexMap<String, NifValue>) -> (usize, usize, usize) {
    let data = nif.add_block(&spec.data_type, Some(data_fields));
    let interp = nif.add_block(&spec.interpolator_type, Some(IndexMap::from([("Data".to_owned(), NifValue::Ref(data as i32))])));
    let controller = nif.add_block(&spec.controller_type, None);
    let c = &mut nif.blocks[controller];
    c.set_field("Next Controller", NifValue::Ref(-1));
    c.set_field("Flags", NifValue::UInt(spec.flags));
    c.set_field("Frequency", NifValue::Float(spec.frequency));
    c.set_field("Phase", NifValue::Float(spec.phase));
    c.set_field("Start Time", NifValue::Float(spec.start_time));
    c.set_field("Stop Time", NifValue::Float(spec.stop_time));
    c.set_field("Target", NifValue::Ref(spec.target.block_id));
    c.set_field("Interpolator", NifValue::Ref(interp as i32));
    for (name, value) in &spec.controlled_fields {
        c.set_field(name, value.clone());
    }
    (controller, interp, data)
}

fn controlled_block_entry(spec: &ControllerChainSpec, controller: usize, interp: usize) -> NifValue {
    let controller_id = match spec.controlled_fields.values().next() {
        Some(NifValue::String(s)) => s.clone(),
        Some(v) => nif_core::operations::access::num(v).map(|n| n.to_string()).unwrap_or_default(),
        None => String::new(),
    };
    let node_name = if spec.node_name.is_empty() { &spec.target.display_name } else { &spec.node_name };
    NifValue::Struct(IndexMap::from([
        ("Interpolator".to_owned(), NifValue::Ref(interp as i32)),
        ("Controller".to_owned(), NifValue::Ref(controller as i32)),
        ("Priority".to_owned(), NifValue::UInt(0)),
        ("Node Name".to_owned(), NifValue::String(node_name.clone())),
        ("Property Type".to_owned(), NifValue::String(spec.target.property_type.clone())),
        ("Controller Type".to_owned(), NifValue::String(spec.controller_type.clone())),
        ("Controller ID".to_owned(), NifValue::String(controller_id)),
        ("Interpolator ID".to_owned(), NifValue::String(String::new())),
    ]))
}

fn ensure_chain_appendable(nif: &NifFile, target: &NifBlock) -> Result<(), String> {
    let mut current = target.get_field("Controller").map_or(-1, ref_id);
    let mut visited = HashSet::new();
    while current >= 0 {
        if !visited.insert(current) {
            return Err("Controller chain contains a cycle".into());
        }
        let block = block(nif, current).ok_or_else(|| format!("Controller chain references missing block: {current}"))?;
        current = block.get_field("Next Controller").map_or(-1, ref_id);
    }
    Ok(())
}

fn append_controller_to_chain(nif: &mut NifFile, target: usize, controller: usize) -> Result<(), String> {
    let first = nif.blocks[target].get_field("Controller").map_or(-1, ref_id);
    if first < 0 {
        nif.blocks[target].set_field("Controller", NifValue::Ref(controller as i32));
        return Ok(());
    }
    let mut current = first;
    let mut visited = HashSet::new();
    while current >= 0 && visited.insert(current) {
        let Some(block) = block(nif, current) else { break };
        let next = block.get_field("Next Controller").map_or(-1, ref_id);
        if next < 0 {
            nif.blocks[current as usize].set_field("Next Controller", NifValue::Ref(controller as i32));
            return Ok(());
        }
        current = next;
    }
    Err("Controller chain contains a cycle".into())
}

pub fn remove_standalone_controller(nif: &mut NifFile, target_block_id: usize, controller_id: usize) -> Result<RemoveResult, String> {
    nif.get_block(target_block_id).ok_or_else(|| format!("Target block not found: {target_block_id}"))?;
    unlink_from_target_chain(nif, target_block_id, controller_id)?;
    let Some(controller) = nif.get_block(controller_id) else { return Ok(RemoveResult { removed_block_ids: Vec::new(), detached_controller_id: controller_id }) };
    let interp = controller.get_field("Interpolator").map_or(-1, ref_id);
    Ok(remove_owned(nif, controller_id, interp))
}

pub fn remove_sequence_controller(nif: &mut NifFile, sequence_block_id: usize, controller_id: usize) -> Result<RemoveResult, String> {
    let seq = nif.get_block(sequence_block_id).ok_or_else(|| format!("Sequence block not found: {sequence_block_id}"))?;
    let controlled = array(seq.get_field("Controlled Blocks")).to_vec();
    let is_target = |e: &NifValue| nif_core::operations::access::field(e, "Controller").map_or(-1, ref_id) == controller_id as i32;
    let removed_entry = controlled.iter().find(|e| is_target(e)).cloned().ok_or_else(|| format!("Controller {controller_id} is not linked from sequence {sequence_block_id}"))?;
    let kept: Vec<NifValue> = controlled.into_iter().filter(|e| !is_target(e)).collect();
    let seq = &mut nif.blocks[sequence_block_id];
    seq.set_field("Num Controlled Blocks", NifValue::UInt(kept.len() as u64));
    seq.set_field("Controlled Blocks", NifValue::Array(kept));

    let mut interp = nif_core::operations::access::field(&removed_entry, "Interpolator").map_or(-1, ref_id);
    if interp < 0 {
        interp = nif.get_block(controller_id).and_then(|c| c.get_field("Interpolator")).map_or(-1, ref_id);
    }
    Ok(remove_owned(nif, controller_id, interp))
}

fn remove_owned(nif: &mut NifFile, controller_id: usize, interp: i32) -> RemoveResult {
    let mut candidates = vec![controller_id];
    if let Some(interp_block) = block(nif, interp) {
        candidates.push(interp as usize);
        if let Ok(data) = usize::try_from(interp_block.get_field("Data").map_or(-1, ref_id)) {
            candidates.push(data);
        }
    }
    let removable = removable_owned_blocks(nif, &candidates);
    nif.remove_blocks(&removable);
    RemoveResult { removed_block_ids: removable, detached_controller_id: controller_id }
}

fn unlink_from_target_chain(nif: &mut NifFile, target: usize, controller_id: usize) -> Result<(), String> {
    let next_of = |nif: &NifFile, id: i32| block(nif, id).and_then(|b| b.get_field("Next Controller")).map_or(-1, ref_id);
    let first = nif.blocks[target].get_field("Controller").map_or(-1, ref_id);
    if first == controller_id as i32 {
        let next = next_of(nif, first);
        nif.blocks[target].set_field("Controller", NifValue::Ref(next));
        return Ok(());
    }
    let mut current = first;
    let mut visited = HashSet::new();
    while current >= 0 && visited.insert(current) {
        if block(nif, current).is_none() {
            break;
        }
        let next = next_of(nif, current);
        if next == controller_id as i32 {
            let removed_next = next_of(nif, next);
            nif.blocks[current as usize].set_field("Next Controller", NifValue::Ref(removed_next));
            return Ok(());
        }
        current = next;
    }
    Err(format!("Controller {controller_id} is not linked from target {target}"))
}

/// Candidates nobody outside the candidate set still references.
fn removable_owned_blocks(nif: &NifFile, candidates: &[usize]) -> Vec<usize> {
    let mut removable: HashSet<usize> = candidates.iter().copied().collect();
    let mut changed = true;
    while changed {
        changed = false;
        for &id in candidates {
            if removable.contains(&id) && ref_count(nif, id, &removable) > 0 {
                removable.remove(&id);
                changed = true;
            }
        }
    }
    candidates.iter().copied().filter(|id| removable.contains(id)).collect()
}

fn ref_count(nif: &NifFile, id: usize, ignore: &HashSet<usize>) -> usize {
    nif.blocks.iter().filter(|b| !ignore.contains(&b.block_id)).map(|b| b.get_refs(&SCHEMA).into_iter().filter(|&r| r == id as i32).count()).sum()
}

fn st(entries: Vec<(&str, NifValue)>) -> NifValue {
    NifValue::Struct(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn point3(v: [f64; 3]) -> NifValue {
    st(vec![("x", NifValue::Float(v[0])), ("y", NifValue::Float(v[1])), ("z", NifValue::Float(v[2]))])
}

fn make_key(kind: ValueKind, time: f64, value: &KeyValue) -> Result<NifValue, String> {
    let encoded = match (kind, value) {
        (ValueKind::Point3, KeyValue::Point3(v)) => point3(*v),
        (ValueKind::Point3, _) => return Err("Point3 keys must be three numbers".into()),
        (ValueKind::Bool, KeyValue::Bool(b)) => NifValue::Bool(*b),
        (ValueKind::Bool, KeyValue::Float(f)) => NifValue::Bool(*f != 0.0),
        (_, KeyValue::Float(f)) => NifValue::Float(*f),
        (_, KeyValue::Bool(b)) => NifValue::Float(if *b { 1.0 } else { 0.0 }),
        _ => return Err("Float keys must be numbers".into()),
    };
    Ok(st(vec![("Time", NifValue::Float(time)), ("Value", encoded), ("Interpolation", NifValue::UInt(1))]))
}

fn key_group(kind: ValueKind, keys: &[(f64, KeyValue)]) -> Result<NifValue, String> {
    Ok(st(vec![
        ("Interpolation", NifValue::UInt(1)),
        ("Num Keys", NifValue::UInt(keys.len() as u64)),
        ("Keys", NifValue::Array(keys.iter().map(|(t, v)| make_key(kind, *t, v)).collect::<Result<_, _>>()?)),
    ]))
}

fn make_data_fields(kind: ValueKind, keys: &[(f64, KeyValue)]) -> Result<IndexMap<String, NifValue>, String> {
    if kind != ValueKind::Transform {
        return Ok(IndexMap::from([("Data".to_owned(), key_group(kind, keys)?)]));
    }
    let (mut translations, mut scales, mut rotations) = (Vec::new(), Vec::new(), [Vec::new(), Vec::new(), Vec::new()]);
    for (time, value) in keys {
        let KeyValue::Transform { translation, rotation, scale } = value else { return Err("Transform keys must be dictionaries".into()) };
        translations.push((*time, KeyValue::Point3(*translation)));
        scales.push((*time, KeyValue::Float(*scale)));
        for (axis, angle) in rotations.iter_mut().zip(rotation) {
            axis.push(st(vec![("Time", NifValue::Float(*time)), ("Value", NifValue::Float(*angle))]));
        }
    }
    let axis_group = |keys: Vec<NifValue>| st(vec![("Interpolation", NifValue::UInt(1)), ("Num Keys", NifValue::UInt(keys.len() as u64)), ("Keys", NifValue::Array(keys))]);
    Ok(IndexMap::from([
        ("Num Rotation Keys".to_owned(), NifValue::UInt(u64::from(!keys.is_empty()))),
        ("Rotation Type".to_owned(), NifValue::UInt(if keys.is_empty() { 1 } else { 4 })),
        ("Quaternion Keys".to_owned(), NifValue::Array(Vec::new())),
        ("XYZ Rotations".to_owned(), NifValue::Array(rotations.into_iter().map(axis_group).collect())),
        ("Translations".to_owned(), key_group(ValueKind::Point3, &translations)?),
        ("Scales".to_owned(), key_group(ValueKind::Float, &scales)?),
    ]))
}

fn is_particle_controller(t: &str) -> bool {
    ["PSys", "NiPS", "BSPSys"].iter().any(|tok| t.contains(tok))
}

fn field_names(t: &str) -> HashSet<&'static str> {
    SCHEMA.get_all_fields(t).iter().map(|f| f.name).collect()
}

fn infer_value_kind(t: &str) -> ValueKind {
    if matches!(t, "NiControllerManager" | "NiControllerSequence") {
        ValueKind::Manager
    } else if is_particle_controller(t) {
        ValueKind::Particle
    } else if t.contains("Morph") {
        ValueKind::Morph
    } else if t.contains("ExtraData") {
        ValueKind::ExtraData
    } else if SCHEMA.is_subtype_of(t, "NiBoolInterpController") || t.contains("VisController") {
        ValueKind::Bool
    } else if SCHEMA.is_subtype_of(t, "NiPoint3InterpController") || t.contains("ColorController") {
        ValueKind::Point3
    } else if ["Transform", "Keyframe", "Path"].iter().any(|tok| t.contains(tok)) {
        ValueKind::Transform
    } else if SCHEMA.is_subtype_of(t, "NiFloatInterpController") || NUMERIC_FLOAT_TOKENS.iter().any(|tok| t.contains(tok)) {
        ValueKind::Float
    } else {
        ValueKind::Custom
    }
}

fn infer_target_kind(t: &str, kind: ValueKind) -> &'static str {
    if t.contains("EffectShaderProperty") {
        "effect_shader_property"
    } else if t.contains("LightingShaderProperty") {
        "lighting_shader_property"
    } else if t.contains("ShaderProperty") {
        "shader_property"
    } else if t.contains("Light") {
        "light"
    } else if is_particle_controller(t) {
        "particle_system"
    } else if t.contains("ExtraData") {
        "extra_data"
    } else if t.contains("Morph") {
        "geometry"
    } else if kind == ValueKind::Manager {
        "manager"
    } else {
        "node"
    }
}

fn inferred_entry(t: &str) -> ControllerRegistryEntry {
    let kind = infer_value_kind(t);
    let fields = field_names(t);
    let (interpolator_type, data_type) = if kind == ValueKind::Particle && !fields.contains("Interpolator") { ("", "") } else { default_types(kind) };
    let link_contexts = if kind == ValueKind::Manager {
        vec![LinkContext::Manager]
    } else if fields.contains("Next Controller") && fields.contains("Target") {
        vec![LinkContext::Standalone, LinkContext::Sequence]
    } else {
        vec![LinkContext::Sequence]
    };
    ControllerRegistryEntry {
        controller_type: t.into(),
        target_kind: infer_target_kind(t, kind),
        value_kind: kind,
        interpolator_type,
        data_type,
        controlled_field: CONTROLLED_FIELDS.into_iter().find(|f| fields.contains(f)).unwrap_or(""),
        link_contexts,
        support_tier: if kind == ValueKind::Manager { SupportTier::ReadOnly } else { SupportTier::Advanced },
        friendly_name: "",
        default_flags: 72,
        default_frequency: 1.0,
        default_phase: 0.0,
        unsupported_reason: "",
    }
}

fn friendly_overrides() -> Vec<ControllerRegistryEntry> {
    use LinkContext::{Sequence as Seq, Standalone as Sa};
    use ValueKind::*;
    let entry = |t: &str, target_kind, kind, interp, data, controlled, links: &[LinkContext], tier, name| ControllerRegistryEntry {
        controller_type: t.into(),
        target_kind,
        value_kind: kind,
        interpolator_type: interp,
        data_type: data,
        controlled_field: controlled,
        link_contexts: links.to_vec(),
        support_tier: tier,
        friendly_name: name,
        default_flags: 72,
        default_frequency: 1.0,
        default_phase: 0.0,
        unsupported_reason: "",
    };
    let (f, a) = (SupportTier::Friendly, SupportTier::Advanced);
    let (fi, fd, pi, pd, ti, td) = ("NiFloatInterpolator", "NiFloatData", "NiPoint3Interpolator", "NiPosData", "NiTransformInterpolator", "NiTransformData");
    vec![
        entry("BSEffectShaderPropertyFloatController", "effect_shader_property", Float, fi, fd, "Controlled Variable", &[Sa, Seq], f, "Effect Shader Float"),
        entry("BSEffectShaderPropertyColorController", "effect_shader_property", Point3, pi, pd, "Controlled Color", &[Seq], f, "Effect Shader Color"),
        entry("BSLightingShaderPropertyFloatController", "lighting_shader_property", Float, fi, fd, "Controlled Variable", &[Sa, Seq], f, "Lighting Shader Float"),
        entry("BSLightingShaderPropertyColorController", "lighting_shader_property", Point3, pi, pd, "Controlled Color", &[Seq], f, "Lighting Shader Color"),
        entry("BSLightingShaderPropertyUShortController", "lighting_shader_property", Float, fi, fd, "Controlled U Short", &[Seq], a, "Lighting Shader UShort"),
        entry("NiAlphaController", "node", Float, fi, fd, "", &[Sa, Seq], f, "Alpha"),
        entry("NiVisController", "node", Bool, "NiBoolInterpolator", "NiBoolData", "", &[Sa, Seq], f, "Visibility"),
        entry("NiTransformController", "node", Transform, ti, td, "", &[Sa, Seq], f, "Transform"),
        entry("NiLightDimmerController", "light", Float, fi, fd, "", &[Seq], f, "Light Dimmer"),
        entry("NiLightRadiusController", "light", Float, fi, fd, "", &[Seq], f, "Light Radius"),
        entry("NiLightColorController", "light", Point3, pi, pd, "", &[Seq], f, "Light Color"),
        entry("NiTextureTransformController", "shader_property", Transform, ti, td, "", &[Seq], f, "Texture Transform"),
        entry("NiFlipController", "shader_property", Custom, "", "", "", &[Seq], f, "Texture Flip"),
        entry("NiPSysEmitterCtlr", "particle_system", Particle, fi, "NiPSysEmitterCtlrData", "", &[Seq], f, "Particle Emitter"),
    ]
}

#[cfg(test)]
mod tests {
    use nif_core::operations::access::{field, num};

    use super::*;
    use crate::anim::manager::{AnimationManager, LEGACY_TRANSFORM_SEQUENCE};

    fn fx_target(prop: usize) -> AuthoringTarget {
        AuthoringTarget::new(prop as i32, "fx1:0", "effect_shader_property", "BSEffectShaderProperty")
    }

    fn float_spec(prop: usize, variable: &str) -> ControllerChainSpec {
        ControllerChainSpec::new("BSEffectShaderPropertyFloatController", fx_target(prop), ValueKind::Float, "NiFloatInterpolator", "NiFloatData", LinkContext::Standalone, vec![(0.0, KeyValue::Float(0.0)), (1.0, KeyValue::Float(1.0))])
            .with_controlled("Controlled Variable", variable)
    }

    fn seq_spec(prop: usize, seq: usize, variable: &str) -> ControllerChainSpec {
        let mut spec = float_spec(prop, variable);
        spec.link_context = LinkContext::Sequence;
        spec.sequence_block_id = seq as i32;
        spec.node_name = "fx1:0".into();
        spec
    }

    fn new_sequence(nif: &mut NifFile) -> usize {
        let seq = nif.add_block("NiControllerSequence", None);
        nif.blocks[seq].set_field("Name", NifValue::String("x_test".into()));
        nif.blocks[seq].set_field("Stop Time", NifValue::Float(0.0));
        nif.blocks[seq].set_field("Controlled Blocks", NifValue::Array(Vec::new()));
        seq
    }

    fn keys_of(block: &NifBlock, name: &str) -> Vec<NifValue> {
        array(block.get_field(name).and_then(|g| field(g, "Keys"))).to_vec()
    }

    fn r(block: &NifBlock, name: &str) -> i32 {
        block.get_field(name).map_or(-1, ref_id)
    }

    #[test]
    fn templates_cover_registry() {
        let registry = build_controller_registry();
        let templates = build_controller_templates(&registry);
        let covered: HashSet<&str> = templates.iter().flat_map(|t| t.chain_specs.iter().map(|c| c.controller_type.as_str())).collect();
        assert!(registry.keys().filter(|k| !matches!(k.as_str(), "NiControllerManager" | "NiControllerSequence")).all(|k| covered.contains(k.as_str())));
        let by_id = |id: &str| templates.iter().find(|t| t.template_id == id).unwrap();
        let update = by_id("advanced:NiPSysUpdateCtlr");
        assert_eq!((update.authorable, update.unsupported_reason.as_str()), (false, "Controller does not expose key data"));
        let scroll = by_id("texture_scroll");
        let vars: Vec<_> = scroll.chain_specs.iter().map(|c| c.controlled_fields["Controlled Variable"].clone()).collect();
        assert_eq!(vars, [NifValue::String("U Offset".into()), NifValue::String("V Offset".into())]);
    }

    #[test]
    fn standalone_float_point3_and_transform_chains() {
        let mut nif = NifFile::new("fo4");
        let prop = nif.add_block("BSEffectShaderProperty", None);
        let res = add_controller_chain(&mut nif, &float_spec(prop, "V Offset")).unwrap();
        let c = &nif.blocks[res.controller_id];
        assert_eq!(r(&nif.blocks[prop], "Controller"), res.controller_id as i32);
        assert_eq!((r(c, "Target"), r(c, "Interpolator")), (prop as i32, res.interpolator_id as i32));
        assert_eq!(c.get_field("Controlled Variable"), Some(&NifValue::String("V Offset".into())));
        assert_eq!(r(&nif.blocks[res.interpolator_id], "Data"), res.data_id as i32);
        let keys = keys_of(&nif.blocks[res.data_id], "Data");
        assert_eq!(keys.iter().map(|k| field(k, "Value").and_then(num).unwrap()).collect::<Vec<_>>(), [0.0, 1.0]);

        let mut color = ControllerChainSpec::new("BSEffectShaderPropertyColorController", fx_target(prop), ValueKind::Point3, "NiPoint3Interpolator", "NiPosData", LinkContext::Standalone, vec![(0.0, KeyValue::Point3([1.0; 3])), (1.0, KeyValue::Point3([0.2, 0.3, 0.4]))]);
        color = color.with_controlled("Controlled Color", "Emissive Color");
        let res = add_controller_chain(&mut nif, &color).unwrap();
        assert_eq!(nif.blocks[res.data_id].type_name, "NiPosData");
        assert_eq!(field(&keys_of(&nif.blocks[res.data_id], "Data")[1], "Value"), Some(&point3([0.2, 0.3, 0.4])));

        let tf = |t: [f64; 3], rot: [f64; 3], s| KeyValue::Transform { translation: t, rotation: rot, scale: s };
        let spec = ControllerChainSpec::new("NiTransformController", AuthoringTarget::new(0, "Root", "node", ""), ValueKind::Transform, "NiTransformInterpolator", "NiTransformData", LinkContext::Standalone, vec![(0.0, tf([0.0, 1.0, 2.0], [0.1, 0.2, 0.3], 1.0)), (1.0, tf([3.0, 4.0, 5.0], [0.4, 0.5, 0.6], 2.0))]);
        let res = add_controller_chain(&mut nif, &spec).unwrap();
        let data = &nif.blocks[res.data_id];
        assert_eq!(field(&keys_of(data, "Translations")[1], "Value"), Some(&point3([3.0, 4.0, 5.0])));
        assert_eq!(keys_of(data, "Scales").iter().map(|k| field(k, "Value").and_then(num).unwrap()).collect::<Vec<_>>(), [1.0, 2.0]);
        assert_eq!(data.get_field("Rotation Type"), Some(&NifValue::UInt(4)));
        let x_axis = array(field(&array(data.get_field("XYZ Rotations"))[0], "Keys")).to_vec();
        assert_eq!(x_axis.iter().map(|k| field(k, "Value").and_then(num).unwrap()).collect::<Vec<_>>(), [0.1, 0.4]);

        let mut mgr = AnimationManager::new();
        nif.blocks[0].set_field("Name", NifValue::String("Root".into()));
        mgr.scan(Some(&nif));
        assert!(mgr.has_sequence(LEGACY_TRANSFORM_SEQUENCE), "authored transform chain plays as the legacy sequence");
    }

    #[test]
    fn sequence_chain_and_removal() {
        let mut nif = NifFile::new("fo4");
        let prop = nif.add_block("BSEffectShaderProperty", None);
        let seq = new_sequence(&mut nif);
        let mut spec = seq_spec(prop, seq, "Alpha Transparency");
        spec.keys = vec![(0.0, KeyValue::Float(0.0)), (2.0, KeyValue::Float(1.0))];
        spec.stop_time = 2.0;
        let res = add_controller_chain(&mut nif, &spec).unwrap();
        let s = &nif.blocks[seq];
        assert_eq!((s.get_field("Num Controlled Blocks"), s.get_field("Stop Time")), (Some(&NifValue::UInt(1)), Some(&NifValue::Float(2.0))));
        let entry = &array(s.get_field("Controlled Blocks"))[0];
        assert_eq!(field(entry, "Controller ID"), Some(&NifValue::String("Alpha Transparency".into())));
        assert_eq!(field(entry, "Node Name"), Some(&NifValue::String("fx1:0".into())));
        assert_eq!(field(entry, "Controller").map(ref_id), Some(res.controller_id as i32));

        let removed = remove_sequence_controller(&mut nif, seq, res.controller_id).unwrap();
        assert_eq!(removed.removed_block_ids, [res.controller_id, res.interpolator_id, res.data_id]);
        assert!(array(nif.blocks[seq].get_field("Controlled Blocks")).is_empty());
        assert_eq!(nif.blocks.len(), seq + 1);
    }

    #[test]
    fn removal_keeps_shared_interpolator_and_relinks_chain() {
        let mut nif = NifFile::new("fo4");
        let prop = nif.add_block("BSEffectShaderProperty", None);
        let first = add_controller_chain(&mut nif, &float_spec(prop, "U Offset")).unwrap();
        let middle = add_controller_chain(&mut nif, &float_spec(prop, "V Offset")).unwrap();
        let last = add_controller_chain(&mut nif, &float_spec(prop, "EmissiveMultiple")).unwrap();
        nif.blocks[last.controller_id].set_field("Interpolator", NifValue::Ref(middle.interpolator_id as i32));

        let removed = remove_standalone_controller(&mut nif, prop, middle.controller_id).unwrap();
        assert_eq!(removed.removed_block_ids, [middle.controller_id], "interp/data still used by the last controller");
        let next = r(&nif.blocks[first.controller_id], "Next Controller");
        assert_eq!(nif.blocks[next as usize].get_field("Controlled Variable"), Some(&NifValue::String("EmissiveMultiple".into())));

        let removed = remove_standalone_controller(&mut nif, prop, first.controller_id).unwrap();
        assert_eq!(removed.removed_block_ids, [first.controller_id, first.interpolator_id, first.data_id]);
        let head = r(&nif.blocks[prop], "Controller");
        assert_eq!(nif.blocks[head as usize].get_field("Controlled Variable"), Some(&NifValue::String("EmissiveMultiple".into())));
    }

    #[test]
    fn failures_leave_the_nif_untouched() {
        let mut nif = NifFile::new("fo4");
        let prop = nif.add_block("BSEffectShaderProperty", None);
        let other = nif.add_block("BSEffectShaderProperty", None);
        let chain = add_controller_chain(&mut nif, &float_spec(other, "U Offset")).unwrap();
        let before = nif.blocks.len();
        let err = remove_standalone_controller(&mut nif, prop, chain.controller_id).unwrap_err();
        assert_eq!(err, format!("Controller {} is not linked from target {prop}", chain.controller_id));

        let missing = ControllerChainSpec::new("NiTransformController", AuthoringTarget::new(99, "Missing", "node", ""), ValueKind::Transform, "NiTransformInterpolator", "NiTransformData", LinkContext::Standalone, vec![]);
        assert!(add_controller_chain(&mut nif, &missing).unwrap_err().starts_with("Target block not found"));
        let mut bad = missing.clone();
        bad.target.block_id = 0;
        bad.keys = vec![(0.0, KeyValue::Float(0.0))];
        assert_eq!(add_controller_chain(&mut nif, &bad).unwrap_err(), "Transform keys must be dictionaries");

        let c = nif.blocks[chain.controller_id].block_id as i32;
        nif.blocks[chain.controller_id].set_field("Next Controller", NifValue::Ref(c));
        assert_eq!(add_controller_chain(&mut nif, &float_spec(other, "V Offset")).unwrap_err(), "Controller chain contains a cycle");
        assert_eq!(nif.blocks.len(), before);
    }
}
