//! Visibility keys (NiVisController + NiBoolData) as a readable node prop that Max shows on the
//! node's visibility track: `visibility_keys=<sequence>@t:v,t:v;...`, times in seconds from the
//! sequence start, an empty sequence name for the node's own (lone) NiVisController. Export writes
//! the prop's keys back into those NiBoolData blocks (the rest stays in `nif_controllers`' props).

use std::collections::HashMap;

use indexmap::IndexMap;
use nif_core_native::model::{NifFile, NifValue};

use crate::nif_import::{Scene, array, link, member, number, text};

pub(crate) const VISIBILITY: &str = "visibility_keys";
const VIS: &str = "NiVisController";
/// What vanilla sequence-driven NiVisControllers use (5558 of 5742).
const SEQUENCE_CONTROLLER_FLAGS: u64 = 108;

fn bool_data(nif: &NifFile, interpolator: Option<usize>) -> Option<usize> {
    let data = link(nif.get_block(interpolator?)?.get_field("Data"))?;
    (nif.get_block(data)?.type_name == "NiBoolData").then_some(data)
}

fn keys_text(nif: &NifFile, data: usize, start: f64) -> String {
    let keys = array(nif.blocks[data].get_field("Data").and_then(|d| member(d, "Keys")));
    keys.iter().map(|k| format!("{}:{}", number(member(k, "Time"), 0.0) - start, number(member(k, "Value"), 0.0) as u64)).collect::<Vec<_>>().join(",")
}

fn is_vis(entry: &NifValue) -> bool {
    matches!(member(entry, "Controller Type"), Some(NifValue::String(t)) if t == VIS)
}

fn node_name(entry: &NifValue) -> &str {
    match member(entry, "Node Name") {
        Some(NifValue::String(n)) => n,
        _ => "",
    }
}

/// The node's NiVisController when no sequence drives it (a driven one keeps an interpolator too).
fn lone_controller(nif: &NifFile, node_block: usize) -> Option<usize> {
    let driven = |c: usize| {
        nif.blocks.iter().filter(|b| b.type_name == "NiControllerSequence").any(|s| array(s.get_field("Controlled Blocks")).iter().any(|e| is_vis(e) && link(member(e, "Controller")) == Some(c)))
    };
    crate::nif_controllers::chain(nif, node_block).into_iter().find(|&c| nif.blocks[c].type_name == VIS && !driven(c))
}

pub(crate) fn read(nif: &NifFile, node_of_block: &HashMap<usize, usize>, scene: &mut Scene) {
    let mut segments: HashMap<usize, Vec<String>> = HashMap::new();
    let mut owned: Vec<(&usize, &usize)> = node_of_block.iter().collect();
    owned.sort();
    for (&block, &node) in owned {
        if let Some(data) = lone_controller(nif, block).and_then(|c| bool_data(nif, link(nif.blocks[c].get_field("Interpolator")))) {
            segments.entry(node).or_default().push(format!("@{}", keys_text(nif, data, 0.0)));
        }
    }
    if let Some(manager) = nif.blocks.iter().find(|b| b.type_name == "NiControllerManager") {
        for sequence in array(manager.get_field("Controller Sequences")).iter().filter_map(|v| nif.get_block(link(Some(v))?)) {
            let start = number(sequence.get_field("Start Time"), 0.0);
            for entry in array(sequence.get_field("Controlled Blocks")).iter().filter(|e| is_vis(e)) {
                let (Some(node), Some(data)) = (scene.nodes.iter().position(|n| n.name == node_name(entry)), bool_data(nif, link(member(entry, "Interpolator")))) else { continue };
                segments.entry(node).or_default().push(format!("{}@{}", text(sequence, "Name"), keys_text(nif, data, start)));
            }
        }
    }
    for (node, list) in segments {
        scene.nodes[node].props.push((VISIBILITY.into(), list.join(";")));
    }
}

fn parse_keys(list: &str) -> Vec<(f64, u64)> {
    list.split(',').filter_map(|k| k.split_once(':')).filter_map(|(t, v)| Some((t.trim().parse().ok()?, v.trim().parse::<f64>().ok()? as u64))).collect()
}

