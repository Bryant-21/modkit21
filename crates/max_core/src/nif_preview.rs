//! Weapon (or any prop) NIF geometry for previewing on a rig. Each mesh is anchored to its nearest
//! ancestor node named like a skeleton bone (`WEAPON` -> `Weapon`, `WeaponMagazineChild1`, ...), the
//! way the game drives weapon parts from the actor's Weapon* bones.

use havok_native::animation::parsers::SkeletonRecord;

use crate::nif_import::read_scene;
use crate::xform::{self, Tm};

pub struct PreviewMesh {
    pub name: String,
    pub bone: usize,
    pub local: Tm,
    pub vertices: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
}

/// Meshes of a NIF anchored to `skeleton` bones; geometry above any bone-named node hangs off
/// `Weapon` (or the root bone when the skeleton has none). Returns the meshes and warnings.
pub fn load_preview(bytes: &[u8], skeleton: &SkeletonRecord) -> Result<(Vec<PreviewMesh>, Vec<String>), String> {
    let scene = read_scene(bytes, "")?;
    let fallback = skeleton.bone_names.iter().position(|b| b == "Weapon").unwrap_or(0);
    let mut anchors: Vec<(usize, Tm)> = Vec::with_capacity(scene.nodes.len());
    let mut meshes = Vec::new();
    for node in scene.nodes {
        let inherited = node.parent.map_or((fallback, xform::IDENTITY), |p| anchors[p]);
        let anchor = match skeleton.bone_names.iter().position(|b| b.eq_ignore_ascii_case(&node.name)) {
            // The node *is* the bone: the rig supplies its transform.
            Some(bone) => (bone, xform::IDENTITY),
            None => (inherited.0, xform::mul(&node.local, &inherited.1)),
        };
        anchors.push(anchor);
        let collision = node.props.iter().any(|(k, _)| k == crate::nif_collision::SHAPE_PROP);
        if let Some(mesh) = node.mesh.filter(|_| !collision) {
            meshes.push(PreviewMesh { name: node.name, bone: anchor.0, local: anchor.1, vertices: mesh.vertices, uvs: mesh.uvs, triangles: mesh.triangles });
        }
    }
    if meshes.is_empty() {
        return Err("the NIF has no meshes".into());
    }
    Ok((meshes, scene.warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pistol_parts_follow_their_weapon_bones_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_default();
        let nif = format!("{root}/Meshes/Weapons/44/44.nif");
        if !std::path::Path::new(&nif).exists() {
            return;
        }
        let skeleton = crate::load_skeleton(&format!("{root}/Meshes/Actors/Character/CharacterAssets/skeleton.hkx")).unwrap();
        let (meshes, _) = load_preview(&std::fs::read(&nif).unwrap(), &skeleton.record).unwrap();
        let bone_of = |mesh: &str| {
            let m = meshes.iter().find(|m| m.name.starts_with(mesh)).unwrap_or_else(|| panic!("{mesh} missing"));
            skeleton.record.bone_names[m.bone].as_str()
        };
        assert_eq!(bone_of("44MagnumCylinder"), "WeaponMagazineChild1");
        assert_eq!(bone_of("44MagnumReceiver"), "Weapon");
        assert!(meshes.iter().all(|m| m.uvs.len() == m.vertices.len()));
    }
}
