//! `skeleton_loader.py`: Camera and Weapon bone world positions from the first-person skeleton NIF.
use std::collections::HashMap;
use std::path::Path;

use glam::{DMat3, DVec3};
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::{array, num, ref_id, rotation_rows, vec3_lenient};
use nif_core::schema::SCHEMA;

use super::pose::WorldPose;

pub const DEFAULT_CAMERA_POS: DVec3 = DVec3::new(0.0, 0.0, 120.48);
pub const DEFAULT_WEAPON_POS: DVec3 = DVec3::new(0.0, 0.0, 100.0);
/// Forward from the weapon: +Y in FO4.
pub const AIM_DIRECTION: DVec3 = DVec3::Y;

#[derive(Debug, Clone, PartialEq)]
pub struct SkeletonBones {
    pub camera_pos: DVec3,
    pub weapon_pos: DVec3,
    /// Only from a sighted pose.
    pub weapon_rot: Option<DMat3>,
    pub aim_direction: DVec3,
}

fn is_node(nif: &NifFile, id: usize) -> bool {
    nif.blocks
        .get(id)
        .is_some_and(|b| SCHEMA.is_subtype_of(&b.type_name, "NiNode"))
}

fn parent_map(nif: &NifFile) -> HashMap<usize, usize> {
    let mut map = HashMap::new();
    for block in nif
        .blocks
        .iter()
        .filter(|b| SCHEMA.is_subtype_of(&b.type_name, "NiNode"))
    {
        for child in array(block.get_field("Children")) {
            if let Ok(id) = usize::try_from(ref_id(child)) {
                map.insert(id, block.block_id);
            }
        }
    }
    map
}

fn find_node(nif: &NifFile, name: &str) -> Option<usize> {
    (0..nif.blocks.len()).find(|&id| {
        is_node(nif, id)
            && matches!(nif.blocks[id].get_field("Name"), Some(NifValue::String(n)) if n == name)
    })
}

/// Accumulates translation, rotation (stored transposed) and uniform scale from the root down.
fn world_position(nif: &NifFile, id: usize, parents: &HashMap<usize, usize>) -> DVec3 {
    let mut chain = vec![id];
    while let Some(p) = parents.get(chain.last().expect("non-empty")) {
        chain.push(*p);
    }
    let (mut pos, mut rot, mut scale) = (DVec3::ZERO, DMat3::IDENTITY, 1.0);
    for block in chain.iter().rev().filter_map(|&b| nif.blocks.get(b)) {
        let t = DVec3::from(vec3_lenient(block.get_field("Translation")));
        pos += rot * (t * scale);
        let rows = rotation_rows(block.get_field("Rotation"));
        rot *= DMat3::from_cols_array_2d(&rows);
        scale *= block
            .get_field("Scale")
            .and_then(num)
            .filter(|s| *s != 0.0)
            .unwrap_or(1.0);
    }
    pos
}

pub fn load_skeleton_bones(skeleton_nif: &Path) -> anyhow::Result<SkeletonBones> {
    let nif = NifFile::load(skeleton_nif)?;
    let parents = parent_map(&nif);
    let at =
        |id: Option<usize>, default| id.map_or(default, |id| world_position(&nif, id, &parents));
    let camera = find_node(&nif, "Camera");
    if camera.is_none() {
        log::warn!("Camera bone not found in skeleton, using default position");
    }
    let weapon = find_node(&nif, "Weapon").or_else(|| find_node(&nif, "RArm_Hand"));
    if weapon.is_none() {
        log::warn!("Weapon bone not found in skeleton, using default position");
    }
    Ok(SkeletonBones {
        camera_pos: at(camera, DEFAULT_CAMERA_POS),
        weapon_pos: at(weapon, DEFAULT_WEAPON_POS),
        weapon_rot: None,
        aim_direction: AIM_DIRECTION,
    })
}

/// `load_sighted_pose_bones`: the same record from a sighted animation's frame-0 pose.
pub fn bones_from_pose(pose: &WorldPose) -> SkeletonBones {
    let weapon = pose.get("Weapon").or_else(|| pose.get("RArm_Hand"));
    SkeletonBones {
        camera_pos: pose.position("Camera").unwrap_or(DEFAULT_CAMERA_POS),
        weapon_pos: weapon.map_or(DEFAULT_WEAPON_POS, |(p, _)| p),
        weapon_rot: weapon.map(|(_, r)| r),
        aim_direction: AIM_DIRECTION,
    }
}
