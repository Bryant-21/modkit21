//! Undoable structural edits: insert/remove/duplicate/copy/paste/move/attach.
//! Each edit returns the applied `SnapshotAction`; the app pushes it, marks the NIF dirty and rebuilds the scene.

use std::collections::{BTreeSet, HashMap, VecDeque};

use nif_core::model::{NifBlock, NifFile, NifValue, remap_block_refs};
use nif_core::operations::access::{ref_id, ref_list};
use nif_core::operations::actions::SnapshotAction;
use nif_core::schema::SCHEMA;
use nif_core::schema::generated::NIOBJECT_TYPES;
use nif_core::types::{BLOCK_CATEGORIES, categorize_block_type};

const FO4_VERSIONS: [&str; 8] =
    ["#FO4#", "#FO4_AND_LATER#", "#F76#", "#BETHESDA#", "#FO3_AND_LATER#", "#SKY_AND_LATER#", "#SSE#", "#BS_GTE_152#"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compat {
    Fo4,
    /// No version restriction.
    Maybe,
    NonFo4,
}

fn classify_fo4_compat(versions: &str) -> Compat {
    let mut tokens = versions.split_whitespace().peekable();
    if tokens.peek().is_none() {
        Compat::Maybe
    } else if tokens.any(|t| FO4_VERSIONS.contains(&t)) {
        Compat::Fo4
    } else {
        Compat::NonFo4
    }
}

/// Every non-abstract block type by category (table order, then `Other`), sorted by name.
pub fn all_block_types() -> Vec<(&'static str, Vec<(&'static str, Compat)>)> {
    let mut out: Vec<(&'static str, Vec<(&'static str, Compat)>)> =
        BLOCK_CATEGORIES.iter().map(|(cat, _)| (*cat, Vec::new())).chain([("Other", Vec::new())]).collect();
    for obj in NIOBJECT_TYPES.iter().filter(|o| !o.abstract_) {
        let cat = categorize_block_type(obj.name, Some(&SCHEMA));
        let slot = out.iter().position(|(c, _)| *c == cat).unwrap_or(out.len() - 1);
        out[slot].1.push((obj.name, classify_fo4_compat(obj.versions)));
    }
    for (_, types) in &mut out {
        types.sort_by_key(|(name, _)| *name);
    }
    out
}

pub fn block_type_description(type_name: &str) -> &'static str {
    SCHEMA.get_niobject(type_name).map_or("", |o| o.description)
}

fn is_node(nif: &NifFile, block_id: usize) -> bool {
    nif.get_block(block_id).is_some_and(|b| SCHEMA.is_subtype_of(&b.type_name, "NiNode"))
}

