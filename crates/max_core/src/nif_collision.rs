//! FO4 collision <-> Max proxy meshes. A node's `bhkNPCollisionObject` points at one body of the shared
//! `bhkPhysicsSystem` blob; each shape of that body becomes a proxy mesh under the node (node space, game units)
//! whose user props carry the body settings. Export groups a node's proxies back into one body (polytope,
//! compressed mesh, or a compound of several) and bakes every body into a single blob.

use std::collections::HashMap;

use havok_native::collision::capsule::fo4_capsule;
use havok_native::collision::compound::{CompoundChild, CompoundChildKind};
use havok_native::collision::compressed_mesh::BuildOptions;
use havok_native::collision::multi_body::{BodyMeta, BodyMotionType, build_fo4_multi_body_collision, build_fo4_multi_body_collision_with_constraints};
use havok_native::collision::{Constraint, ConstraintKind, MultiBodyShape, PositionMotor, PreviewMesh, SourceConvexShape, SourceLeafPrimitive, SourceLeafShape, build_constraints, extract_direct_raw_compressed_mesh_from_blob, extract_preview_meshes_from_blob, extract_source_leaf_shapes_from_blob, hull, source_polytope_from_points};
use havok_native::hkx::model::{HkxFile, HkxMember};
use havok_native::hkx::types::HkxValue;
use havok_native::convert::creature_ragdoll::{QsTransformIr, RigBoneIr, RigSkeletonIr, fo4_biped_part, fo4_ragdoll_data_from_physics_system};
use nif_core_native::model::{NifFile, NifValue};
use nif_core_native::operations::collision::{HAVOK_SCALE, ensure_root_havok_bsx_flag, get_collision_layers};
use nif_core_native::operations::collision_materials::{CollisionMaterial, collision_material_type_name, resolve_collision_material};

use crate::nif_import::{MeshData, Scene, SceneNode, link, member};
use crate::xform::{self, Tm};

/// User prop present on every collision proxy mesh.
pub const SHAPE_PROP: &str = "collision_shape";
/// User prop present on every constraint helper.
pub const CONSTRAINT_PROP: &str = "constraint_type";
const SYSTEM_PROP: &str = "collision_system";
const PART_PROP: &str = "collision_part";
const ANIMSTATIC: u8 = 2;

pub struct Proxy {
    pub mesh: MeshData,
    pub props: Vec<(String, String)>,
    /// The proxy in its node: identity, or a capsule/sphere's frame (capsule axis = local Z).
    pub local: Tm,
}

/// Size props of capsule and sphere proxies (game units); the mesh is only their preview.
pub(crate) const RADIUS_PROP: &str = "collision_radius";
pub(crate) const HALF_LENGTH_PROP: &str = "collision_half_length";

/// A capsule's frame (axis = local Z, centre at the origin) and half length.
pub(crate) fn capsule_frame(a: [f64; 3], b: [f64; 3]) -> Option<(Tm, f64)> {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if length <= 1e-6 {
        return None;
    }
    let cross = |u: [f64; 3], v: [f64; 3]| [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let z = d.map(|c| c / length);
    let x = cross(if z[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] }, z);
    let x_len = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
    let x = x.map(|c| c / x_len);
    let middle = [0, 1, 2].map(|k| (a[k] + b[k]) * 0.5);
    Some(([x, cross(z, x), z, middle], length * 0.5))
}

/// A phantom body's material `triggerType` (the BGS Collision Group's Phantom): vanilla bumpers are 2,
/// with material flags 0x200000 and body flags 16 (544 of them, every other body 0).
const TRIGGER_PROP: &str = "collision_trigger";
const TRIGGER_MATERIAL_FLAGS: i64 = 0x20_0000;
const TRIGGER_BODY_FLAGS: i64 = 16;
const DYNAMIC_BODY_FLAGS: i64 = 128;
/// `hknpBodyCinfo.flags` in hex, only where they differ from what export writes by default (1,257
/// vanilla dynamic bodies are 0x10080, the rest 128). A ragdoll's are always 0x10080.
const BODY_FLAGS_PROP: &str = "collision_body_flags";
/// `collisionFilterInfo` above the layer byte, in hex. Absent on an authored body, whose constrained
/// bodies take the builder's part numbering so they don't collide with each other.
const FILTER_PROP: &str = "collision_filter";
const RAW_SHAPE: &str = "raw_mesh";
/// Hex of a one-body physics blob holding a shape with no triangles (see `read_proxies`).
pub const RAW_PROP: &str = "collision_raw";

pub fn is_raw(props: &[(String, String)]) -> bool {
    prop(props, SHAPE_PROP) == Some(RAW_SHAPE)
}

fn raw_mesh(props: &[(String, String)]) -> Option<MultiBodyShape> {
    let hex = prop(props, RAW_PROP)?.trim();
    let bytes = (0..hex.len() / 2).map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()?;
    Some(MultiBodyShape::RawCompressedMesh { data: extract_direct_raw_compressed_mesh_from_blob(&bytes, 0).ok()?? })
}

/// A polytope's `convexRadius`, game units; without it export takes [`authored_convex_radius`].
const CONVEX_RADIUS_PROP: &str = "collision_convex_radius";

fn primitive(leaf: &SourceLeafShape) -> Option<(&'static str, Tm, Vec<(String, String)>)> {
    let s = HAVOK_SCALE as f64;
    let game = |v: [f32; 3]| v.map(|c| f64::from(c) * s);
    let size = |r: f64| ((r * 1e4).round() / 1e4).to_string();
    let radius = f64::from(leaf.convex_radius) * s;
    match leaf.primitive? {
        SourceLeafPrimitive::Sphere { center } => {
            let mut local = xform::IDENTITY;
            local[3] = game(center);
            Some(("sphere", local, vec![(RADIUS_PROP.into(), size(radius))]))
        }
        SourceLeafPrimitive::Capsule { a, b } => {
            let (a, b) = (game(a), game(b));
            let (frame, half) = capsule_frame(a, b)?;
            let props = vec![(RADIUS_PROP.into(), size(radius)), (HALF_LENGTH_PROP.into(), size(half))];
            Some(("capsule", frame, props))
        }
    }
}

#[derive(Clone, Default)]
struct BodyInfo {
    layer: u8,
    material_crc: Option<u32>,
    inverse_mass: f64,
    filter: u32,
    /// Linear and angular damping of the body's motion properties (ragdoll bodies).
    damping: Option<[f32; 2]>,
    constrained: bool,
    trigger: u8,
    flags: i64,
}

const DAMPING_PROP: &str = "collision_damping";
/// The human skeleton's ragdoll damping (vanilla: human 0.4/0.6, super mutant and yao guai 0.2/0.2,
/// dog 0.1/0.1), for ragdoll bodies without a prop.
const RAGDOLL_DAMPING: [f32; 2] = [0.400_390_63, 0.601_562_5];

fn members<'a>(members: &'a [HkxMember], name: &str) -> Option<&'a HkxValue> {
    members.iter().find(|m| m.name == name).map(|m| &m.value)
}

fn number(value: Option<&HkxValue>) -> Option<f64> {
    match value? {
        HkxValue::U8(v) => Some(f64::from(*v)),
        HkxValue::I8(v) => Some(f64::from(*v)),
        HkxValue::U16(v) => Some(f64::from(*v)),
        HkxValue::U32(v) => Some(f64::from(*v)),
        HkxValue::I32(v) => Some(f64::from(*v)),
        HkxValue::F32(v) => Some(f64::from(*v)),
        _ => None,
    }
}

