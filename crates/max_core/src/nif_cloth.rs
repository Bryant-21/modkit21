//! FO4 cloth as editable scene data. `BSClothExtraData` holds a Havok cloth packfile
//! (hclClothData → hclSimClothData, constraint sets, collidables, operators). Import keeps the
//! blob verbatim in its `extra:` prop and adds, per sim cloth, a mesh of its particles (vertex
//! colour = per-particle channels, props = sim parameters) and one node per collidable. Export
//! rebuilds the blob from those only when they differ from it, so unedited cloth stays byte-exact.

use std::borrow::Cow;

use havok_native::cloth::ClothEditor;
use havok_native::hkx::types::HkxValue;
use havok_native::hkx::{HkxFile, HkxMember, HkxObject};
use nif_core_native::model::NifBlock;

use crate::nif_import::{MeshData, Scene, SceneNode};
use crate::xform::{self, Tm};

/// `<extra prop key>|<sim cloth index>` on the particle mesh.
pub const SIM_PROP: &str = "cloth_sim";
/// `<extra prop key>|<sim cloth index>|<collidable index>` on a collidable node.
pub const COLLIDABLE_PROP: &str = "cloth_collidable";
/// Collidable index of a node made in Max that the blob does not hold yet.
pub const NEW_COLLIDABLE: &str = "new";
/// On an exported particle mesh: the Max vertex (= particle) of each exported, seam-split vertex.
pub const VERTEX_MAP_PROP: &str = "cloth_vertex_map";
/// Moved particles below this (game units) are float noise from the Max round trip.
pub(crate) const MOVE_TOLERANCE: f32 = 1e-3;
/// Sim mesh prop: `index:class` of each constraint set; deleting an entry removes the set on export.
const SETS_PROP: &str = "cloth_sets";
const CLOTH_EXTRA: &str = "extra:BSClothExtraData:";
const IDENTITY: Tm = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]];

pub fn is_cloth_node(node: &SceneNode) -> bool {
    node.props.iter().any(|(k, _)| k == SIM_PROP || k == COLLIDABLE_PROP)
}

/// Trimmed: MaxScript's `setUserProp` writes `key = value`.
pub(crate) fn prop<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v.trim())
}

fn blob_of(value: &str) -> Option<Vec<u8>> {
    let fields = crate::nif_extra::decode(value)?;
    nif_core_native::cloth::byte_array_to_bytes(fields.get("Binary Data")?).ok()
}

pub(crate) fn member<'a>(members: &'a [HkxMember], name: &str) -> Option<&'a HkxValue> {
    members.iter().find(|m| m.name == name).map(|m| &m.value)
}

pub(crate) fn member_mut<'a>(members: &'a mut [HkxMember], name: &str) -> Option<&'a mut HkxValue> {
    members.iter_mut().find(|m| m.name == name).map(|m| &mut m.value)
}

pub(crate) fn items(value: Option<&HkxValue>) -> &[HkxValue] {
    match value {
        Some(HkxValue::Array(a)) => a,
        _ => &[],
    }
}

pub(crate) fn number(value: Option<&HkxValue>) -> f32 {
    match value {
        Some(HkxValue::F32(v)) => *v,
        Some(HkxValue::U8(v)) => f32::from(*v),
        Some(HkxValue::U16(v)) => f32::from(*v),
        Some(HkxValue::U32(v)) => *v as f32,
        Some(HkxValue::I32(v)) => *v as f32,
        Some(HkxValue::I16(v)) => f32::from(*v),
        _ => 0.0,
    }
}

pub(crate) fn index(value: &HkxValue) -> usize {
    number(Some(value)) as usize
}

pub(crate) fn pointers(value: Option<&HkxValue>) -> Vec<usize> {
    items(value).iter().filter_map(|v| if let HkxValue::Pointer(Some(i)) = v { Some(*i) } else { None }).collect()
}

fn vector(value: Option<&HkxValue>) -> [f32; 4] {
    match value {
        Some(HkxValue::F32List(v)) => std::array::from_fn(|i| v.get(i).copied().unwrap_or(0.0)),
        _ => [0.0; 4],
    }
}

pub(crate) fn set_number(slot: &mut HkxValue, v: f32) {
    *slot = match slot {
        HkxValue::U32(_) => HkxValue::U32(v as u32),
        HkxValue::I32(_) => HkxValue::I32(v as i32),
        HkxValue::U16(_) => HkxValue::U16(v as u16),
        _ => HkxValue::F32(v),
    };
}

fn differs(a: f32, b: f32) -> bool {
    (a - b).abs() > 1e-5 * b.abs().max(1.0)
}

fn floats(text: &str) -> Vec<f32> {
    text.split(',').filter_map(|c| c.trim().parse().ok()).collect()
}

fn join(v: &[f32]) -> String {
    v.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",")
}

pub(crate) fn sim_objects(hkx: &HkxFile) -> Vec<usize> {
    hkx.objects().iter().find(|o| o.class_name == "hclClothData").map(|o| pointers(member(&o.members, "simClothDatas"))).unwrap_or_default()
}

/// Per particle: fixed (pinned to the skinned mesh), mass, and the local range constraint's
/// maximum distance (None when no constraint holds the particle).
struct Channels {
    fixed: Vec<bool>,
    mass: Vec<f32>,
    max_distance: Vec<Option<f32>>,
}

fn local_range_sets(hkx: &HkxFile, sim: usize) -> Vec<usize> {
    let objects = hkx.objects();
    pointers(member(&objects[sim].members, "staticConstraintSets")).into_iter().filter(|&c| objects[c].class_name == "hclLocalRangeConstraintSet").collect()
}

fn channels(hkx: &HkxFile, sim: usize) -> Channels {
    let members = &hkx.objects()[sim].members;
    let particles = items(member(members, "particleDatas"));
    let mut fixed = vec![false; particles.len()];
    for p in items(member(members, "fixedParticles")) {
        if let Some(f) = fixed.get_mut(index(p)) {
            *f = true;
        }
    }
    let mass = particles.iter().map(|p| p.as_object_members().map_or(0.0, |m| number(member(m, "mass")))).collect();
    let mut max_distance = vec![None; particles.len()];
    for set in local_range_sets(hkx, sim) {
        for c in items(member(&hkx.objects()[set].members, "localConstraints")).iter().filter_map(|c| c.as_object_members()) {
            if let Some(slot) = member(c, "particleIndex").and_then(|p| max_distance.get_mut(index(p))) {
                *slot = Some(number(member(c, "maximumDistance")));
            }
        }
    }
    Channels { fixed, mass, max_distance }
}

fn simulate_operators(hkx: &HkxFile, sim_index: usize) -> Vec<usize> {
    let objects = hkx.objects();
    let ops = objects.iter().find(|o| o.class_name == "hclClothData").map(|o| pointers(member(&o.members, "operators"))).unwrap_or_default();
    ops.into_iter().filter(|&o| objects[o].class_name == "hclSimulateOperator" && index(member(&objects[o].members, "simClothIndex").unwrap_or(&HkxValue::U32(0))) == sim_index).collect()
}

fn uniform(values: impl Iterator<Item = f32>) -> Option<f32> {
    let values: Vec<f32> = values.collect();
    values.first().copied().filter(|f| values.iter().all(|v| v == f))
}

fn max_of(values: impl Iterator<Item = f32>) -> f32 {
    let max = values.fold(0.0f32, f32::max);
    if max > 0.0 { max } else { 1.0 }
}

fn params(hkx: &HkxFile, sim: usize, sim_index: usize, ch: &Channels) -> Vec<(String, String)> {
    let members = &hkx.objects()[sim].members;
    let info = member(members, "simulationInfo").and_then(HkxValue::as_object_members).unwrap_or(&[]);
    let particles: Vec<&[HkxMember]> = items(member(members, "particleDatas")).iter().filter_map(|p| p.as_object_members()).collect();
    let mut props = vec![
        ("cloth_gravity".to_string(), join(&vector(member(info, "gravity"))[..3])),
        ("cloth_damping".to_string(), number(member(info, "globalDampingPerSecond")).to_string()),
        ("cloth_collision_tolerance".to_string(), number(member(info, "collisionTolerance")).to_string()),
    ];
    for (key, field) in [("cloth_radius", "radius"), ("cloth_friction", "friction")] {
        if let Some(v) = uniform(particles.iter().map(|p| number(member(p, field)))) {
            props.push((key.to_string(), v.to_string()));
        }
    }
    if let Some(&op) = simulate_operators(hkx, sim_index).first() {
        let op = &hkx.objects()[op].members;
        props.push(("cloth_substeps".to_string(), number(member(op, "subSteps")).to_string()));
        props.push(("cloth_iterations".to_string(), number(member(op, "numberOfSolveIterations")).to_string()));
    }
    let sets = pointers(member(members, "staticConstraintSets")).iter().enumerate().map(|(i, &c)| format!("{i}:{}", hkx.objects()[c].class_name)).collect::<Vec<_>>().join(",");
    props.push((SETS_PROP.to_string(), sets));
    props.push(("cloth_stiffness".to_string(), "1".to_string()));
    props.push(("cloth_mass_scale".to_string(), max_of(ch.mass.iter().copied()).to_string()));
    props.push(("cloth_max_distance".to_string(), max_of(ch.max_distance.iter().flatten().copied()).to_string()));
    props
}

