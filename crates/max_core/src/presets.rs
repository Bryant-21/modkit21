//! BGS export presets as data. The BGS Max 2013 plugin's presets are its `PE *.script` files
//! (`plugins/BGS/Scripts`): an ordered list of processing plug-ins ending in the NIF exporter. Each row here records
//! which of those steps the preset runs, for the ones that change what our exporter writes. A preset is applied to
//! the scene right before it is written; no preset = export as is.

use nif_core_native::model::{NifFile, NifValue};

use crate::nif_import::Scene;

/// BSFadeNodes. Recorded only: shipped FO4 meshes hold no BSFadeNode (0 of the 43,123 loose vanilla NIFs), so
/// roots are written as NiNode.
pub const FADE: u32 = 1 << 0;
/// BSLeafAnimNodes: BSLeafAnimNode nodes are kept (without it, NiNode).
pub const LEAF_ANIM: u32 = 1 << 1;
/// BSHavokProcess: collision and constraints are exported.
pub const HAVOK: u32 = 1 << 2;
/// BSSequenceMaker: embedded animation (controller sequences) is exported.
pub const SEQUENCES: u32 = 1 << 3;
/// ExtraData: string/integer/float extra data from user props.
pub const EXTRA: u32 = 1 << 4;
/// BSBehaviorGraph: BSBehaviorGraphExtraData.
pub const BEHAVIOR: u32 = 1 << 5;
/// BSDismemSkin: segments (BSSubIndexTriShape); without it shapes are BSTriShape.
pub const DISMEMBER: u32 = 1 << 6;
/// KillHidden: hidden nodes are not exported (skin bones are kept).
pub const KILL_HIDDEN: u32 = 1 << 7;
/// BethsoftProcessPlugin TES4AnimFlags=TRUE: the BSX flags block is written.
pub const ANIM_FLAGS: u32 = 1 << 8;
/// BethsoftSkinSkelExport (TES4Skel on, TES4Skin off) instead of the NIF exporter: nodes only.
pub const SKELETON: u32 = 1 << 10;
/// Vanilla FaceGenData rules: unnamed NiNode root (flags 0x400E) without extra data, texture paths
/// without the `textures\` prefix (`facegen_rules`), and the `facegen` module's structure.
pub const FACEGEN: u32 = 1 << 11;
/// BSOrderedNodes: `OrderedRenderingNode*` nodes become BSOrderedNode (`preset_steps`, as the rest below).
pub const ORDERED: u32 = 1 << 12;
/// BSMultiBoundNodes: `Multibound*` meshes become the multibound of a BSMultiBoundNode parent.
pub const MULTIBOUND: u32 = 1 << 13;
/// BSRenderOrder: children are written by their Render Order modifier (`mc_export_preset_render_order`).
pub const RENDER_ORDER: u32 = 1 << 14;
/// BSDestructionNodes: `AddOnNode*`, `DamageStage*`, `BlastNode*` node names become those blocks.
pub const DESTRUCTION: u32 = 1 << 15;
/// AddOnPart: `ParentAttachment` user prop -> root `Prn`.
pub const ADDON: u32 = 1 << 16;
/// BSBoneLOD: `BSBoneLOD#` user props -> root BSBoneLODExtraData.
pub const BONE_LOD: u32 = 1 << 17;
/// BSTreeNodes: the root is a BSTreeNode with its trunk and branch bone lists.
pub const TREE: u32 = 1 << 18;
/// BSProjectileSceneOrder: `Projectile*`/`Tracer*` nodes first among their siblings.
pub const PROJECTILE: u32 = 1 << 19;
/// MeshLOD: `MeshLODLevel`-tagged sibling shapes merge into one BSMeshLODTriShape.
pub const MESH_LOD: u32 = 1 << 20;

pub struct Preset {
    pub name: &'static str,
    pub steps: u32,
}

