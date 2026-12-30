//! Controllers other than the sequences' transform tracks (shader float/colour, visibility, light, alpha test, lone
//! transform, ...) with their interpolators and data, plus particle-system blocks: kept as the NIF blocks themselves,
//! JSON in node props, so they survive Max unchanged and export writes them back field for field.
//!
//! A prop holds `{"chain":n,"blocks":[...]}`: each block is `{"$type":T, field: value, ...}` in NIF field order, and
//! the first `n` blocks are the owner's controller chain in order. References are `{"$b":k}` (block k of the same
//! prop), `{"$owner":0}` (the block the prop belongs to), `{"$node":name[,"nth":k]}` (a scene node by name),
//! `{"$shader":{"$node":name}}` (that shape's shader), `{"$ctrl":{...}}` (a controller of another prop) or
//! `{"$ref":-1}`. Values JSON can't tell apart are tagged (`{"$vec3":[..]}`, `{"$char":s}`, ...).

use std::collections::HashMap;

use nif_core_native::model::{NifFile, NifValue};
use serde_json::Value;

use crate::nif_import::{Scene, array, link, member, text};

pub(crate) const OWNERS: [(&str, Option<&str>); 3] = [("controllers", None), ("shader_controllers", Some("Shader Property")), ("alpha_controllers", Some("Alpha Property"))];
/// Root prop per sequence (`sequence_controllers:<name>`): its controlled blocks that are not
/// transform tracks (those are `nif_anim`'s).
pub(crate) const SEQUENCE_PREFIX: &str = "sequence_controllers:";
const ANIM_TYPES: [&str; 3] = ["NiControllerManager", "NiControllerSequence", "NiDefaultAVObjectPalette"];
const MULTI_TARGET: &str = "NiMultiTargetTransformController";

pub(crate) fn is_block_prop(key: &str) -> bool {
    OWNERS.iter().any(|(k, _)| *k == key) || key == crate::nif_particles::FIELDS || key == crate::nif_visibility::VISIBILITY || key.starts_with(SEQUENCE_PREFIX)
}

/// Whether the scene has any controller export keeps (BSX Animated then stays set).
pub(crate) fn any(scene: &Scene) -> bool {
    scene.nodes.iter().any(|n| n.props.iter().any(|(k, _)| is_block_prop(k))) || !weapon_parts(scene).is_empty()
}

/// The actor skeleton's bones a weapon's moving parts follow (`weapon_fit::parts::WEAPON_BONES`).
const WEAPON_BONES: [&str; 14] = [
    "Weapon", "WeaponBolt", "WeaponExtra1", "WeaponExtra2", "WeaponExtra3", "WeaponMagazine", "WeaponMagazineChild1", "WeaponMagazineChild2",
    "WeaponMagazineChild3", "WeaponMagazineChild4", "WeaponMagazineChild5", "WeaponOptics1", "WeaponOptics2", "WeaponTrigger",
];

/// A weapon NIF made in Max whose BSX asks for Animated (vanilla's 203) and that has no part controller yet: the root
/// and every node named after a weapon bone get vanilla's lone transform controller, which Animated stands for.
/// Vanilla 203 receivers (combat rifle, 10mm, hunting rifle, ...) carry one on each part; 202 ones (the .44, lasers)
/// none. An imported vanilla weapon keeps its own controllers (only on the parts that move) untouched.
fn weapon_parts(scene: &Scene) -> Vec<usize> {
    let weapon = |root: &&crate::nif_import::SceneNode| root.name.eq_ignore_ascii_case("WEAPON") || root.props.iter().any(|(k, v)| k == "extra:NiStringExtraData:Prn" && v.eq_ignore_ascii_case("WEAPON"));
    let Some(root) = scene.nodes.first().filter(weapon) else { return Vec::new() };
    let animated = root.props.iter().any(|(k, v)| k.starts_with("extra:BSXFlags") && v.parse::<u64>().is_ok_and(|bsx| bsx & 1 != 0));
    if !animated {
        return Vec::new();
    }
    let parts: Vec<usize> = std::iter::once(0).chain((1..scene.nodes.len()).filter(|&i| WEAPON_BONES.iter().any(|b| b.eq_ignore_ascii_case(&scene.nodes[i].name)))).collect();
    if parts.iter().any(|&i| scene.nodes[i].props.iter().any(|(k, _)| k == "controllers")) {
        return Vec::new();
    }
    parts
}

