//! The BGS export presets' name-convention and LOD steps (`presets.rs` runs the rest). They work on
//! what the plugin's own conventions leave in the scene: a node named by the BGS convention becomes
//! its special block type here unless an import already typed it. Evidence for each rule is in the
//! tests below.

use std::collections::BTreeMap;

use crate::nif_import::{MeshData, Scene, SceneNode};
use crate::presets::{ADDON, BONE_LOD, DESTRUCTION, MESH_LOD, MULTIBOUND, ORDERED, PROJECTILE, TREE};
use crate::xform::Tm;

fn prop<'a>(node: &'a SceneNode, key: &str) -> Option<&'a str> {
    node.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn set_prop(node: &mut SceneNode, key: &str, value: String) {
    node.props.retain(|(k, _)| k != key);
    node.props.push((key.to_string(), value));
}

fn starts_with_ignore_case(name: &str, prefix: &str) -> bool {
    name.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

fn untyped(node: &SceneNode) -> bool {
    node.mesh.is_none() && matches!(prop(node, "nif_type"), None | Some("NiNode"))
}

/// BSOrderedNodes / BSDestructionNodes: name prefix (`_strnicmp`) -> block type. BSDestructionNodes
/// also makes BSDebrisNode from "DebrisNode"; no vanilla FO4 NIF holds one, so it stays a NiNode.
fn typed_by_name(node: &mut SceneNode, steps: u32) {
    if !untyped(node) {
        return;
    }
    let rules: [(u32, &str, &str); 4] = [
        (ORDERED, "OrderedRenderingNode", "BSOrderedNode"),
        (DESTRUCTION, "AddOnNode", "BSValueNode"),
        (DESTRUCTION, "DamageStage", "BSDamageStage"),
        (DESTRUCTION, "BlastNode", "BSBlastNode"),
    ];
    for (step, prefix, block) in rules {
        if steps & step != 0 && starts_with_ignore_case(&node.name, prefix) {
            set_prop(node, "nif_type", block.to_string());
            if block == "BSValueNode" {
                // AddOnNode<digits>[@#...]: vanilla pads the digits ("AddOnNode06") and BSValueNode.Value is their number.
                let digits: String = node.name[prefix.len()..].chars().take_while(char::is_ascii_digit).collect();
                set_prop(node, "value", digits.parse::<u64>().unwrap_or(0).to_string());
            }
            return;
        }
    }
}

/// AddOnPart: the `ParentAttachment` user prop becomes the root's `Prn`; the Scene tab's `Prn` wins.
fn parent_attachment(scene: &mut Scene) {
    let parents: Vec<String> = scene.nodes.iter().filter_map(|n| prop(n, "ParentAttachment").map(|v| v.trim().to_string())).collect();
    if parents.windows(2).any(|p| p[0] != p[1]) {
        scene.warnings.push("Multiple attachment parents are defined; only the first is written (BGS AddOnPart fails here)".into());
    }
    if let Some(first) = parents.into_iter().next() {
        if prop(&scene.nodes[0], "extra:NiStringExtraData:Prn").is_none() {
            set_prop(&mut scene.nodes[0], "extra:NiStringExtraData:Prn", first);
        }
    }
}

/// BSBoneLOD: root user props `BSBoneLOD# = Distance,BoneName` become the `BSBoneLOD` block unless
/// the Scene tab (or an import) already wrote one.
fn bone_lods(scene: &mut Scene) {
    const KEY: &str = "extra:BSBoneLODExtraData:BSBoneLOD";
    let root = &mut scene.nodes[0];
    if prop(root, KEY).is_some() {
        return;
    }
    let mut lines: Vec<(u64, String)> = root
        .props
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("BSBoneLOD").and_then(|n| n.parse::<u64>().ok()).map(|n| (n, v.trim().to_string())))
        .collect();
    lines.sort_by_key(|(n, _)| *n);
    let text = lines.into_iter().map(|(_, v)| v).collect::<Vec<_>>().join(";");
    let bad = text.split(';').filter(|l| !l.is_empty()).any(|l| l.split_once(',').is_none_or(|(d, _)| d.trim().parse::<u64>().is_err()));
    if bad {
        scene.warnings.push("BSBoneLOD data must be in \"BSBoneLOD# = Distance,BoneName\" format".into());
    } else if let Ok(buffer) = crate::scene_fields::set("", "bone_lod", &text, 0) {
        if let Some(value) = buffer.strip_prefix(&format!("{KEY}=")) {
            set_prop(root, KEY, value.to_string());
        }
    }
}