const WEAPON: u32 = FADE | LEAF_ANIM | HAVOK | EXTRA | BEHAVIOR | KILL_HIDDEN | ANIM_FLAGS | ORDERED | MULTIBOUND | RENDER_ORDER | DESTRUCTION;
const FACEGEN_SKINNED: u32 = EXTRA | KILL_HIDDEN | FACEGEN;

/// Every BGS preset that writes a NIF (the two particle masters and the pose arrays write none).
pub const PRESETS: &[Preset] = &[
    Preset { name: "Add-On Geometry", steps: HAVOK | EXTRA | KILL_HIDDEN | ANIM_FLAGS | ORDERED | MULTIBOUND | ADDON },
    Preset { name: "Add-On Geometry (Dangly)", steps: HAVOK | EXTRA | KILL_HIDDEN | ANIM_FLAGS | ORDERED | MULTIBOUND | ADDON },
    Preset { name: "Anim", steps: FADE | LEAF_ANIM | HAVOK | SEQUENCES | EXTRA | BEHAVIOR | ANIM_FLAGS | ORDERED | MULTIBOUND | RENDER_ORDER | DESTRUCTION },
    Preset { name: "Anim - No FadeNode", steps: HAVOK | SEQUENCES | EXTRA | BEHAVIOR | ANIM_FLAGS | ORDERED | MULTIBOUND | RENDER_ORDER | DESTRUCTION },
    Preset { name: "Camera", steps: FADE },
    Preset { name: "Camera - No FadeNode", steps: 0 },
    Preset { name: "FaceGen Head (Dismem)", steps: DISMEMBER | EXTRA | KILL_HIDDEN | FACEGEN },
    Preset { name: "FaceGen Skinned", steps: FACEGEN_SKINNED },
    Preset { name: "FaceGen Skinned (Dismem)", steps: FACEGEN_SKINNED | DISMEMBER },
    Preset { name: "FaceGen Skinned (Morph)", steps: EXTRA | KILL_HIDDEN | FACEGEN },
    Preset { name: "FaceGen Skinned (NoVertSplits)", steps: FACEGEN_SKINNED },
    Preset { name: "Morphing Add-On Geometry", steps: HAVOK | EXTRA | KILL_HIDDEN | ADDON },
    Preset { name: "Morphing Static Geometry", steps: FADE | LEAF_ANIM | HAVOK | SEQUENCES | EXTRA | KILL_HIDDEN | RENDER_ORDER | ADDON },
    Preset { name: "Projectile", steps: WEAPON | PROJECTILE },
    Preset { name: "Skeleton", steps: FADE | HAVOK | KILL_HIDDEN | SKELETON | ORDERED | MULTIBOUND | BONE_LOD },
    Preset { name: "Skeleton (1stP)", steps: FADE | KILL_HIDDEN | SKELETON | ORDERED | MULTIBOUND | BONE_LOD },
    Preset { name: "Skin Anim", steps: SEQUENCES | EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skin Anim Ragdoll", steps: HAVOK | SEQUENCES | EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skin Anim MBH Ragdoll", steps: HAVOK | SEQUENCES | EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skin MBH", steps: EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skin MBH Ragdoll", steps: HAVOK | EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skinned Geometry", steps: EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skinned Geometry (1stPersonDismem)", steps: DISMEMBER | EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skinned Geometry (Dismem)", steps: DISMEMBER | EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skinned Geometry (EyeReflect)", steps: EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skinned Geometry Anim (Dismem)", steps: DISMEMBER | SEQUENCES | EXTRA | BEHAVIOR | KILL_HIDDEN },
    Preset { name: "Skinned Tree Geometry", steps: FADE | LEAF_ANIM | HAVOK | EXTRA | BEHAVIOR | KILL_HIDDEN | MULTIBOUND | TREE | MESH_LOD },
    Preset { name: "Sky", steps: HAVOK | EXTRA | KILL_HIDDEN | ANIM_FLAGS | ORDERED | MULTIBOUND | RENDER_ORDER | DESTRUCTION },
    Preset { name: "Static Art", steps: WEAPON | MESH_LOD },
    Preset { name: "Terrain Effect", steps: HAVOK | SEQUENCES | EXTRA | BEHAVIOR | KILL_HIDDEN | ORDERED | RENDER_ORDER },
    Preset { name: "Weapon", steps: WEAPON | ADDON },
    Preset { name: "Weapon - Skinned", steps: WEAPON | ADDON },
    Preset { name: "Weapon Anim", steps: WEAPON | SEQUENCES | ADDON },
    Preset { name: "Weapon Anim Skinned", steps: WEAPON | SEQUENCES | ADDON },
];

pub fn find(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

fn prop<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

const PRESET_PROP: &str = "export_preset";

/// Drops the marked nodes and everything under them, remapping parents, skin bones and tracks.
pub(crate) fn remove_nodes(scene: &mut Scene, mut remove: Vec<bool>) {
    for i in 0..scene.nodes.len() {
        if let Some(p) = scene.nodes[i].parent {
            remove[i] |= remove[p];
        }
    }
    let mut new_index = vec![None; remove.len()];
    let mut next = 0;
    for (i, gone) in remove.iter().enumerate() {
        if !gone {
            new_index[i] = Some(next);
            next += 1;
        }
    }
    let mut i = 0;
    scene.nodes.retain(|_| {
        i += 1;
        !remove[i - 1]
    });
    for node in &mut scene.nodes {
        node.parent = node.parent.and_then(|p| new_index[p]);
        if let Some(skin) = node.mesh.as_mut().and_then(|m| m.skin.as_mut()) {
            skin.bones = skin.bones.iter().map(|&b| new_index[b].expect("skin bones are kept")).collect();
        }
    }
    for sequence in &mut scene.sequences {
        sequence.tracks.retain(|t| new_index[t.node].is_some());
        for track in &mut sequence.tracks {
            track.node = new_index[track.node].expect("retained");
        }
    }
}

pub fn apply(scene: &mut Scene, preset: &Preset) {
    let has = |step: u32| preset.steps & step != 0;
    if scene.nodes.is_empty() {
        return;
    }
    crate::preset_steps::apply(scene, preset.steps);
    let root = &mut scene.nodes[0];
    let root_type = match prop(&root.props, "nif_type") {
        Some("BSLeafAnimNode") if has(LEAF_ANIM) => "BSLeafAnimNode",
        Some("BSTreeNode") if has(TREE) => "BSTreeNode",
        Some("BSMultiBoundNode") if has(MULTIBOUND) => "BSMultiBoundNode",
        _ => "NiNode",
    };
    root.props.retain(|(k, _)| k != "nif_type" && k != PRESET_PROP);
    root.props.push(("nif_type".into(), root_type.into()));
    root.props.push((PRESET_PROP.into(), preset.name.into()));
    if has(FACEGEN) {
        // Vanilla facegeom roots: unnamed NiNode, flags 0x400E, no extra data at all.
        root.name.clear();
        root.props.retain(|(k, _)| k != "nif_flags" && !k.starts_with("extra:"));
        root.props.push(("nif_flags".into(), "16398".into()));
    }
    let collision = scene.nodes.iter().any(|n| prop(&n.props, crate::nif_collision::SHAPE_PROP).is_some());
    let root = &mut scene.nodes[0];
    if has(ANIM_FLAGS) {
        // The BSX block is computed, not only kept: Havok follows the collision written.
        let key = root.props.iter().position(|(k, _)| k.starts_with("extra:BSXFlags")).unwrap_or_else(|| {
            root.props.push(("extra:BSXFlags:BSX".into(), "0".into()));
            root.props.len() - 1
        });
        let flags = root.props[key].1.parse::<u64>().unwrap_or(0);
        root.props[key].1 = (if collision && has(HAVOK) { flags | 2 } else { flags & !2 }).to_string();
    }
    for (index, node) in scene.nodes.iter_mut().enumerate() {
        if index > 0 && !has(LEAF_ANIM) && prop(&node.props, "nif_type") == Some("BSLeafAnimNode") {
            node.props.retain(|(k, _)| k != "nif_type");
            node.props.push(("nif_type".into(), "NiNode".into()));
        }
        node.props.retain(|(key, _)| {
            let kind = key.strip_prefix("extra:").map(|rest| rest.rsplit_once(':').map_or(rest, |(k, _)| k));
            match kind {
                Some("NiStringExtraData" | "NiIntegerExtraData" | "NiFloatExtraData") => has(EXTRA),
                Some("BSBehaviorGraphExtraData") => has(BEHAVIOR),
                Some("BSXFlags") => has(ANIM_FLAGS),
                _ => !(key.starts_with("segment_") && !has(DISMEMBER | FACEGEN)),
            }
        });
        if let Some(mesh) = node.mesh.as_mut() {
            if !has(DISMEMBER | FACEGEN) {
                mesh.triangle_parts.clear();
            }
        }
    }
    if !has(SEQUENCES) {
        scene.sequences.clear();
    }
    let bones: std::collections::HashSet<usize> = scene.nodes.iter().filter_map(|n| n.mesh.as_ref()?.skin.as_ref()).flat_map(|s| s.bones.iter().copied()).collect();
    let remove = scene
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let collision = n.props.iter().any(|(k, _)| k == crate::nif_collision::SHAPE_PROP || k == crate::nif_collision::CONSTRAINT_PROP);
            let geometry = n.mesh.is_some() && !collision;
            // Vanilla facegeom ships hidden shapes (beard hairlines), so FaceGen keeps them.
            let kept = bones.contains(&i) || (geometry && has(FACEGEN));
            i > 0 && ((collision && !has(HAVOK)) || (geometry && has(SKELETON)) || (n.hidden && has(KILL_HIDDEN) && !kept))
        })
        .collect();
    remove_nodes(scene, remove);
    if has(FACEGEN) {
        crate::facegen::regroup(scene);
    }
}