/// Vanilla's part controller: flags 76, no time range, an interpolator with no pose and no keys.
fn write_weapon_part_controller(nif: &mut NifFile, node: usize) {
    let unset = f64::from(-f32::MAX);
    let fields = |entries: &[(&str, NifValue)]| NifValue::Struct(entries.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
    let interpolator = nif.add_block("NiTransformInterpolator", None);
    let transform = fields(&[
        ("Translation", fields(&[("x", NifValue::Float(unset)), ("y", NifValue::Float(unset)), ("z", NifValue::Float(unset))])),
        ("Rotation", fields(&[("w", NifValue::Float(unset)), ("x", NifValue::Float(unset)), ("y", NifValue::Float(unset)), ("z", NifValue::Float(unset))])),
        ("Scale", NifValue::Float(1.0)),
    ]);
    nif.blocks[interpolator].set_field("Transform", transform);
    nif.blocks[interpolator].set_field("Data", NifValue::Ref(-1));
    let controller = nif.add_block("NiTransformController", None);
    let b = &mut nif.blocks[controller];
    for (field, value) in [("Flags", NifValue::UInt(76)), ("Frequency", NifValue::Float(1.0)), ("Phase", NifValue::Float(0.0)), ("Start Time", NifValue::Float(0.0)), ("Stop Time", NifValue::Float(0.0))] {
        b.set_field(field, value);
    }
    b.set_field("Target", NifValue::Ref(node as i32));
    b.set_field("Interpolator", NifValue::Ref(interpolator as i32));
    attach_chain(nif, node, &[controller]);
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).expect("strings serialize")
}

fn floats(tag: &str, values: impl IntoIterator<Item = f32>) -> String {
    let list: Vec<String> = values.into_iter().map(|v| float_json(f64::from(v))).collect();
    format!("{{\"${tag}\":[{}]}}", list.join(","))
}

fn float_json(v: f64) -> String {
    if v.is_finite() { serde_json::to_string(&v).expect("finite floats serialize") } else { format!("{{\"$f\":\"{v}\"}}") }
}

struct Encoder<'a> {
    nif: &'a NifFile,
    nodes: &'a HashMap<usize, String>,
    controllers: &'a HashMap<usize, String>,
    /// Shapes' shader properties as `$shader` references (a lightning controller names one).
    shaders: &'a HashMap<usize, String>,
    owner: Option<usize>,
    blocks: Vec<usize>,
    local: HashMap<usize, usize>,
    lost: Vec<String>,
}