/// Each body's motion properties index (bodyCinfos -> motionCinfos -> motionPropertiesId), None for
/// bodies without a motion or with the 0xFFFF "none" id.
fn motion_properties_ids(root: &[HkxMember]) -> Vec<Option<usize>> {
    let list = |name| match members(root, name) {
        Some(HkxValue::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    let motions = list("motionCinfos");
    list("bodyCinfos")
        .iter()
        .map(|body| {
            let motion = motions.get(number(members(body.as_object_members()?, "motionId"))? as usize)?;
            Some(number(members(motion.as_object_members()?, "motionPropertiesId"))? as usize).filter(|&id| id != usize::from(u16::MAX))
        })
        .collect()
}

fn ragdoll_damping(blob: &[u8]) -> Vec<Option<[f32; 2]>> {
    let Ok(hkx) = HkxFile::read(blob) else { return Vec::new() };
    let Some(root) = hkx.objects().first() else { return Vec::new() };
    let Some(HkxValue::Array(properties)) = members(&root.members, "motionProperties") else { return Vec::new() };
    motion_properties_ids(&root.members)
        .into_iter()
        .map(|id| {
            let p = properties.get(id?)?.as_object_members()?;
            Some([number(members(p, "linearDamping"))? as f32, number(members(p, "angularDamping"))? as f32])
        })
        .collect()
}

/// Gives every motion its own motion properties, as vanilla ragdolls do (`motionPropertiesId` =
/// motion index), each a copy of the builder's entry with its body's damping.
fn per_body_motion_properties(blob: &[u8], damping: &[[f32; 2]]) -> Result<Vec<u8>, String> {
    let hkx = HkxFile::read(blob).map_err(|e| format!("ragdoll motions: {e}"))?;
    let mut objects = hkx.objects().to_vec();
    let root = &mut objects.first_mut().ok_or("ragdoll motions: empty blob")?.members;
    let ids = motion_properties_ids(root);
    let Some(HkxValue::Array(properties)) = members(root, "motionProperties") else { return Ok(blob.to_vec()) };
    let Some(prototype) = properties.first().cloned() else { return Ok(blob.to_vec()) };
    let motion_ids: Vec<Option<usize>> = match members(root, "bodyCinfos") {
        Some(HkxValue::Array(bodies)) => bodies.iter().map(|b| number(members(b.as_object_members()?, "motionId")).map(|m| m as usize)).collect(),
        _ => Vec::new(),
    };
    let mut table = Vec::new();
    let mut new_ids = Vec::new();
    for (body, (motion, id)) in motion_ids.iter().zip(&ids).enumerate() {
        let (Some(motion), Some(_)) = (motion, id) else { continue };
        let mut entry = prototype.clone();
        for m in entry.as_object_members_mut().into_iter().flatten() {
            match m.name.as_str() {
                "linearDamping" => m.value = HkxValue::F32(damping[body][0]),
                "angularDamping" => m.value = HkxValue::F32(damping[body][1]),
                _ => {}
            }
        }
        new_ids.push((*motion, table.len()));
        table.push(entry);
    }
    for member in root.iter_mut() {
        match (member.name.as_str(), &mut member.value) {
            ("motionProperties", HkxValue::Array(items)) => *items = std::mem::take(&mut table),
            ("motionCinfos", HkxValue::Array(motions)) => {
                for &(motion, id) in &new_ids {
                    for m in motions.get_mut(motion).and_then(HkxValue::as_object_members_mut).into_iter().flatten() {
                        if m.name == "motionPropertiesId" {
                            m.value = HkxValue::U16(id as u16);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(HkxFile::from_tagxml(hkx.class_version(), hkx.contents_version().to_string(), objects).save())
}

/// Decoded physics systems of one NIF, keyed by block id: blob, bodies, and whether it is a
/// skeleton's `bhkRagdollSystem`.
#[derive(Default)]
pub struct Cache {
    systems: HashMap<usize, (Vec<u8>, Vec<BodyInfo>, bool)>,
}

const RAGDOLL_SYSTEM: &str = "bhkRagdollSystem";

fn blob_of(nif: &NifFile, block: usize) -> Option<Vec<u8>> {
    let data = nif.get_block(block).filter(|b| b.type_name == "bhkPhysicsSystem" || b.type_name == RAGDOLL_SYSTEM)?.get_field("Binary Data")?;
    match member(data, "Data").unwrap_or(data) {
        NifValue::Bytes(bytes) => Some(bytes.clone()),
        NifValue::Array(items) => Some(items.iter().map(|v| (v.as_i64() & 0xFF) as u8).collect()),
        _ => None,
    }
}

#[cfg(test)]
pub fn tests_blob(nif: &NifFile, block: usize) -> Option<Vec<u8>> {
    blob_of(nif, block)
}

fn body_triggers(blob: &[u8]) -> Vec<u8> {
    let Ok(hkx) = HkxFile::read(blob) else { return Vec::new() };
    let Some(root) = hkx.objects().first() else { return Vec::new() };
    let (Some(HkxValue::Array(bodies)), Some(HkxValue::Array(materials))) = (members(&root.members, "bodyCinfos"), members(&root.members, "materials")) else { return Vec::new() };
    bodies
        .iter()
        .map(|body| {
            let material = body.as_object_members().and_then(|b| number(members(b, "materialId"))).and_then(|id| materials.get(id as usize)).and_then(|m| m.as_object_members());
            material.and_then(|m| number(members(m, "triggerType"))).unwrap_or(0.0) as u8
        })
        .collect()
}

fn body_flags(blob: &[u8]) -> Vec<i64> {
    let Ok(hkx) = HkxFile::read(blob) else { return Vec::new() };
    let Some(root) = hkx.objects().first() else { return Vec::new() };
    let Some(HkxValue::Array(bodies)) = members(&root.members, "bodyCinfos") else { return Vec::new() };
    bodies.iter().map(|body| body.as_object_members().and_then(|b| number(members(b, "flags"))).unwrap_or(0.0) as i64).collect()
}

fn bodies_of(blob: &[u8]) -> Vec<BodyInfo> {
    let Ok(text) = havok_native::api::havok_collision_summary(blob) else { return Vec::new() };
    let Ok(summary) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let mut bodies = Vec::new();
    for body in summary["bodies"].as_array().into_iter().flatten() {
        let id = body["body_id"].as_u64().unwrap_or(0) as usize;
        if bodies.len() <= id {
            bodies.resize(id + 1, BodyInfo::default());
        }
        bodies[id] = BodyInfo {
            layer: body["layer"].as_u64().unwrap_or(1) as u8,
            material_crc: body["material_crc"].as_u64().and_then(|c| u32::try_from(c).ok()),
            inverse_mass: body["inverse_mass"].as_f64().unwrap_or(0.0),
            filter: body["collision_filter_info"].as_u64().unwrap_or(0) as u32,
            damping: None,
            constrained: false,
            trigger: 0,
            flags: 0,
        };
    }
    for (body, trigger) in bodies.iter_mut().zip(body_triggers(blob)) {
        body.trigger = trigger;
    }
    for (body, flags) in bodies.iter_mut().zip(body_flags(blob)) {
        body.flags = flags;
    }
    if let Ok((constraints, _)) = havok_native::collision::read_constraints(blob) {
        // A constraint to no other body of this system isn't exported, so it can't renumber anything.
        let count = bodies.len();
        for id in constraints.iter().filter(|c| c.body_a != c.body_b && (c.body_a as usize) < count && (c.body_b as usize) < count).flat_map(|c| [c.body_a as usize, c.body_b as usize]) {
            bodies[id].constrained = true;
        }
    }
    bodies
}

pub(crate) fn layer_name(layer: u8) -> String {
    get_collision_layers(None).iter().find(|(_, v)| *v == i64::from(layer)).map_or_else(|| layer.to_string(), |(n, _)| (*n).to_string())
}

pub(crate) fn flat_normals(vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0f32; 3]; vertices.len()];
    for t in triangles {
        let [a, b, c] = t.map(|i| vertices[i as usize]);
        let (e1, e2) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        for &i in t {
            for k in 0..3 {
                normals[i as usize][k] += n[k];
            }
        }
    }
    normals.iter().map(|n| {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 0.0 { n.map(|c| c / len) } else { [0.0, 0.0, 1.0] }
    }).collect()
}

#[cfg(test)]
mod tests {
    use havok_native::hkx::model::HkxObject;
    use havok_native::hkx::types::HkxValue;
    use nif_core_native::model::NifFile;

    use crate::nif_import::{MeshData, read_scene};

    fn bounds(m: &MeshData) -> ([f32; 3], [f32; 3]) {
        m.vertices.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), v| (std::array::from_fn(|i| lo[i].min(v[i])), std::array::from_fn(|i| hi[i].max(v[i]))))
    }

    /// Proxies are in their node's space, not world space: the windows of this vanilla SCOL sit on
    /// physics nodes ~900 units from the origin, and their collision is centred on those nodes.
    #[test]
    fn proxies_are_in_node_space() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let scene = read_scene(&std::fs::read(format!("{root}/Meshes/SCOL/Fallout4.esm/cm0001c169.nif")).unwrap(), "").unwrap();
        let mut checked = 0;
        for proxy in scene.nodes.iter().filter(|n| n.props.iter().any(|(k, _)| k == super::SHAPE_PROP)) {
            let node = &scene.nodes[proxy.parent.unwrap()];
            let t = node.local[3];
            let distance = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
            if !node.name.starts_with("HitExtAWindow") || distance < 100.0 {
                continue;
            }
            let (lo, hi) = bounds(proxy.mesh.as_ref().unwrap());
            let center: [f64; 3] = std::array::from_fn(|i| f64::from(lo[i] + hi[i]) * 0.5);
            let offset = (center[0] * center[0] + center[1] * center[1] + center[2] * center[2]).sqrt();
            assert!(offset < distance * 0.5, "{}: proxy centre {center:?} vs node at {t:?}", node.name);
            checked += 1;
        }
        assert!(checked >= 2, "expected the two window nodes");
    }

    /// Shape classes of every physics system in a NIF, and each compound instance's shape class
    /// with its size word (hknpShapeInstance transform column 2 w).
    fn shape_layout(bytes: &[u8]) -> (Vec<String>, Vec<(String, u32)>) {
        let nif = NifFile::from_bytes(bytes, None).unwrap();
        let (mut classes, mut instances) = (Vec::new(), Vec::new());
        for block in 0..nif.blocks.len() {
            let Some(blob) = super::blob_of(&nif, block) else { continue };
            let hkx = havok_native::hkx::model::HkxFile::read(&blob).unwrap();
            let objects = hkx.objects();
            classes.extend(objects.iter().map(|o| o.class_name.clone()));
            for o in objects.iter().filter(|o| o.class_name == "hknpDynamicCompoundShape") {
                let instances_member = o.members.iter().find(|m| m.name == "instances").unwrap();
                let elements = instances_member.value.as_object_members().unwrap().iter().find(|m| m.name == "elements").unwrap();
                let HkxValue::Array(items) = &elements.value else { panic!("instances") };
                for item in items {
                    let members = item.as_object_members().unwrap();
                    let shape = members.iter().find_map(|m| match (m.name.as_str(), &m.value) { ("shape", HkxValue::Pointer(Some(i))) => Some(*i), _ => None }).unwrap();
                    let size = members.iter().find_map(|m| match (m.name.as_str(), &m.value) { ("transform", HkxValue::F32List(t)) => Some(t[11].to_bits()), _ => None }).unwrap();
                    instances.push((objects[shape].class_name.clone(), size));
                }
            }
        }
        (classes, instances)
    }

    /// Vanilla bodies round-trip with the shape kinds vanilla uses: a compressed mesh beside polytopes in one compound,
    /// flat and point-sized hulls as hknpConvexShape, a lone dynamic sphere, "no material" (CRC 0), and a ragdoll with a
    /// massless body.
    #[test]
    fn vanilla_collision_kinds_round_trip() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let cases: [(&str, &[&str]); 6] = [
            ("architecture/buildings/bldgbrick3story6x2rescustomenta.nif", &["hknpDynamicCompoundShape", "hknpCompressedMeshShape", "hknpConvexPolytopeShape"]),
            ("architecture/buildings/decokit/decomaina1x1winc01.nif", &["hknpConvexShape"]),
            ("setdressing/foodandfoodware/kitchenshortening01.nif", &["hknpDynamicCompoundShape", "hknpConvexShape", "hknpConvexPolytopeShape"]),
            ("actors/dlc01/robot/parts/assaultron/assaultronconstructionarmleftarmor_10.nif", &["hknpSphereShape"]),
            ("interiors/institute/main/inspylonlower02.nif", &["hknpCompressedMeshShape"]),
            ("actors/dlc01/turret/characterassets/skeletonmountedlight.nif", &["hknpRagdollData", "hknpCapsuleShape"]),
        ];
        for (file, classes) in cases {
            let path = std::path::Path::new(&root).join("Meshes").join(file);
            crate::nif_export::tests::compare(&path).unwrap_or_else(|e| panic!("{file}: {e}"));
            let bytes = std::fs::read(&path).unwrap();
            let (written, _) = crate::nif_export::write_scene(&read_scene(&bytes, "").unwrap()).unwrap();
            let (found, instances) = shape_layout(&written);
            for class in classes {
                assert!(found.iter().any(|c| c == class), "{file}: no {class} in {found:?}");
            }
            if file.contains("bldgbrick") {
                let (_, mut vanilla) = shape_layout(&bytes);
                let mut ours = instances;
                vanilla.sort();
                ours.sort();
                assert_eq!(vanilla, ours, "{file}: compound instances");
            }
        }
    }

    fn ragdoll_blob_len(bytes: &[u8]) -> usize {
        let nif = NifFile::from_bytes(bytes, None).unwrap();
        let system = nif.blocks.iter().position(|b| b.type_name == super::RAGDOLL_SYSTEM).expect("ragdoll system");
        super::blob_of(&nif, system).unwrap().len()
    }

    /// The human ragdoll is capsules: they come back as capsules with vanilla's hull, and the rebuilt system stays
    /// near vanilla's size.
    #[test]
    fn capsules_round_trip_as_capsules() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let bytes = std::fs::read(format!("{root}/Meshes/Actors/Character/CharacterAssets/skeleton.nif")).unwrap();
        let nif = NifFile::from_bytes(&bytes, None).unwrap();
        let blob = super::blob_of(&nif, nif.blocks.iter().position(|b| b.type_name == super::RAGDOLL_SYSTEM).unwrap()).unwrap();
        let Some(havok_native::collision::SourcePrimitiveShape::Capsule(c)) = havok_native::collision::extract_direct_source_primitive_from_blob(&blob, 0).unwrap() else { panic!("body 0 is a capsule") };
        let mine = havok_native::collision::capsule::fo4_capsule([c.a[0], c.a[1], c.a[2]], [c.b[0], c.b[1], c.b[2]], c.convex_radius).unwrap();
        for (v, m) in c.hull.vertices.iter().zip(&mine.hull.vertices) {
            assert!((0..3).all(|k| (v[k] - m[k]).abs() < 1e-6), "hull {:?} vs {:?}", c.hull.vertices, mine.hull.vertices);
        }

        let scene = read_scene(&bytes, "").unwrap();
        let capsules = scene.nodes.iter().filter(|n| n.props.iter().any(|(k, v)| k == super::SHAPE_PROP && v == "capsule")).count();
        assert!(capsules >= 10, "{capsules} capsule proxies");
        let (out, warnings) = crate::nif_export::write_scene(&scene).unwrap();
        let (before, after) = (ragdoll_blob_len(&bytes), ragdoll_blob_len(&out));
        eprintln!("ragdoll system {before} -> {after} bytes");
        assert!(after * 10 <= before * 13, "ragdoll system {before} -> {after} bytes, warnings {warnings:?}");
    }

    fn ragdoll_motion_properties(bytes: &[u8]) -> Vec<HkxValue> {
        let nif = NifFile::from_bytes(bytes, None).unwrap();
        let blob = super::blob_of(&nif, nif.blocks.iter().position(|b| b.type_name == super::RAGDOLL_SYSTEM).unwrap()).unwrap();
        let hkx = havok_native::hkx::model::HkxFile::read(&blob).unwrap();
        let root = &hkx.objects()[0].members;
        let Some(HkxValue::Array(table)) = super::members(root, "motionProperties") else { panic!("motionProperties") };
        let ids: Vec<usize> = super::motion_properties_ids(root).into_iter().map(Option::unwrap).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "one motion properties entry per body");
        assert_eq!(table.len(), ids.len());
        ids.iter().map(|&i| table[i].clone()).collect()
    }

    /// Vanilla ragdolls give each body its own motion properties with the skeleton's damping
    /// (human 0.4/0.6, super mutant and yao guai 0.2, dog 0.1): imported as `collision_damping`, they
    /// come back member for member.
    #[test]
    fn ragdoll_motion_properties_match_vanilla() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        for (file, damping) in [("Character", "0.40039063,0.6015625"), ("Dogmeat", "0.100097656,0.100097656"), ("YaoGuai", "0.20019531,0.20019531"), ("SuperMutant", "0.20019531,0.20019531")] {
            let bytes = std::fs::read(format!("{root}/Meshes/Actors/{file}/CharacterAssets/skeleton.nif")).unwrap();
            let scene = read_scene(&bytes, "").unwrap();
            assert!(scene.nodes.iter().any(|n| n.props.iter().any(|(k, v)| k == super::DAMPING_PROP && v == damping)), "{file}: damping prop");
            let (out, _) = crate::nif_export::write_scene(&scene).unwrap();
            let (vanilla, ours) = (ragdoll_motion_properties(&bytes), ragdoll_motion_properties(&out));
            assert_eq!(vanilla.len(), ours.len(), "{file}");
            for (v, o) in vanilla.iter().zip(&ours) {
                assert_eq!(format!("{v:?}"), format!("{o:?}"), "{file}");
            }
        }
    }

    /// CK-merged SCOL bodies with no triangles survive export with their compressed mesh data.
    #[test]
    fn scol_bodies_without_triangles_are_kept() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        for file in ["cm000018f8", "cm000018fa", "cm00001900"] {
            let path = std::path::PathBuf::from(format!("{root}/Meshes/SCOL/dlccoast.esm/{file}.nif"));
            let bytes = std::fs::read(&path).unwrap();
            let scene = read_scene(&bytes, "").unwrap();
            let raw = scene.nodes.iter().filter(|n| super::is_raw(&n.props)).count();
            assert!(raw >= 1 && !scene.warnings.iter().any(|w| w.contains("no decodable")), "{file}: {raw} {:?}", scene.warnings);
            let (out, _) = crate::nif_export::write_scene(&scene).unwrap();
            let objects = |b: &[u8]| NifFile::from_bytes(b, None).unwrap().blocks.iter().filter(|x| x.type_name == "bhkNPCollisionObject").count();
            assert_eq!(objects(&bytes), objects(&out), "{file}");
            crate::nif_export::tests::compare(&path).unwrap_or_else(|e| panic!("{file}: {e}"));
            let meshes = |b: &[u8]| {
                let nif = NifFile::from_bytes(b, None).unwrap();
                let blob = (0..nif.blocks.len()).find_map(|i| super::blob_of(&nif, i)).unwrap();
                let d = havok_native::collision::extract_direct_raw_compressed_mesh_from_blob(&blob, 0).unwrap().unwrap();
                (d.sections, d.shared_vertices, d.num_primitive_keys, d.master_tree_nodes)
            };
            assert_eq!(meshes(&bytes), meshes(&out), "{file}");
        }
        // A degenerate body exported beside a real compressed mesh stays raw, not its neighbour's mesh.
        crate::nif_export::tests::compare(std::path::Path::new(&format!("{root}/Meshes/SCOL/dlccoast.esm/cm00002d0e.nif"))).unwrap();
    }

    fn hull_radii(bytes: &[u8]) -> Vec<f32> {
        let nif = NifFile::from_bytes(bytes, None).unwrap();
        let mut radii = Vec::new();
        for block in 0..nif.blocks.len() {
            let Some(blob) = super::blob_of(&nif, block) else { continue };
            let hkx = havok_native::hkx::model::HkxFile::read(&blob).unwrap();
            for o in hkx.objects().iter().filter(|o| matches!(o.class_name.as_str(), "hknpConvexPolytopeShape" | "hknpConvexShape")) {
                let Some(HkxValue::F32(r)) = super::members(&o.members, "convexRadius") else { panic!("radius") };
                radii.push(*r);
            }
        }
        radii.sort_by(f32::total_cmp);
        radii
    }

    /// Radii are per shape in vanilla (0.0068, 0.01, 0.05, thinnest half extents...): they come back
    /// shape for shape, in lone bodies and compounds. Without the prop, export takes the authored rule.
    #[test]
    fn convex_radius_round_trips_and_authored_bodies_take_the_rule() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        for file in ["setdressing/crates/woodenbarrel01dest.nif", "actors/bloatfly/characterassets/bloatflydeathexplosion.nif", "architecture/buildings/bldgbrick3story6x2rescustomenta.nif", "setdressing/foodandfoodware/kitchenshortening01.nif"] {
            let bytes = std::fs::read(format!("{root}/Meshes/{file}")).unwrap();
            let (out, _) = crate::nif_export::write_scene(&read_scene(&bytes, "").unwrap()).unwrap();
            let (vanilla, ours) = (hull_radii(&bytes), hull_radii(&out));
            assert!(!vanilla.is_empty(), "{file}");
            assert_eq!(vanilla.len(), ours.len(), "{file}");
            for (v, o) in vanilla.iter().zip(&ours) {
                assert!((v - o).abs() < 5e-7, "{file}: {v} vs {o}");
            }
        }
        // The barrel's debris box: thinnest half extent 0.0068, under the 0.01 rule.
        let bytes = std::fs::read(format!("{root}/Meshes/setdressing/crates/woodenbarrel01dest.nif")).unwrap();
        let mut scene = read_scene(&bytes, "").unwrap();
        for node in &mut scene.nodes {
            node.props.retain(|(k, _)| k != super::CONVEX_RADIUS_PROP);
        }
        let (out, _) = crate::nif_export::write_scene(&scene).unwrap();
        assert!((hull_radii(&out)[0] - hull_radii(&bytes)[0]).abs() < 1e-4, "{:?} vs {:?}", hull_radii(&out), hull_radii(&bytes));
        assert!(hull_radii(&out).iter().all(|r| *r <= 0.01));
    }

    /// A hand-made body of a hull, a capsule and a sphere comes back as those three kinds, frames and sizes kept.
    #[test]
    fn mixed_compound_primitives_import_as_primitives() {
        use crate::nif_import::{Scene, SceneNode};
        let proxy = |f: crate::body::Fitted, name: &str| {
            let mut props = f.props.clone();
            props.extend([("collision_layer".to_string(), "STATIC".to_string()), ("collision_motion".to_string(), "static".to_string())]);
            let mesh = MeshData { normals: vec![[0.0, 0.0, 1.0]; f.vertices.len()], uvs: vec![[0.0; 2]; f.vertices.len()], vertices: f.vertices, triangles: f.triangles, ..Default::default() };
            SceneNode { name: name.into(), parent: Some(1), local: f.local, hidden: false, mesh: Some(mesh), material: None, props }
        };
        let fit = |kind: &str, lo: [f32; 3], hi: [f32; 3]| crate::body::fit(kind, &[lo, hi, [lo[0], hi[1], lo[2]], [hi[0], lo[1], hi[2]], [lo[0], lo[1], hi[2]], [hi[0], hi[1], lo[2]]], &[]).unwrap();
        let node = |name: &str, parent| SceneNode { name: name.into(), parent, local: crate::xform::IDENTITY, hidden: false, mesh: None, material: None, props: Vec::new() };
        let scene = Scene {
            nodes: vec![
                node("Root", None),
                node("Part", Some(0)),
                proxy(fit("box", [-10.0, -10.0, -10.0], [10.0, 10.0, 10.0]), "Part:Collision0"),
                proxy(fit("capsule", [40.0, -5.0, -30.0], [50.0, 5.0, 30.0]), "Part:Collision1"),
                proxy(fit("sphere", [-60.0, -8.0, -8.0], [-44.0, 8.0, 8.0]), "Part:Collision2"),
            ],
            materials: Vec::new(),
            warnings: Vec::new(),
            sequences: Vec::new(),
            lone: Vec::new(),
        };
        let (bytes, _) = crate::nif_export::write_scene(&scene).unwrap();
        let back = read_scene(&bytes, "").unwrap();
        let of = |kind: &str| back.nodes.iter().find(|n| n.props.iter().any(|(k, v)| k == super::SHAPE_PROP && v == kind)).unwrap_or_else(|| panic!("no {kind} in {:?}", back.nodes.iter().map(|n| (&n.name, &n.props)).collect::<Vec<_>>()));
        let size = |n: &SceneNode, key: &str| n.props.iter().find(|(k, _)| k == key).unwrap().1.parse::<f64>().unwrap();
        let (capsule, sphere) = (of("capsule"), of("sphere"));
        of("polytope");
        assert!((size(capsule, "collision_radius") - 5.0).abs() < 1e-3 && (size(capsule, "collision_half_length") - 25.0).abs() < 1e-3);
        assert!((capsule.local[3][0] - 45.0).abs() < 1e-3 && capsule.local[3][2].abs() < 1e-3, "{:?}", capsule.local);
        assert!((capsule.local[2][2].abs() - 1.0).abs() < 1e-4, "axis {:?}", capsule.local);
        assert!((size(sphere, "collision_radius") - 8.0).abs() < 1e-3 && (sphere.local[3][0] + 52.0).abs() < 1e-3, "{:?}", sphere.local);
    }

    fn body_filters_and_flags(bytes: &[u8]) -> Vec<(u32, i64, u8)> {
        let nif = NifFile::from_bytes(bytes, None).unwrap();
        let mut found = Vec::new();
        for block in (0..nif.blocks.len()).filter(|&b| nif.blocks[b].type_name == "bhkPhysicsSystem") {
            let blob = super::blob_of(&nif, block).unwrap();
            let hkx = havok_native::hkx::model::HkxFile::read(&blob).unwrap();
            let root = &hkx.objects()[0].members;
            let Some(HkxValue::Array(bodies)) = super::members(root, "bodyCinfos") else { panic!("bodies") };
            let triggers = super::body_triggers(&blob);
            for (body, trigger) in bodies.iter().zip(triggers) {
                let m = body.as_object_members().unwrap();
                found.push((super::number(super::members(m, "collisionFilterInfo")).unwrap() as u32, super::number(super::members(m, "flags")).unwrap_or(0.0) as i64, trigger));
            }
        }
        found.sort();
        found
    }

    /// Constrained bodies keep vanilla's filters: Gurney01's bare layer, TrapCanChimes01's part numbers.
    /// The human skeleton's CharacterBumper keeps its phantom material and body flags.
    #[test]
    fn filters_and_phantoms_match_vanilla() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        for file in ["SetDressing/Hospital/Gurney01.nif", "traps/trapcanchimes01.nif", "actors/deathclaw/deathclawrarmreplace.nif", "Actors/Character/CharacterAssets/skeleton.nif", "Traps/GrenadeBouquet.nif"] {
            let bytes = std::fs::read(format!("{root}/Meshes/{file}")).unwrap();
            let (out, _) = crate::nif_export::write_scene(&read_scene(&bytes, "").unwrap()).unwrap();
            assert_eq!(body_filters_and_flags(&bytes), body_filters_and_flags(&out), "{file}");
        }
        let bytes = std::fs::read(format!("{root}/Meshes/Actors/Character/CharacterAssets/skeleton.nif")).unwrap();
        assert!(body_filters_and_flags(&bytes).iter().any(|&(_, flags, trigger)| flags == super::TRIGGER_BODY_FLAGS && trigger == 2), "the bumper is a trigger");
    }

    /// Vanilla bodies' flags come back exact: dynamic 0x10080, and non-dynamic 128 (precombined). A
    /// dynamic body on the default 128 carries no prop.
    #[test]
    fn body_flags_match_vanilla() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        for (file, flags) in [
            ("critters/roach/roachfakeactor.nif", 0x10080),
            ("interiors/subway/platforms/subplatformcol01desta.nif", 0x10080),
            ("setdressing/concmuseum/pictureframe07dest.nif", 0x10080),
            ("setdressing/signage/roadsigns/signroad_curveleft02dest.nif", 0x10080),
            ("setdressing/signage/roadsigns/signroad_stop03dest.nif", 0x10080),
            ("setdressing/trafficlights/trafficlightsignal02.nif", 0x10080),
            ("precombined/0000e583_135b94fb_oc.nif", 0x10080),
            ("precombined/00000fc9_428526c0_oc.nif", 128),
        ] {
            let bytes = std::fs::read(format!("{root}/Meshes/{file}")).unwrap();
            let vanilla = body_filters_and_flags(&bytes);
            assert!(vanilla.iter().any(|b| b.1 == flags), "{file}: no body with {flags:#X}");
            let scene = read_scene(&bytes, "").unwrap();
            let has = |n: &crate::nif_import::SceneNode, key: &str, value: &str| n.props.iter().any(|(k, v)| k == key && v == value);
            assert!(!scene.nodes.iter().any(|n| has(n, "collision_motion", "dynamic") && has(n, super::BODY_FLAGS_PROP, "0x80")), "{file}");
            let (out, _) = crate::nif_export::write_scene(&scene).unwrap();
            assert_eq!(vanilla, body_filters_and_flags(&out), "{file}");
        }
    }

    /// Values compared as numbers (the reader's and the builder's integer kinds differ), pointers by presence.
    fn same(a: &HkxValue, b: &HkxValue) -> bool {
        let number = |v: &HkxValue| match v {
            HkxValue::Bool(x) => Some(f64::from(u8::from(*x))),
            HkxValue::U8(x) => Some(f64::from(*x)),
            HkxValue::U16(x) => Some(f64::from(*x)),
            HkxValue::U32(x) => Some(f64::from(*x)),
            HkxValue::U64(x) => Some(*x as f64),
            HkxValue::I32(x) => Some(f64::from(*x)),
            HkxValue::F32(x) => Some(f64::from(*x)),
            _ => None,
        };
        match (a, b) {
            (HkxValue::Object(x), HkxValue::Object(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.name == q.name && same(&p.value, &q.value)),
            (HkxValue::Array(x), HkxValue::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
            (HkxValue::F32List(x), HkxValue::F32List(y)) => x == y,
            (HkxValue::Pointer(x), HkxValue::Pointer(y)) => x.is_some() == y.is_some(),
            _ => number(a).is_some_and(|x| number(b).is_some_and(|y| x == y || (x - y).abs() <= 1e-6 * x.abs())),
        }
    }

    /// An authored constraint (no `constraint_pivot_b`/`constraint_axes_b`) takes body B's frame
    /// from the helper: after export it reads back with B's pivot/axes = the helper seen from B.
    #[test]
    fn authored_constraint_takes_body_b_frame_from_the_helper() {
        use crate::nif_import::{Scene, SceneNode};
        let cube = || {
            let vertices: Vec<[f32; 3]> = (0..8).map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 1 { 5.0 } else { -5.0 })).collect();
            let triangles = vec![[0, 1, 3], [0, 3, 2], [4, 6, 7], [4, 7, 5], [0, 4, 5], [0, 5, 1], [2, 3, 7], [2, 7, 6], [0, 2, 6], [0, 6, 4], [1, 5, 7], [1, 7, 3]];
            MeshData { normals: vec![[0.0, 0.0, 1.0]; 8], uvs: vec![[0.0; 2]; 8], colors: Vec::new(), vertices, triangles, skin: None, triangle_parts: Vec::new() }
        };
        let props = |p: &[(&str, &str)]| p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let body = [("collision_shape", "polytope"), ("collision_layer", "CLUTTER"), ("collision_motion", "dynamic"), ("collision_mass", "1")];
        let node = |name: &str, parent: Option<usize>, local: crate::xform::Tm, mesh: Option<MeshData>, p: Vec<(String, String)>| SceneNode { name: name.into(), parent, local, hidden: false, mesh, material: None, props: p };
        let mut b_local = crate::xform::IDENTITY;
        b_local[3] = [0.0, 0.0, 20.0];
        let a_local = [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 30.0]];
        let mut helper = crate::xform::IDENTITY;
        helper[3] = [4.0, 0.0, 0.0];
        let scene = Scene {
            nodes: vec![
                node("Root", None, crate::xform::IDENTITY, None, Vec::new()),
                node("B", Some(0), b_local, None, Vec::new()),
                node("B:Collision", Some(1), crate::xform::IDENTITY, Some(cube()), props(&body)),
                node("A", Some(1), a_local, None, Vec::new()),
                node("A:Collision", Some(3), crate::xform::IDENTITY, Some(cube()), props(&body)),
                node("A:Constraint", Some(3), helper, None, props(&[("constraint_type", "limited_hinge"), ("constraint_body_b", "B"), ("constraint_limit", "-45,60"), ("constraint_friction", "0"), ("constraint_motor", "-100,100,0.8,1,2,1")])),
            ],
            materials: Vec::new(),
            warnings: Vec::new(),
            sequences: Vec::new(),
            lone: Vec::new(),
        };
        let (bytes, warnings) = crate::nif_export::write_scene(&scene).unwrap();
        assert!(!warnings.iter().any(|w| w.contains("skipped")), "{warnings:?}");
        let back = read_scene(&bytes, "").unwrap();
        let c = back.nodes.iter().find(|n| n.name == "A:Constraint").expect("constraint");
        let get = |k: &str| c.props.iter().find(|(p, _)| p == k).unwrap().1.split(',').map(|v| v.parse::<f64>().unwrap()).collect::<Vec<_>>();
        let pivot = get("constraint_pivot_b");
        assert!(pivot.iter().zip([0.0, 4.0, 30.0]).all(|(p, q)| (p - q).abs() < 1e-3), "{pivot:?}");
        let axes = get("constraint_axes_b");
        assert!(axes.iter().zip([0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0]).all(|(p, q)| (p - q).abs() < 1e-4), "{axes:?}");
        assert_eq!(get("constraint_limit").iter().map(|v| v.round()).collect::<Vec<_>>(), [-45.0, 60.0]);
        assert_eq!(get("constraint_motor"), [-100.0, 100.0, 0.8, 1.0, 2.0, 1.0]);
    }

    /// Rebuilding each vanilla constraint from its decoded values gives back the vanilla
    /// constraint data and motor objects, member for member.
    #[test]
    fn rebuilt_constraints_match_vanilla_objects() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let mut checked = 0;
        for file in ["Actors/Character/CharacterAssets/skeleton.nif", "SetDressing/Hospital/Gurney01.nif", "Traps/GrenadeBouquet.nif", "Actors/Bloatfly/CharacterAssets/BloatflyExplodePelvis.nif"] {
            let nif = NifFile::from_bytes(&std::fs::read(format!("{root}/Meshes/{file}")).unwrap(), None).unwrap();
            for block in 0..nif.blocks.len() {
                let Some(blob) = super::blob_of(&nif, block) else { continue };
                let (constraints, skipped) = havok_native::collision::read_constraints(&blob).unwrap();
                assert!(skipped.is_empty(), "{file}: {skipped:?}");
                let Some(vanilla) = havok_native::collision::extract_grafted_constraints(&blob).unwrap() else { continue };
                let rebuilt = super::build_constraints(&constraints).unwrap();
                for (v, r) in vanilla.cinfos.iter().zip(&rebuilt.cinfos) {
                    assert_eq!((v.body_a, v.body_b), (r.body_a, r.body_b), "{file}");
                    let (vo, ro) = (&vanilla.objects[v.data_object], &rebuilt.objects[r.data_object]);
                    assert_eq!(vo.class_name, ro.class_name, "{file}");
                    let atoms = |o: &HkxObject| o.members.iter().find(|m| m.name == "atoms").unwrap().value.clone();
                    assert!(same(&atoms(vo), &atoms(ro)), "{file} {}:\n{:?}\nvs\n{:?}", vo.class_name, atoms(vo), atoms(ro));
                    checked += 1;
                }
                let motors = |g: &havok_native::collision::GraftedConstraints| g.objects.iter().filter(|o| o.class_name == "hkpPositionConstraintMotor").map(|o| HkxValue::Object(o.members.clone())).collect::<Vec<_>>();
                assert!(same(&HkxValue::Array(motors(&vanilla)), &HkxValue::Array(motors(&rebuilt))), "{file} motors");
            }
        }
        assert!(checked > 40, "{checked}");
    }
}