/// BSTreeNodes: the root becomes a BSTreeNode. Bones the sway shader drives are named by their role:
/// vanilla's tree (`TreeMapleForest01_Skinned`) has one `TrunkBone` and branch bones in the second list.
fn tree(scene: &mut Scene) {
    let bones = |tag: &str| scene.nodes.iter().filter(|n| n.name.to_ascii_lowercase().contains(tag) && n.mesh.is_none()).map(|n| n.name.clone()).collect::<Vec<_>>().join(",");
    let (trunk, branch) = (bones("trunk"), bones("branch"));
    let root = &mut scene.nodes[0];
    set_prop(root, "nif_type", "BSTreeNode".into());
    if prop(root, "tree_bones1").is_none() {
        set_prop(root, "tree_bones1", trunk);
    }
    if prop(root, "tree_bones2").is_none() {
        set_prop(root, "tree_bones2", branch);
    }
}

fn bounds(mesh: &MeshData) -> ([f64; 3], [f64; 3]) {
    let mut low = [f64::MAX; 3];
    let mut high = [f64::MIN; 3];
    for v in &mesh.vertices {
        for a in 0..3 {
            low[a] = low[a].min(f64::from(v[a]));
            high[a] = high[a].max(f64::from(v[a]));
        }
    }
    (low, high)
}

/// BSMultiBoundNodes: a mesh named `Multibound*` is the OBB (its vertices' local bounds in its local
/// rotation) of a BSMultiBoundNode parent; the mesh itself does not ship. In this scene's form a
/// multibound is a meshless `nif_type=BSMultiBoundOBB` child whose rows are the axes scaled by the
/// half sizes (`nif_nodes`).
fn multibounds(scene: &mut Scene) {
    for i in 0..scene.nodes.len() {
        let (Some(parent), Some(mesh)) = (scene.nodes[i].parent, scene.nodes[i].mesh.as_ref()) else { continue };
        if !starts_with_ignore_case(&scene.nodes[i].name, "Multibound") || mesh.vertices.is_empty() {
            continue;
        }
        let (low, high) = bounds(mesh);
        let center_local = [0, 1, 2].map(|a| (low[a] + high[a]) * 0.5);
        let half = [0, 1, 2].map(|a| (high[a] - low[a]) * 0.5);
        let local = scene.nodes[i].local;
        let center = [0, 1, 2].map(|a| local[3][a] + center_local[0] * local[0][a] + center_local[1] * local[1][a] + center_local[2] * local[2][a]);
        let scaled: Tm = [local[0].map(|v| v * half[0]), local[1].map(|v| v * half[1]), local[2].map(|v| v * half[2]), center];
        let parent_name = scene.nodes[parent].name.clone();
        let node = &mut scene.nodes[i];
        node.mesh = None;
        node.material = None;
        node.local = scaled;
        node.name = format!("{parent_name}:MultiBound");
        node.props.retain(|(k, _)| k != "nif_type" && k != "shader" && k != "shader_flags");
        node.props.push(("nif_type".into(), "BSMultiBoundOBB".into()));
        let parent = &mut scene.nodes[parent];
        if matches!(prop(parent, "nif_type"), None | Some("NiNode")) {
            set_prop(parent, "nif_type", "BSMultiBoundNode".into());
        }
    }
}