pub(crate) fn applied(scene: &Scene) -> Option<&'static Preset> {
    scene.nodes.first().and_then(|r| prop(&r.props, PRESET_PROP)).and_then(find)
}

/// NIF-level rules of the preset named in the root's props, on the written blocks.
pub fn finish(nif: &mut NifFile, scene: &Scene) {
    let Some(preset) = applied(scene) else { return };
    if preset.steps & FACEGEN != 0 {
        facegen_rules(nif);
    }
}

/// Vanilla FaceGenData: texture paths without the `textures\` prefix.
fn facegen_rules(nif: &mut NifFile) {
    let strip = |s: &str| {
        let lower = s.to_lowercase();
        if lower.starts_with("textures\\") || lower.starts_with("textures/") { s[9..].to_string() } else { s.to_string() }
    };
    for block in &mut nif.blocks {
        if block.type_name == "BSShaderTextureSet" {
            if let Some(NifValue::Array(textures)) = block.fields.get_mut("Textures") {
                for t in textures.iter_mut() {
                    if let NifValue::String(s) = t {
                        *s = strip(s);
                    }
                }
            }
        }
        for field in ["Source Texture", "Greyscale Texture", "Env Map Texture", "Normal Texture", "Env Mask Texture"] {
            if let Some(NifValue::String(s)) = block.fields.get_mut(field) {
                *s = strip(s);
            }
        }
    }
}