pub fn read_proxies(nif: &NifFile, object: usize, game: crate::nif_legacy::Game, cache: &mut Cache) -> Result<Vec<Proxy>, String> {
    let block = nif.get_block(object).ok_or("missing collision object")?;
    if block.type_name != "bhkNPCollisionObject" {
        if !game.has_fo4_layout() {
            return crate::nif_legacy::read_proxies(nif, block, game);
        }
        return Err(format!("{} not imported yet", block.type_name));
    }
    let system = link(block.get_field("Data")).ok_or("collision object has no physics system")?;
    let body = block.get_field("Body ID").map_or(0, NifValue::as_i64) as usize;
    if !cache.systems.contains_key(&system) {
        let blob = blob_of(nif, system).ok_or("physics system has no data")?;
        let mut bodies = bodies_of(&blob);
        let ragdoll = nif.get_block(system).is_some_and(|b| b.type_name == RAGDOLL_SYSTEM);
        if ragdoll {
            for (body, damping) in bodies.iter_mut().zip(ragdoll_damping(&blob)) {
                body.damping = damping;
            }
        }
        cache.systems.insert(system, (blob, bodies, ragdoll));
    }
    let (blob, bodies, ragdoll) = &cache.systems[&system];
    let ragdoll = *ragdoll;
    let info = bodies.get(body).cloned().unwrap_or_default();
    let mut shapes = extract_preview_meshes_from_blob(blob, HAVOK_SCALE as f32, Some(body)).map_err(|e| e.to_string())?;
    for shape in &mut shapes {
        shape.triangles.retain(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]);
    }
    // Paired before empties are dropped: leaves come in the order of the non-mesh previews.
    let leaves = extract_source_leaf_shapes_from_blob(blob, body);
    let paired = leaves.len() == shapes.iter().filter(|s| s.shape_type != "compressed_mesh").count();
    let mut next_leaf = leaves.iter();
    let mut leaf_of_shape: Vec<Option<SourceLeafShape>> = shapes.iter().map(|s| if s.shape_type == "compressed_mesh" || !paired { None } else { next_leaf.next().copied() }).collect();
    let mut keep = shapes.iter().map(|s| !s.triangles.is_empty());
    leaf_of_shape.retain(|_| keep.next().unwrap_or(false));
    shapes.retain(|s| !s.triangles.is_empty());
    // The preview splits a big compressed mesh into its sections; it is one shape in Max (and export).
    if shapes.len() > 1 && shapes.iter().all(|s| s.shape_type == "compressed_mesh") {
        let mut merged = shapes.swap_remove(0);
        for shape in shapes.drain(..) {
            let base = merged.vertices.len() as u32;
            merged.vertices.extend(shape.vertices);
            merged.triangles.extend(shape.triangles.into_iter().map(|t| t.map(|i| i + base)));
        }
        shapes.push(merged);
        leaf_of_shape = vec![None];
    }
    // CK-merged SCOL bodies: a compressed mesh whose primitives are all degenerate, so nothing to show
    // in Max; the shape rides along as a one-body blob on a Point helper.
    let raw_body = if shapes.is_empty() {
        let data = extract_direct_raw_compressed_mesh_from_blob(blob, body).ok().flatten().ok_or(format!("body {body} has no decodable shapes"))?;
        let single = build_fo4_multi_body_collision(&[MultiBodyShape::RawCompressedMesh { data }], &BuildOptions::default(), None, None).map_err(|e| e.to_string())?;
        shapes.push(PreviewMesh { shape_type: "compressed_mesh".into(), vertices: Vec::new(), triangles: Vec::new() });
        leaf_of_shape = vec![None];
        Some(single.iter().map(|b| format!("{b:02x}")).collect::<String>())
    } else {
        None
    };
    let motion = if info.inverse_mass > 0.0 {
        "dynamic"
    } else if info.layer == ANIMSTATIC {
        "keyframed"
    } else {
        "static"
    };
    let material = info
        .material_crc
        .map(|crc| collision_material_type_name(Some(&CollisionMaterial::Crc(i64::from(crc))), None).ok().flatten().unwrap_or_else(|| format!("0x{crc:08X}")))
        .unwrap_or_default();
    Ok(shapes
        .into_iter()
        .zip(leaf_of_shape)
        .map(|(mut shape, leaf)| {
            let primitive = leaf.as_ref().and_then(primitive);
            let (kind, local, mut size) = match &primitive {
                Some((kind, local, size)) => (*kind, *local, size.clone()),
                None => (if shape.shape_type == "compressed_mesh" { "compressed_mesh" } else { "polytope" }, xform::IDENTITY, Vec::new()),
            };
            if let (None, Some(leaf)) = (&primitive, &leaf) {
                size.push((CONVEX_RADIUS_PROP.into(), convex_radius_text(leaf.convex_radius)));
            }
            let kind = if raw_body.is_some() { RAW_SHAPE } else { kind };
            size.extend(raw_body.iter().map(|hex| (RAW_PROP.to_string(), hex.clone())));
            if primitive.is_some() {
                let to_local = xform::inverse(&local);
                for v in &mut shape.vertices {
                    let q = v.map(f64::from);
                    *v = std::array::from_fn(|c| (q[0] * to_local[0][c] + q[1] * to_local[1][c] + q[2] * to_local[2][c] + to_local[3][c]) as f32);
                }
            }
            let mut props = vec![
                (SHAPE_PROP.to_string(), kind.to_string()),
                ("collision_layer".into(), layer_name(info.layer)),
                ("collision_material".into(), material.clone()),
                ("collision_motion".into(), motion.into()),
            ];
            props.extend(size);
            if info.inverse_mass > 0.0 {
                props.push(("collision_mass".into(), format!("{}", (1.0 / info.inverse_mass * 1000.0).round() / 1000.0)));
            }
            if info.trigger != 0 {
                props.push((TRIGGER_PROP.into(), info.trigger.to_string()));
            }
            let default_flags = if info.inverse_mass > 0.0 { DYNAMIC_BODY_FLAGS } else if info.trigger != 0 { TRIGGER_BODY_FLAGS } else { 0 };
            if !ragdoll && info.flags != default_flags {
                props.push((BODY_FLAGS_PROP.into(), format!("0x{:X}", info.flags)));
            }
            if !ragdoll && (info.constrained || info.filter >> 8 != 0) {
                props.push((FILTER_PROP.into(), format!("0x{:X}", info.filter >> 8)));
            }
            if ragdoll {
                props.push((SYSTEM_PROP.into(), "ragdoll".into()));
                // The BIPED_PART (bits 8..12 of the filter) pairs the actor's bodies that may collide.
                props.push((PART_PROP.into(), ((info.filter >> 8) & 0x1F).to_string()));
                if let Some(d) = info.damping {
                    props.push((DAMPING_PROP.into(), list(&d)));
                }
            }
            Proxy {
                mesh: MeshData {
                    normals: flat_normals(&shape.vertices, &shape.triangles),
                    uvs: vec![[0.0, 0.0]; shape.vertices.len()],
                    colors: Vec::new(),
                    vertices: shape.vertices,
                    triangles: shape.triangles,
                    skin: None,
                    triangle_parts: Vec::new(),
                },
                props,
                local,
            }
        })
        .collect())
}

