//! NIF bash: merge a source NIF into the target root. Geometry and
//! collision go under a new NiNode named after the source; connect points, BSXFlags, other root
//! extra data and animations merge at root level.

use std::collections::HashMap;
use std::path::Path;

use indexmap::IndexMap;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::{block_ref, ref_list, string_field};
use nif_core::operations::actions::SnapshotAction;
use nif_core::operations::copy::copy_blocks;
use nif_core::operations::sanitize::{reorder_blocks, sanitize_links};
use nif_core::schema::SCHEMA;

const EXTRA_DATA_TYPES: [&str; 13] = [
    "BSConnectPoint::Parents", "BSConnectPoint::Children", "BSXFlags", "BSBehaviorGraphExtraData",
    "NiDefaultAVObjectPalette", "NiStringExtraData", "NiIntegerExtraData", "NiFloatExtraData",
    "NiBooleanExtraData", "NiBinaryExtraData", "BSInvMarker", "BSBoneLODExtraData", "BSFurnitureMarkerNode",
];
const ANIMATION_TYPES: [&str; 3] = ["NiControllerManager", "NiControllerSequence", "NiMultiTargetTransformController"];
const CONNECT_POINT_TYPES: [&str; 2] = ["BSConnectPoint::Parents", "BSConnectPoint::Children"];

#[derive(Default)]
pub struct BashResult {
    pub blocks_added: usize,
    pub merged: Vec<String>,
    pub skipped: Vec<String>,
    pub error: String,
    /// Already applied; the caller pushes it on its undo stack.
    pub action: Option<SnapshotAction>,
}

#[derive(Default)]
struct SourceParts {
    geometry: Vec<usize>,
    animations: Vec<usize>,
    connect_points: Vec<usize>,
    extra_data: Vec<usize>,
    collision_id: Option<usize>,
}

fn valid_refs(nif: &NifFile, block_id: usize, field: &str) -> Vec<usize> {
    let Some(block) = nif.get_block(block_id) else { return Vec::new() };
    ref_list(block.get_field(field)).into_iter().filter(|&r| r >= 0 && (r as usize) < nif.blocks.len()).map(|r| r as usize).collect()
}

fn controller_chain(nif: &NifFile, node: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut bid = nif.get_block(node).and_then(|b| block_ref(b, "Controller")).unwrap_or(-1);
    while bid >= 0 && (bid as usize) < nif.blocks.len() && !out.contains(&(bid as usize)) {
        out.push(bid as usize);
        bid = block_ref(&nif.blocks[bid as usize], "Next Controller").unwrap_or(-1);
    }
    out
}

fn find_on_root(nif: &NifFile, type_name: &str) -> Option<usize> {
    valid_refs(nif, 0, "Children")
        .into_iter()
        .chain(valid_refs(nif, 0, "Extra Data List"))
        .chain(controller_chain(nif, 0))
        .find(|&b| nif.blocks[b].type_name == type_name)
}

fn gather_source_parts(source: &NifFile) -> SourceParts {
    let mut parts = SourceParts::default();
    for bid in valid_refs(source, 0, "Children") {
        let t = source.blocks[bid].type_name.as_str();
        if ANIMATION_TYPES.contains(&t) {
            parts.animations.push(bid);
        } else if CONNECT_POINT_TYPES.contains(&t) {
            parts.connect_points.push(bid);
        } else if EXTRA_DATA_TYPES.contains(&t) {
            parts.extra_data.push(bid);
        } else {
            parts.geometry.push(bid);
        }
    }
    for bid in valid_refs(source, 0, "Extra Data List") {
        if CONNECT_POINT_TYPES.contains(&source.blocks[bid].type_name.as_str()) {
            parts.connect_points.push(bid);
        } else {
            parts.extra_data.push(bid);
        }
    }
    for bid in controller_chain(source, 0) {
        if ANIMATION_TYPES.contains(&source.blocks[bid].type_name.as_str()) && !parts.animations.contains(&bid) {
            parts.animations.push(bid);
        }
    }
    parts.collision_id = source.blocks.first().and_then(|r| block_ref(r, "Collision Object")).filter(|&c| c >= 0).map(|c| c as usize);
    parts
}

