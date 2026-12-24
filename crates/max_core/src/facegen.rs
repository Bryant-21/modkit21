//! Vanilla FaceGenData structure, measured on the 1,510 vanilla `facegeom` NIFs: every shape is a
//! BSSubIndexTriShape under one `BSFaceGenNiNodeSkinned` NiNode (the root's last child), every
//! other node (the skin bones) sits directly under the root, and shaders are inline (no name).

use std::collections::HashSet;

use crate::nif_import::{SEGMENT_PARTS, Scene, SceneNode};
use crate::xform::{self, IDENTITY, Tm};

pub const GROUP: &str = "BSFaceGenNiNodeSkinned";
/// The smallest vanilla layout: an empty segment 0, then segment 1 holding every triangle.
const SEGMENTS: &str = "0,4294967295;1,4294967295";

fn root_space(scene: &Scene, i: usize, memo: &mut [Option<Tm>]) -> Tm {
    if let Some(tm) = memo[i] {
        return tm;
    }
    let tm = match scene.nodes[i].parent {
        Some(p) if i > 0 => xform::mul(&scene.nodes[i].local, &root_space(scene, p, memo)),
        _ => IDENTITY,
    };
    memo[i] = Some(tm);
    tm
}

/// Shapes under the group, everything else flat under the root (root-space transforms kept), and
/// a segment for each shape that has none.
pub fn regroup(scene: &mut Scene) {
    let group = scene.nodes.iter().position(|n| n.name == GROUP && n.mesh.is_none()).unwrap_or_else(|| {
        scene.nodes.push(SceneNode {
            name: GROUP.into(),
            parent: Some(0),
            local: IDENTITY,
            hidden: false,
            mesh: None,
            material: None,
            props: vec![("nif_type".into(), "NiNode".into())],
        });
        scene.nodes.len() - 1
    });
    let mut memo = vec![None; scene.nodes.len()];
    let space: Vec<Tm> = (0..scene.nodes.len()).map(|i| root_space(scene, i, &mut memo)).collect();
    for (i, node) in scene.nodes.iter_mut().enumerate().skip(1) {
        let shape = node.mesh.is_some();
        node.parent = Some(if shape { group } else { 0 });
        node.local = if i == group { IDENTITY } else { space[i] };
        let Some(mesh) = node.mesh.as_mut() else { continue };
        if !node.props.iter().any(|(k, _)| k.starts_with("segment_")) || mesh.triangle_parts.len() != mesh.triangles.len() {
            node.props.retain(|(k, _)| !k.starts_with("segment_"));
            node.props.push((SEGMENT_PARTS.into(), SEGMENTS.into()));
            mesh.triangle_parts = vec![1; mesh.triangles.len()];
        }
    }
}