/// Game units to 5 decimals: enough for the blob's value, and stable through export and re-import.
fn convex_radius_text(radius: f32) -> String {
    ((f64::from(radius) * HAVOK_SCALE as f64 * 1e5).round() / 1e5).to_string()
}

fn list(values: &[f32]) -> String {
    values.iter().map(f32::to_string).collect::<Vec<_>>().join(",")
}

fn constraint_props(c: &Constraint, body_b: &str) -> (Tm, Vec<(String, String)>) {
    let s = HAVOK_SCALE as f32;
    let row = |f: &[f32; 16], i: usize, scale: f32| [0, 1, 2].map(|k| f64::from(f[i * 4 + k] * scale));
    let tm = [row(&c.frame_a, 0, 1.0), row(&c.frame_a, 1, 1.0), row(&c.frame_a, 2, 1.0), row(&c.frame_a, 3, s)];
    let deg = |r: f32| r.to_degrees();
    let (kind, params): (&str, Vec<(&str, Vec<f32>)>) = match c.kind {
        ConstraintKind::BallAndSocket => ("ball_and_socket", vec![]),
        ConstraintKind::StiffSpring { min_length, max_length } => ("stiff_spring", vec![("constraint_length", vec![min_length * s, max_length * s])]),
        ConstraintKind::Hinge => ("hinge", vec![]),
        ConstraintKind::LimitedHinge { min_angle, max_angle, friction } => {
            ("limited_hinge", vec![("constraint_limit", vec![deg(min_angle), deg(max_angle)]), ("constraint_friction", vec![friction])])
        }
        ConstraintKind::Prismatic { min, max, friction } => ("prismatic", vec![("constraint_limit", vec![min * s, max * s]), ("constraint_friction", vec![friction])]),
        ConstraintKind::Ragdoll { cone, plane_min, plane_max, twist_min, twist_max, friction } => (
            "ragdoll",
            vec![
                ("constraint_cone", vec![deg(cone)]),
                ("constraint_plane", vec![deg(plane_min), deg(plane_max)]),
                ("constraint_twist", vec![deg(twist_min), deg(twist_max)]),
                ("constraint_friction", vec![friction]),
            ],
        ),
    };
    let mut props = vec![(CONSTRAINT_PROP.to_string(), kind.to_string()), ("constraint_body_b".into(), body_b.to_string())];
    props.push(("constraint_pivot_b".into(), list(&[0, 1, 2].map(|k| c.frame_b[12 + k] * s))));
    if c.kind.has_axes() {
        props.push(("constraint_axes_b".into(), list(&[0, 1, 2, 4, 5, 6, 8, 9, 10].map(|k| c.frame_b[k]))));
    }
    props.extend(params.into_iter().map(|(k, v)| (k.to_string(), list(&v))));
    if let Some(m) = c.motor {
        props.push(("constraint_motor".into(), list(&[m.min_force, m.max_force, m.tau, m.damping, m.proportional_recovery_velocity, m.constant_recovery_velocity])));
    }
    (tm, props)
}