impl Encoder<'_> {
    fn reference(&mut self, id: i32) -> String {
        let Ok(id) = usize::try_from(id) else { return "{\"$ref\":-1}".into() };
        if let Some(k) = self.local.get(&id) {
            return format!("{{\"$b\":{k}}}");
        }
        if Some(id) == self.owner {
            return "{\"$owner\":0}".into();
        }
        if let Some(r) = self.nodes.get(&id).or_else(|| self.controllers.get(&id)).or_else(|| self.shaders.get(&id)) {
            return r.clone();
        }
        if self.nif.get_block(id).is_some_and(|b| b.type_name == MULTI_TARGET) {
            return "{\"$multi\":0}".into();
        }
        match self.nif.get_block(id) {
            Some(b) if !ANIM_TYPES.contains(&b.type_name.as_str()) && b.type_name != MULTI_TARGET => {
                self.local.insert(id, self.blocks.len());
                self.blocks.push(id);
                format!("{{\"$b\":{}}}", self.blocks.len() - 1)
            }
            other => {
                self.lost.push(other.map_or("a missing block".into(), |b| b.type_name.clone()));
                "{\"$ref\":-1}".into()
            }
        }
    }

    fn value(&mut self, value: &NifValue) -> String {
        match value {
            NifValue::Null => "null".into(),
            NifValue::Bool(b) => b.to_string(),
            NifValue::Int(i) => i.to_string(),
            NifValue::UInt(u) => u.to_string(),
            NifValue::Float(f) => float_json(*f),
            NifValue::FloatNan(bits) => format!("{{\"$nan\":{bits}}}"),
            NifValue::String(s) => json_str(s),
            NifValue::Char(s) => format!("{{\"$char\":{}}}", json_str(s)),
            NifValue::Ref(r) => self.reference(*r),
            NifValue::Vec3(v) => floats("vec3", *v),
            NifValue::Vec4(v) => floats("vec4", *v),
            NifValue::Color3(v) => floats("color3", *v),
            NifValue::Color4(v) => floats("color4", *v),
            NifValue::Quaternion(v) => floats("quat", *v),
            NifValue::Matrix33(m) => floats("m33", m.iter().flatten().copied()),
            NifValue::Matrix44(m) => floats("m44", m.iter().flatten().copied()),
            NifValue::Bytes(b) => format!("{{\"$bytes\":{}}}", serde_json::to_string(b).expect("bytes serialize")),
            NifValue::Array(items) => format!("[{}]", items.iter().map(|v| self.value(v)).collect::<Vec<_>>().join(",")),
            NifValue::Struct(fields) => self.fields(fields.iter().map(|(k, v)| (k.as_str(), v))),
        }
    }

    fn fields<'v>(&mut self, fields: impl Iterator<Item = (&'v str, &'v NifValue)>) -> String {
        let fields: Vec<String> = fields.map(|(k, v)| format!("{}:{}", json_str(k), self.value(v))).collect();
        format!("{{{}}}", fields.join(","))
    }

    fn blocks(&mut self, skip: &dyn Fn(usize, &str) -> bool) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.blocks.len() {
            let nif = self.nif;
            let block = nif.get_block(self.blocks[i]).expect("queued blocks exist");
            let fields = self.fields(std::iter::once(("$type", &NifValue::String(block.type_name.clone()))).chain(block.fields.iter().filter(|(k, _)| !skip(i, k)).map(|(k, v)| (k.as_str(), v))).collect::<Vec<_>>().into_iter());
            out.push(fields);
            i += 1;
        }
        out
    }
}

/// The owner's controllers in chain order, minus the sequence manager and its multi-target
/// transform controller (`nif_anim`'s).
pub(crate) fn chain(nif: &NifFile, owner: usize) -> Vec<usize> {
    let mut ids = Vec::new();
    let mut next = nif.get_block(owner).and_then(|b| link(b.get_field("Controller")));
    while let Some(id) = next.filter(|id| !ids.contains(id)) {
        ids.push(id);
        next = nif.get_block(id).and_then(|b| link(b.get_field("Next Controller")));
    }
    let managed = ids.iter().any(|&id| nif.get_block(id).is_some_and(|b| b.type_name == "NiControllerManager"));
    ids.retain(|&id| nif.get_block(id).is_some_and(|b| !(ANIM_TYPES.contains(&b.type_name.as_str()) || managed && b.type_name == MULTI_TARGET)));
    ids
}

fn node_refs(scene: &Scene, node_of_block: &HashMap<usize, usize>) -> HashMap<usize, String> {
    node_of_block
        .iter()
        .map(|(&block, &node)| {
            let name = &scene.nodes[node].name;
            let nth = scene.nodes[..node].iter().filter(|n| &n.name == name).count();
            let r = if nth == 0 { format!("{{\"$node\":{}}}", json_str(name)) } else { format!("{{\"$node\":{},\"nth\":{nth}}}", json_str(name)) };
            (block, r)
        })
        .collect()
}