fn particle_mesh(hkx: &HkxFile, sim: usize, ch: &Channels, props: &[(String, String)]) -> MeshData {
    let objects = hkx.objects();
    let members = &objects[sim].members;
    let pose = pointers(member(members, "simClothPoses")).first().map(|&p| items(member(&objects[p].members, "positions"))).unwrap_or(&[]);
    let vertices: Vec<[f32; 3]> = pose.iter().map(|p| { let v = vector(Some(p)); [v[0], v[1], v[2]] }).collect();
    let corners: Vec<u32> = items(member(members, "triangleIndices")).iter().map(|i| index(i) as u32).collect();
    let triangles: Vec<[u32; 3]> = corners.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    let mut normals = vec![[0.0f32; 3]; vertices.len()];
    for t in &triangles {
        let [a, b, c] = t.map(|i| vertices[i as usize]);
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for &i in t {
            for k in 0..3 {
                normals[i as usize][k] += n[k];
            }
        }
    }
    for n in &mut normals {
        if n.iter().all(|c| *c == 0.0) {
            *n = [0.0, 0.0, 1.0];
        }
    }
    let scale = |key: &str| prop(props, key).and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
    let (mass_scale, distance_scale) = (scale("cloth_mass_scale"), scale("cloth_max_distance"));
    let colors = (0..vertices.len())
        .map(|i| [if ch.fixed[i] { 0.0 } else { 1.0 }, ch.max_distance[i].unwrap_or(0.0) / distance_scale, ch.mass[i] / mass_scale, 1.0])
        .collect();
    MeshData { uvs: vec![[0.0; 2]; vertices.len()], vertices, normals, colors, triangles, skin: None, triangle_parts: Vec::new() }
}

pub(crate) fn tube(a: [f32; 3], b: [f32; 3], ra: f32, rb: f32) -> MeshData {
    const SIDES: u32 = 8;
    let axis = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let len = axis.iter().map(|c| c * c).sum::<f32>().sqrt();
    let dir = if len > 1e-6 { axis.map(|c| c / len) } else { [0.0, 0.0, 1.0] };
    let helper = if dir[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let cross = |p: [f32; 3], q: [f32; 3]| [p[1] * q[2] - p[2] * q[1], p[2] * q[0] - p[0] * q[2], p[0] * q[1] - p[1] * q[0]];
    let u = cross(dir, helper);
    let ul = u.iter().map(|c| c * c).sum::<f32>().sqrt();
    let u = u.map(|c| c / ul);
    let v = cross(dir, u);
    // A sphere (equal ends) still needs some length to show; push the ends out by the radius.
    let (a, b) = if len < 1e-6 { ([a[0], a[1], a[2] - ra], [b[0], b[1], b[2] + rb]) } else { (a, b) };
    let mut vertices = Vec::new();
    for (centre, r) in [(a, ra), (b, rb)] {
        for s in 0..SIDES {
            let t = std::f32::consts::TAU * s as f32 / SIDES as f32;
            vertices.push(std::array::from_fn(|k| centre[k] + r * (t.cos() * u[k] + t.sin() * v[k])));
        }
    }
    let mut triangles = Vec::new();
    for s in 0..SIDES {
        let n = (s + 1) % SIDES;
        triangles.push([s, n, SIDES + s]);
        triangles.push([n, SIDES + n, SIDES + s]);
    }
    for s in 1..SIDES - 1 {
        triangles.push([0, s + 1, s]);
        triangles.push([SIDES, SIDES + s, SIDES + s + 1]);
    }
    let count = vertices.len();
    MeshData { normals: vec![[0.0, 0.0, 1.0]; count], uvs: vec![[0.0; 2]; count], vertices, colors: Vec::new(), triangles, skin: None, triangle_parts: Vec::new() }
}

/// Shape props of a collidable: `cloth_shape`, `cloth_start`/`cloth_end` (collidable space) and
/// `cloth_radius` (`small,big` for a tapered capsule).
fn shape_props(class: &str, shape: &[HkxMember]) -> Option<Vec<(String, String)>> {
    let p3 = |name: &str| join(&vector(member(shape, name))[..3]);
    let (kind, start, end, radius) = match class {
        "hclCapsuleShape" => ("capsule", p3("start"), p3("end"), number(member(shape, "radius")).to_string()),
        "hclTaperedCapsuleShape" => ("tapered_capsule", p3("small"), p3("big"), join(&[number(member(shape, "smallRadius")), number(member(shape, "bigRadius"))])),
        _ => return None,
    };
    Some(vec![("cloth_shape".into(), kind.into()), ("cloth_start".into(), start), ("cloth_end".into(), end), ("cloth_radius".into(), radius)])
}

fn collidable_tm(collidable: &[HkxMember]) -> Tm {
    match member(collidable, "transform") {
        Some(HkxValue::F32List(t)) if t.len() >= 16 => std::array::from_fn(|r| std::array::from_fn(|k| f64::from(t[r * 4 + k]))),
        _ => IDENTITY,
    }
}

pub(crate) fn bone_names(hkx: &HkxFile) -> Vec<String> {
    let skeleton = hkx.objects().iter().find(|o| o.class_name == "hkaSkeleton");
    items(skeleton.and_then(|s| member(&s.members, "bones")))
        .iter()
        .map(|b| match b.as_object_members().and_then(|m| member(m, "name")) {
            Some(HkxValue::String { value, .. }) => value.clone(),
            _ => String::new(),
        })
        .collect()
}

pub fn import(scene: &mut Scene) {
    let owners: Vec<(usize, String, String)> = scene
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(i, n)| n.props.iter().filter(|(k, _)| k.starts_with(CLOTH_EXTRA)).map(move |(k, v)| (i, k.clone(), v.clone())))
        .collect();
    for (owner, key, value) in owners {
        let Some(hkx) = blob_of(&value).and_then(|b| havok_native::hkx::read_packfile(&b).ok()) else {
            scene.warnings.push(format!("{key}: cloth blob not readable, kept verbatim"));
            continue;
        };
        let bones = bone_names(&hkx);
        let owner_name = scene.nodes[owner].name.clone();
        for (s, &sim) in sim_objects(&hkx).iter().enumerate() {
            let ch = channels(&hkx, sim);
            let mut props = vec![(SIM_PROP.to_string(), format!("{key}|{s}"))];
            props.extend(params(&hkx, sim, s, &ch));
            let mesh = particle_mesh(&hkx, sim, &ch, &props);
            scene.nodes.push(SceneNode { name: format!("{owner_name}:Cloth[{s}]"), parent: Some(owner), local: IDENTITY, hidden: false, mesh: Some(mesh), material: None, props });
            let members = &hkx.objects()[sim].members;
            let map = member(members, "collidableTransformMap").and_then(HkxValue::as_object_members).unwrap_or(&[]);
            let bone_of = items(member(map, "transformIndices"));
            for (c, &collidable) in pointers(member(members, "perInstanceCollidables")).iter().enumerate() {
                let col = &hkx.objects()[collidable].members;
                let Some(HkxValue::Pointer(Some(shape))) = member(col, "shape") else { continue };
                let shape = &hkx.objects()[*shape];
                let Some(shape_props) = shape_props(&shape.class_name, &shape.members) else {
                    scene.warnings.push(format!("{key}: {} collidable kept verbatim, not shown", shape.class_name));
                    continue;
                };
                let local = collidable_tm(col);
                let name = match member(col, "name") {
                    Some(HkxValue::String { value, .. }) if !value.is_empty() => value.clone(),
                    _ => format!("Collidable{c}"),
                };
                let bone = bone_of.get(c).and_then(|b| bones.get(index(b))).cloned().unwrap_or_default();
                let at = |k: &str| floats(prop(&shape_props, k).unwrap_or(""));
                let (a, b, r) = (at("cloth_start"), at("cloth_end"), at("cloth_radius"));
                let mesh = tube([a[0], a[1], a[2]], [b[0], b[1], b[2]], r[0], *r.last().unwrap_or(&r[0]));
                let mut props = vec![(COLLIDABLE_PROP.to_string(), format!("{key}|{s}|{c}")), ("cloth_bone".to_string(), bone)];
                props.extend(shape_props);
                scene.nodes.push(SceneNode { name: format!("{owner_name}:Cloth[{s}]:{name}"), parent: Some(owner), local, hidden: false, mesh: Some(mesh), material: None, props });
            }
        }
    }
}