fn floats(props: &[(String, String)], key: &str, count: usize) -> Result<Option<Vec<f32>>, String> {
    let Some(text) = prop(props, key) else { return Ok(None) };
    let values = text.split(',').map(|v| v.trim().parse::<f32>()).collect::<Result<Vec<_>, _>>().map_err(|_| format!("{key}: '{text}' is not a number list"))?;
    if values.len() != count {
        return Err(format!("{key}: expected {count} numbers, found {}", values.len()));
    }
    Ok(Some(values))
}

/// The helper's constraint between bodies `body_a` and `body_b` (Havok units, radians). Without
/// `constraint_pivot_b`/`constraint_axes_b` (an authored constraint), body B's frame is the
/// helper's own, `in_b` (the helper in B's space).
fn constraint_from_props(local: &Tm, props: &[(String, String)], body_a: u32, body_b: u32, in_b: &Tm) -> Result<Constraint, String> {
    let s = HAVOK_SCALE as f32;
    let need = |key: &str, count: usize| floats(props, key, count)?.ok_or(format!("missing {key}"));
    let pair = |key: &str, scale: f32| need(key, 2).map(|v| (v[0] * scale, v[1] * scale));
    let rad = 1f32.to_radians();
    let friction = || need("constraint_friction", 1).map(|v| v[0]);
    let kind = match prop(props, CONSTRAINT_PROP).unwrap_or_default() {
        "ball_and_socket" => ConstraintKind::BallAndSocket,
        "stiff_spring" => {
            let (min_length, max_length) = pair("constraint_length", 1.0 / s)?;
            ConstraintKind::StiffSpring { min_length, max_length }
        }
        "hinge" => ConstraintKind::Hinge,
        "limited_hinge" => {
            let (min_angle, max_angle) = pair("constraint_limit", rad)?;
            ConstraintKind::LimitedHinge { min_angle, max_angle, friction: friction()? }
        }
        "prismatic" => {
            let (min, max) = pair("constraint_limit", 1.0 / s)?;
            ConstraintKind::Prismatic { min, max, friction: friction()? }
        }
        "ragdoll" => {
            let ((plane_min, plane_max), (twist_min, twist_max)) = (pair("constraint_plane", rad)?, pair("constraint_twist", rad)?);
            ConstraintKind::Ragdoll { cone: need("constraint_cone", 1)?[0] * rad, plane_min, plane_max, twist_min, twist_max, friction: friction()? }
        }
        other => return Err(format!("unknown constraint_type '{other}'")),
    };
    // A scaled helper (bigger in the viewport) still has unit axes.
    let unit = |tm: &Tm, r: usize| {
        let len = (tm[r][0].powi(2) + tm[r][1].powi(2) + tm[r][2].powi(2)).sqrt();
        tm[r].map(|c| if (len - 1.0).abs() > 1e-4 && len > 0.0 { c / len } else { c })
    };
    let mut frame_a = [0.0f32; 16];
    let mut frame_b = [0.0f32; 16];
    for r in 0..4 {
        let (row_a, row_b) = if r == 3 { (local[3], in_b[3]) } else { (unit(local, r), unit(in_b, r)) };
        for k in 0..3 {
            frame_a[r * 4 + k] = row_a[k] as f32 / if r == 3 { s } else { 1.0 };
            frame_b[r * 4 + k] = row_b[k] as f32 / if r == 3 { s } else { 1.0 };
        }
    }
    if !kind.has_axes() {
        for r in 0..3 {
            for k in 0..3 {
                frame_b[r * 4 + k] = if r == k { 1.0 } else { 0.0 };
            }
        }
    } else if let Some(axes_b) = floats(props, "constraint_axes_b", 9)? {
        for (i, v) in axes_b.into_iter().enumerate() {
            frame_b[i / 3 * 4 + i % 3] = v;
        }
    }
    if let Some(pivot_b) = floats(props, "constraint_pivot_b", 3)? {
        for (k, v) in pivot_b.into_iter().enumerate() {
            frame_b[12 + k] = v / s;
        }
    }
    let motor = floats(props, "constraint_motor", 6)?.map(|m| PositionMotor {
        min_force: m[0],
        max_force: m[1],
        tau: m[2],
        damping: m[3],
        proportional_recovery_velocity: m[4],
        constant_recovery_velocity: m[5],
    });
    Ok(Constraint { body_a, body_b, kind, frame_a, frame_b, motor })
}