fn warn_lost(scene: &mut Scene, at: &str, lost: Vec<String>) {
    for kind in lost {
        scene.warnings.push(format!("{at}: a reference to {kind} is not kept"));
    }
}

/// Every controller chain (on nodes, shader and alpha properties), each sequence's non-transform
/// controlled blocks and each particle system's own blocks into props.
pub(crate) fn read(nif: &NifFile, node_of_block: &HashMap<usize, usize>, scene: &mut Scene) {
    let nodes = node_refs(scene, node_of_block);
    let mut owners: Vec<(usize, usize, usize, &str)> = Vec::new();
    for (&block, &node) in node_of_block {
        for (key, field) in OWNERS {
            let owner = match field {
                None => Some(block),
                Some(f) => nif.get_block(block).and_then(|b| link(b.get_field(f))),
            };
            if let Some(owner) = owner {
                owners.push((node, block, owner, key));
            }
        }
    }
    owners.sort();
    let mut controllers = HashMap::new();
    let chains: Vec<Vec<usize>> = owners.iter().map(|&(_, _, owner, _)| chain(nif, owner)).collect();
    for ((_, block, _, key), ids) in owners.iter().zip(&chains) {
        let at = nodes[block].clone();
        for (i, &id) in ids.iter().enumerate() {
            controllers.insert(id, format!("{{\"$ctrl\":{{\"at\":{at},\"prop\":\"{key}\",\"i\":{i}}}}}"));
        }
    }
    let mut shaders = HashMap::new();
    for (node, _, owner, key) in &owners {
        if *key == "shader_controllers" {
            shaders.insert(*owner, format!("{{\"$shader\":{{\"$node\":{}}}}}", json_str(&scene.nodes[*node].name)));
        }
    }
    let empty = HashMap::new();
    for ((node, _, owner, key), ids) in owners.iter().zip(chains) {
        if ids.is_empty() {
            continue;
        }
        let n = ids.len();
        let mut encoder = Encoder { nif, nodes: &nodes, controllers: &empty, shaders: &shaders, owner: Some(*owner), local: ids.iter().enumerate().map(|(i, &b)| (b, i)).collect(), blocks: ids, lost: Vec::new() };
        let blocks = encoder.blocks(&|i, field| i < n && field == "Next Controller");
        let lost = std::mem::take(&mut encoder.lost);
        let name = scene.nodes[*node].name.clone();
        warn_lost(scene, &name, lost);
        scene.nodes[*node].props.push((key.to_string(), format!("{{\"chain\":{n},\"blocks\":[{}]}}", blocks.join(","))));
    }
    for (&block, &node) in node_of_block {
        let Some(own) = nif.get_block(block) else { continue };
        let Some(kept) = crate::nif_particles::kept_fields(own) else { continue };
        let mut encoder = Encoder { nif, nodes: &nodes, controllers: &controllers, shaders: &shaders, owner: Some(block), local: HashMap::new(), blocks: Vec::new(), lost: Vec::new() };
        let fields = encoder.fields(own.fields.iter().filter(|(k, _)| kept(k)).map(|(k, v)| (k.as_str(), v)));
        let blocks = encoder.blocks(&|_, _| false);
        let name = scene.nodes[node].name.clone();
        warn_lost(scene, &name, std::mem::take(&mut encoder.lost));
        scene.nodes[node].props.push((crate::nif_particles::FIELDS.into(), format!("{{\"fields\":{fields},\"blocks\":[{}]}}", blocks.join(","))));
    }
    read_sequences(nif, &nodes, &controllers, &shaders, scene);
    crate::nif_visibility::read(nif, node_of_block, scene);
    crate::nif_tracks::read(nif, node_of_block, scene);
}

