//! Writes a new weapon the way vanilla weapons are laid out: a root node named `WEAPON` (the actor's
//! `Weapon` bone) with one child node per `Weapon*` bone, each at its pivot, and the meshes under them.

use std::collections::HashMap;

use glam::Vec3;
use max_core::nif_collision::SHAPE_PROP;
use max_core::nif_export::write_scene;
use max_core::nif_import::{Scene, SceneNode, read_scene};
use max_core::xform::{self, Tm};

use crate::parts::{WEAPON_BONES, compose, weapon_bone};
use crate::spec::FitSpec;

fn helper_node(name: &str, parent: usize, local: Tm) -> SceneNode {
    SceneNode { name: name.to_string(), parent: Some(parent), local, hidden: false, mesh: None, material: None, props: vec![("nif_type".to_string(), "NiNode".to_string())] }
}

fn at(position: Vec3) -> Tm {
    compose(glam::Mat3::IDENTITY, position, 1.0)
}

/// The new NIF's bytes and writer warnings. Errors when the source is one merged mesh, or when a
/// spec entry names a mesh or bone that does not exist.
pub fn align_nif(spec: &FitSpec, source: &[u8]) -> Result<(Vec<u8>, Vec<String>), String> {
    let scene = read_scene(source, "")?;
    let is_collision = |n: &SceneNode| n.props.iter().any(|(k, _)| k == SHAPE_PROP);
    let meshes: Vec<usize> = scene.nodes.iter().enumerate().filter(|(_, n)| n.mesh.is_some() && !is_collision(n)).map(|(i, _)| i).collect();
    if meshes.len() < 2 {
        return Err(format!(
            "{}: the NIF has {} mesh; moving parts must already be separate meshes (split the bolt, magazine, trigger, ... in a modelling tool first)",
            spec.new_nif,
            meshes.len()
        ));
    }
    let mut bone_of: HashMap<&str, &'static str> = HashMap::new();
    for part in &spec.parts {
        if !meshes.iter().any(|m| scene.nodes[*m].name == part.mesh) {
            return Err(format!("parts: no mesh named {:?} in {}", part.mesh, spec.new_nif));
        }
        bone_of.insert(&part.mesh, weapon_bone(&part.bone).ok_or(format!("parts: {} is not a Weapon* bone", part.bone))?);
    }
    if let Some(skinned) = meshes.iter().find(|m| scene.nodes[**m].mesh.as_ref().is_some_and(|d| d.skin.is_some())) {
        return Err(format!("{}: skinned weapon meshes are not supported", scene.nodes[*skinned].name));
    }

    let mut world: Vec<Tm> = Vec::with_capacity(scene.nodes.len());
    for node in &scene.nodes {
        world.push(xform::mul(&node.local, &node.parent.map_or(xform::IDENTITY, |p| world[p])));
    }
    let align = spec.align.matrix();
    let pivot = |bone: &str| spec.pivots.get(bone).and_then(|m| m.new).map(Vec3::from_array);

    let Scene { nodes, materials, .. } = scene;
    let mut root_props = nodes[0].props.clone();
    root_props.retain(|(k, _)| k != "nif_type");
    root_props.push(("nif_type".to_string(), "NiNode".to_string()));
    let mut out = vec![SceneNode { name: "WEAPON".to_string(), parent: None, local: xform::IDENTITY, hidden: false, mesh: None, material: None, props: root_props }];

    let mut node_of: HashMap<&'static str, usize> = HashMap::from([("Weapon", 0usize)]);
    let mut world_of: HashMap<&'static str, Vec3> = HashMap::from([("Weapon", pivot("Weapon").unwrap_or(Vec3::ZERO))]);
    for bone in WEAPON_BONES.iter().skip(1) {
        let parent_bone = if bone.starts_with("WeaponMagazineChild") { "WeaponMagazine" } else { "Weapon" };
        let (parent_node, parent_world) = (node_of[parent_bone], world_of[parent_bone]);
        let position = pivot(bone).unwrap_or(parent_world);
        node_of.insert(bone, out.len());
        world_of.insert(bone, position);
        out.push(helper_node(bone, parent_node, at(position - parent_world)));
    }

    let mut warnings = Vec::new();
    for (index, node) in nodes.into_iter().enumerate() {
        let aligned = xform::mul(&world[index], &align);
        let connect = node.props.iter().any(|(k, v)| k == "nif_type" && v == "BSConnectPoint::Parents");
        if is_collision(&node) {
            warnings.push(format!("{}: collision is not carried over; build it again for the new placement", node.name));
        } else if connect {
            out.push(SceneNode { parent: Some(0), local: aligned, ..node });
        } else if node.mesh.is_some() {
            let bone = bone_of.get(node.name.as_str()).copied().unwrap_or("Weapon");
            let local = xform::mul(&aligned, &xform::inverse_rigid(&at(world_of[bone])));
            out.push(SceneNode { parent: Some(node_of[bone]), local, ..node });
        }
    }
    write_scene(&Scene { nodes: out, materials, warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() }).map(|(bytes, mut w)| {
        warnings.append(&mut w);
        (bytes, warnings)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::{NifModel, bounds, point};
    use crate::spec::{Align, Measure, PartBone};

    fn weapons() -> Option<String> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        let dir = format!("{root}/meshes/weapons");
        std::path::Path::new(&dir).join("machinegun/machinegun01.nif").is_file().then_some(dir)
    }

    #[test]
    fn single_mesh_is_a_clear_error_when_extracted() {
        let Some(dir) = weapons() else { return };
        let bytes = std::fs::read(format!("{dir}/machinegun/mgbarrelshort.nif")).unwrap();
        let spec = FitSpec { new_nif: "barrel".into(), ..FitSpec::default() };
        let error = align_nif(&spec, &bytes).unwrap_err();
        assert!(error.contains("separate meshes"), "{error}");
    }

    #[test]
    fn aligned_weapon_lands_on_its_bones_at_the_pivots_when_extracted() {
        let Some(dir) = weapons() else { return };
        let bytes = std::fs::read(format!("{dir}/machinegun/machinegun01.nif")).unwrap();
        let source = NifModel::from_bytes(&bytes).unwrap();
        let mut spec = FitSpec { new_nif: "mg".into(), align: Align { translation: [1.0, 2.0, -3.0], ..Align::default() }, ..FitSpec::default() };
        for part in &source.parts {
            spec.parts.push(PartBone { mesh: part.name.clone(), bone: part.bone.unwrap().to_string() });
        }
        spec.pivots.insert("WeaponBolt".into(), Measure { base: None, new: Some([5.0, 9.0, 6.0]), confidence: 1.0, source: "test".into() });
        let (written, warnings) = align_nif(&spec, &bytes).unwrap();
        let again = NifModel::from_bytes(&written).unwrap();
        assert_eq!(again.parts.len(), source.parts.len(), "{warnings:?}");
        for (a, b) in again.parts.iter().map(|p| (p, source.parts.iter().find(|s| s.name == p.name).unwrap())) {
            assert_eq!(a.bone, b.bone, "{}", a.name);
            let (lo_a, hi_a) = bounds(a.weapon_points());
            let (lo_b, hi_b) = bounds(b.weapon_points());
            let shift = Vec3::new(1.0, 2.0, -3.0);
            assert!((lo_a - lo_b - shift).length() < 0.01 && (hi_a - hi_b - shift).length() < 0.01, "{}: {lo_a} vs {lo_b}", a.name);
        }
        let bolt = again.weapon_nodes.iter().find(|(n, _)| *n == "WeaponBolt").unwrap().1;
        assert!(bolt.abs_diff_eq(Vec3::new(5.0, 9.0, 6.0), 1e-3), "{bolt}");
        assert_eq!(again.weapon_nodes.len(), WEAPON_BONES.len());
        let _ = point(Vec3::ZERO, &xform::IDENTITY);
    }
}