/// One helper per constraint of every imported physics system, under body A's node and named
/// `<A>:Constraint[i]`; `node_of_block` maps NIF node blocks to scene nodes.
pub fn read_constraint_helpers(nif: &NifFile, node_of_block: &HashMap<usize, usize>, cache: &Cache, scene: &mut Scene) {
    let mut node_of_body = HashMap::new();
    for (&block, &node) in node_of_block {
        let Some(object) = nif.get_block(block).and_then(|b| link(b.get_field("Collision Object"))).and_then(|o| nif.get_block(o)) else { continue };
        if let Some(system) = link(object.get_field("Data")) {
            node_of_body.insert((system, object.get_field("Body ID").map_or(0, NifValue::as_i64) as u32), node);
        }
    }
    let mut systems: Vec<_> = cache.systems.iter().collect();
    systems.sort_by_key(|(block, _)| **block);
    for (&system, (blob, _, _)) in systems {
        let (constraints, skipped) = match havok_native::collision::read_constraints(blob) {
            Ok(found) => found,
            Err(e) => (Vec::new(), vec![e.to_string()]),
        };
        let mut helpers = Vec::new();
        let mut lost = skipped;
        for c in &constraints {
            match (node_of_body.get(&(system, c.body_a)), node_of_body.get(&(system, c.body_b))) {
                (Some(&a), Some(&b)) => helpers.push((a, constraint_props(c, &scene.nodes[b].name))),
                _ => lost.push(format!("bodies {} and {} have no nodes", c.body_a, c.body_b)),
            }
        }
        if !lost.is_empty() {
            // The system's first body node owns the note (constraints don't otherwise belong to one node).
            let owner = node_of_body.iter().filter(|((s, _), _)| *s == system).min_by_key(|((_, body), _)| *body).map_or(0, |(_, &n)| n);
            scene.nodes[owner].props.push(("constraints".into(), "present (not imported yet)".into()));
            scene.warnings.push(format!("{}: {} constraint(s) not imported: {}", scene.nodes[owner].name, lost.len(), lost.join("; ")));
        }
        for (i, (a, (local, props))) in helpers.iter().enumerate() {
            let count = helpers.iter().filter(|(other, _)| other == a).count();
            let index = helpers[..i].iter().filter(|(other, _)| other == a).count();
            let name = &scene.nodes[*a].name;
            scene.nodes.push(SceneNode {
                name: if count == 1 { format!("{name}:Constraint") } else { format!("{name}:Constraint{index}") },
                parent: Some(*a),
                local: *local,
                hidden: false,
                mesh: None,
                material: None,
                props: props.clone(),
            });
        }
    }
}