fn read_sequences(nif: &NifFile, nodes: &HashMap<usize, String>, controllers: &HashMap<usize, String>, shaders: &HashMap<usize, String>, scene: &mut Scene) {
    let Some(manager) = nif.blocks.iter().find(|b| b.type_name == "NiControllerManager") else { return };
    let sequences: Vec<usize> = array(manager.get_field("Controller Sequences")).iter().filter_map(|v| link(Some(v))).collect();
    for (position, &id) in sequences.iter().enumerate() {
        let Some(sequence) = nif.get_block(id) else { continue };
        let mut encoder = Encoder { nif, nodes, controllers, shaders, owner: None, local: HashMap::new(), blocks: Vec::new(), lost: Vec::new() };
        let mut entries: Vec<&NifValue> = array(sequence.get_field("Controlled Blocks"))
            .iter()
            .filter(|e| {
                let controller = link(member(e, "Controller")).and_then(|c| nif.get_block(c));
                let interpolator = link(member(e, "Interpolator")).and_then(|i| nif.get_block(i));
                let sampled = controller.is_some_and(|c| c.type_name == MULTI_TARGET)
                    && interpolator.is_some_and(|i| i.type_name == "NiTransformInterpolator" || crate::nif_anim::BSPLINE_TYPES.contains(&i.type_name.as_str()))
                    && matches!(member(e, "Node Name"), Some(NifValue::String(n)) if scene.nodes.iter().any(|node| node.name == *n));
                !sampled
            })
            .collect();
        // Export re-sorts controlled blocks by target block, so keep them in an order that survives that.
        let key = |e: &NifValue| ["Node Name", "Property Type", "Controller Type", "Controller ID", "Interpolator ID"].map(|f| match member(e, f) {
            Some(NifValue::String(s)) => s.clone(),
            _ => String::new(),
        });
        entries.sort_by_key(|e| key(e));
        // Controllers no block owns (Target -1, reached only from here) come along as this prop's blocks.
        let controlled: Vec<String> = entries.into_iter().map(|e| encoder.value(e)).collect();
        if controlled.is_empty() {
            continue;
        }
        let blocks = encoder.blocks(&|_, _| false);
        let mut name = text(sequence, "Name").to_string();
        warn_lost(scene, &name, std::mem::take(&mut encoder.lost));
        // Some vanilla managers repeat a sequence name: the later ones are `<name>#k` (k-th among all
        // of that name, also those without such blocks, which is how export finds the sequence).
        let nth = sequences[..position].iter().filter(|&&s| nif.get_block(s).is_some_and(|b| text(b, "Name") == name)).count();
        if nth > 0 {
            name = format!("{name}#{nth}");
        }
        scene.nodes[0].props.push((format!("{SEQUENCE_PREFIX}{name}"), format!("{{\"controlled\":[{}],\"blocks\":[{}]}}", controlled.join(","), blocks.join(","))));
    }
}

struct Decoder<'a> {
    scene: &'a Scene,
    blocks: &'a [Option<usize>],
    chains: HashMap<(usize, String), Vec<usize>>,
    shaders: HashMap<usize, usize>,
    /// The manager's NiMultiTargetTransformController (non-sampled tracks point at it).
    multi: Option<usize>,
}