fn set_keys(nif: &mut NifFile, data: usize, keys: &[(f64, u64)], start: f64) {
    let old = nif.blocks[data].get_field("Data").cloned();
    let interpolation = old.as_ref().and_then(|d| member(d, "Interpolation")).cloned().unwrap_or(NifValue::UInt(5));
    // Keep the reader's value kind (byte keys read back as UInt, some as Bool).
    let as_bool = old.as_ref().and_then(|d| array(member(d, "Keys")).first().and_then(|k| member(k, "Value")).cloned()).is_some_and(|v| matches!(v, NifValue::Bool(_)));
    let keys: Vec<NifValue> = keys
        .iter()
        .map(|&(t, v)| {
            let value = if as_bool { NifValue::Bool(v != 0) } else { NifValue::UInt(v) };
            NifValue::Struct(IndexMap::from([("Time".to_string(), NifValue::Float(t + start)), ("Value".to_string(), value)]))
        })
        .collect();
    let group = IndexMap::from([("Num Keys".to_string(), NifValue::UInt(keys.len() as u64)), ("Interpolation".to_string(), interpolation), ("Keys".to_string(), NifValue::Array(keys))]);
    nif.blocks[data].set_field("Data", NifValue::Struct(group));
}

/// A new NiVisController (bool interpolator + data) on `node_block`, for visibility keyed in Max.
fn new_controller(nif: &mut NifFile, node_block: usize, keys: &[(f64, u64)]) -> usize {
    let (controller, interpolator, data) = (nif.add_block(VIS, None), nif.add_block("NiBoolInterpolator", None), nif.add_block("NiBoolData", None));
    let stop = keys.iter().map(|k| k.0).fold(0.0, f64::max);
    let b = &mut nif.blocks[controller];
    // Flags 72 = active, clamp (vanilla lone controllers).
    for (field, value) in [("Flags", NifValue::UInt(72)), ("Frequency", NifValue::Float(1.0)), ("Phase", NifValue::Float(0.0)), ("Start Time", NifValue::Float(0.0)), ("Stop Time", NifValue::Float(stop))] {
        b.set_field(field, value);
    }
    b.set_field("Target", NifValue::Ref(node_block as i32));
    b.set_field("Interpolator", NifValue::Ref(interpolator as i32));
    nif.blocks[interpolator].set_field("Value", NifValue::UInt(2));
    nif.blocks[interpolator].set_field("Data", NifValue::Ref(data as i32));
    crate::nif_controllers::attach_chain(nif, node_block, &[controller]);
    data
}

pub(crate) fn write(nif: &mut NifFile, scene: &Scene, blocks: &[Option<usize>], warnings: &mut Vec<String>) {
    let mut added = false;
    for (index, node) in scene.nodes.iter().enumerate() {
        let (Some(block), Some(text)) = (blocks[index], node.props.iter().find(|(k, _)| k == VISIBILITY).map(|(_, v)| v)) else { continue };
        // A manager can repeat a sequence name: the k-th segment of a name is the k-th of those sequences with a track on this node.
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for segment in text.split(';').filter(|s| !s.trim().is_empty()) {
            let (sequence, list) = segment.split_once('@').unwrap_or(("", segment));
            let keys = parse_keys(list);
            if sequence.is_empty() {
                let data = match lone_controller(nif, block).and_then(|c| bool_data(nif, link(nif.blocks[c].get_field("Interpolator")))) {
                    Some(data) => data,
                    None if keys.is_empty() => continue,
                    None => new_controller(nif, block, &keys),
                };
                set_keys(nif, data, &keys, 0.0);
                continue;
            }
            let nth = *seen.entry(sequence).and_modify(|n| *n += 1).or_insert(0);
            let named: Vec<usize> = nif.blocks.iter().enumerate().filter(|(_, b)| b.type_name == "NiControllerSequence" && matches!(b.get_field("Name"), Some(NifValue::String(n)) if n == sequence)).map(|(i, _)| i).collect();
            let with_track: Vec<usize> = named.iter().copied().filter(|&s| array(nif.blocks[s].get_field("Controlled Blocks")).iter().any(|e| is_vis(e) && node_name(e) == node.name && bool_data(nif, link(member(e, "Interpolator"))).is_some())).collect();
            let Some(owner) = with_track.get(nth).or(with_track.first()).or(named.first()).copied() else {
                warnings.push(format!("{}: visibility keys in '{sequence}' not exported (no such sequence)", node.name));
                continue;
            };
            let entry = array(nif.blocks[owner].get_field("Controlled Blocks")).iter().filter(|e| is_vis(e) && node_name(e) == node.name).find_map(|e| bool_data(nif, link(member(e, "Interpolator"))));
            let start = number(nif.blocks[owner].get_field("Start Time"), 0.0);
            match entry {
                Some(data) => set_keys(nif, data, &keys, start),
                None if keys.is_empty() => {}
                None => {
                    let data = new_sequence_block(nif, owner, block, &node.name, &keys);
                    set_keys(nif, data, &keys, start);
                    added = true;
                }
            }
        }
    }
    if added {
        crate::nif_controllers::order_sequence_targets(nif);
    }
}