/// One node's collision: its block, world transform, and its proxies (meshes in node space, props,
/// and the proxy's transform in the node, which places a capsule or sphere).
pub struct ExportBody<'a> {
    pub node_block: usize,
    pub node_name: &'a str,
    pub world: Tm,
    pub proxies: Vec<ExportProxy<'a>>,
}

pub type ExportProxy<'a> = (MeshData, &'a [(String, String)], Tm);

fn primitive_body(proxy: &ExportProxy) -> Option<MultiBodyShape> {
    let (_, props, local) = proxy;
    let s = HAVOK_SCALE as f64;
    let size = |key: &str| prop(props, key)?.parse::<f64>().ok();
    let point = |p: [f64; 3]| -> [f32; 3] { std::array::from_fn(|c| ((p[0] * local[0][c] + p[1] * local[1][c] + p[2] * local[2][c] + local[3][c]) / s) as f32) };
    let scale = (local[0][0].powi(2) + local[0][1].powi(2) + local[0][2].powi(2)).sqrt();
    let radius = (size(RADIUS_PROP)? * scale / s) as f32;
    match prop(props, SHAPE_PROP)? {
        "capsule" => {
            let h = size(HALF_LENGTH_PROP)?;
            fo4_capsule(point([0.0, 0.0, h]), point([0.0, 0.0, -h]), radius).map(|shape| MultiBodyShape::Capsule { shape })
        }
        "sphere" => Some(MultiBodyShape::Sphere { radius, position: point([0.0; 3]) }),
        _ => None,
    }
}

/// One proxy as its own Havok shape. A polytope with no solid hull (flat, or all its points
/// within a weld distance) stays a plain point set, as vanilla stores it (`hknpConvexShape`).
fn proxy_shape(proxy: &ExportProxy) -> MultiBodyShape {
    let (mesh, props, _) = proxy;
    if let Some(shape) = primitive_body(proxy) {
        return shape;
    }
    let vertices = havok_vertices(mesh);
    if prop(props, SHAPE_PROP) == Some("compressed_mesh") {
        return MultiBodyShape::CompressedMesh { vertices, triangles: mesh_triangles(mesh) };
    }
    let radius = prop(props, CONVEX_RADIUS_PROP).and_then(|r| r.trim().parse::<f32>().ok()).filter(|r| r.is_finite() && *r >= 0.0).map(|r| r / HAVOK_SCALE as f32);
    let eps = (hull::max_extent(&vertices) * 1e-5).max(1e-5);
    let (welded, _) = hull::weld_vertices(&vertices, eps);
    let solid = welded.len() >= 4 && hull::compute_hull_topology(&welded).is_ok();
    if solid || vertices.is_empty() || vertices.len() > 252 {
        return match source_polytope_from_points(&vertices, 0.0) {
            Ok(mut shape) => {
                shape.convex_radius = radius.unwrap_or_else(|| authored_convex_radius(&shape.vertices, &shape.planes));
                MultiBodyShape::SourcePolytope { shape }
            }
            Err(_) => MultiBodyShape::Polytope { vertices },
        };
    }
    // The w lane carries the vertex index (hkVector4 int24 W), as in vanilla.
    let vertices = vertices.iter().enumerate().map(|(i, v)| [v[0], v[1], v[2], f32::from_bits(0x3F00_0000 | i as u32)]).collect();
    MultiBodyShape::SourceConvex { shape: SourceConvexShape { vertices, convex_radius: radius.unwrap_or(0.0), mass_properties: None } }
}

/// Vanilla's radius for an authored hull: 0.01 Havok units, or the hull's thinnest half width when
/// that is smaller.
fn authored_convex_radius(vertices: &[[f32; 3]], planes: &[[f32; 4]]) -> f32 {
    let half_width = |plane: &[f32; 4]| {
        let (lo, hi) = vertices.iter().map(|v| v[0] * plane[0] + v[1] * plane[1] + v[2] * plane[2]).fold((f32::MAX, f32::MIN), |(lo, hi), d| (lo.min(d), hi.max(d)));
        (hi - lo) * 0.5
    };
    planes.iter().map(half_width).fold(0.01, f32::min)
}

fn prop<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn havok_vertices(mesh: &MeshData) -> Vec<[f32; 3]> {
    let s = HAVOK_SCALE as f32;
    mesh.vertices.iter().map(|v| v.map(|c| c / s)).collect()
}

/// Triangles without repeated corners (vanilla compressed meshes carry some; Havok rejects them).
fn mesh_triangles(mesh: &MeshData) -> Vec<[u32; 3]> {
    mesh.triangles.iter().copied().filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).collect()
}

fn merged_mesh(proxies: &[ExportProxy]) -> MultiBodyShape {
    let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
    for (mesh, _, _) in proxies {
        let base = vertices.len() as u32;
        vertices.extend(havok_vertices(mesh));
        triangles.extend(mesh_triangles(mesh).into_iter().map(|t| t.map(|i| i + base)));
    }
    MultiBodyShape::CompressedMesh { vertices, triangles }
}

pub struct ExportConstraint<'a> {
    pub name: &'a str,
    pub body_a_block: usize,
    pub local: Tm,
    pub props: &'a [(String, String)],
}

/// Bakes the bodies and their constraints into one `bhkPhysicsSystem` (plus a `bhkRagdollSystem`
/// for ragdoll bodies) and links a `bhkNPCollisionObject` per node.
pub fn write_collision(nif: &mut NifFile, bodies: &[ExportBody], constraints: &[ExportConstraint], warnings: &mut Vec<String>) -> Result<(), String> {
    let order: Vec<&ExportBody> = bodies.iter().filter(|b| !b.proxies.is_empty()).collect();
    // A skeleton's ragdoll is its own system (bhkRagdollSystem); other bodies (its CharacterBumper) share another.
    let (ragdoll, physics): (Vec<&ExportBody>, Vec<&ExportBody>) = order.into_iter().partition(|b| is_ragdoll(b));
    for (group, ragdoll) in [(physics, false), (ragdoll, true)] {
        if !group.is_empty() {
            write_system(nif, group, ragdoll, constraints, warnings)?;
        }
    }
    Ok(())
}

fn is_ragdoll(body: &ExportBody) -> bool {
    body.proxies.iter().any(|(_, props, _)| prop(props, SYSTEM_PROP) == Some("ragdoll"))
}