/// Inlines each shape's `.bgsm`/`.bgem` (its values, already read into `fields`) and drops the
/// name. Runs after the material files are read; a material that could not be read keeps its link.
pub fn inline_materials(scene: &mut Scene, warnings: &mut Vec<String>) {
    if !crate::presets::applied(scene).is_some_and(|p| p.steps & crate::presets::FACEGEN != 0) {
        return;
    }
    let used: HashSet<usize> = scene.nodes.iter().filter(|n| n.mesh.is_some()).filter_map(|n| n.material).collect();
    for (index, material) in scene.materials.iter_mut().enumerate() {
        if !used.contains(&index) || crate::material::material_relative(&material.name).is_none() {
            continue;
        }
        if material.fields.is_some() {
            material.inline.get_or_insert_with(|| crate::inline_material::Inline { leaves: Vec::new() });
            material.name.clear();
        } else {
            warnings.push(format!("{}: material not found, so the FaceGen shader keeps the link instead of inline values", material.name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::{MeshData, SceneMaterial, Skin, array, link, number, text};
    use nif_core_native::model::{NifFile, NifValue};

    fn node(name: &str, parent: Option<usize>, local: Tm) -> SceneNode {
        SceneNode { name: name.into(), parent, local, hidden: false, mesh: None, material: None, props: Vec::new() }
    }

    fn moved(z: f64) -> Tm {
        let mut tm = IDENTITY;
        tm[3] = [0.0, 0.0, z];
        tm
    }

    /// A Max-authored head: shape and bone nested under a body node, no segments, a linked material.
    fn authored() -> Scene {
        let mut head = node("Head", Some(1), moved(5.0));
        head.mesh = Some(MeshData {
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0]; 3],
            triangles: vec![[0, 1, 2]],
            skin: Some(Skin { bones: vec![3], bind: vec![IDENTITY], indices: vec![[0; 4]; 3], weights: vec![[1.0, 0.0, 0.0, 0.0]; 3] }),
            ..Default::default()
        });
        head.material = Some(0);
        let nodes = vec![node("Root", None, IDENTITY), node("Body", Some(0), moved(100.0)), head, node("HEAD", Some(1), moved(20.0))];
        let mut material = SceneMaterial::named("Materials\\Actors\\Character\\BaseHumanMale\\BaseMaleHead.bgsm".into());
        material.fields = Some(crate::material::Material::new(false, 2));
        Scene { nodes, materials: vec![material], warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() }
    }

    fn write(scene: &mut Scene) -> NifFile {
        let mut warnings = Vec::new();
        inline_materials(scene, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        let (bytes, _) = crate::nif_export::write_scene(scene).unwrap();
        NifFile::from_bytes(&bytes, None).unwrap()
    }

    /// (type, name) of the root's children, and per grouped shape (name, type, segments, shader name).
    #[allow(clippy::type_complexity)]
    fn structure(nif: &NifFile) -> (Vec<(String, String)>, Vec<(String, String, f64, String)>) {
        let children = |b: usize| array(nif.blocks[b].get_field("Children")).iter().filter_map(|c| link(Some(c))).collect::<Vec<_>>();
        let top = children(0).into_iter().map(|c| (nif.blocks[c].type_name.clone(), text(&nif.blocks[c], "Name").to_string())).collect();
        let group = children(0).into_iter().find(|&c| text(&nif.blocks[c], "Name") == GROUP).expect("group node");
        let shapes = children(group)
            .into_iter()
            .map(|c| {
                let b = &nif.blocks[c];
                let shader = link(b.get_field("Shader Property")).map_or(String::new(), |s| text(&nif.blocks[s], "Name").to_string());
                (text(b, "Name").to_string(), b.type_name.clone(), number(b.get_field("Num Segments"), 0.0), shader)
            })
            .collect();
        (top, shapes)
    }

    #[test]
    fn facegen_preset_regroups_segments_and_inlines_an_authored_head() {
        let mut scene = authored();
        crate::presets::apply(&mut scene, crate::presets::find("FaceGen Skinned").unwrap());
        let parent = |name: &str| scene.nodes.iter().find(|n| n.name == name).and_then(|n| n.parent).map(|p| scene.nodes[p].name.as_str());
        assert_eq!([parent("Body"), parent("HEAD"), parent(GROUP), parent("Head")], [Some(""), Some(""), Some(""), Some(GROUP)]);
        let head = scene.nodes.iter().find(|n| n.name == "Head").unwrap();
        assert_eq!(head.local[3], [0.0, 0.0, 105.0], "root-space transform kept");
        assert_eq!(scene.nodes.iter().find(|n| n.name == "HEAD").unwrap().local[3], [0.0, 0.0, 120.0]);
        assert!(head.props.iter().any(|(k, v)| k == SEGMENT_PARTS && v == SEGMENTS));
        assert_eq!(head.mesh.as_ref().unwrap().triangle_parts, [1]);
        let nif = write(&mut scene);
        assert_eq!((nif.blocks[0].type_name.as_str(), text(&nif.blocks[0], "Name"), number(nif.blocks[0].get_field("Flags"), 0.0)), ("NiNode", "", 16398.0));
        let (top, shapes) = structure(&nif);
        assert_eq!(top.last().unwrap(), &("NiNode".to_string(), GROUP.to_string()), "the group is the root's last child");
        assert_eq!(shapes, [("Head".to_string(), "BSSubIndexTriShape".to_string(), 2.0, String::new())]);
        assert_eq!(scene.materials[0].name, "", "the shader is inline");
        let mut unread = authored();
        unread.materials[0].fields = None;
        crate::presets::apply(&mut unread, crate::presets::find("FaceGen Skinned").unwrap());
        let mut warnings = Vec::new();
        inline_materials(&mut unread, &mut warnings);
        assert_eq!(warnings.len(), 1);
        assert!(unread.materials[0].name.ends_with(".bgsm"));
        let mut weapon = authored();
        crate::presets::apply(&mut weapon, crate::presets::find("Weapon").unwrap());
        inline_materials(&mut weapon, &mut warnings);
        assert!(weapon.materials[0].name.ends_with(".bgsm") && weapon.nodes.iter().all(|n| n.name != GROUP));
    }

    /// Vanilla facegeom imported and exported with the FaceGen preset keeps the vanilla structure.
    #[test]
    fn vanilla_facegen_round_trips_with_the_facegen_preset_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let dir = std::path::Path::new(&root).join("Meshes/Actors/Character/FaceGenData/FaceGeom");
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().flat_map(|plugin| std::fs::read_dir(plugin.path()).unwrap().flatten().map(|e| e.path())).collect();
        files.sort();
        let files: Vec<_> = files.into_iter().step_by(20).collect();
        assert!(files.len() > 10);
        for path in files {
            let bytes = std::fs::read(&path).unwrap();
            let vanilla = NifFile::from_bytes(&bytes, None).unwrap();
            let mut scene = crate::nif_import::read_scene(&bytes, "").unwrap();
            crate::presets::apply(&mut scene, crate::presets::find("FaceGen Skinned").unwrap());
            let exported = write(&mut scene);
            let at = path.display();
            assert_eq!(structure(&exported), structure(&vanilla), "{at}");
            assert_eq!((text(&exported.blocks[0], "Name"), number(exported.blocks[0].get_field("Flags"), 0.0)), ("", 16398.0), "{at}");
            let totals = |nif: &NifFile| nif.blocks.iter().filter(|b| b.type_name == "BSSubIndexTriShape").map(|b| number(b.get_field("Total Segments"), 0.0)).collect::<Vec<_>>();
            assert_eq!(totals(&exported), totals(&vanilla), "{at}: sub-segments");
            assert!(exported.blocks.iter().all(|b| !matches!(b.get_field("Name"), Some(NifValue::String(s)) if s.to_lowercase().ends_with(".bgsm"))), "{at}");
        }
    }
}