/// Applies the named preset to everything added to `export` so far ("" = none); 0 for an unknown name.
///
/// # Safety
/// `export` live; `preset` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_preset(export: *mut crate::McExport, preset: *const std::ffi::c_char) -> i32 {
    let name = unsafe { std::ffi::CStr::from_ptr(preset) }.to_string_lossy();
    if name.trim().is_empty() {
        return 1;
    }
    match find(&name) {
        Some(preset) => {
            apply(&mut unsafe { &mut *export }.scene, preset);
            1
        }
        None => {
            crate::set_error(format!("unknown export preset '{name}'"));
            0
        }
    }
}

/// 1 when the named preset writes children by their Render Order modifier ("" = no preset: yes).
///
/// # Safety
/// `preset` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_preset_render_order(preset: *const std::ffi::c_char) -> i32 {
    let name = unsafe { std::ffi::CStr::from_ptr(preset) }.to_string_lossy();
    find(&name).is_none_or(|p| p.steps & RENDER_ORDER != 0) as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn mc_export_preset_names() -> *const std::ffi::c_char {
    static NAMES: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| std::ffi::CString::new(PRESETS.iter().map(|p| p.name).collect::<Vec<_>>().join("\n")).unwrap_or_default()).as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::nif_import::{MeshData, SceneMaterial, SceneNode};

    fn node(name: &str, parent: Option<usize>, props: &[(&str, &str)]) -> SceneNode {
        SceneNode {
            name: name.into(),
            parent,
            local: crate::xform::IDENTITY,
            hidden: false,
            mesh: None,
            material: None,
            props: props.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    fn triangle() -> MeshData {
        MeshData {
            vertices: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]],
            colors: vec![[1.0, 0.5, 0.5, 1.0]; 3],
            triangles: vec![[0, 1, 2]],
            ..Default::default()
        }
    }

    /// Root (NiNode, BSX 0x80 + extra data), a shape with colours and segments, a hidden marker,
    /// a hidden skin bone, a collision proxy and one sequence.
    fn sample() -> Scene {
        let mut nodes = vec![
            node(
                "Root",
                None,
                &[
                    ("nif_type", "BSFadeNode"),
                    ("extra:BSXFlags:BSX", "128"),
                    ("extra:NiStringExtraData:Prn", "WEAPON"),
                    ("extra:BSBehaviorGraphExtraData:BGED", "Weapons\\x.hkx;0"),
                ],
            ),
            node("Shape", Some(0), &[("segment_parts", "0,4294967295")]),
            node("Marker", Some(0), &[]),
            node("Bone", Some(0), &[]),
            node("Shape:Collision", Some(0), &[("collision_shape", "polytope"), ("collision_layer", "WEAPON")]),
        ];
        let mut mesh = triangle();
        mesh.triangle_parts = vec![0];
        mesh.skin = Some(crate::nif_import::Skin { bones: vec![3], bind: vec![crate::xform::IDENTITY], indices: vec![[0; 4]; 3], weights: vec![[1.0, 0.0, 0.0, 0.0]; 3] });
        nodes[1].mesh = Some(mesh);
        nodes[1].material = Some(0);
        nodes[2].hidden = true;
        nodes[3].hidden = true;
        nodes[4].mesh = Some(MeshData { colors: Vec::new(), ..triangle() });
        let mut material = SceneMaterial::named("Shape".into());
        material.diffuse = "textures\\actors\\character\\head_d.dds".into();
        material.normal = "textures\\actors\\character\\head_n.dds".into();
        let track = crate::nif_anim::Track { node: 3, frames: vec![crate::xform::IDENTITY; 2] };
        let sequence = crate::nif_anim::Sequence { name: "Idle".into(), cycle: 0, start: 0.0, stop: 1.0, text_keys: vec![(0.0, "start".into()), (1.0, "end".into())], tracks: vec![track] };
        Scene { nodes, materials: vec![material], warnings: Vec::new(), sequences: vec![sequence], lone: Vec::new() }
    }

    fn names(scene: &Scene) -> Vec<&str> {
        scene.nodes.iter().map(|n| n.name.as_str()).collect()
    }

    fn has_prop(n: &SceneNode, key: &str) -> bool {
        n.props.iter().any(|(k, _)| k.starts_with(key))
    }

    fn applied(name: &str) -> Scene {
        let mut scene = sample();
        apply(&mut scene, find(name).unwrap());
        scene
    }

    #[test]
    fn weapon_preset_fades_the_root_keeps_havok_and_drops_what_it_has_no_step_for() {
        let scene = applied("Weapon");
        let root = &scene.nodes[0];
        assert_eq!(prop(&root.props, "nif_type"), Some("NiNode"), "vanilla FO4 ships no BSFadeNode");
        assert_eq!(prop(&root.props, "extra:BSXFlags:BSX"), Some("130"), "Havok follows the collision proxy");
        assert!(has_prop(root, "extra:NiStringExtraData") && has_prop(root, "extra:BSBehaviorGraphExtraData"));
        assert_eq!(names(&scene), ["Root", "Shape", "Bone", "Shape:Collision"], "hidden marker killed, hidden skin bone kept");
        assert!(scene.sequences.is_empty(), "no BSSequenceMaker step");
        let shape = &scene.nodes[1];
        assert!(!has_prop(shape, "segment_parts") && shape.mesh.as_ref().unwrap().triangle_parts.is_empty(), "no BSDismemSkin step");
        assert_eq!(shape.mesh.as_ref().unwrap().skin.as_ref().unwrap().bones, [2], "skin bones remapped");
        assert_eq!(shape.mesh.as_ref().unwrap().colors.len(), 3);
        let mut leaf = sample();
        leaf.nodes[0].props[0].1 = "BSLeafAnimNode".into();
        apply(&mut leaf, find("Static Art").unwrap());
        assert_eq!(prop(&leaf.nodes[0].props, "nif_type"), Some("BSLeafAnimNode"));
        apply(&mut leaf, find("Skinned Geometry").unwrap());
        assert_eq!(prop(&leaf.nodes[0].props, "nif_type"), Some("NiNode"), "no BSLeafAnimNodes step");
        let anim = applied("Weapon Anim");
        assert_eq!(anim.sequences[0].tracks[0].node, 2, "tracks remapped");
    }

    #[test]
    fn facegen_preset_strips_colours_and_texture_prefixes() {
        let mut scene = applied("FaceGen Skinned");
        assert_eq!(scene.nodes[1].mesh.as_ref().unwrap().colors.len(), 3, "vanilla facegeom keeps vertex colours");
        let root = &scene.nodes[0];
        assert_eq!((root.name.as_str(), prop(&root.props, "nif_type"), prop(&root.props, "nif_flags")), ("", Some("NiNode"), Some("16398")));
        assert!(!has_prop(root, "extra:"), "facegeom roots carry no extra data");
        scene.nodes[1].props.clear();
        let (bytes, _) = crate::nif_export::write_scene(&scene).unwrap();
        let nif = NifFile::from_bytes(&bytes, None).unwrap();
        let set = nif.blocks.iter().find(|b| b.type_name == "BSShaderTextureSet").unwrap();
        let textures = crate::nif_import::array(set.get_field("Textures"));
        assert_eq!(textures[0], NifValue::String("actors\\character\\head_d.dds".into()));
        assert_eq!(textures[1], NifValue::String("actors\\character\\head_n.dds".into()));
        let mut plain = sample();
        plain.nodes.pop();
        let (bytes, _) = crate::nif_export::write_scene(&plain).unwrap();
        let nif = NifFile::from_bytes(&bytes, None).unwrap();
        let set = nif.blocks.iter().find(|b| b.type_name == "BSShaderTextureSet").unwrap();
        assert_eq!(crate::nif_import::array(set.get_field("Textures"))[0], NifValue::String("textures\\actors\\character\\head_d.dds".into()));
    }

    #[test]
    fn export_abi_rejects_unknown_presets() {
        let export = crate::mc_export_begin();
        let name = std::ffi::CString::new("Not A Preset").unwrap();
        assert_eq!(unsafe { mc_export_preset(export, name.as_ptr()) }, 0);
        let none = std::ffi::CString::new("").unwrap();
        assert_eq!(unsafe { mc_export_preset(export, none.as_ptr()) }, 1);
        unsafe { crate::mc_export_free(export) };
        let names = unsafe { std::ffi::CStr::from_ptr(mc_export_preset_names()) }.to_string_lossy().into_owned();
        assert_eq!(names.lines().count(), PRESETS.len());
    }
}