/// Appends `child` to `parent`'s Children; the count follows only when the block already has one,
/// unless `force_count`.
fn push_child(nif: &mut NifFile, parent: usize, child: usize, force_count: bool) {
    let block = &mut nif.blocks[parent];
    let mut children = match block.get_field("Children") {
        Some(NifValue::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    children.push(NifValue::Ref(child as i32));
    let len = children.len() as u64;
    block.set_field("Children", NifValue::Array(children));
    match block.get_field_mut("Num Children") {
        Some(NifValue::Int(n)) => *n = len as i64,
        Some(n) => *n = NifValue::UInt(len),
        None if force_count => block.set_field("Num Children", NifValue::UInt(len)),
        None => {}
    }
}

/// `block_id` plus every block reachable through Ref/Ptr fields, ascending.
pub fn collect_descendants(nif: &NifFile, block_id: usize) -> Vec<usize> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::from([block_id as i32]);
    while let Some(bid) = queue.pop_front() {
        if bid < 0 || bid as usize >= nif.blocks.len() || !visited.insert(bid as usize) {
            continue;
        }
        queue.extend(nif.blocks[bid as usize].get_refs(&SCHEMA));
    }
    visited.into_iter().collect()
}

pub fn find_parent(nif: &NifFile, block_id: usize) -> Option<usize> {
    nif.blocks.iter().position(|b| {
        SCHEMA.is_subtype_of(&b.type_name, "NiNode")
            && ref_list(b.get_field("Children")).contains(&(block_id as i32))
    })
}

pub fn copy_branch(nif: &NifFile, block_id: usize) -> Vec<NifBlock> {
    std::iter::once(block_id)
        .chain(collect_descendants(nif, block_id).into_iter().filter(|&b| b != block_id))
        .filter_map(|b| nif.get_block(b).cloned())
        .collect()
}

/// Appends `branch` with its internal refs remapped; returns old id → new id.
fn append_branch(nif: &mut NifFile, branch: &[NifBlock]) -> HashMap<usize, usize> {
    let start = nif.blocks.len();
    let id_map: HashMap<usize, usize> = branch.iter().enumerate().map(|(i, b)| (b.block_id, start + i)).collect();
    let ref_map: HashMap<i32, i32> = id_map.iter().map(|(&o, &n)| (o as i32, n as i32)).collect();
    for block in branch {
        let mut block = block.clone();
        block.block_id = id_map[&block.block_id];
        remap_block_refs(&mut block, &ref_map, &SCHEMA);
        nif.blocks.push(block);
    }
    nif.rebuild_header();
    id_map
}

fn snapshot(nif: &NifFile, description: String) -> SnapshotAction {
    let mut action = SnapshotAction::new(description);
    action.capture_before(nif);
    action
}

fn finish(nif: &NifFile, mut action: SnapshotAction) -> SnapshotAction {
    action.capture_after(nif);
    action
}

pub fn insert_block(nif: &mut NifFile, type_name: &str, parent: Option<usize>) -> SnapshotAction {
    let action = snapshot(nif, format!("Insert {type_name}"));
    let new_id = nif.add_block(type_name, None);
    if let Some(parent) = parent.filter(|&p| is_node(nif, p)) {
        push_child(nif, parent, new_id, false);
    }
    finish(nif, action)
}

/// Removes the block and everything it references. The root is never removed.
pub fn remove_block(nif: &mut NifFile, block_id: usize) -> Option<SnapshotAction> {
    if block_id == 0 || block_id >= nif.blocks.len() {
        return None;
    }
    let action = snapshot(nif, format!("Remove block {block_id}"));
    nif.remove_blocks(&collect_descendants(nif, block_id));
    Some(finish(nif, action))
}

pub fn duplicate_branch(nif: &mut NifFile, block_id: usize) -> Option<SnapshotAction> {
    let branch = copy_branch(nif, block_id);
    if branch.is_empty() {
        return None;
    }
    let action = snapshot(nif, format!("Duplicate block {block_id}"));
    let parent = find_parent(nif, block_id);
    let id_map = append_branch(nif, &branch);
    if let Some(parent) = parent {
        push_child(nif, parent, id_map[&block_id], false);
    }
    Some(finish(nif, action))
}

/// Pastes a copied branch; its root is attached when `parent` is a node.
pub fn paste_branch(nif: &mut NifFile, branch: &[NifBlock], parent: Option<usize>) -> Option<SnapshotAction> {
    let root = branch.first()?.block_id;
    let action = snapshot(nif, "Paste branch".into());
    let id_map = append_branch(nif, branch);
    if let Some(parent) = parent.filter(|&p| is_node(nif, p)) {
        push_child(nif, parent, id_map[&root], false);
    }
    Some(finish(nif, action))
}

/// Pastes a branch under block 0 of a fresh NIF (Paste Branch Into New); returns the pasted root id.
pub fn paste_branch_into_new(target: &mut NifFile, branch: &[NifBlock]) -> Option<usize> {
    let root = branch.first()?.block_id;
    let id_map = append_branch(target, branch);
    let first_new = id_map[&root];
    if !target.blocks.is_empty() {
        push_child(target, 0, first_new, true);
    }
    Some(first_new)
}

/// Moves a block up (`-1`) or down (`+1`) among its parent's Children.
pub fn move_in_parent(nif: &mut NifFile, block_id: usize, direction: i32) -> Option<SnapshotAction> {
    let parent = find_parent(nif, block_id)?;
    let Some(NifValue::Array(children)) = nif.blocks[parent].get_field("Children") else { return None };
    let idx = children.iter().position(|r| ref_id(r) == block_id as i32)?;
    let new_idx = idx.checked_add_signed(direction as isize).filter(|&i| i < children.len())?;
    let action = snapshot(nif, format!("Move block {block_id} {}", if direction < 0 { "up" } else { "down" }));
    if let Some(NifValue::Array(children)) = nif.blocks[parent].get_field_mut("Children") {
        children.swap(idx, new_idx);
    }
    Some(finish(nif, action))
}

/// Creates a property block and links it to the shape; a lighting shader also gets a texture set.
pub fn attach_property(nif: &mut NifFile, shape_id: usize, prop_type: &str) -> Option<SnapshotAction> {
    nif.get_block(shape_id)?;
    let action = snapshot(nif, format!("Attach {prop_type}"));
    let new_id = nif.add_block(prop_type, None);
    let link = if prop_type.contains("Shader") {
        Some("Shader Property")
    } else if prop_type.contains("Alpha") {
        Some("Alpha Property")
    } else {
        None
    };
    if let Some(field) = link {
        nif.blocks[shape_id].set_field(field, NifValue::Ref(new_id as i32));
    }
    if prop_type == "BSLightingShaderProperty" {
        let ts = nif.add_block("BSShaderTextureSet", None);
        nif.blocks[new_id].set_field("Texture Set", NifValue::Ref(ts as i32));
    }
    Some(finish(nif, action))
}

#[cfg(test)]
mod tests {
    use nif_core::operations::actions::NifAction;

    use super::*;

    fn source_with_branch() -> (NifFile, usize) {
        let mut nif = NifFile::new("fo4");
        let branch = nif.add_block("NiNode", None);
        nif.blocks[branch].set_field("Name", NifValue::String("Branch".into()));
        nif.blocks[branch].set_field("Children", NifValue::Array(vec![]));
        let shape = nif.add_block("BSTriShape", None);
        push_child(&mut nif, branch, shape, false);
        push_child(&mut nif, 0, branch, false);
        (nif, branch)
    }

    #[test]
    fn paste_branch_into_new_creates_child_branch() {
        let (source, branch_id) = source_with_branch();
        let branch = copy_branch(&source, branch_id);
        assert_eq!(branch[0].block_id, branch_id);
        let mut target = NifFile::new("fo4");
        let first = paste_branch_into_new(&mut target, &branch).unwrap();
        assert_eq!(first, 1);
        assert_eq!(ref_list(target.blocks[0].get_field("Children")), [1]);
        assert_eq!(target.blocks[1].get_field("Name"), Some(&NifValue::String("Branch".into())));
        assert_eq!(ref_list(target.blocks[1].get_field("Children")), [2]);
        assert_eq!(target.header.num_blocks, 3);
    }

    #[test]
    fn duplicate_attaches_copy_to_same_parent_and_undoes() {
        let (mut nif, branch_id) = source_with_branch();
        let mut action = duplicate_branch(&mut nif, branch_id).unwrap();
        assert_eq!(nif.blocks.len(), 5);
        assert_eq!(ref_list(nif.blocks[0].get_field("Children")), [1, 3]);
        assert_eq!(ref_list(nif.blocks[3].get_field("Children")), [4]);
        assert_eq!(nif.blocks[0].get_field("Num Children"), Some(&NifValue::UInt(2)));
        action.undo(&mut nif);
        assert_eq!(nif.blocks.len(), 3);
    }

    #[test]
    fn remove_takes_descendants_but_never_root() {
        let (mut nif, branch_id) = source_with_branch();
        assert!(remove_block(&mut nif, 0).is_none());
        remove_block(&mut nif, branch_id).unwrap();
        assert_eq!(nif.blocks.len(), 1);
        assert!(ref_list(nif.blocks[0].get_field("Children")).iter().all(|&r| r == -1));
    }

    #[test]
    fn move_and_insert_and_attach() {
        let (mut nif, branch_id) = source_with_branch();
        insert_block(&mut nif, "NiNode", Some(0));
        assert_eq!(ref_list(nif.blocks[0].get_field("Children")), [1, 3]);
        assert!(move_in_parent(&mut nif, branch_id, -1).is_none());
        move_in_parent(&mut nif, branch_id, 1).unwrap();
        assert_eq!(ref_list(nif.blocks[0].get_field("Children")), [3, 1]);
        attach_property(&mut nif, 2, "BSLightingShaderProperty").unwrap();
        assert_eq!(nif.blocks[2].get_field("Shader Property"), Some(&NifValue::Ref(4)));
        assert_eq!(nif.blocks[4].get_field("Texture Set"), Some(&NifValue::Ref(5)));
        assert_eq!(nif.blocks[5].type_name, "BSShaderTextureSet");
    }
}