/// Applies the scene's particle channels, geometry, sim parameters and collidables for the cloth
/// in `key` to `hkx`; true when anything changed. Indices in the tags refer to the base blob, so
/// removals and additions come after the in-place edits.
fn apply(scene: &Scene, key: &str, hkx: &mut HkxFile, warnings: &mut Vec<String>) -> bool {
    let mut changed = false;
    let tag = |n: &'_ SceneNode, p: &str| prop(&n.props, p).and_then(|v| v.strip_prefix(key)?.strip_prefix('|')).map(str::to_owned);
    let rebuilt = rebuild_if_topology_changed(scene, &tag, hkx, warnings);
    changed |= rebuilt.is_some();
    if rebuilt.is_none() {
        for node in scene.nodes.iter().filter(|n| tag(n, SIM_PROP).is_some()) {
            if let Some(s) = tag(node, SIM_PROP).and_then(|s| s.parse::<usize>().ok()).filter(|&s| s < sim_objects(hkx).len()) {
                changed |= remove_sets(node, s, hkx);
            }
        }
    }
    let sims = sim_objects(hkx);
    let mut present = std::collections::BTreeMap::<usize, Vec<usize>>::new();
    let mut added = Vec::new();
    for node in scene.nodes.iter().filter(|n| tag(n, SIM_PROP).is_some()) {
        let Some(s) = tag(node, SIM_PROP).and_then(|s| s.parse::<usize>().ok()) else { continue };
        let Some(&sim) = sims.get(s) else { continue };
        present.entry(s).or_default();
        changed |= apply_sim(rebuilt.as_ref().unwrap_or(node), s, sim, hkx, warnings);
    }
    for node in &scene.nodes {
        let Some(t) = tag(node, COLLIDABLE_PROP) else { continue };
        let Some((s, c)) = t.split_once('|') else { continue };
        let Ok(s) = s.parse::<usize>() else { continue };
        let (Some(&sim), Some(kept)) = (sims.get(s), present.get_mut(&s)) else { continue };
        if c == NEW_COLLIDABLE || rebuilt.is_some() {
            added.push((s, node));
        } else if let Ok(c) = c.parse::<usize>() {
            kept.push(c);
            changed |= apply_collidable(node, sim, c, hkx);
        }
    }
    for (&s, kept) in &present {
        let objects = hkx.objects();
        let all = pointers(member(&objects[sims[s]].members, "perInstanceCollidables"));
        let shown = |&c: &usize| matches!(member(&objects[all[c]].members, "shape"), Some(HkxValue::Pointer(Some(shape))) if shape_props(&objects[*shape].class_name, &objects[*shape].members).is_some());
        let gone: Vec<usize> = (0..all.len()).rev().filter(|c| shown(c) && !kept.contains(c)).collect();
        for c in gone {
            match ClothEditor::new(hkx).and_then(|mut e| e.remove_capsule(c, s)) {
                Ok(()) => changed = true,
                Err(e) => warnings.push(format!("{key}: collidable {c} not removed: {e}")),
            }
        }
    }
    for (s, node) in added {
        changed |= add_collidable(node, s, hkx, warnings);
    }
    changed
}

/// A single sim cloth whose mesh lost its particles or triangles comes back as a new setup built
/// from the mesh; returns the node with a vertex map into it.
fn rebuild_if_topology_changed(scene: &Scene, tag: &dyn Fn(&SceneNode, &str) -> Option<String>, hkx: &mut HkxFile, warnings: &mut Vec<String>) -> Option<SceneNode> {
    let sims = sim_objects(hkx);
    let node = scene.nodes.iter().find(|n| tag(n, SIM_PROP).as_deref() == Some("0")).filter(|_| sims.len() == 1)?;
    node.mesh.as_ref()?;
    let particles = channels(hkx, sims[0]).fixed.len();
    if particle_map(node, hkx, sims[0], particles).is_some() {
        return None;
    }
    let (file, map) = match crate::nif_cloth_new::rebuild(scene, node, hkx) {
        Ok(rebuilt) => rebuilt,
        Err(e) => {
            warnings.push(format!("{}: particles or triangles changed, cloth not rebuilt: {e}", node.name));
            return None;
        }
    };
    *hkx = file;
    warnings.push(format!("{}: particles or triangles changed, cloth rebuilt: per-link stiffness and collidables that are not shown as nodes are reset", node.name));
    let mut props: Vec<(String, String)> = node.props.iter().filter(|(k, _)| k != VERTEX_MAP_PROP).cloned().collect();
    props.push((VERTEX_MAP_PROP.to_string(), map.iter().map(usize::to_string).collect::<Vec<_>>().join(",")));
    Some(SceneNode { name: node.name.clone(), parent: node.parent, local: node.local, hidden: node.hidden, mesh: node.mesh.clone(), material: node.material, props })
}

fn remove_sets(node: &SceneNode, s: usize, hkx: &mut HkxFile) -> bool {
    let Some(list) = prop(&node.props, SETS_PROP) else { return false };
    let kept: Vec<usize> = list.split(',').filter_map(|entry| entry.split(':').next()?.trim().parse().ok()).collect();
    let sim = sim_objects(hkx)[s];
    let sets = pointers(member(&hkx.objects()[sim].members, "staticConstraintSets"));
    let gone: Vec<usize> = (0..sets.len()).filter(|i| !kept.contains(i)).collect();
    if gone.is_empty() {
        return false;
    }
    if let Some(HkxValue::Array(list)) = member_mut(&mut hkx.objects_mut()[sim].members, "staticConstraintSets") {
        let mut position = 0;
        list.retain(|_| {
            position += 1;
            !gone.contains(&(position - 1))
        });
    }
    for op in simulate_operators(hkx, s) {
        if let Some(HkxValue::Array(order)) = member_mut(&mut hkx.objects_mut()[op].members, "constraintExecution") {
            order.retain(|e| !gone.contains(&(number(Some(e)) as i32 as usize)));
            for entry in order.iter_mut() {
                let v = number(Some(entry));
                if v >= 0.0 {
                    set_number(entry, v - gone.iter().filter(|&&g| (g as f32) < v).count() as f32);
                }
            }
        }
    }
    let doomed: std::collections::HashSet<usize> = gone.iter().map(|&i| sets[i]).collect();
    hkx.retain_objects_remap_pointers(|i, _| !doomed.contains(&i));
    true
}

/// A new collidable: its shape props are in the node's frame, the blob wants them in the bone's.
fn add_collidable(node: &SceneNode, s: usize, hkx: &mut HkxFile, warnings: &mut Vec<String>) -> bool {
    let at = |k: &str| floats(prop(&node.props, k).unwrap_or(""));
    let (a, b, r) = (at("cloth_start"), at("cloth_end"), at("cloth_radius"));
    let bone = prop(&node.props, "cloth_bone").unwrap_or("");
    if a.len() < 3 || b.len() < 3 || r.is_empty() {
        warnings.push(format!("{}: new collidable needs cloth_start, cloth_end and cloth_radius", node.name));
        return false;
    }
    let result = ClothEditor::new(hkx).and_then(|mut e| {
        let t = e.bone_transform(bone, s)?;
        let bone_tm: Tm = std::array::from_fn(|r| std::array::from_fn(|k| f64::from(t[r * 4 + k])));
        let delta = xform::mul(&node.local, &xform::inverse(&bone_tm));
        let (start, end) = (point(&delta, [a[0], a[1], a[2]]), point(&delta, [b[0], b[1], b[2]]));
        let (start4, end4) = ([start[0], start[1], start[2], 0.0], [end[0], end[1], end[2], 0.0]);
        let scale = scale_of(&delta);
        let (class, members) = if prop(&node.props, "cloth_shape") == Some("tapered_capsule") {
            ("hclTaperedCapsuleShape", havok_native::cloth::bake::tapered_capsule_shape_members(start4, end4, r[0] * scale, *r.get(1).unwrap_or(&r[0]) * scale))
        } else {
            ("hclCapsuleShape", havok_native::cloth::bake::capsule_shape_members(start4, end4, r[0] * scale))
        };
        let name = node.name.rsplit(':').next().unwrap_or(&node.name);
        e.add_collidable(name, bone, class, members, s)
    });
    if let Err(e) = &result {
        warnings.push(format!("{}: new collidable on bone {bone:?} skipped: {e}", node.name));
    }
    result.is_ok()
}

fn point(m: &Tm, p: [f32; 3]) -> [f32; 3] {
    let p = p.map(f64::from);
    std::array::from_fn(|k| (p[0] * m[0][k] + p[1] * m[1][k] + p[2] * m[2][k] + m[3][k]) as f32)
}

fn scale_of(m: &Tm) -> f32 {
    ((0..3).map(|r| m[r].iter().map(|c| c * c).sum::<f64>().sqrt()).sum::<f64>() / 3.0) as f32
}