impl Decoder<'_> {
    fn node(&self, name: &str, nth: usize) -> Option<usize> {
        let index = self.scene.nodes.iter().enumerate().filter(|(_, n)| n.name == name).nth(nth)?.0;
        self.blocks[index]
    }

    fn reference(&self, tag: &str, value: &Value, ids: &[usize], owner: Option<usize>) -> Result<i32, String> {
        let found = match tag {
            "$b" => value["$b"].as_u64().and_then(|k| ids.get(k as usize).copied()),
            "$owner" => owner,
            "$multi" => self.multi,
            "$node" => self.node(value["$node"].as_str().unwrap_or_default(), value["nth"].as_u64().unwrap_or(0) as usize),
            "$shader" => self.node(value["$shader"]["$node"].as_str().unwrap_or_default(), value["$shader"]["nth"].as_u64().unwrap_or(0) as usize).and_then(|b| self.shaders.get(&b).copied()),
            "$ctrl" => {
                let c = &value["$ctrl"];
                let at = &c["at"];
                let node = self.node(at["$node"].as_str().unwrap_or_default(), at["nth"].as_u64().unwrap_or(0) as usize);
                let index = node.and_then(|b| self.blocks.iter().position(|x| *x == Some(b)));
                index.and_then(|n| self.chains.get(&(n, c["prop"].as_str().unwrap_or_default().to_string()))).and_then(|chain| chain.get(c["i"].as_u64()? as usize).copied())
            }
            _ => return Ok(-1),
        };
        found.map(|b| b as i32).ok_or_else(|| format!("unresolved reference {value}"))
    }

    fn value(&self, value: &Value, ids: &[usize], owner: Option<usize>) -> Result<NifValue, String> {
        let f32s = |v: &Value| -> Vec<f32> { v.as_array().map_or(Vec::new(), |a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()) };
        Ok(match value {
            Value::Null => NifValue::Null,
            Value::Bool(b) => NifValue::Bool(*b),
            Value::Number(n) => match (n.as_u64(), n.as_i64()) {
                (Some(u), _) if !n.is_f64() => NifValue::UInt(u),
                (_, Some(i)) if !n.is_f64() => NifValue::Int(i),
                _ => NifValue::Float(n.as_f64().unwrap_or(0.0)),
            },
            Value::String(s) => NifValue::String(s.clone()),
            Value::Array(items) => NifValue::Array(items.iter().map(|v| self.value(v, ids, owner)).collect::<Result<_, _>>()?),
            Value::Object(map) => match map.keys().find(|k| k.starts_with('$')).map(String::as_str) {
                None => NifValue::Struct(map.iter().map(|(k, v)| Ok((k.clone(), self.value(v, ids, owner)?))).collect::<Result<_, String>>()?),
                Some(tag @ ("$b" | "$owner" | "$node" | "$shader" | "$ctrl" | "$ref" | "$multi")) => NifValue::Ref(self.reference(tag, value, ids, owner)?),
                Some("$f") => NifValue::Float(map["$f"].as_str().and_then(|s| s.parse().ok()).unwrap_or(f64::NAN)),
                Some("$nan") => NifValue::FloatNan(map["$nan"].as_u64().unwrap_or(0)),
                Some("$char") => NifValue::Char(map["$char"].as_str().unwrap_or_default().to_string()),
                Some("$bytes") => NifValue::Bytes(map["$bytes"].as_array().map_or(Vec::new(), |a| a.iter().map(|b| b.as_u64().unwrap_or(0) as u8).collect())),
                Some(tag) => {
                    let v = f32s(&map[tag]);
                    let get = |i: usize| v.get(i).copied().unwrap_or(0.0);
                    match tag {
                        "$vec3" => NifValue::Vec3(std::array::from_fn(get)),
                        "$vec4" => NifValue::Vec4(std::array::from_fn(get)),
                        "$color3" => NifValue::Color3(std::array::from_fn(get)),
                        "$color4" => NifValue::Color4(std::array::from_fn(get)),
                        "$quat" => NifValue::Quaternion(std::array::from_fn(get)),
                        "$m33" => NifValue::Matrix33(std::array::from_fn(|r| std::array::from_fn(|c| get(r * 3 + c)))),
                        "$m44" => NifValue::Matrix44(std::array::from_fn(|r| std::array::from_fn(|c| get(r * 4 + c)))),
                        other => return Err(format!("unknown tag {other}")),
                    }
                }
            },
        })
    }

    fn blocks(&self, nif: &mut NifFile, blocks: &[Value], owner: Option<usize>) -> Result<Vec<usize>, String> {
        let ids: Vec<usize> = blocks.iter().map(|b| nif.add_block(b["$type"].as_str().unwrap_or("NiFloatInterpolator"), None)).collect();
        for (&id, block) in ids.iter().zip(blocks) {
            for (field, value) in block.as_object().into_iter().flatten().filter(|(k, _)| *k != "$type") {
                let value = self.value(value, &ids, owner)?;
                nif.blocks[id].set_field(field, value);
            }
        }
        Ok(ids)
    }
}

fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

pub(crate) fn write(nif: &mut NifFile, scene: &Scene, blocks: &[Option<usize>], warnings: &mut Vec<String>) {
    let shaders = blocks.iter().flatten().filter_map(|&b| Some((b, link(nif.blocks[b].get_field("Shader Property"))?))).collect();
    let multi = nif.blocks.iter().position(|b| b.type_name == MULTI_TARGET);
    let mut decoder = Decoder { scene, blocks, chains: HashMap::new(), shaders, multi };
    for (index, node) in scene.nodes.iter().enumerate() {
        let Some(block) = blocks[index] else { continue };
        for (key, field) in OWNERS {
            let Some(text) = node.props.iter().find(|(k, _)| k == key).map(|(_, v)| v) else { continue };
            let owner = match field {
                None => Some(block),
                Some(f) => link(nif.blocks[block].get_field(f)),
            };
            let result = owner.ok_or_else(|| format!("no {} to attach them to", field.unwrap_or("block"))).and_then(|owner| {
                let value = parse(text)?;
                let ids = decoder.blocks(nif, value["blocks"].as_array().map_or(&[][..], Vec::as_slice), Some(owner))?;
                let chain = &ids[..(value["chain"].as_u64().unwrap_or(0) as usize).min(ids.len())];
                attach_chain(nif, owner, chain);
                Ok(chain.to_vec())
            });
            match result {
                Ok(chain) => {
                    decoder.chains.insert((index, key.to_string()), chain);
                }
                Err(e) => warnings.push(format!("{}: {key} not exported: {e}", node.name)),
            }
        }
    }
    for (index, node) in scene.nodes.iter().enumerate() {
        let (Some(block), Some(text)) = (blocks[index], node.props.iter().find(|(k, _)| k == crate::nif_particles::FIELDS).map(|(_, v)| v)) else { continue };
        let result = parse(text).and_then(|value| {
            let ids = decoder.blocks(nif, value["blocks"].as_array().map_or(&[][..], Vec::as_slice), Some(block))?;
            for (field, v) in value["fields"].as_object().into_iter().flatten() {
                let v = decoder.value(v, &ids, Some(block))?;
                nif.blocks[block].set_field(field, v);
            }
            Ok(())
        });
        if let Err(e) = result {
            warnings.push(format!("{}: particle data not exported: {e}", node.name));
        }
    }
    for index in weapon_parts(scene) {
        if let Some(block) = blocks[index] {
            write_weapon_part_controller(nif, block);
        }
    }
    let mut touched = false;
    for (key, text) in scene.nodes.first().map_or(&[][..], |root| root.props.as_slice()) {
        let Some(name) = key.strip_prefix(SEQUENCE_PREFIX) else { continue };
        let (name, nth) = name.rsplit_once('#').and_then(|(n, k)| Some((n, k.parse::<usize>().ok()?))).unwrap_or((name, 0));
        let sequence = nif.blocks.iter().enumerate().filter(|(_, b)| b.type_name == "NiControllerSequence" && text_eq(b.get_field("Name"), name)).nth(nth).map(|(i, _)| i);
        let result = sequence.ok_or_else(|| "the sequence is not exported (no `start -name` note range)".to_string()).and_then(|sequence| {
            let value = parse(text)?;
            let ids = decoder.blocks(nif, value["blocks"].as_array().map_or(&[][..], Vec::as_slice), None)?;
            let mut entries = array(nif.blocks[sequence].get_field("Controlled Blocks")).to_vec();
            for entry in value["controlled"].as_array().into_iter().flatten() {
                entries.push(decoder.value(entry, &ids, None)?);
            }
            nif.blocks[sequence].set_field("Num Controlled Blocks", NifValue::UInt(entries.len() as u64));
            nif.blocks[sequence].set_field("Controlled Blocks", NifValue::Array(entries));
            Ok(())
        });
        match result {
            Ok(()) => touched = true,
            Err(e) => warnings.push(format!("sequence {name}: controllers not exported: {e}")),
        }
    }
    if touched {
        order_sequence_targets(nif);
    }
    crate::nif_visibility::write(nif, scene, blocks, warnings);
    crate::nif_tracks::write(nif, scene, blocks, &decoder.chains);
}