fn write_system(nif: &mut NifFile, mut order: Vec<&ExportBody>, ragdoll: bool, constraints: &[ExportConstraint], warnings: &mut Vec<String>) -> Result<(), String> {
    order.retain(|b| {
        let unreadable = b.proxies.iter().any(|(_, props, _)| is_raw(props) && raw_mesh(props).is_none());
        if unreadable {
            warnings.push(format!("{}: {RAW_PROP} is not a physics blob, body skipped", b.node_name));
        }
        !unreadable
    });
    if order.is_empty() {
        return Ok(());
    }
    let is_mesh = |b: &ExportBody| b.proxies.iter().all(|(_, props, _)| prop(props, SHAPE_PROP) == Some("compressed_mesh") || is_raw(props));
    // Vanilla order: compressed-mesh bodies first, then polytopes/compounds.
    order.sort_by_key(|b| !is_mesh(b));

    let layers = get_collision_layers(None);
    let mut shapes = Vec::new();
    let mut materials = Vec::new();
    let mut metas = Vec::new();
    let mut shared_mass = 0.0f32;
    for body in &order {
        let props = body.proxies[0].1;
        let shape = if let Some(raw) = body.proxies.iter().find_map(|(_, props, _)| raw_mesh(props)) {
            raw
        } else if is_mesh(body) {
            merged_mesh(&body.proxies)
        } else if body.proxies.len() == 1 {
            proxy_shape(&body.proxies[0])
        } else {
            let children: Vec<MultiBodyShape> = body.proxies.iter().map(proxy_shape).collect();
            let hulls: Vec<CompoundChild> = children
                .iter()
                .filter_map(|c| match c {
                    MultiBodyShape::Polytope { vertices } => Some(CompoundChild { transform: CompoundChild::identity_transform(), kind: CompoundChildKind::Polytope { vertices: vertices.clone() } }),
                    MultiBodyShape::SourcePolytope { shape } => Some(CompoundChild { transform: CompoundChild::identity_transform(), kind: CompoundChildKind::SourcePolytope { shape: shape.clone() } }),
                    _ => None,
                })
                .collect();
            if hulls.len() == children.len() {
                MultiBodyShape::Compound { children: hulls }
            } else {
                MultiBodyShape::MixedCompound { children: children.into_iter().map(|c| (CompoundChild::identity_transform(), c)).collect() }
            }
        };
        shapes.push(shape);

        let layer_text = prop(props, "collision_layer").unwrap_or("STATIC");
        let layer = layers.iter().find(|(n, _)| n.eq_ignore_ascii_case(layer_text)).map(|(_, v)| *v).or_else(|| layer_text.parse().ok()).unwrap_or_else(|| {
            warnings.push(format!("{}: unknown collision layer '{layer_text}', using STATIC", body.node_name));
            1
        }) as u8;
        let material = match prop(props, "collision_material") {
            // Imported "no material" (CRC 0); a hand-made proxy without the prop takes the default.
            Some("") => Some(0),
            Some(name) => match resolve_collision_material(Some(&CollisionMaterial::Name(name.to_string())), None) {
                Ok(crc) => crc.and_then(|c| u32::try_from(c).ok()),
                Err(e) => {
                    warnings.push(format!("{}: {e}", body.node_name));
                    None
                }
            },
            None => None,
        };
        materials.push(material);
        let motion = prop(props, "collision_motion").unwrap_or(if layer == ANIMSTATIC { "keyframed" } else { "static" });
        let dynamic = motion == "dynamic";
        let mass = prop(props, "collision_mass").and_then(|m| m.parse::<f32>().ok()).filter(|m| *m > 0.0);
        if dynamic && mass.is_none() {
            warnings.push(format!("{}: dynamic collision without collision_mass, using 1", body.node_name));
        }
        if dynamic && shared_mass == 0.0 {
            shared_mass = mass.unwrap_or(1.0);
        }
        let pose = xform::to_pose(&body.world);
        let t = pose.t.map(|c| c / HAVOK_SCALE as f32);
        let trigger = prop(props, TRIGGER_PROP).and_then(|t| t.trim().parse::<u8>().ok()).filter(|t| *t != 0);
        let hex_prop = |key| prop(props, key).and_then(|text: &str| u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok());
        let filter_bits = hex_prop(FILTER_PROP);
        let body_flags = hex_prop(BODY_FLAGS_PROP).map(i64::from);
        metas.push(BodyMeta {
            collision_filter_info: filter_bits.map(|bits| bits << 8 | u32::from(layer)),
            filter_verbatim: filter_bits.is_some(),
            layer,
            body_flags: body_flags.or(trigger.map(|_| TRIGGER_BODY_FLAGS)),
            body_flags_verbatim: body_flags.is_some(),
            material_flags: trigger.map(|_| TRIGGER_MATERIAL_FLAGS),
            material_trigger_type: trigger,
            contact_material: None,
            source_motion: None,
            position: [t[0], t[1], t[2], 0.0],
            orientation: pose.q,
            // Every ragdoll body has a motion (hknpRagdollData needs one per body); a massless one
            // (the mounted light's Arm) is a keyframed motion.
            motion_type: if motion == "keyframed" || (ragdoll && !dynamic) { BodyMotionType::Keyframed } else { BodyMotionType::Static },
            body_mass: dynamic.then(|| mass.unwrap_or(1.0)),
            mass_distribution: None,
            dynamic: Some(dynamic),
        });
    }
    let options = BuildOptions {
        friction: 0.5,
        restitution: 0.4,
        layer: metas[0].layer,
        mass: shared_mass,
        user_data: None,
        convex_radius: 0.05,
        materials: Vec::new(),
        body_props_raw: None,
        mass_distribution: None,
    };
    let mut specs = Vec::new();
    for c in constraints {
        let Some(a) = order.iter().position(|b| b.node_block == c.body_a_block) else { continue };
        let body_b = prop(c.props, "constraint_body_b").unwrap_or_default();
        let Some(b) = order.iter().position(|b| b.node_name == body_b) else {
            warnings.push(format!("{}: body B '{body_b}' has no collision in this system, constraint skipped", c.name));
            continue;
        };
        let in_b = xform::local(&xform::mul(&c.local, &order[a].world), &order[b].world);
        match constraint_from_props(&c.local, c.props, a as u32, b as u32, &in_b) {
            Ok(spec) => specs.push(spec),
            Err(e) => warnings.push(format!("{}: {e}, constraint skipped", c.name)),
        }
    }
    let grafted = (!specs.is_empty()).then(|| build_constraints(&specs)).transpose().map_err(|e| format!("constraints: {e}"))?;
    let mut blob = build_fo4_multi_body_collision_with_constraints(&shapes, &options, Some(&materials), Some(&metas), grafted.as_ref()).map_err(|e| format!("collision: {e}"))?;
    if ragdoll {
        let mut damping = Vec::new();
        for body in &order {
            let found = body.proxies.iter().map(|(_, props, _)| floats(props, DAMPING_PROP, 2)).find(|d| !matches!(d, Ok(None)));
            damping.push(match found {
                Some(Ok(Some(d))) => [d[0], d[1]],
                Some(Err(e)) => {
                    warnings.push(format!("{}: {e}, using the human ragdoll's", body.node_name));
                    RAGDOLL_DAMPING
                }
                _ => RAGDOLL_DAMPING,
            });
        }
        blob = per_body_motion_properties(&blob, &damping)?;
        blob = ragdoll_blob(&blob, &order, &metas, &specs)?;
    }

    let system = nif.add_block(if ragdoll { RAGDOLL_SYSTEM } else { "bhkPhysicsSystem" }, None);
    nif.blocks[system].set_field("Binary Data", nif_core_native::cloth::bytes_to_byte_array(&blob));
    for (body_id, body) in order.iter().enumerate() {
        let object = nif.add_block("bhkNPCollisionObject", None);
        let b = &mut nif.blocks[object];
        b.set_field("Flags", NifValue::UInt(0x80));
        b.set_field("Target", NifValue::Ref(body.node_block as i32));
        b.set_field("Data", NifValue::Ref(system as i32));
        b.set_field("Body ID", NifValue::UInt(body_id as u64));
        nif.blocks[body.node_block].set_field("Collision Object", NifValue::Ref(object as i32));
    }
    ensure_root_havok_bsx_flag(nif, 0);
    Ok(())
}

/// The ragdoll skeleton follows the constraints (body A's parent is body B, as in vanilla), its
/// bones parents-first, each posed relative to its parent body (the root at its world pose).
fn ragdoll_blob(physics: &[u8], order: &[&ExportBody], metas: &[BodyMeta], specs: &[Constraint]) -> Result<Vec<u8>, String> {
    let parent_of: Vec<Option<usize>> = (0..order.len()).map(|i| specs.iter().find(|c| c.body_a as usize == i).map(|c| c.body_b as usize)).collect();
    let mut bones: Vec<usize> = Vec::new();
    while bones.len() < order.len() {
        let placed = bones.len();
        for i in 0..order.len() {
            if !bones.contains(&i) && parent_of[i].is_none_or(|p| bones.contains(&p)) {
                bones.push(i);
            }
        }
        if bones.len() == placed {
            return Err("ragdoll constraints form a loop".into());
        }
    }
    let world = |i: usize| xform::from_pose(&havok_native::animation::parsers::BonePose { t: metas[i].position[..3].try_into().unwrap(), q: metas[i].orientation, s: [1.0; 3] });
    let skeleton = RigSkeletonIr {
        name: String::new(),
        bones: bones
            .iter()
            .map(|&i| {
                let pose = xform::to_pose(&parent_of[i].map_or_else(|| world(i), |p| xform::local(&world(i), &world(p))));
                RigBoneIr {
                    name: order[i].node_name.to_string(),
                    parent: parent_of[i].and_then(|p| bones.iter().position(|&b| b == p)),
                    reference_pose: QsTransformIr { translation: pose.t, rotation: pose.q, scale: [1.0; 3] },
                    lock_translation: parent_of[i].is_some(),
                }
            })
            .collect(),
    };
    let bone_to_body: Vec<Option<usize>> = bones.iter().map(|&i| Some(i)).collect();
    let parts: Vec<u32> = order
        .iter()
        .map(|b| b.proxies.iter().find_map(|(_, props, _)| prop(props, PART_PROP)?.parse().ok()).unwrap_or_else(|| fo4_biped_part(b.node_name)))
        .collect();
    fo4_ragdoll_data_from_physics_system(physics, &skeleton, &bone_to_body, &parts).map_err(|e| format!("ragdoll: {e}"))
}