/// A visibility track in a sequence: the node's NiVisController (a new one when it has none) drives a
/// new controlled block, as the vanilla ones do. Returns its NiBoolData.
fn new_sequence_block(nif: &mut NifFile, sequence: usize, node_block: usize, node_name: &str, keys: &[(f64, u64)]) -> usize {
    let existing = crate::nif_controllers::chain(nif, node_block).into_iter().find(|&c| nif.blocks[c].type_name == VIS);
    let controller = existing.unwrap_or_else(|| {
        let controller = nif.add_block(VIS, None);
        let stop = keys.iter().map(|k| k.0).fold(0.0, f64::max);
        for (field, value) in [("Flags", NifValue::UInt(SEQUENCE_CONTROLLER_FLAGS)), ("Frequency", NifValue::Float(1.0)), ("Phase", NifValue::Float(0.0)), ("Start Time", NifValue::Float(0.0)), ("Stop Time", NifValue::Float(stop))] {
            nif.blocks[controller].set_field(field, value);
        }
        nif.blocks[controller].set_field("Target", NifValue::Ref(node_block as i32));
        crate::nif_controllers::attach_chain(nif, node_block, &[controller]);
        controller
    });
    let (interpolator, data) = (nif.add_block("NiBoolInterpolator", None), nif.add_block("NiBoolData", None));
    nif.blocks[interpolator].set_field("Value", NifValue::UInt(2));
    nif.blocks[interpolator].set_field("Data", NifValue::Ref(data as i32));
    if existing.is_none() {
        nif.blocks[controller].set_field("Interpolator", NifValue::Ref(interpolator as i32));
    }
    let null = NifValue::Null;
    let entry: IndexMap<String, NifValue> = [
        ("Interpolator", NifValue::Ref(interpolator as i32)),
        ("Controller", NifValue::Ref(controller as i32)),
        ("Priority", NifValue::UInt(0)),
        ("Node Name", NifValue::String(node_name.to_string())),
        ("Property Type", null.clone()),
        ("Controller Type", NifValue::String(VIS.to_string())),
        ("Controller ID", null.clone()),
        ("Interpolator ID", null),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let mut entries = array(nif.blocks[sequence].get_field("Controlled Blocks")).to_vec();
    entries.push(NifValue::Struct(entry));
    nif.blocks[sequence].set_field("Num Controlled Blocks", NifValue::UInt(entries.len() as u64));
    nif.blocks[sequence].set_field("Controlled Blocks", NifValue::Array(entries));
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_export::write_scene;
    use crate::nif_import::read_scene;

    fn vis_door() -> Option<Scene> {
        // The first vanilla file whose first sequence has a visibility track; see the survey notes in SKILL.md.
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        let path = std::path::Path::new(&root).join("Meshes/Interiors/vault/doors");
        let mut files: Vec<_> = std::fs::read_dir(&path).ok()?.flatten().map(|e| e.path()).collect();
        files.sort();
        files.iter().filter_map(|f| read_scene(&std::fs::read(f).ok()?, "").ok()).find(|s| s.sequences.len() >= 2)
    }

    fn keys_of(scene: &Scene, node: usize) -> Option<String> {
        scene.nodes[node].props.iter().find(|(k, _)| k == VISIBILITY).map(|(_, v)| v.clone())
    }

    #[test]
    fn keys_in_a_sequence_with_no_controller_get_one_and_cleared_keys_stay_cleared_when_extracted() {
        let Some(mut scene) = vis_door() else { return };
        let node = scene.nodes.iter().position(|n| n.mesh.is_none() && n.parent == Some(0)).expect("a child node");
        let name = scene.sequences[0].name.clone();
        scene.nodes[node].props.retain(|(k, _)| k != VISIBILITY);
        scene.nodes[node].props.push((VISIBILITY.into(), format!("{name}@0:0,0.5:1")));
        let (written, warnings) = write_scene(&scene).unwrap();
        assert!(!warnings.iter().any(|w| w.starts_with("error ")), "{warnings:?}");
        let mut back = read_scene(&written, "").unwrap();
        assert_eq!(keys_of(&back, node).as_deref(), Some(format!("{name}@0:0,0.5:1").as_str()));
        back.nodes[node].props.retain(|(k, _)| k != VISIBILITY);
        back.nodes[node].props.push((VISIBILITY.into(), format!("{name}@")));
        let (written, warnings) = write_scene(&back).unwrap();
        assert!(!warnings.iter().any(|w| w.starts_with("error ")), "{warnings:?}");
        let again = read_scene(&written, "").unwrap();
        assert_eq!(keys_of(&again, node).as_deref(), Some(format!("{name}@").as_str()));
    }
}