fn text_eq(value: Option<&NifValue>, name: &str) -> bool {
    matches!(value, Some(NifValue::String(s)) if s == name)
}

/// Controller chain of `owner` gets `chain` appended (after `nif_anim`'s manager on the root).
pub(crate) fn attach_chain(nif: &mut NifFile, owner: usize, chain: &[usize]) {
    let Some(&first) = chain.first() else { return };
    for pair in chain.windows(2) {
        nif.blocks[pair[0]].set_field("Next Controller", NifValue::Ref(pair[1] as i32));
    }
    nif.blocks[*chain.last().expect("non-empty")].set_field("Next Controller", NifValue::Ref(-1));
    let mut field_of = (owner, "Controller");
    while let Some(next) = link(nif.blocks[field_of.0].get_field(field_of.1)).filter(|n| !chain.contains(n)) {
        field_of = (next, "Next Controller");
    }
    nif.blocks[field_of.0].set_field(field_of.1, NifValue::Ref(first as i32));
}

/// Controlled blocks sorted by target block, and the multi-target controller listing every
/// controlled target in block order, with an empty slot for the root (what `nif_core` validation wants).
pub(crate) fn order_sequence_targets(nif: &mut NifFile) {
    let mut names: HashMap<String, usize> = HashMap::new();
    for block in &nif.blocks {
        if let Some(NifValue::String(name)) = block.get_field("Name").filter(|_| block.get_field("Translation").is_some()) {
            names.entry(name.clone()).or_insert(block.block_id);
        }
    }
    let target = |entry: &NifValue| match member(entry, "Node Name") {
        Some(NifValue::String(n)) if !n.is_empty() => names.get(n).copied(),
        _ => None,
    };
    let Some(manager) = nif.blocks.iter().position(|b| b.type_name == "NiControllerManager") else { return };
    let mut all = Vec::new();
    for sequence in array(nif.blocks[manager].get_field("Controller Sequences")).iter().filter_map(|v| link(Some(v))).collect::<Vec<_>>() {
        let mut entries = array(nif.blocks[sequence].get_field("Controlled Blocks")).to_vec();
        entries.sort_by_key(|e| target(e).unwrap_or(usize::MAX));
        all.extend(entries.iter().filter_map(target));
        nif.blocks[sequence].set_field("Controlled Blocks", NifValue::Array(entries));
    }
    all.sort_unstable();
    all.dedup();
    if let Some(multi) = link(nif.blocks[manager].get_field("Next Controller")).filter(|&m| nif.blocks[m].type_name == MULTI_TARGET) {
        nif.blocks[multi].set_field("Num Extra Targets", NifValue::UInt(all.len() as u64));
        nif.blocks[multi].set_field("Extra Targets", NifValue::Array(all.iter().map(|&b| NifValue::Ref(if b == 0 { -1 } else { b as i32 })).collect()));
    }
}