fn array_field(nif: &NifFile, block: usize, name: &str) -> Vec<NifValue> {
    match nif.blocks[block].get_field(name) {
        Some(NifValue::Array(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn set_array(nif: &mut NifFile, block: usize, name: &str, count_name: &str, items: Vec<NifValue>) {
    let len = items.len() as u64;
    let block = &mut nif.blocks[block];
    block.set_field(name, NifValue::Array(items));
    block.set_field(count_name, NifValue::UInt(len));
}

fn append_ref(nif: &mut NifFile, node: usize, field: &str, count: &str, new_id: usize) {
    let mut items = array_field(nif, node, field);
    items.push(NifValue::Ref(new_id as i32));
    set_array(nif, node, field, count, items);
}

fn struct_name(value: &NifValue) -> Option<&NifValue> {
    match value {
        NifValue::Struct(fields) => fields.get("Name"),
        _ => None,
    }
}

fn merge_parents(target: &mut NifFile, t_bid: usize, source: &NifFile, s_bid: usize) -> Option<String> {
    let mut cps = array_field(target, t_bid, "Connect Points");
    let mut names: Vec<NifValue> = cps.iter().filter_map(struct_name).cloned().collect();
    let mut added = 0;
    for cp in array_field(source, s_bid, "Connect Points") {
        let Some(name) = struct_name(&cp).cloned() else { continue };
        if !names.contains(&name) {
            names.push(name);
            cps.push(cp);
            added += 1;
        }
    }
    (added > 0).then(|| {
        set_array(target, t_bid, "Connect Points", "Num Connect Points", cps);
        format!("Merged {added} parent connect point(s)")
    })
}

fn merge_children(target: &mut NifFile, t_bid: usize, source: &NifFile, s_bid: usize) -> Option<String> {
    let mut points = array_field(target, t_bid, "Points");
    let mut added = 0;
    for pt in array_field(source, s_bid, "Points") {
        if !points.contains(&pt) {
            points.push(pt);
            added += 1;
        }
    }
    if source.blocks[s_bid].get_field("Skinned").is_some_and(|v| v.as_i64() != 0) {
        target.blocks[t_bid].set_field("Skinned", NifValue::Bool(true));
    }
    (added > 0).then(|| {
        set_array(target, t_bid, "Points", "Num Points", points);
        format!("Merged {added} child connect point(s)")
    })
}

fn merge_bsx_flags(target: &mut NifFile, t_bid: usize, source: &NifFile, s_bid: usize) -> Option<String> {
    let int_data = |nif: &NifFile, b: usize| nif.blocks[b].get_field("Integer Data").map_or(0, NifValue::as_i64);
    let (t_val, s_val) = (int_data(target, t_bid), int_data(source, s_bid));
    let merged = t_val | s_val;
    (merged != t_val).then(|| {
        target.blocks[t_bid].set_field("Integer Data", NifValue::UInt(merged as u64));
        format!("BSXFlags: {t_val:#x} | {s_val:#x} = {merged:#x}")
    })
}

fn merge_object_palette(target: &mut NifFile, t_bid: usize, id_map: &HashMap<usize, usize>) -> Option<String> {
    let mut objs = array_field(target, t_bid, "Objs");
    let mut added = 0;
    for &new_id in id_map.values() {
        let Some(block) = target.get_block(new_id) else { continue };
        let name = string_field(block, "Name");
        if name.is_empty() {
            continue;
        }
        let mut entry = IndexMap::new();
        entry.insert("Name".to_owned(), NifValue::String(name));
        entry.insert("AV Object".to_owned(), NifValue::Ref(new_id as i32));
        objs.push(NifValue::Struct(entry));
        added += 1;
    }
    (added > 0).then(|| {
        set_array(target, t_bid, "Objs", "Num Objs", objs);
        format!("Added {added} palette entries")
    })
}

fn merge_animations(target: &mut NifFile, source: &NifFile, anim_ids: &[usize], geometry_map: &HashMap<usize, usize>) -> Vec<String> {
    if anim_ids.is_empty() {
        return Vec::new();
    }
    let source_mgr = anim_ids.iter().copied().find(|&s| source.blocks[s].type_name == "NiControllerManager");
    let Some(t_mgr) = find_on_root(target, "NiControllerManager") else {
        let id_map = copy_blocks(source, anim_ids, target, None);
        if let Some(new_mgr) = source_mgr.and_then(|s| id_map.get(&s).copied()) {
            target.blocks[0].set_field("Controller", NifValue::Ref(new_mgr as i32));
            target.blocks[new_mgr].set_field("Target", NifValue::Ref(0));
        }
        return vec![format!("Copied {} animation blocks (no existing manager)", id_map.len())];
    };
    let Some(s_mgr) = source_mgr else {
        let id_map = copy_blocks(source, anim_ids, target, None);
        return vec![format!("Copied {} animation blocks (source has no manager)", id_map.len())];
    };
    let seq_ids: Vec<usize> = ref_list(source.blocks[s_mgr].get_field("Controller Sequences"))
        .into_iter()
        .filter(|&r| r >= 0)
        .map(|r| r as usize)
        .collect();
    if seq_ids.is_empty() {
        return vec!["Source manager has no controller sequences".into()];
    }
    let mut messages = Vec::new();
    let seq_map = copy_blocks(source, &seq_ids, target, None);
    let mut seqs = array_field(target, t_mgr, "Controller Sequences");
    let new_seqs: Vec<usize> = seq_ids.iter().filter_map(|s| seq_map.get(s).copied()).collect();
    seqs.extend(new_seqs.iter().map(|&n| NifValue::Ref(n as i32)));
    set_array(target, t_mgr, "Controller Sequences", "Num Controller Sequences", seqs);
    messages.push(format!("Merged {} controller sequence(s)", new_seqs.len()));

    if let Some(palette) = block_ref(&target.blocks[t_mgr], "Object Palette").filter(|&p| p >= 0)
        && let Some(msg) = merge_object_palette(target, palette as usize, geometry_map)
    {
        messages.push(msg);
    }
    for &new_id in seq_map.values() {
        if target.blocks[new_id].type_name != "NiMultiTargetTransformController" {
            continue;
        }
        let remapped: Vec<NifValue> = array_field(target, new_id, "Extra Targets")
            .into_iter()
            .map(|t| match t {
                NifValue::Ref(r) if r >= 0 => geometry_map.get(&(r as usize)).map_or(t, |&n| NifValue::Ref(n as i32)),
                other => other,
            })
            .collect();
        target.blocks[new_id].set_field("Extra Targets", NifValue::Array(remapped));
    }
    messages
}

fn copy_to_root_extra(target: &mut NifFile, source: &NifFile, s_bid: usize) {
    if let Some(&new_id) = copy_blocks(source, &[s_bid], target, None).get(&s_bid) {
        append_ref(target, 0, "Extra Data List", "Num Extra Data List", new_id);
    }
}

pub fn bash_nif(target: &mut NifFile, source: &NifFile, source_path: &str) -> BashResult {
    if target.blocks.is_empty() {
        return BashResult { error: "No NIF file loaded".into(), ..Default::default() };
    }
    if source.blocks.is_empty() {
        return BashResult { error: "Source NIF has no blocks".into(), ..Default::default() };
    }
    if !SCHEMA.is_subtype_of(&source.blocks[0].type_name, "NiNode") {
        return BashResult { error: "Source NIF root is not an NiNode subtype".into(), ..Default::default() };
    }
    let mut action = SnapshotAction::new("Bash NIF");
    action.capture_before(target);
    let (mut merged, mut skipped) = (Vec::new(), Vec::new());
    let blocks_before = target.blocks.len();
    let parts = gather_source_parts(source);

    let stem = Path::new(source_path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let node_name = if !stem.is_empty() {
        stem
    } else {
        Some(string_field(&source.blocks[0], "Name")).filter(|n| !n.is_empty()).unwrap_or_else(|| "BashedNode".into())
    };
    let wrapper = target.add_block("NiNode", Some(IndexMap::from([("Name".to_owned(), NifValue::String(node_name.clone()))])));
    append_ref(target, 0, "Children", "Num Children", wrapper);
    merged.push(format!("Created NiNode \"{node_name}\""));

    let mut geometry_map = HashMap::new();
    if !parts.geometry.is_empty() {
        geometry_map = copy_blocks(source, &parts.geometry, target, Some(wrapper));
        merged.push(format!("Added {} geometry branch(es)", parts.geometry.len()));
    }
    if let Some(col) = parts.collision_id
        && let Some(&new_col) = copy_blocks(source, &[col], target, None).get(&col)
    {
        target.blocks[wrapper].set_field("Collision Object", NifValue::Ref(new_col as i32));
        merged.push("Copied collision data".into());
    }

    for &s_bid in &parts.connect_points {
        let cp_type = source.blocks[s_bid].type_name.clone();
        match find_on_root(target, &cp_type) {
            Some(t_bid) => {
                let msg = if cp_type == "BSConnectPoint::Parents" {
                    merge_parents(target, t_bid, source, s_bid)
                } else {
                    merge_children(target, t_bid, source, s_bid)
                };
                merged.extend(msg);
            }
            None => {
                copy_to_root_extra(target, source, s_bid);
                merged.push(format!("Copied {cp_type}"));
            }
        }
    }

    for &s_bid in &parts.extra_data {
        let type_name = source.blocks[s_bid].type_name.clone();
        if type_name == "NiDefaultAVObjectPalette" {
            continue;
        }
        match find_on_root(target, &type_name) {
            Some(t_bid) if type_name == "BSXFlags" => merged.extend(merge_bsx_flags(target, t_bid, source, s_bid)),
            Some(_) => skipped.push(format!("Skipped {type_name} (already exists)")),
            None => {
                copy_to_root_extra(target, source, s_bid);
                merged.push(format!("Copied {type_name}"));
            }
        }
    }

    merged.extend(merge_animations(target, source, &parts.animations, &geometry_map));
    sanitize_links(target);
    reorder_blocks(target);
    action.capture_after(target);
    for msg in merged.iter().chain(&skipped) {
        log::info!("Bash: {msg}");
    }
    BashResult { blocks_added: target.blocks.len().saturating_sub(blocks_before), merged, skipped, error: String::new(), action: Some(action) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_root_children(types: &[&str]) -> NifFile {
        let mut nif = NifFile::new("fo4");
        for t in types {
            let id = nif.add_block(*t, None);
            append_ref(&mut nif, 0, "Children", "Num Children", id);
        }
        nif
    }

    fn add_extra(nif: &mut NifFile, type_name: &str, field: (&str, NifValue)) -> usize {
        let id = nif.add_block(type_name, None);
        nif.blocks[id].set_field(field.0, field.1);
        append_ref(nif, 0, "Extra Data List", "Num Extra Data List", id);
        id
    }

    fn cp(name: &str) -> NifValue {
        NifValue::Struct(IndexMap::from([("Name".to_owned(), NifValue::String(name.into()))]))
    }

    #[test]
    fn bash_wraps_geometry_and_merges_root_data() {
        let mut target = with_root_children(&["BSTriShape"]);
        add_extra(&mut target, "BSXFlags", ("Integer Data", NifValue::UInt(0x2)));
        add_extra(&mut target, "BSConnectPoint::Parents", ("Connect Points", NifValue::Array(vec![cp("P-A")])));
        let mut source = with_root_children(&["BSTriShape", "BSTriShape"]);
        add_extra(&mut source, "BSXFlags", ("Integer Data", NifValue::UInt(0x9)));
        add_extra(&mut source, "BSConnectPoint::Parents", ("Connect Points", NifValue::Array(vec![cp("P-A"), cp("P-B")])));
        add_extra(&mut source, "BSBehaviorGraphExtraData", ("Name", NifValue::String("BGED".into())));

        let result = bash_nif(&mut target, &source, "C:/x/Scope_Long.nif");
        assert!(result.error.is_empty());
        assert!(result.action.is_some());
        assert_eq!(result.merged[0], "Created NiNode \"Scope_Long\"");
        assert!(result.merged.contains(&"Added 2 geometry branch(es)".to_owned()));
        assert!(result.merged.contains(&"BSXFlags: 0x2 | 0x9 = 0xb".to_owned()));
        assert!(result.merged.contains(&"Merged 1 parent connect point(s)".to_owned()));
        assert!(result.merged.contains(&"Copied BSBehaviorGraphExtraData".to_owned()));
        let wrapper = find_on_root(&target, "NiNode").unwrap();
        assert_eq!(string_field(&target.blocks[wrapper], "Name"), "Scope_Long");
        assert_eq!(valid_refs(&target, wrapper, "Children").len(), 2);
        let parents = find_on_root(&target, "BSConnectPoint::Parents").unwrap();
        assert_eq!(array_field(&target, parents, "Connect Points").len(), 2);
        assert_eq!(result.blocks_added, 4);
    }

    #[test]
    fn bash_rejects_bad_sources() {
        let mut target = NifFile::new("fo4");
        assert_eq!(bash_nif(&mut target, &NifFile::default(), "").error, "Source NIF has no blocks");
        let mut bad = NifFile::new("fo4");
        bad.blocks[0].type_name = "BSTriShape".into();
        assert!(bash_nif(&mut target, &bad, "").error.contains("NiNode"));
    }
}