fn apply_collidable(node: &SceneNode, sim: usize, c: usize, hkx: &mut HkxFile) -> bool {
    let Some(&collidable) = pointers(member(&hkx.objects()[sim].members, "perInstanceCollidables")).get(c) else { return false };
    let Some(HkxValue::Pointer(Some(shape))) = member(&hkx.objects()[collidable].members, "shape").cloned() else { return false };
    let class = hkx.objects()[shape].class_name.clone();
    let Some(current) = shape_props(&class, &hkx.objects()[shape].members) else { return false };
    let wanted = |k: &str| floats(prop(&node.props, k).or(prop(&current, k)).unwrap_or(""));
    let is_edited = ["cloth_start", "cloth_end", "cloth_radius"].iter().any(|k| {
        let (w, c) = (wanted(k), floats(prop(&current, k).unwrap_or("")));
        w.len() != c.len() || w.iter().zip(&c).any(|(a, b)| differs(*a, *b))
    });
    // The collidable's frame is its bone's bind, which the game skeleton owns: a moved node moves
    // the shape inside that frame.
    let frame = collidable_tm(&hkx.objects()[collidable].members);
    let delta = xform::mul(&node.local, &xform::inverse(&frame));
    let is_moved = (0..4).any(|r| (0..3).any(|k| (delta[r][k] - IDENTITY[r][k]).abs() > f64::from(MOVE_TOLERANCE)));
    let (a, b, mut r) = (wanted("cloth_start"), wanted("cloth_end"), wanted("cloth_radius"));
    if !(is_edited || is_moved) || a.len() < 3 || b.len() < 3 || r.is_empty() {
        return false;
    }
    let (mut a, mut b) = ([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
    if is_moved {
        (a, b) = (point(&delta, a), point(&delta, b));
        r.iter_mut().for_each(|v| *v *= scale_of(&delta));
    }
    let (a, b) = ([a[0], a[1], a[2], 0.0], [b[0], b[1], b[2], 0.0]);
    let members = if class == "hclCapsuleShape" {
        havok_native::cloth::bake::capsule_shape_members(a, b, r[0])
    } else {
        havok_native::cloth::bake::tapered_capsule_shape_members(a, b, r[0], *r.get(1).unwrap_or(&r[0]))
    };
    let shape = &mut hkx.objects_mut()[shape];
    for m in members {
        if let Some(slot) = member_mut(&mut shape.members, &m.name) {
            *slot = m.value;
        }
    }
    true
}

/// The particle of each exported vertex (vertices come back split by face corner), or None when
/// the mesh no longer has the blob's particles and triangles.
fn particle_map(node: &SceneNode, hkx: &HkxFile, sim: usize, particles: usize) -> Option<Vec<usize>> {
    let mesh = node.mesh.as_ref()?;
    let map: Vec<usize> = match prop(&node.props, VERTEX_MAP_PROP) {
        Some(list) => list.split(',').filter_map(|v| v.parse().ok()).collect(),
        None => (0..mesh.vertices.len()).collect(),
    };
    if map.len() != mesh.vertices.len() || map.iter().any(|&p| p >= particles) {
        return None;
    }
    // A triangle list compares equal whatever corner each triangle starts at.
    let sorted = |tris: Vec<[usize; 3]>| {
        let mut out: Vec<[usize; 3]> = tris.into_iter().map(|t| { let r = (0..3).min_by_key(|&i| t[i]).unwrap(); [t[r], t[(r + 1) % 3], t[(r + 2) % 3]] }).collect();
        out.sort_unstable();
        out
    };
    let exported = sorted(mesh.triangles.iter().map(|t| t.map(|v| map[v as usize])).collect());
    let stored: Vec<usize> = items(member(&hkx.objects()[sim].members, "triangleIndices")).iter().map(index).collect();
    (exported == sorted(stored.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect())).then_some(map)
}

fn apply_sim(node: &SceneNode, s: usize, sim: usize, hkx: &mut HkxFile, warnings: &mut Vec<String>) -> bool {
    let ch = channels(hkx, sim);
    let current = params(hkx, sim, s, &ch);
    let wanted = |k: &str| prop(&node.props, k).or(prop(&current, k)).and_then(|v| v.parse::<f32>().ok());
    let map = particle_map(node, hkx, sim, ch.fixed.len());
    if map.is_none() && node.mesh.is_some() {
        warnings.push(format!("{}: particles or triangles were added or removed, its channels and positions are ignored", node.name));
    }
    let mut changed = false;

    // Channels: R < 0.5 = fixed, G * cloth_max_distance, B * cloth_mass_scale.
    let pose = particle_mesh(hkx, sim, &ch, &current).vertices;
    let mut fixed = ch.fixed.clone();
    let mut mass = ch.mass.clone();
    let mut distance = ch.max_distance.clone();
    let mut new_range = Vec::new();
    let mut positions = pose.clone();
    if let (Some(map), Some(mesh)) = (&map, node.mesh.as_ref()) {
        let (mass_scale, distance_scale) = (wanted("cloth_mass_scale").unwrap_or(1.0), wanted("cloth_max_distance").unwrap_or(1.0));
        for (i, v) in mesh.vertices.iter().enumerate() {
            positions[map[i]] = point(&node.local, *v);
        }
        for (i, c) in mesh.colors.iter().enumerate().filter(|_| mesh.colors.len() == mesh.vertices.len()) {
            let p = map[i];
            fixed[p] = c[0] < 0.5;
            mass[p] = if c[0] < 0.5 { ch.mass[p].min(c[2] * mass_scale) } else { c[2] * mass_scale };
            if distance[p].is_some() {
                distance[p] = Some(c[1] * distance_scale);
            } else if c[1] > 0.0 && c[0] >= 0.5 && !new_range.iter().any(|(q, _)| *q == p) {
                new_range.push((p, c[1] * distance_scale));
            }
        }
    }
    let moved: Vec<usize> = move_operators(hkx, s).iter().flat_map(|&o| items(member(&hkx.objects()[o].members, "vertexParticlePairs")).iter().filter_map(|p| p.as_object_members().map(|m| index(member(m, "particleIndex").unwrap_or(&HkxValue::U32(0))))).collect::<Vec<_>>()).collect();
    for p in 0..fixed.len() {
        if fixed[p] && !ch.fixed[p] && !moved.contains(&p) {
            warnings.push(format!("{}: particle {p} has no skinned vertex to follow, left simulated", node.name));
            fixed[p] = false;
        }
        // Fixed particles carry no mass; a freed one needs some.
        if fixed[p] != ch.fixed[p] {
            mass[p] = if fixed[p] { 0.0 } else if mass[p] > 0.0 { mass[p] } else { max_of(ch.mass.iter().copied()) };
        }
    }
    if fixed != ch.fixed {
        set_fixed(hkx, s, sim, &fixed);
        changed = true;
    }
    let radius = wanted("cloth_radius");
    let friction = wanted("cloth_friction");
    let sim_obj = &mut hkx.objects_mut()[sim];
    let mut old_total = 0.0;
    let mut new_total = 0.0;
    if let Some(HkxValue::Array(particles)) = member_mut(&mut sim_obj.members, "particleDatas") {
        for (p, particle) in particles.iter_mut().enumerate() {
            let HkxValue::Object(m) = particle else { continue };
            old_total += number(member(m, "mass"));
            new_total += mass[p];
            for (field, value) in [("mass", Some(mass[p])), ("invMass", Some(if mass[p] > 0.0 { 1.0 / mass[p] } else { 0.0 })), ("radius", radius), ("friction", friction)] {
                let Some(value) = value else { continue };
                if let Some(slot) = member_mut(m, field).filter(|s| differs(number(Some(s)), value)) {
                    set_number(slot, value);
                    changed = true;
                }
            }
        }
    }
    // totalMass and maxParticleRadius follow the particles they summarize.
    if changed {
        if let Some(slot) = member_mut(&mut sim_obj.members, "totalMass").filter(|_| differs(old_total, new_total)) {
            let total = number(Some(slot));
            set_number(slot, if old_total > 0.0 { total * new_total / old_total } else { new_total });
        }
        if let (Some(r), Some(slot)) = (radius, member_mut(&mut sim_obj.members, "maxParticleRadius")) {
            set_number(slot, r);
        }
    }
    if let Some(HkxValue::Object(info)) = member_mut(&mut sim_obj.members, "simulationInfo") {
        for (field, value) in [("globalDampingPerSecond", wanted("cloth_damping")), ("collisionTolerance", wanted("cloth_collision_tolerance"))] {
            if let (Some(value), Some(slot)) = (value, member_mut(info, field)) {
                if differs(number(Some(slot)), value) {
                    set_number(slot, value);
                    changed = true;
                }
            }
        }
        let gravity = floats(prop(&node.props, "cloth_gravity").unwrap_or(""));
        if let (3, Some(HkxValue::F32List(g))) = (gravity.len(), member_mut(info, "gravity")) {
            if g.iter().zip(&gravity).any(|(a, b)| differs(*a, *b)) {
                g[..3].copy_from_slice(&gravity);
                changed = true;
            }
        }
    }
    for set in local_range_sets(hkx, sim) {
        if let Some(HkxValue::Array(cs)) = member_mut(&mut hkx.objects_mut()[set].members, "localConstraints") {
            for c in cs.iter_mut() {
                let HkxValue::Object(m) = c else { continue };
                let p = index(member(m, "particleIndex").unwrap_or(&HkxValue::U32(0)));
                if let (Some(Some(d)), Some(slot)) = (distance.get(p), member_mut(m, "maximumDistance")) {
                    if differs(number(Some(slot)), *d) {
                        set_number(slot, *d);
                        changed = true;
                    }
                }
            }
        }
    }
    for op in simulate_operators(hkx, s) {
        for (field, key) in [("subSteps", "cloth_substeps"), ("numberOfSolveIterations", "cloth_iterations")] {
            if let (Some(v), Some(slot)) = (wanted(key), member_mut(&mut hkx.objects_mut()[op].members, field)) {
                if differs(number(Some(slot)), v) {
                    set_number(slot, v.round());
                    changed = true;
                }
            }
        }
    }
    changed |= add_local_range(hkx, s, sim, &new_range);
    changed |= crate::nif_cloth_geometry::apply(hkx, s, sim, &pose, &positions, &ch.fixed, &node.name, warnings);
    if let Some(factor) = wanted("cloth_stiffness").filter(|f| differs(*f, 1.0)) {
        let sets = pointers(member(&hkx.objects()[sim].members, "staticConstraintSets"));
        for set in sets {
            if let Some(HkxValue::Array(links)) = member_mut(&mut hkx.objects_mut()[set].members, "links") {
                for link in links.iter_mut() {
                    let HkxValue::Object(m) = link else { continue };
                    for field in ["stiffness", "bendStiffness", "stretchStiffness"] {
                        if let Some(slot) = member_mut(m, field) {
                            let v = number(Some(slot));
                            set_number(slot, v * factor);
                        }
                    }
                }
            }
        }
        changed = true;
    }
    changed
}

/// Gives `(particle, max distance)` local range constraints, in the sim cloth's first set or a new
/// one (vanilla runs local range sets before the links). The reference is the particle's vertex
/// in the skinned scratch buffer.
fn add_local_range(hkx: &mut HkxFile, s: usize, sim: usize, new: &[(usize, f32)]) -> bool {
    if new.is_empty() {
        return false;
    }
    let objects = hkx.objects();
    let gather = cloth_operators(hkx, "hclGatherAllVerticesOperator").first().map(|&o| items(member(&objects[o].members, "vertexInputFromVertexOutput")).iter().map(|v| number(Some(v)) as i32).collect::<Vec<_>>());
    let buffer = move_operators(hkx, s).first().map_or(0, |&o| number(member(&objects[o].members, "refBufferIdx")) as u32);
    let field = |name: &str, value: HkxValue| HkxMember { name: name.to_string(), value };
    let existing = local_range_sets(hkx, sim).first().copied();
    // Vanilla scales the normal limit with the distance, set by set.
    let normal_ratio = existing.and_then(|set| items(member(&objects[set].members, "localConstraints")).first()).and_then(HkxValue::as_object_members).map_or(1.0, |c| number(member(c, "maxNormalDistance")) / number(member(c, "maximumDistance")).max(1e-6));
    let constraints: Vec<HkxValue> = new
        .iter()
        .map(|&(p, d)| {
            let reference = gather.as_ref().and_then(|g| g.get(p)).filter(|&&v| v >= 0).map_or(p as u16, |&v| v as u16);
            HkxValue::Object(vec![
                field("particleIndex", HkxValue::U16(p as u16)),
                field("referenceVertex", HkxValue::U16(reference)),
                field("maximumDistance", HkxValue::F32(d)),
                field("maxNormalDistance", HkxValue::F32(d * normal_ratio)),
                field("minNormalDistance", HkxValue::F32(0.0)),
            ])
        })
        .collect();
    if let Some(set) = existing {
        if let Some(HkxValue::Array(list)) = member_mut(&mut hkx.objects_mut()[set].members, "localConstraints") {
            list.extend(constraints);
        }
        return true;
    }
    let set = hkx.push_object(HkxObject {
        name: None,
        offset: 0,
        signature: 0,
        class_name: "hclLocalRangeConstraintSet".to_string(),
        members: vec![
            field("name", HkxValue::String { value: "distanceConstraint".to_string(), is_null: false }),
            field("localConstraints", HkxValue::Array(constraints)),
            field("referenceMeshBufferIdx", HkxValue::U32(buffer)),
            field("stiffness", HkxValue::F32(1.0)),
            field("shapeType", HkxValue::U32(0)),
            field("applyNormalComponent", HkxValue::Bool(false)),
        ],
    });
    let mut position = 0;
    if let Some(HkxValue::Array(sets)) = member_mut(&mut hkx.objects_mut()[sim].members, "staticConstraintSets") {
        position = sets.len() as i32;
        sets.push(HkxValue::Pointer(Some(set)));
    }
    for op in simulate_operators(hkx, s) {
        if let Some(HkxValue::Array(order)) = member_mut(&mut hkx.objects_mut()[op].members, "constraintExecution") {
            order.insert(0, HkxValue::I32(position));
        }
    }
    true
}

pub(crate) fn cloth_operators(hkx: &HkxFile, class: &str) -> Vec<usize> {
    let objects = hkx.objects();
    objects.iter().find(|o| o.class_name == "hclClothData").map(|o| pointers(member(&o.members, "operators"))).unwrap_or_default().into_iter().filter(|&o| objects[o].class_name == class).collect()
}

pub(crate) fn move_operators(hkx: &HkxFile, sim_index: usize) -> Vec<usize> {
    let objects = hkx.objects();
    let ops = objects.iter().find(|o| o.class_name == "hclClothData").map(|o| pointers(member(&o.members, "operators"))).unwrap_or_default();
    ops.into_iter().filter(|&o| objects[o].class_name == "hclMoveParticlesOperator" && index(member(&objects[o].members, "simClothIndex").unwrap_or(&HkxValue::U32(0))) == sim_index).collect()
}

/// Rewrites `fixedParticles` (keeping its element type) and drops freed particles from the
/// move-particles operators, which would otherwise keep pinning them to the skinned mesh.
fn set_fixed(hkx: &mut HkxFile, s: usize, sim: usize, fixed: &[bool]) {
    let ops = move_operators(hkx, s);
    if let Some(HkxValue::Array(list)) = member_mut(&mut hkx.objects_mut()[sim].members, "fixedParticles") {
        let template = list.first().cloned().unwrap_or(HkxValue::U16(0));
        *list = (0..fixed.len())
            .filter(|&p| fixed[p])
            .map(|p| {
                let mut v = template.clone();
                set_number(&mut v, p as f32);
                v
            })
            .collect();
    }
    for op in ops {
        if let Some(HkxValue::Array(pairs)) = member_mut(&mut hkx.objects_mut()[op].members, "vertexParticlePairs") {
            pairs.retain(|pair| pair.as_object_members().is_none_or(|m| fixed.get(index(member(m, "particleIndex").unwrap_or(&HkxValue::U32(0)))).copied().unwrap_or(true)));
        }
    }
}

/// The `BSClothExtraData` prop value to export: `value` itself unless the scene's cloth nodes
/// for `key` were edited, then the same fields around a rebuilt blob.
pub fn export_value<'a>(scene: &Scene, key: &str, value: &'a str, warnings: &mut Vec<String>) -> Cow<'a, str> {
    if !key.starts_with(CLOTH_EXTRA) || !scene.nodes.iter().any(is_cloth_node) {
        return Cow::Borrowed(value);
    }
    let (Some(mut fields), Some(blob)) = (crate::nif_extra::decode(value), blob_of(value)) else { return Cow::Borrowed(value) };
    let Ok(mut hkx) = havok_native::hkx::read_packfile(&blob) else { return Cow::Borrowed(value) };
    if !apply(scene, key, &mut hkx, warnings) {
        return Cow::Borrowed(value);
    }
    let order = havok_native::cloth::bake::vanilla_object_order(hkx.objects());
    hkx.reorder_objects_remap_pointers(order);
    let rebuilt = havok_native::hkx::write_hkx(&hkx, &mut havok_native::hkx::descriptors::DescriptorRegistry::new());
    fields.insert("Binary Data".into(), nif_core_native::cloth::bytes_to_byte_array(&rebuilt));
    let mut block = NifBlock::new(0, "BSClothExtraData");
    block.fields = fields;
    Cow::Owned(crate::nif_extra::encode(&block))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_export::write_scene;
    use crate::nif_import::read_scene;

    const HAIR: &str = "actors/character/characterassets/hair/female/femalehair05_facebones.nif";
    const OUTFIT: &str = "armor/dcguard/foutfit.nif";

    fn vanilla(file: &str) -> Option<Vec<u8>> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        Some(std::fs::read(std::path::Path::new(&root).join("Meshes").join(file)).unwrap())
    }

    fn blobs(nif: &[u8]) -> Vec<Vec<u8>> {
        nif_core_native::cloth::extract_cloth_blobs(nif).unwrap()
    }

    /// Paths (array indices dropped) of every leaf that differs between two packfiles of the same shape.
    fn diff(a: &HkxValue, b: &HkxValue, path: &str, out: &mut std::collections::BTreeSet<String>) {
        match (a, b) {
            (HkxValue::Object(x), HkxValue::Object(y)) => {
                assert_eq!(x.iter().map(|m| &m.name).collect::<Vec<_>>(), y.iter().map(|m| &m.name).collect::<Vec<_>>(), "{path}");
                for (p, q) in x.iter().zip(y) {
                    diff(&p.value, &q.value, &format!("{path}.{}", p.name), out);
                }
            }
            (HkxValue::Array(x), HkxValue::Array(y)) if x.len() == y.len() => x.iter().zip(y).for_each(|(p, q)| diff(p, q, path, out)),
            (HkxValue::F32List(x), HkxValue::F32List(y)) if x.len() == y.len() => {
                if x.iter().zip(y).any(|(p, q)| p.to_bits() != q.to_bits()) {
                    out.insert(path.to_string());
                }
            }
            (HkxValue::F32(x), HkxValue::F32(y)) => {
                if x.to_bits() != y.to_bits() {
                    out.insert(path.to_string());
                }
            }
            _ if std::mem::discriminant(a) != std::mem::discriminant(b) => panic!("{path}: {a:?} became {b:?}"),
            _ => {
                if a != b {
                    out.insert(format!("{path}#"));
                }
            }
        }
    }

    fn changed_fields(before: &[u8], after: &[u8]) -> std::collections::BTreeSet<String> {
        let (a, b) = (havok_native::hkx::read_packfile(before).unwrap(), havok_native::hkx::read_packfile(after).unwrap());
        let classes = |h: &HkxFile| h.objects().iter().map(|o| o.class_name.clone()).collect::<Vec<_>>();
        assert_eq!(classes(&a), classes(&b));
        let mut out = std::collections::BTreeSet::new();
        for (p, q) in a.objects().iter().zip(b.objects()) {
            diff(&HkxValue::Object(p.members.clone()), &HkxValue::Object(q.members.clone()), &p.class_name, &mut out);
        }
        out
    }

    fn set_prop(node: &mut SceneNode, key: &str, value: String) {
        node.props.iter_mut().find(|(k, _)| k == key).unwrap().1 = value;
    }

    /// Unedited cloth exports byte-exact; edits to a channel, a sim parameter and a collidable
    /// rebuild a blob that differs from vanilla in exactly those fields and re-imports with them.
    #[test]
    fn vanilla_cloth_edits_round_trip() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let sim = scene.nodes.iter().position(|n| prop(&n.props, SIM_PROP).is_some()).expect("particle mesh");
        let capsules = scene.nodes.iter().filter(|n| prop(&n.props, "cloth_shape") == Some("capsule")).count();
        assert_eq!((scene.nodes[sim].mesh.as_ref().unwrap().vertices.len(), capsules), (30, 3));
        assert_eq!(prop(&scene.nodes[sim].props, "cloth_gravity"), Some("0,0,-686.7"));
        assert_eq!(scene.nodes.iter().find(|n| n.name.ends_with("Collidable_Chest002")).and_then(|n| prop(&n.props, "cloth_bone")), Some("Chest"));

        let (written, _) = write_scene(&scene).unwrap();
        assert_eq!(blobs(&written), blobs(&bytes), "unedited cloth must stay byte-exact");

        let mesh = scene.nodes[sim].mesh.as_mut().unwrap();
        let free = mesh.colors.iter().position(|c| c[0] > 0.5).unwrap();
        mesh.colors[free][2] *= 0.5;
        set_prop(&mut scene.nodes[sim], "cloth_damping", "0.5".into());
        let capsule = scene.nodes.iter().position(|n| prop(&n.props, "cloth_shape") == Some("capsule")).unwrap();
        set_prop(&mut scene.nodes[capsule], "cloth_radius", "5".into());
        let (written, _) = write_scene(&scene).unwrap();
        let fields = changed_fields(&blobs(&bytes)[0], &blobs(&written)[0]);
        let expected = ["hclSimClothData.particleDatas.mass", "hclSimClothData.particleDatas.invMass", "hclSimClothData.totalMass", "hclSimClothData.simulationInfo.globalDampingPerSecond", "hclCapsuleShape.radius"];
        assert_eq!(fields, expected.iter().map(|s| s.to_string()).collect(), "rebuilt blob changed other fields");

        let again = read_scene(&written, "").unwrap();
        let node = again.nodes.iter().find(|n| prop(&n.props, SIM_PROP).is_some()).unwrap();
        assert_eq!(prop(&node.props, "cloth_damping"), Some("0.5"));
        let edited = scene.nodes[sim].mesh.as_ref().unwrap().colors[free][2] * prop(&scene.nodes[sim].props, "cloth_mass_scale").unwrap().parse::<f32>().unwrap();
        let back = node.mesh.as_ref().unwrap().colors[free][2] * prop(&node.props, "cloth_mass_scale").unwrap().parse::<f32>().unwrap();
        assert!((edited - back).abs() < 1e-4, "{edited} vs {back}");
        assert!(again.nodes.iter().any(|n| prop(&n.props, "cloth_radius") == Some("5")));
    }

    #[test]
    fn vanilla_clothing_max_distance_and_fixed_edits() {
        let Some(bytes) = vanilla(OUTFIT) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let sim = scene.nodes.iter().position(|n| prop(&n.props, SIM_PROP).is_some()).unwrap();
        let (written, _) = write_scene(&scene).unwrap();
        assert_eq!(blobs(&written), blobs(&bytes));

        let mesh = scene.nodes[sim].mesh.as_mut().unwrap();
        let constrained = mesh.colors.iter().position(|c| c[0] > 0.5 && c[1] > 0.0).unwrap();
        mesh.colors[constrained][1] *= 0.5;
        let fixed = mesh.colors.iter().position(|c| c[0] < 0.5).unwrap();
        mesh.colors[fixed][0] = 1.0;
        let (written, warnings) = write_scene(&scene).unwrap();
        let fields = changed_fields(&blobs(&bytes)[0], &blobs(&written)[0]);
        for f in ["hclLocalRangeConstraintSet.localConstraints.maximumDistance", "hclSimClothData.fixedParticles#", "hclMoveParticlesOperator.vertexParticlePairs#"] {
            assert!(fields.iter().any(|x| x.starts_with(f.trim_end_matches('#'))), "{f} not in {fields:?} ({warnings:?})");
        }
        let again = read_scene(&written, "").unwrap();
        let colors = &again.nodes.iter().find(|n| prop(&n.props, SIM_PROP).is_some()).unwrap().mesh.as_ref().unwrap().colors;
        assert!(colors[fixed][0] > 0.5, "freed particle is simulated after re-import");
    }

    fn sim_node(scene: &Scene) -> usize {
        scene.nodes.iter().position(|n| prop(&n.props, SIM_PROP).is_some()).unwrap()
    }

    /// Moving a free particle rewrites what its rest position feeds and nothing else; a moved
    /// collidable node moves its shape inside the bone frame.
    #[test]
    fn moved_particles_and_collidables_reach_the_blob() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let sim = sim_node(&scene);
        let mesh = scene.nodes[sim].mesh.as_mut().unwrap();
        let free = mesh.colors.iter().position(|c| c[0] > 0.5).unwrap();
        let rest = mesh.vertices[free];
        mesh.vertices[free][1] += 1.5;
        let capsule = scene.nodes.iter().position(|n| n.name.ends_with("Collidable_Head002")).unwrap();
        let tm_before = scene.nodes[capsule].local;
        scene.nodes[capsule].local[3][2] += 2.0;
        let (written, warnings) = write_scene(&scene).unwrap();
        assert!(warnings.iter().all(|w| !w.contains("Cloth")), "{warnings:?}");
        let fields = changed_fields(&blobs(&bytes)[0], &blobs(&written)[0]);
        let expected = [
            "hclSimClothPose.positions",
            "hclStandardLinkConstraintSet.links.restLength",
            "hclStretchLinkConstraintSet.links.restLength",
            "hclBendStiffnessConstraintSet.links.weightA",
            "hclBendStiffnessConstraintSet.links.weightB",
            "hclBendStiffnessConstraintSet.links.weightC",
            "hclBendStiffnessConstraintSet.links.weightD",
            "hclBendStiffnessConstraintSet.links.restCurvature",
            "hclObjectSpaceSkinPNOperator.localPNs.localPosition#",
            "hclSimpleMeshBoneDeformOperator.localBoneTransforms",
            "hclCapsuleShape.start",
            "hclCapsuleShape.end",
            "hclCapsuleShape.dir",
            "hclCapsuleShape.capLenSqrdInv",
        ];
        let expected: std::collections::BTreeSet<String> = expected.iter().map(|s| s.to_string()).collect();
        assert!(fields.iter().all(|f| expected.contains(f)), "unexpected {fields:?}");
        for f in ["hclSimClothPose.positions", "hclStandardLinkConstraintSet.links.restLength", "hclObjectSpaceSkinPNOperator.localPNs.localPosition#", "hclCapsuleShape.start"] {
            assert!(fields.contains(f), "{f} missing from {fields:?}");
        }

        let again = read_scene(&written, "").unwrap();
        let node = &again.nodes[sim_node(&again)];
        let back = node.mesh.as_ref().unwrap().vertices[free];
        assert_eq!(back, [rest[0], rest[1] + 1.5, rest[2]]);
        let (hkx, old) = (havok_native::hkx::read_packfile(&blobs(&written)[0]).unwrap(), havok_native::hkx::read_packfile(&blobs(&bytes)[0]).unwrap());
        let pose = |h: &HkxFile| -> Vec<[f32; 4]> { items(member(&h.objects().iter().find(|o| o.class_name == "hclSimClothPose").unwrap().members, "positions")).iter().map(|v| vector(Some(v))).collect() };
        let (now, was) = (pose(&hkx), pose(&old));
        let dist = |p: &[[f32; 4]], a: usize, b: usize| (0..3).map(|k| (p[a][k] - p[b][k]).powi(2)).sum::<f32>().sqrt();
        let links = |h: &HkxFile| items(member(&h.objects().iter().find(|o| o.class_name == "hclStandardLinkConstraintSet").unwrap().members, "links")).to_vec();
        for (l, m) in links(&hkx).iter().zip(links(&old)) {
            let (l, m) = (l.as_object_members().unwrap(), m.as_object_members().unwrap());
            let (a, b) = (index(member(l, "particleA").unwrap()), index(member(l, "particleB").unwrap()));
            let ratio = number(member(m, "restLength")) / dist(&was, a, b);
            assert!((number(member(l, "restLength")) - ratio * dist(&now, a, b)).abs() < 1e-3);
        }
        // The capsule keeps its bone frame; its ends carry the move. Bone frame Z in collidable space.
        let tube = again.nodes.iter().find(|n| n.name.ends_with("Collidable_Head002")).unwrap();
        assert_eq!(tube.local, tm_before);
        let (a0, a1) = (floats(prop(&scene.nodes[capsule].props, "cloth_start").unwrap()), floats(prop(&tube.props, "cloth_start").unwrap()));
        let moved = point(&tm_before, [a1[0], a1[1], a1[2]]);
        let original = point(&tm_before, [a0[0], a0[1], a0[2]]);
        assert!((moved[2] - original[2] - 2.0).abs() < 1e-3 && (moved[0] - original[0]).abs() < 1e-3, "{moved:?} vs {original:?}");
    }

    /// Exported vertices split by seams map back through the vertex map; a changed triangle list is
    /// refused, not guessed at.
    #[test]
    fn vertex_map_and_topology_changes() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let sim = sim_node(&scene);
        {
            let node = &mut scene.nodes[sim];
            let mesh = node.mesh.as_mut().unwrap();
            let n = mesh.vertices.len();
            let map: Vec<usize> = (0..n).chain(mesh.triangles[0].iter().map(|&v| v as usize)).collect();
            for k in 0..3 {
                mesh.vertices.push(mesh.vertices[mesh.triangles[0][k] as usize]);
                mesh.colors.push(mesh.colors[mesh.triangles[0][k] as usize]);
                mesh.normals.push([0.0, 0.0, 1.0]);
                mesh.uvs.push([0.0; 2]);
            }
            mesh.triangles[0] = [n as u32, n as u32 + 1, n as u32 + 2];
            node.props.push((VERTEX_MAP_PROP.into(), map.iter().map(usize::to_string).collect::<Vec<_>>().join(",")));
        }
        let (written, _) = write_scene(&scene).unwrap();
        assert_eq!(blobs(&written), blobs(&bytes), "seam-split vertices are not an edit");

        scene.nodes[sim].mesh.as_mut().unwrap().triangles.pop();
        let (written, warnings) = write_scene(&scene).unwrap();
        assert!(warnings.iter().any(|w| w.contains("cloth rebuilt")), "{warnings:?}");
        assert_ne!(blobs(&written), blobs(&bytes));
    }

    /// Painting max distance on a particle without a range: hair has no local range set, so the
    /// first one is created and runs before the links; the next one joins it.
    #[test]
    fn max_distance_adds_the_local_range_set() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let sim = sim_node(&scene);
        set_prop(&mut scene.nodes[sim], "cloth_max_distance", "8".into());
        let free = {
            let mesh = scene.nodes[sim].mesh.as_mut().unwrap();
            let free = mesh.colors.iter().position(|c| c[0] > 0.5).unwrap();
            mesh.colors[free][1] = 0.5;
            free
        };
        let (written, _) = write_scene(&scene).unwrap();
        let hkx = havok_native::hkx::read_packfile(&blobs(&written)[0]).unwrap();
        let cloth = sim_objects(&hkx)[0];
        let sets = pointers(member(&hkx.objects()[cloth].members, "staticConstraintSets"));
        assert_eq!(hkx.objects()[sets[3]].class_name, "hclLocalRangeConstraintSet");
        let classes = hkx.objects().iter().map(|o| o.class_name.as_str()).collect::<Vec<_>>();
        assert!(classes.iter().position(|c| *c == "hclLocalRangeConstraintSet") < classes.iter().position(|c| *c == "hclSimClothPose"), "{classes:?}");
        let exec = items(member(&hkx.objects()[simulate_operators(&hkx, 0)[0]].members, "constraintExecution")).iter().map(|v| number(Some(v)) as i32).collect::<Vec<_>>();
        assert_eq!(exec, [3, 0, 2, 1, -1]);
        let c = items(member(&hkx.objects()[sets[3]].members, "localConstraints"))[0].as_object_members().unwrap().to_vec();
        assert_eq!((index(member(&c, "particleIndex").unwrap()), number(member(&c, "maximumDistance"))), (free, 4.0));
        let gather = items(member(&hkx.objects()[cloth_operators(&hkx, "hclGatherAllVerticesOperator")[0]].members, "vertexInputFromVertexOutput"));
        assert_eq!(index(member(&c, "referenceVertex").unwrap()) as i64, number(Some(&gather[free])) as i64);

        let mut again = read_scene(&written, "").unwrap();
        let sim = sim_node(&again);
        let second = {
            let mesh = again.nodes[sim].mesh.as_mut().unwrap();
            assert!((mesh.colors[free][1] - 1.0).abs() < 1e-5);
            let second = mesh.colors.iter().enumerate().position(|(i, c)| i != free && c[0] > 0.5).unwrap();
            mesh.colors[second][1] = 0.25;
            second
        };
        let (written, _) = write_scene(&again).unwrap();
        let hkx = havok_native::hkx::read_packfile(&blobs(&written)[0]).unwrap();
        let sets = local_range_sets(&hkx, sim_objects(&hkx)[0]);
        assert_eq!(sets.len(), 1);
        let list = items(member(&hkx.objects()[sets[0]].members, "localConstraints"));
        assert_eq!(list.len(), 2);
        assert_eq!(index(member(list[1].as_object_members().unwrap(), "particleIndex").unwrap()), second);
    }

    /// Deleting a collidable node removes it and its mask bit; a node tagged new becomes one on its
    /// bone with the frame vanilla stores for that bone.
    #[test]
    fn collidables_add_and_remove() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let old = havok_native::hkx::read_packfile(&blobs(&bytes)[0]).unwrap();
        let head_frame = old.objects().iter().find(|o| o.class_name == "hclCollidable" && matches!(member(&o.members, "name"), Some(HkxValue::String { value, .. }) if value == "Collidable_Head002")).map(|o| collidable_tm(&o.members)).unwrap();
        let key = prop(&scene.nodes[sim_node(&scene)].props, SIM_PROP).unwrap().rsplit_once('|').unwrap().0.to_string();
        let neck = scene.nodes.iter().position(|n| n.name.ends_with("Collidable_Neck001")).unwrap();
        scene.nodes.remove(neck);
        scene.nodes.push(SceneNode {
            name: "Owner:Cloth[0]:Collidable_New".into(),
            parent: Some(0),
            local: head_frame,
            hidden: false,
            mesh: None,
            material: None,
            props: vec![
                (COLLIDABLE_PROP.into(), format!("{key}|0|{NEW_COLLIDABLE}")),
                ("cloth_bone".into(), "Head".into()),
                ("cloth_shape".into(), "capsule".into()),
                ("cloth_start".into(), "0,0,0".into()),
                ("cloth_end".into(), "5,0,0".into()),
                ("cloth_radius".into(), "3".into()),
            ],
        });
        let (written, warnings) = write_scene(&scene).unwrap();
        assert!(warnings.is_empty() || warnings.iter().all(|w| !w.contains("ollidable")), "{warnings:?}");
        let hkx = havok_native::hkx::read_packfile(&blobs(&written)[0]).unwrap();
        let cloth = &hkx.objects()[sim_objects(&hkx)[0]];
        let cols = pointers(member(&cloth.members, "perInstanceCollidables"));
        assert_eq!(cols.len(), 3);
        let new = &hkx.objects()[cols[2]];
        assert!(matches!(member(&new.members, "name"), Some(HkxValue::String { value, .. }) if value == "Collidable_New"));
        let frame = collidable_tm(&new.members);
        assert!((0..4).all(|r| (0..3).all(|k| (frame[r][k] - head_frame[r][k]).abs() < 1e-3)), "{frame:?} vs {head_frame:?}");
        let classes_old: Vec<&str> = old.objects().iter().map(|o| o.class_name.as_str()).collect();
        let classes_new: Vec<&str> = hkx.objects().iter().map(|o| o.class_name.as_str()).collect();
        assert_eq!(classes_old, classes_new, "same object layout after one out, one in");
        let member_names = |o: &havok_native::hkx::HkxObject| o.members.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
        let (shape_old, shape_new) = (old.objects().iter().find(|o| o.class_name == "hclCapsuleShape").unwrap(), hkx.objects().iter().find(|o| o.class_name == "hclCapsuleShape").unwrap());
        assert_eq!(member_names(shape_old), member_names(shape_new));
        assert_eq!(member_names(old.objects().iter().find(|o| o.class_name == "hclCollidable").unwrap()), member_names(new));
        let map = member(&cloth.members, "collidableTransformMap").unwrap().as_object_members().unwrap();
        assert_eq!(items(member(map, "transformIndices")).len(), 3);
        assert_eq!(items(member(map, "offsets")).len(), 3);
        assert_eq!(index(&items(member(map, "transformIndices"))[2]), bone_names(&hkx).iter().position(|b| b == "Head").unwrap());
        assert_eq!(items(member(&cloth.members, "collidablePinchingDatas")).len(), 3);
        let masks: Vec<u32> = items(member(&cloth.members, "staticCollisionMasks")).iter().map(|m| number(Some(m)) as u32).collect();
        let fixed = items(member(&cloth.members, "fixedParticles")).iter().map(index).collect::<Vec<_>>();
        assert!(masks.iter().enumerate().all(|(p, &m)| if fixed.contains(&p) { m == 0 } else { m == 0b111 }), "{masks:?}");
        assert_eq!(number(member(&cloth.members, "maxCollisionPairs")) as u32, 72);
        let again = read_scene(&written, "").unwrap();
        assert!(again.nodes.iter().any(|n| n.name.ends_with("Collidable_New") && prop(&n.props, "cloth_bone") == Some("Head")));
    }

    #[test]
    fn removing_a_particle_rebuilds_the_cloth() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let sim = sim_node(&scene);
        let mesh = scene.nodes[sim].mesh.as_mut().unwrap();
        let victim = mesh.colors.iter().rposition(|c| c[0] > 0.5).unwrap();
        let (fixed_before, particles) = (mesh.colors.iter().filter(|c| c[0] < 0.5).count(), mesh.vertices.len());
        mesh.vertices.remove(victim);
        mesh.colors.remove(victim);
        mesh.normals.remove(victim);
        mesh.uvs.remove(victim);
        mesh.triangles.retain(|t| !t.contains(&(victim as u32)));
        mesh.triangles.iter_mut().flatten().for_each(|v| *v -= (*v > victim as u32) as u32);
        let (written, warnings) = write_scene(&scene).unwrap();
        assert!(warnings.iter().any(|w| w.contains("cloth rebuilt")), "{warnings:?}");
        let old = havok_native::hkx::read_packfile(&blobs(&bytes)[0]).unwrap();
        let hkx = havok_native::hkx::read_packfile(&blobs(&written)[0]).unwrap();
        // The particle mesh has no seams, so it copies where vanilla gathered from a split scratch buffer.
        let classes = |h: &HkxFile| h.objects().iter().map(|o| o.class_name.replace("GatherAllVertices", "CopyVertices")).collect::<Vec<_>>();
        assert_eq!(classes(&old), classes(&hkx));
        let cloth = &hkx.objects()[sim_objects(&hkx)[0]];
        assert_eq!(items(member(&cloth.members, "particleDatas")).len(), particles - 1);
        assert_eq!(items(member(&cloth.members, "fixedParticles")).len(), fixed_before);
        assert_eq!(pointers(member(&cloth.members, "perInstanceCollidables")).len(), 3);
        let data = havok_native::cloth::ClothData::from_hkx_file(&hkx).unwrap();
        let result = havok_native::cloth::validate_cloth_data(Some(&data));
        assert!(result.errors().is_empty(), "{:?}", result.errors());
    }

    #[test]
    fn deleted_constraint_set_leaves_the_blob() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let mut scene = read_scene(&bytes, "").unwrap();
        let sim = sim_node(&scene);
        let list = prop(&scene.nodes[sim].props, SETS_PROP).unwrap().to_string();
        let kept: Vec<&str> = list.split(',').filter(|e| !e.contains("StretchLink")).collect();
        assert_eq!(kept.len() + 1, list.split(',').count());
        set_prop(&mut scene.nodes[sim], SETS_PROP, kept.join(","));
        let (written, _) = write_scene(&scene).unwrap();
        let hkx = havok_native::hkx::read_packfile(&blobs(&written)[0]).unwrap();
        assert!(hkx.objects().iter().all(|o| o.class_name != "hclStretchLinkConstraintSet"));
        let count = pointers(member(&hkx.objects()[sim_objects(&hkx)[0]].members, "staticConstraintSets")).len();
        assert_eq!(count, kept.len());
        let op = simulate_operators(&hkx, 0)[0];
        let order: Vec<i32> = items(member(&hkx.objects()[op].members, "constraintExecution")).iter().map(|e| number(Some(e)) as i32).collect();
        let mut used: Vec<i32> = order.iter().copied().filter(|&e| e >= 0).collect();
        used.sort_unstable();
        assert_eq!(used, (0..count as i32).collect::<Vec<_>>(), "{order:?}");
    }

    #[test]
    fn bend_formula_matches_vanilla() {
        let Some(bytes) = vanilla(HAIR) else { return };
        let hkx = havok_native::hkx::read_packfile(&blobs(&bytes)[0]).unwrap();
        let objects = hkx.objects();
        let pose: Vec<[f64; 3]> = items(member(&objects.iter().find(|o| o.class_name == "hclSimClothPose").unwrap().members, "positions")).iter().map(|v| { let v = vector(Some(v)); [v[0], v[1], v[2]].map(f64::from) }).collect();
        let links = items(member(&objects.iter().find(|o| o.class_name == "hclBendStiffnessConstraintSet").unwrap().members, "links"));
        let close = links.iter().filter(|l| {
            let l = l.as_object_members().unwrap();
            let p = |n: &str| pose[index(member(l, n).unwrap())];
            let g = |n: &str| f64::from(number(member(l, n)));
            let (w, c) = havok_native::cloth::bake::bend_link_rest(p("particleA"), p("particleB"), p("particleC"), p("particleD"));
            ["weightA", "weightB", "weightC", "weightD"].iter().zip(w).all(|(n, v)| (g(n) - v).abs() < 1e-3) && (g("restCurvature") - c).abs() < 1e-3
        }).count();
        assert_eq!(close, links.len(), "bend links reproduced");
    }

    /// Every vanilla cloth blob imports and, unedited, exports byte-exact; every vanilla capsule and
    /// tapered capsule matches the shape the exporter derives from its ends and radii.
    #[test]
    #[ignore = "walks all of Meshes (~1 min); run when the cloth import or havok shape math changes"]
    fn every_vanilla_cloth_imports_unchanged() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out)
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("nif")) {
                    out.push(p)
                }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(&root).join("Meshes"), &mut files);
        let (mut count, mut shapes) = (0, 0);
        for f in files {
            let bytes = std::fs::read(&f).unwrap();
            if !bytes.windows(16).any(|w| w == b"BSClothExtraData") {
                continue;
            }
            count += 1;
            let scene = read_scene(&bytes, "").unwrap();
            for node in &scene.nodes {
                for (key, value) in node.props.iter().filter(|(k, _)| k.starts_with(CLOTH_EXTRA)) {
                    assert!(matches!(export_value(&scene, key, value, &mut Vec::new()), Cow::Borrowed(_)), "{}", f.display());
                }
            }
            shapes += scene.nodes.iter().filter(|n| prop(&n.props, COLLIDABLE_PROP).is_some()).count();
            for blob in blobs(&bytes) {
                let hkx = havok_native::hkx::read_packfile(&blob).unwrap();
                for shape in hkx.objects().iter().filter(|o| o.class_name.ends_with("CapsuleShape")) {
                    let v = |n: &str| vector(member(&shape.members, n));
                    let s = |n: &str| number(member(&shape.members, n));
                    let derived = if shape.class_name == "hclCapsuleShape" {
                        havok_native::cloth::bake::capsule_shape_members(v("start"), v("end"), s("radius"))
                    } else {
                        havok_native::cloth::bake::tapered_capsule_shape_members(v("small"), v("big"), s("smallRadius"), s("bigRadius"))
                    };
                    for m in derived {
                        let stored = member(&shape.members, &m.name).unwrap_or_else(|| panic!("{}: no {}", shape.class_name, m.name));
                        let (a, b) = match (stored, &m.value) {
                            (HkxValue::F32List(a), HkxValue::F32List(b)) => (a.clone(), b.clone()),
                            (a, b) => (vec![number(Some(a))], vec![number(Some(b))]),
                        };
                        let worst = a.iter().zip(&b).map(|(x, y)| (x - y).abs() / x.abs().max(1.0)).fold(0.0f32, f32::max);
                        assert!(worst < 1e-3, "{}: {}.{} {a:?} vs derived {b:?}", f.display(), shape.class_name, m.name);
                    }
                }
            }
        }
        assert_eq!(count, 412);
        println!("{count} cloth NIFs, {shapes} collidables");
    }
}