fn reorder(scene: &mut Scene, order: &[usize]) {
    let mut new_index = vec![0; order.len()];
    for (new, &old) in order.iter().enumerate() {
        new_index[old] = new;
    }
    let mut taken: Vec<Option<SceneNode>> = scene.nodes.drain(..).map(Some).collect();
    scene.nodes = order.iter().map(|&i| taken[i].take().expect("each node once")).collect();
    for node in &mut scene.nodes {
        node.parent = node.parent.map(|p| new_index[p]);
        if let Some(skin) = node.mesh.as_mut().and_then(|m| m.skin.as_mut()) {
            skin.bones.iter_mut().for_each(|b| *b = new_index[*b]);
        }
    }
    for track in scene.sequences.iter_mut().flat_map(|s| &mut s.tracks) {
        track.node = new_index[track.node];
    }
}

/// BSProjectileSceneOrder: "projectile is first child": nodes named exactly `Projectile` and `Tracer`
/// lead their siblings (`NiNode::GetObjectByName` in BSScriptPlugins; vanilla's `ProjectileNode` attach
/// nodes are unaffected).
fn projectile_first(scene: &mut Scene) {
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, node) in scene.nodes.iter().enumerate() {
        if let Some(p) = node.parent {
            children.entry(p).or_default().push(i);
        }
    }
    for list in children.values_mut() {
        list.sort_by_key(|&i| match scene.nodes[i].name.as_str() {
            n if n.eq_ignore_ascii_case("Projectile") => 0,
            n if n.eq_ignore_ascii_case("Tracer") => 1,
            _ => 2,
        });
    }
    fn walk(at: usize, children: &BTreeMap<usize, Vec<usize>>, out: &mut Vec<usize>) {
        out.push(at);
        for &c in children.get(&at).into_iter().flatten() {
            walk(c, children, out);
        }
    }
    let mut order = Vec::with_capacity(scene.nodes.len());
    walk(0, &children, &mut order);
    reorder(scene, &order);
}

/// BSMeshLOD ("MeshLOD"): sibling shapes tagged `MeshLODLevel` 0-2 with one material merge into one
/// BSMeshLODTriShape, its triangles grouped by level. Vanilla writes that layout in Static Art
/// (e.g. the L1_/L2_ architecture parts). BGS refuses to merge skinned shapes; so do we.
fn merge_mesh_lods(scene: &mut Scene) {
    let mut groups: BTreeMap<(Option<usize>, Option<usize>), Vec<usize>> = BTreeMap::new();
    for (i, node) in scene.nodes.iter().enumerate() {
        if node.mesh.as_ref().is_some_and(|m| m.skin.is_none()) && prop(node, "MeshLODLevel").is_some() {
            groups.entry((node.parent, node.material)).or_default().push(i);
        }
    }
    let mut remove = vec![false; scene.nodes.len()];
    for (_, group) in groups {
        let level = |node: &SceneNode| prop(node, "MeshLODLevel").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0).min(2);
        let mut group = group;
        group.sort_by_key(|&i| level(&scene.nodes[i]));
        let mut sizes = [0usize; 3];
        let mut merged = MeshData::default();
        for &i in &group {
            let lvl = level(&scene.nodes[i]);
            let mesh = scene.nodes[i].mesh.take().expect("shape");
            sizes[lvl] += mesh.triangles.len();
            let base = merged.vertices.len() as u32;
            merged.vertices.extend(mesh.vertices);
            merged.normals.extend(mesh.normals);
            merged.uvs.extend(mesh.uvs);
            merged.colors.extend(mesh.colors);
            merged.triangles.extend(mesh.triangles.iter().map(|t| t.map(|v| v + base)));
        }
        let first = group[0];
        for &other in &group[1..] {
            remove[other] = true;
        }
        let node = &mut scene.nodes[first];
        node.mesh = Some(merged);
        set_prop(node, "nif_type", "BSMeshLODTriShape".into());
        set_prop(node, "lod_sizes", format!("{},{},{}", sizes[0], sizes[1], sizes[2]));
        node.props.retain(|(k, _)| k != "MeshLODLevel");
    }
    crate::presets::remove_nodes(scene, remove);
}

pub fn apply(scene: &mut Scene, steps: u32) {
    if steps & MESH_LOD != 0 {
        merge_mesh_lods(scene);
    }
    if steps & ADDON != 0 {
        parent_attachment(scene);
    }
    if steps & BONE_LOD != 0 {
        bone_lods(scene);
    }
    for node in &mut scene.nodes {
        typed_by_name(node, steps);
    }
    if steps & MULTIBOUND != 0 {
        multibounds(scene);
    }
    if steps & TREE != 0 {
        tree(scene);
    }
    if steps & PROJECTILE != 0 {
        projectile_first(scene);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::read_scene;
    use crate::presets::find;

    fn vanilla(relative: &str) -> Option<Scene> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        read_scene(&std::fs::read(std::path::Path::new(&root).join("Meshes").join(relative)).ok()?, &root).ok()
    }

    fn named<'a>(scene: &'a Scene, name: &str) -> &'a SceneNode {
        scene.nodes.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("no node {name}"))
    }

    fn strip_types(scene: &mut Scene) {
        for node in &mut scene.nodes {
            if matches!(prop(node, "nif_type"), Some("BSOrderedNode" | "BSBlastNode" | "BSDamageStage" | "BSValueNode")) {
                node.props.retain(|(k, _)| k != "nif_type" && k != "value");
            }
        }
    }

    #[test]
    fn ordered_nodes_come_back_by_name_when_extracted() {
        let Some(mut scene) = vanilla("Actors/Deathclaw/CharacterAssets/DeathclawParticleFX.nif") else { return };
        let target = scene.nodes.iter().position(|n| n.name == "OrderedRenderingNode").unwrap();
        strip_types(&mut scene);
        assert!(untyped(&scene.nodes[target]));
        apply(&mut scene, find("Terrain Effect").unwrap().steps);
        assert_eq!(prop(&scene.nodes[target], "nif_type"), Some("BSOrderedNode"));
    }

    #[test]
    fn destruction_names_become_their_blocks_when_extracted() {
        // Every vanilla name form: pure digits, padded digits, `@#` suffixes (addons) and destruction stages.
        for (file, step) in [("Effects/WorkingExamples/WorkingExampleAllAddons.nif", DESTRUCTION), ("SetDressing/SandbagWalls/SandbagWall01.nif", DESTRUCTION), ("Vehicles/Automotive/Car02.nif", DESTRUCTION)] {
            let Some(mut scene) = vanilla(file) else { return };
            let kinds = ["BSValueNode", "BSBlastNode", "BSDamageStage"];
            let want: Vec<(String, Option<String>, Option<String>)> =
                scene.nodes.iter().filter(|n| prop(n, "nif_type").is_some_and(|t| kinds.contains(&t))).map(|n| (n.name.clone(), prop(n, "nif_type").map(str::to_string), prop(n, "value").map(str::to_string))).collect();
            assert!(!want.is_empty(), "{file}");
            strip_types(&mut scene);
            apply(&mut scene, step);
            for (name, ty, value) in want {
                let node = named(&scene, &name);
                assert_eq!((prop(node, "nif_type").map(str::to_string), prop(node, "value").map(str::to_string)), (ty, value), "{file} {name}");
            }
        }
    }

    fn with_blast(name: &str, ty: &str) -> SceneNode {
        SceneNode { name: name.into(), parent: Some(0), local: crate::xform::IDENTITY, hidden: false, mesh: None, material: None, props: vec![("nif_type".into(), ty.into())] }
    }

    fn base() -> Scene {
        Scene { nodes: vec![SceneNode { name: "Root".into(), parent: None, local: crate::xform::IDENTITY, hidden: false, mesh: None, material: None, props: Vec::new() }], materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() }
    }

    #[test]
    fn destruction_rules_cover_vanilla_names() {
        let mut scene = base();
        scene.nodes.push(with_blast("BlastNode", "NiNode"));
        scene.nodes.push(with_blast("DamageStage1-Wall", "NiNode"));
        scene.nodes.push(with_blast("AddOnNode06", "NiNode"));
        scene.nodes.push(with_blast("AddOnNode181@#", "NiNode"));
        apply(&mut scene, find("Weapon").unwrap().steps);
        assert_eq!(prop(&scene.nodes[1], "nif_type"), Some("BSBlastNode"));
        assert_eq!(prop(&scene.nodes[2], "nif_type"), Some("BSDamageStage"));
        assert_eq!((prop(&scene.nodes[3], "nif_type"), prop(&scene.nodes[3], "value")), (Some("BSValueNode"), Some("6")));
        assert_eq!(prop(&scene.nodes[4], "value"), Some("181"));
    }

    #[test]
    fn parent_attachment_and_scene_tab_prn() {
        let mut scene = base();
        scene.nodes.push(with_blast("Part", "NiNode"));
        scene.nodes[1].props.push(("ParentAttachment".into(), "WEAPON".into()));
        apply(&mut scene, find("Add-On Geometry").unwrap().steps);
        assert_eq!(prop(&scene.nodes[0], "extra:NiStringExtraData:Prn"), Some("WEAPON"));
        let mut tab = base();
        tab.nodes[0].props.push(("extra:NiStringExtraData:Prn".into(), "OTHER".into()));
        tab.nodes.push(with_blast("Part", "NiNode"));
        tab.nodes[1].props.push(("ParentAttachment".into(), "WEAPON".into()));
        apply(&mut tab, find("Add-On Geometry").unwrap().steps);
        assert_eq!(prop(&tab.nodes[0], "extra:NiStringExtraData:Prn"), Some("OTHER"), "the Scene tab's value is kept");
    }

    #[test]
    fn bone_lod_props_match_the_vanilla_block_when_extracted() {
        let Some(scene) = vanilla("Actors/Character/CharacterAssets/skeleton.nif") else { return };
        let block = prop(&scene.nodes[0], "extra:BSBoneLODExtraData:BSBoneLOD").unwrap();
        let mut authored = base();
        authored.nodes[0].props.extend([("BSBoneLOD1".to_string(), "1504,L_RibHelper".to_string()), ("BSBoneLOD2".into(), "2500,LLeg_Toe1".into()), ("BSBoneLOD3".into(), "3500,LArm_UpperTwist1".into())]);
        bone_lods(&mut authored);
        assert_eq!(prop(&authored.nodes[0], "extra:BSBoneLODExtraData:BSBoneLOD"), Some(block));
        let mut bad = base();
        bad.nodes[0].props.push(("BSBoneLOD1".into(), "far".into()));
        bone_lods(&mut bad);
        assert!(bad.warnings.iter().any(|w| w.contains("Distance,BoneName")));
    }

    #[test]
    fn tree_root_and_bones_match_vanilla_when_extracted() {
        let Some(mut scene) = vanilla("Landscape/Trees/TreeMapleForest01_Skinned.nif") else { return };
        let (one, two) = (prop(&scene.nodes[0], "tree_bones1").unwrap().to_string(), prop(&scene.nodes[0], "tree_bones2").unwrap().to_string());
        scene.nodes[0].props.retain(|(k, _)| k != "nif_type" && k != "tree_bones1" && k != "tree_bones2");
        apply(&mut scene, find("Skinned Tree Geometry").unwrap().steps);
        assert_eq!(prop(&scene.nodes[0], "nif_type"), Some("BSTreeNode"));
        assert_eq!((prop(&scene.nodes[0], "tree_bones1").unwrap(), prop(&scene.nodes[0], "tree_bones2").unwrap()), (one.as_str(), two.as_str()));
    }

    #[test]
    fn multibound_mesh_becomes_a_scaled_obb_helper() {
        let mut scene = base();
        scene.nodes.push(with_blast("Room", "NiNode"));
        let mut bound = with_blast("MultiboundRoom", "BSTriShape");
        bound.parent = Some(1);
        bound.local = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 5.0]];
        bound.mesh = Some(MeshData { vertices: vec![[-10.0, -2.0, 0.0], [10.0, 4.0, 6.0]], ..Default::default() });
        scene.nodes.push(bound);
        apply(&mut scene, find("Static Art").unwrap().steps);
        assert_eq!(prop(&scene.nodes[1], "nif_type"), Some("BSMultiBoundNode"));
        let node = &scene.nodes[2];
        assert_eq!((node.name.as_str(), prop(node, "nif_type"), node.mesh.is_some()), ("Room:MultiBound", Some("BSMultiBoundOBB"), false));
        assert_eq!(node.local, [[10.0, 0.0, 0.0], [0.0, 3.0, 0.0], [0.0, 0.0, 3.0], [0.0, 1.0, 8.0]]);
    }

    #[test]
    fn mesh_lod_rebuilds_a_vanilla_lod_shape_when_extracted() {
        let Some(mut scene) = vanilla("Architecture/Airport/AirportTerminalWallD01.nif") else { return };
        let i = scene.nodes.iter().position(|n| prop(n, "lod_sizes").is_some_and(|s| s.split(',').filter(|v| *v != "0").count() >= 1)).unwrap();
        let sizes: Vec<usize> = prop(&scene.nodes[i], "lod_sizes").unwrap().split(',').map(|s| s.parse().unwrap()).collect();
        let original = scene.nodes[i].mesh.clone().unwrap();
        let (mut cut, mut parts) = (0, Vec::new());
        for level in 0..3 {
            if sizes[level] > 0 {
                let mut part = original.clone();
                part.triangles = original.triangles[cut..cut + sizes[level]].to_vec();
                part.skin = None;
                parts.push((level, part));
                cut += sizes[level];
            }
        }
        let parent = scene.nodes[i].parent;
        let material = scene.nodes[i].material;
        scene.nodes[i].props.retain(|(k, _)| k != "lod_sizes" && k != "nif_type");
        scene.nodes[i].mesh = None;
        for (index, (level, part)) in parts.into_iter().enumerate() {
            let target = if index == 0 { i } else { scene.nodes.push(SceneNode { name: format!("p{index}"), parent, local: crate::xform::IDENTITY, hidden: false, mesh: None, material, props: Vec::new() }); scene.nodes.len() - 1 };
            scene.nodes[target].mesh = Some(part);
            scene.nodes[target].props.push(("MeshLODLevel".into(), level.to_string()));
        }
        apply(&mut scene, find("Static Art").unwrap().steps);
        let merged = scene.nodes.iter().find(|n| prop(n, "lod_sizes").is_some()).unwrap();
        assert_eq!(prop(merged, "lod_sizes"), Some(sizes.iter().map(usize::to_string).collect::<Vec<_>>().join(",")).as_deref());
        assert_eq!(prop(merged, "nif_type"), Some("BSMeshLODTriShape"));
        assert_eq!(merged.mesh.as_ref().unwrap().triangles.len(), original.triangles.len());
    }

    #[test]
    fn projectile_preset_moves_the_projectile_node_first() {
        let mut scene = base();
        scene.nodes.extend([with_blast("GlowMesh", "NiNode"), with_blast("Trail", "NiNode"), with_blast("Projectile", "NiNode"), with_blast("ProjectileNode", "NiNode")]);
        scene.nodes[2].parent = Some(1);
        apply(&mut scene, find("Projectile").unwrap().steps);
        assert_eq!(scene.nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Root", "Projectile", "GlowMesh", "Trail", "ProjectileNode"]);
        assert_eq!(scene.nodes[3].parent, Some(2));
    }

    #[test]
    fn typed_imports_are_left_alone() {
        let mut scene = base();
        scene.nodes.push(with_blast("OrderedRenderingNode", "BSValueNode"));
        apply(&mut scene, ORDERED);
        assert_eq!(prop(&scene.nodes[1], "nif_type"), Some("BSValueNode"));
    }
}
