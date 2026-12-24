//! A new FO4 cloth from a skinned mesh: the same `ClothSetupObject` the cloth maker's region path
//! builds, set up the way vanilla FO4's cloth tools did (mass split over the free particles, vanilla
//! names and defaults, Gather/Copy by whether the mesh has seams). The blob ends up in a
//! `BSClothExtraData` prop value that import and export treat like a vanilla one.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};

use havok_native::cloth::setup::constraint_setup::{BendStiffnessSetup, ConstraintSetupObject, LocalRangeSetup, OpaqueConstraintSetup, StandardLinkSetup, StretchLinkSetup};
use havok_native::cloth::setup::operator_setup::{GatherAllVerticesSetup, OperatorSetupObject};
use havok_native::cloth::setup::types::VertexFloatInput;
use havok_native::cloth::{ClothEditor, ClothSetupObject, bake, region, skeleton};
use havok_native::hkx::{HkxFile, HkxMember};
use havok_native::hkx::types::HkxValue;
use nif_core_native::model::NifBlock;

use crate::nif_import::{MeshData, Scene, SceneNode, Skin};
use crate::xform::{self, Tm};

pub const EXTRA_NAME: &str = "";
const SIM_NAME: &str = "Simulation Cloth";
// Vanilla values shared by the FO4 hair and clothing samples, or the commonest.
const RADIUS: f32 = 1.0;
const FRICTION: f32 = 0.2;
const DAMPING: f32 = 0.9999;
const COLLISION_TOLERANCE: f32 = 13.99825;
const GRAVITY: f32 = -686.7;
const STRETCH_STIFFNESS: f32 = 0.9;
const BEND_STIFFNESS: f32 = 0.5;
/// maxNormalDistance / maximumDistance in vanilla clothing.
const NORMAL_RATIO: f32 = 0.5333333;

pub struct Options {
    pub total_mass: f32,
    /// 0 = no local range set.
    pub max_distance: f32,
    /// hclBendLinkConstraintSet instead of hclBendStiffnessConstraintSet.
    pub bend_links: bool,
    /// Root-space positions of the particles to pin; empty = particles with no cloth-bone influence.
    pub fixed: Vec<[f32; 3]>,
}

fn world_of(scene: &Scene, mut node: usize) -> Tm {
    let mut world = scene.nodes[node].local;
    while let Some(parent) = scene.nodes[node].parent {
        world = xform::mul(&world, &scene.nodes[parent].local);
        node = parent;
    }
    world
}

fn point(m: &Tm, p: [f32; 3]) -> [f32; 3] {
    let p = p.map(f64::from);
    std::array::from_fn(|k| (p[0] * m[0][k] + p[1] * m[1][k] + p[2] * m[2][k] + m[3][k]) as f32)
}

/// Havok column-major 4x4 of a Max-convention (row vector) transform.
fn havok_columns(m: &Tm) -> Vec<f32> {
    (0..4).flat_map(|r| (0..3).map(move |k| m[r][k] as f32).chain([if r == 3 { 1.0 } else { 0.0 }])).collect()
}

struct Bone {
    name: String,
    parent: i32,
    world: Tm,
}

/// The whole game skeleton as vanilla's transform sets hold it (so a collidable can sit on any body
/// bone), then the mesh's cloth bones under their nearest listed ancestor; skin bones keep the
/// mesh's own bind. Without a game skeleton: the skin bones and their ancestors.
fn skeleton_bones(scene: &Scene, skin: &Skin, shape_world: &Tm, game: Option<&Scene>) -> (Vec<Bone>, Vec<usize>) {
    let mut bones = Vec::new();
    let mut index = HashMap::new();
    let mut add = |bones: &mut Vec<Bone>, name: &str, parent: i32, world: Tm| {
        *index.entry(name.to_lowercase()).or_insert_with(|| {
            bones.push(Bone { name: name.to_string(), parent, world });
            bones.len() - 1
        })
    };
    let chain = |scene: &Scene, node: usize| std::iter::successors(scene.nodes[node].parent, |&p| scene.nodes[p].parent).collect::<Vec<_>>();
    if let Some(game) = game {
        for (i, n) in game.nodes.iter().enumerate().filter(|(_, n)| n.mesh.is_none() && !n.name.is_empty()) {
            let parent = n.parent.filter(|&p| game.nodes[p].mesh.is_none()).and_then(|p| bones_index(&bones, &game.nodes[p].name)).map_or(-1, |p| p as i32);
            add(&mut bones, &n.name, parent, world_of(game, i));
        }
    }
    let mut slots = Vec::with_capacity(skin.bones.len());
    for (slot, &node) in skin.bones.iter().enumerate() {
        let world = xform::mul(&skin.bind[slot], shape_world);
        let mut parent = -1;
        for &ancestor in chain(scene, node).iter().rev() {
            let name = &scene.nodes[ancestor].name;
            parent = bones_index(&bones, name).map_or_else(|| add(&mut bones, name, parent, world_of(scene, ancestor)) as i32, |p| p as i32);
        }
        let name = &scene.nodes[node].name;
        let bone = add(&mut bones, name, parent, world);
        bones[bone].world = world;
        slots.push(bone);
    }
    (bones, slots)
}

/// Some vanilla cloth bones (Pouch_Cloth_01) are in the skeleton list too.
fn is_cloth_bone_name(name: &str) -> bool {
    !skeleton::is_fo4_human_bone(name) || name.to_lowercase().contains("cloth")
}

fn bones_index(bones: &[Bone], name: &str) -> Option<usize> {
    bones.iter().position(|b| b.name.eq_ignore_ascii_case(name))
}

/// Per exported vertex its particle, and per particle its first vertex; vertices weld by position.
fn weld(positions: &[[f32; 3]]) -> (Vec<u32>, Vec<usize>) {
    let mut seen = HashMap::new();
    let mut first = Vec::new();
    let map = positions
        .iter()
        .enumerate()
        .map(|(v, p)| {
            *seen.entry(p.map(|c| (c * 1024.0).round() as i64)).or_insert_with(|| {
                first.push(v);
                (first.len() - 1) as u32
            })
        })
        .collect();
    (map, first)
}

/// Particles with no cloth-bone influence are pinned. A connected patch where every particle has
/// some gets its top row pinned, or it would fall off the body.
fn auto_pins(cloth_weight: &[f32], height: &[f32], triangles: &[[u32; 3]]) -> Vec<usize> {
    let mut group: Vec<usize> = (0..cloth_weight.len()).collect();
    fn root(group: &mut [usize], mut v: usize) -> usize {
        while group[v] != v {
            group[v] = group[group[v]];
            v = group[v];
        }
        v
    }
    for t in triangles {
        for e in 0..3 {
            let (a, b) = (root(&mut group, t[e] as usize), root(&mut group, t[(e + 1) % 3] as usize));
            group[a] = b;
        }
    }
    let mut patches = HashMap::<usize, (bool, f32, f32)>::new();
    for p in 0..cloth_weight.len() {
        let g = root(&mut group, p);
        let patch = patches.entry(g).or_insert((false, f32::MAX, f32::MIN));
        *patch = (patch.0 || cloth_weight[p] < 0.01, patch.1.min(height[p]), patch.2.max(height[p]));
    }
    (0..cloth_weight.len())
        .filter(|&p| {
            let (pinned, low, high) = patches[&root(&mut group, p)];
            cloth_weight[p] < 0.01 || (!pinned && height[p] >= high - 0.05 * (high - low))
        })
        .collect()
}

fn mesh_of(scene: &Scene, shape: usize) -> Result<(&MeshData, &Skin), String> {
    let mesh = scene.nodes[shape].mesh.as_ref().ok_or("the node has no mesh")?;
    let skin = mesh.skin.as_ref().ok_or("the mesh must be skinned: particles follow its body bones and drive its cloth bones")?;
    Ok((mesh, skin))
}

fn cloth_vertices(scene: &Scene, shape: usize) -> usize {
    let Ok((mesh, skin)) = mesh_of(scene, shape) else { return 0 };
    let cloth = |slot: u32| is_cloth_bone_name(&scene.nodes[skin.bones[slot as usize]].name);
    (0..mesh.vertices.len()).filter(|&v| (0..4).any(|k| skin.weights[v][k] > 0.0 && cloth(skin.indices[v][k]))).count()
}

pub fn build_setup(scene: &Scene, shape: usize, game: Option<&Scene>, options: &Options) -> Result<ClothSetupObject, String> {
    let (mesh, skin) = mesh_of(scene, shape)?;
    let shape_world = world_of(scene, shape);
    let all: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| point(&shape_world, *v)).collect();
    let (to_particle, first) = weld(&all);
    let n = first.len();
    if n > 65534 {
        return Err(format!("{n} particles; a cloth holds at most 65534"));
    }
    let (bones, slots) = skeleton_bones(scene, skin, &shape_world, game);
    let influences = |v: usize| -> Vec<(usize, f32)> { (0..4).filter(|&k| skin.weights[v][k] > 0.0).map(|k| (slots[skin.indices[v][k] as usize], skin.weights[v][k])).collect() };
    let is_cloth_bone = |b: usize| is_cloth_bone_name(&bones[b].name);
    let driven: Vec<&str> = slots.iter().copied().filter(|&b| is_cloth_bone(b)).map(|b| bones[b].name.as_str()).collect();
    if driven.is_empty() {
        return Err("none of the skin bones is a cloth bone (outside the FO4 body skeleton, or named *Cloth*)".into());
    }
    let triangles: Vec<[u32; 3]> = mesh.triangles.iter().map(|t| t.map(|v| to_particle[v as usize])).filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).collect();
    let fixed: Vec<usize> = if options.fixed.is_empty() {
        let cloth_weight: Vec<f32> = (0..n).map(|p| influences(first[p]).iter().filter(|(b, _)| is_cloth_bone(*b)).map(|(_, w)| w).sum()).collect();
        let height: Vec<f32> = first.iter().map(|&v| all[v][2]).collect();
        auto_pins(&cloth_weight, &height, &triangles)
    } else {
        // Max computes the selected positions through a different chain of transforms.
        (0..n).filter(|&p| options.fixed.iter().any(|f| (0..3).all(|k| (f[k] - all[first[p]][k]).abs() < 0.01))).collect()
    };
    if fixed.is_empty() || fixed.len() == n {
        return Err(format!("{} of {n} particles are fixed: select the pinned vertices, or skin the mesh so only the hanging part uses cloth bones", fixed.len()));
    }
    let region = serde_json::json!({
        "name": SIM_NAME,
        "positions": first.iter().map(|&v| [all[v][0], all[v][1], all[v][2], 1.0]).collect::<Vec<_>>(),
        "triangles": triangles,
        "fixed_indices": fixed,
        "normals": first.iter().map(|&v| mesh.normals[v]).collect::<Vec<_>>(),
        "skin": {
            "bones": bones.iter().map(|b| serde_json::json!({ "name": b.name, "parent": b.parent, "world": havok_columns(&b.world) })).collect::<Vec<_>>(),
            "weights": first.iter().map(|&v| influences(v)).collect::<Vec<_>>(),
        },
    });
    let json = region::region_generate(&region.to_string(), "thin_cloth", &serde_json::json!({ "driven_bones": driven }).to_string()).map_err(|e| e.to_string())?;
    let mut setup = ClothSetupObject::from_json(&json.replace("CLOTH_Simulation Cloth_SIM", "Sim_Mesh")).map_err(|e| e.to_string())?;
    setup.name = "Character Bone Deforming Clothing".into();

    let free = (n - fixed.len()) as f32;
    let mass = options.total_mass / free;
    let welded = n != all.len();
    let sim = &mut setup.sim_cloth_setups[0];
    sim.particle_mass = VertexFloatInput::constant(mass);
    sim.particle_radius = VertexFloatInput::constant(RADIUS);
    sim.particle_friction = VertexFloatInput::constant(FRICTION);
    sim.global_damping_per_second = DAMPING;
    sim.collision_tolerance = COLLISION_TOLERANCE;
    sim.gravity = [0.0, 0.0, GRAVITY, 1.0];
    // Which body parts a cloth hits is an authoring choice (vanilla: hair 3 capsules, the sample outfit none).
    sim.collidable_setups.clear();
    let mut sets = vec![ConstraintSetupObject::StandardLink(StandardLinkSetup { name: "standardLinks".into(), stiffness: VertexFloatInput::constant(1.0), ..Default::default() })];
    if options.max_distance > 0.0 {
        sets.push(ConstraintSetupObject::LocalRange(LocalRangeSetup {
            name: "distanceConstraint".into(),
            maximum_distance: VertexFloatInput::constant(options.max_distance),
            max_normal_distance: VertexFloatInput::constant(options.max_distance * NORMAL_RATIO),
            min_normal_distance: VertexFloatInput::constant(0.0),
            use_max_normal_distance: true,
            use_min_normal_distance: true,
            ..Default::default()
        }));
    }
    sets.push(ConstraintSetupObject::StretchLink(StretchLinkSetup { name: "StretchLink Constraint".into(), stiffness: VertexFloatInput::constant(STRETCH_STIFFNESS), ..Default::default() }));
    if options.bend_links {
        sets.push(bend_links(sim.simulation_mesh.as_ref().unwrap(), &fixed, mass));
    } else {
        sets.push(ConstraintSetupObject::BendStiffness(BendStiffnessSetup { name: "BendStiffness Constraint".into(), bend_stiffness: VertexFloatInput::constant(BEND_STIFFNESS), use_rest_pose_config: true, ..Default::default() }));
    }
    sim.constraint_setups = sets;

    for op in &mut setup.operator_setups {
        if let OperatorSetupObject::Simulate(s) = op {
            s.configs[0].num_substeps = 3;
            s.configs[0].num_solve_iterations = 1;
            s.configs[0].adapt_constraint_stiffness = true;
        }
    }
    if welded {
        seam_vertices(&mut setup, &all, mesh, &to_particle, &first);
    }
    Ok(setup)
}

/// Every interior edge's opposite pair, as `hclBendLinkSetupObject` builds them.
fn bend_links(mesh: &havok_native::cloth::setup::mesh::SimulationSetupMesh, fixed: &[usize], mass: f32) -> ConstraintSetupObject {
    let field = |name: &str, value: HkxValue| HkxMember { name: name.to_string(), value };
    let mut opposite = std::collections::BTreeMap::<(u32, u32), Vec<u32>>::new();
    for t in &mesh.triangles {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            opposite.entry((a.min(b), a.max(b))).or_default().push(t[(e + 2) % 3]);
        }
    }
    let inv = |p: u32| if fixed.contains(&(p as usize)) { 0.0 } else { 1.0 / mass };
    let mut pairs: Vec<(u32, u32)> = opposite.values().filter(|v| v.len() >= 2 && v[0] != v[1] && inv(v[0]) + inv(v[1]) > 0.0).map(|v| (v[0], v[1])).collect();
    pairs.sort_unstable();
    pairs.dedup();
    let links = pairs
        .into_iter()
        .map(|(a, b)| {
            let (p, q) = (mesh.positions[a as usize], mesh.positions[b as usize]);
            let length = (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>().sqrt();
            let k = 1.0 / (inv(a) + inv(b));
            HkxValue::Object(vec![
                field("particleA", HkxValue::U16(a as u16)),
                field("particleB", HkxValue::U16(b as u16)),
                field("bendMinLength", HkxValue::F32(length)),
                field("stretchMaxLength", HkxValue::F32(length)),
                field("bendStiffness", HkxValue::F32(k)),
                field("stretchStiffness", HkxValue::F32(k)),
            ])
        })
        .collect();
    ConstraintSetupObject::Opaque(OpaqueConstraintSetup {
        name: "Bend Links".into(),
        class_name: "hclBendLinkConstraintSet".into(),
        members: vec![field("name", HkxValue::String { value: "Bend Links".into(), is_null: false }), field("links", HkxValue::Array(links))],
    })
}

/// A mesh with seams: the skinned scratch buffer keeps every vertex and the particles gather from
/// it, as vanilla does (113 cloths; seamless ones just copy).
fn seam_vertices(setup: &mut ClothSetupObject, all: &[[f32; 3]], mesh: &MeshData, to_particle: &[u32], first: &[usize]) {
    let sim_mesh = setup.sim_cloth_setups[0].simulation_mesh.as_mut().unwrap();
    let Some(particle_skin) = sim_mesh.source_mesh.clone() else { return };
    let mut source = (*particle_skin).clone();
    source.positions = all.iter().map(|p| [p[0], p[1], p[2], 1.0]).collect();
    source.normals = mesh.normals.iter().map(|n| [n[0], n[1], n[2], 0.0]).collect();
    source.triangles = mesh.triangles.clone();
    source.bone_weights = to_particle.iter().map(|&p| particle_skin.bone_weights[p as usize].clone()).collect();
    sim_mesh.render_to_sim_map = to_particle.to_vec();
    sim_mesh.sim_to_render_map = vec![Vec::new(); first.len()];
    for (&v, list) in first.iter().zip(&mut sim_mesh.sim_to_render_map) {
        list.push(v as u32);
    }
    sim_mesh.source_mesh = Some(Box::new(source.clone()));
    setup.buffer_setups[0].setup_mesh = Some(source);
    let (input, output) = (setup.buffer_setups[0].name.clone(), setup.buffer_setups[1].name.clone());
    for op in &mut setup.operator_setups {
        if matches!(op, OperatorSetupObject::CopyVertices(_)) {
            *op = OperatorSetupObject::GatherAllVertices(GatherAllVerticesSetup {
                name: "VertGather Op".into(),
                input_buffer_name: input.clone(),
                output_buffer_name: output.clone(),
                gather_normals: true,
                partial_gather: false,
                vertex_input_from_vertex_output: first.iter().map(|&v| v as i16).collect(),
            });
        }
    }
}

pub fn new_cloth_prop(scene: &Scene, shape: usize, game: Option<&Scene>, options: &Options) -> Result<(String, String), String> {
    setup_prop(&build_setup(scene, shape, game, options)?)
}

pub fn setup_prop(setup: &ClothSetupObject) -> Result<(String, String), String> {
    let hkx = bake::bake_cloth_setup(setup).map_err(|e| e.to_string())?;
    let blob = havok_native::hkx::write_hkx(&hkx, &mut havok_native::hkx::descriptors::DescriptorRegistry::new());
    let mut block = NifBlock::new(0, "BSClothExtraData");
    block.fields.insert("Binary Data".into(), nif_core_native::cloth::bytes_to_byte_array(&blob));
    Ok((format!("extra:BSClothExtraData:{EXTRA_NAME}"), crate::nif_extra::encode(&block)))
}

fn blob_skeleton(hkx: &mut HkxFile) -> Result<Scene, String> {
    use crate::nif_cloth::{items, member, number};
    let names = crate::nif_cloth::bone_names(hkx);
    let skeleton = hkx.objects().iter().find(|o| o.class_name == "hkaSkeleton").ok_or("the blob has no skeleton")?;
    let parents: Vec<i32> = items(member(&skeleton.members, "parentIndices")).iter().map(|p| number(Some(p)) as i32).collect();
    let editor = ClothEditor::new(hkx).map_err(|e| e.to_string())?;
    let mut worlds: Vec<Tm> = Vec::with_capacity(names.len());
    let mut nodes = Vec::with_capacity(names.len());
    for (bone, name) in names.iter().enumerate() {
        let c = editor.bone_transform(name, 0).map_err(|e| e.to_string())?;
        let world: Tm = std::array::from_fn(|r| std::array::from_fn(|k| f64::from(c[r * 4 + k])));
        let parent = parents.get(bone).copied().filter(|&p| p >= 0).map(|p| p as usize);
        let local = parent.map_or(world, |p| xform::mul(&world, &xform::inverse(&worlds[p])));
        worlds.push(world);
        nodes.push(SceneNode { name: name.clone(), parent, local, hidden: false, mesh: None, material: None, props: Vec::new() });
    }
    Ok(Scene { nodes, materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() })
}

/// A new setup for an edited particle mesh, its bone weights taken from the nearest vertex of the
/// scene's cloth-skinned mesh. Returns the file and each mesh vertex's particle.
pub fn rebuild(scene: &Scene, node: &SceneNode, hkx: &mut HkxFile) -> Result<(HkxFile, Vec<usize>), String> {
    let mesh = node.mesh.as_ref().ok_or("no particle mesh")?;
    if mesh.colors.len() != mesh.vertices.len() {
        return Err("the particle mesh needs its vertex colours".into());
    }
    let shape = (0..scene.nodes.len()).filter(|&i| mesh_of(scene, i).is_ok()).max_by_key(|&i| cloth_vertices(scene, i)).ok_or("no skinned mesh to take bone weights from")?;
    let (source, skin) = mesh_of(scene, shape)?;
    let shape_world = world_of(scene, shape);
    let source_points: Vec<[f32; 3]> = source.vertices.iter().map(|v| point(&shape_world, *v)).collect();
    let positions: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| point(&node.local, *v)).collect();
    let square = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>();
    let nearest: Vec<usize> = positions.iter().map(|&p| (0..source_points.len()).min_by(|&a, &b| square(p, source_points[a]).total_cmp(&square(p, source_points[b]))).unwrap_or(0)).collect();
    let (to_particle, first) = weld(&positions);
    let mass_scale = crate::nif_cloth::prop(&node.props, "cloth_mass_scale").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
    let free = || first.iter().filter(|&&v| mesh.colors[v][0] >= 0.5);
    let total_mass: f32 = free().map(|&v| mesh.colors[v][2] * mass_scale).sum();
    if total_mass <= 0.0 {
        return Err("no simulated particle has mass".into());
    }
    let fixed = first.iter().filter(|&&v| mesh.colors[v][0] < 0.5).map(|&v| positions[v]).collect();
    let bend_links = hkx.objects().iter().any(|o| o.class_name == "hclBendLinkConstraintSet");
    let game = blob_skeleton(hkx)?;
    let synthetic_skin = Skin {
        bones: skin.bones.clone(),
        bind: skin.bind.iter().map(|b| xform::mul(b, &shape_world)).collect(),
        indices: nearest.iter().map(|&v| skin.indices[v]).collect(),
        weights: nearest.iter().map(|&v| skin.weights[v]).collect(),
    };
    let plain = |n: &SceneNode| SceneNode { name: n.name.clone(), parent: n.parent, local: n.local, hidden: false, mesh: None, material: None, props: Vec::new() };
    let mut nodes: Vec<SceneNode> = scene.nodes.iter().map(plain).collect();
    nodes.push(SceneNode { name: "Sim_Mesh".into(), parent: None, local: xform::IDENTITY, hidden: false, mesh: Some(MeshData { vertices: positions, normals: mesh.normals.clone(), uvs: mesh.uvs.clone(), colors: Vec::new(), triangles: mesh.triangles.clone(), triangle_parts: Vec::new(), skin: Some(synthetic_skin) }), material: None, props: Vec::new() });
    let synthetic = Scene { nodes, materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
    let last = synthetic.nodes.len() - 1;
    let setup = build_setup(&synthetic, last, Some(&game), &Options { total_mass, max_distance: 0.0, bend_links, fixed })?;
    let file = bake::bake_cloth_setup(&setup).map_err(|e| e.to_string())?;
    Ok((file, to_particle.into_iter().map(|p| p as usize).collect()))
}

fn text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

/// See `max_core.h`.
///
/// # Safety
/// `export` live, strings NUL-terminated, `fixed` holds `fixed_count` xyz triples.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn mc_cloth_new(export: *const crate::McExport, shape: *const c_char, data_dir: *const c_char, skeleton: *const c_char, total_mass: f32, max_distance: f32, bend_links: i32, fixed: *const f32, fixed_count: i32) -> *mut c_char {
    let (shape, data_dir, skeleton) = (text(shape), text(data_dir), text(skeleton));
    let scene = unsafe { &(*export).scene };
    let fixed = if fixed_count > 0 { unsafe { std::slice::from_raw_parts(fixed, fixed_count as usize * 3) }.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect() } else { Vec::new() };
    let options = Options { total_mass, max_distance, bend_links: bend_links != 0, fixed };
    let game = (!skeleton.is_empty()).then(|| crate::ragdoll::template_bytes(&data_dir, &skeleton).and_then(|b| crate::nif_import::read_scene(&b, ""))).transpose();
    let result = game.and_then(|game| {
        let index = scene.nodes.iter().position(|n| n.name == shape).ok_or_else(|| format!("{shape}: not in the export"))?;
        new_cloth_prop(scene, index, game.as_ref(), &options)
    });
    match result {
        Ok((key, value)) => CString::new(format!("{key}={value}")).unwrap_or_default().into_raw(),
        Err(message) => {
            crate::set_error(message);
            std::ptr::null_mut()
        }
    }
}

/// See `max_core.h`.
///
/// # Safety
/// Strings NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cloth_nodes(owner: *const c_char, key: *const c_char, value: *const c_char) -> *mut crate::McScene {
    let identity: Tm = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];
    let root = SceneNode { name: text(owner), parent: None, local: identity, hidden: false, mesh: None, material: None, props: vec![(text(key), text(value))] };
    let mut scene = Scene { nodes: vec![root], materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
    crate::nif_cloth::import(&mut scene);
    Box::into_raw(Box::new(crate::McScene {
        node_names: crate::c_strings(scene.nodes.iter().map(|n| n.name.clone())),
        node_props: crate::c_strings(scene.nodes.iter().map(|n| n.props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\r\n"))),
        material_names: Vec::new(),
        material_textures: Vec::new(),
        material_inline: Vec::new(),
        warnings: Vec::new(),
        sequence_names: Vec::new(),
        text_keys: Vec::new(),
        track_locals: Vec::new(),
        scene,
    }))
}

/// See `max_core.h`.
///
/// # Safety
/// `vertices` holds 48 floats, `triangles` 84 indices.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn mc_cloth_tube(ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32, ra: f32, rb: f32, vertices: *mut f32, triangles: *mut u32) {
    let mesh = crate::nif_cloth::tube([ax, ay, az], [bx, by, bz], ra, rb);
    let (v, t) = unsafe { (std::slice::from_raw_parts_mut(vertices, 48), std::slice::from_raw_parts_mut(triangles, 84)) };
    v.iter_mut().zip(mesh.vertices.iter().flatten()).for_each(|(slot, c)| *slot = *c);
    t.iter_mut().zip(mesh.triangles.iter().flatten()).for_each(|(slot, c)| *slot = *c);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::read_scene;
    use std::collections::{BTreeMap, BTreeSet};

    fn vanilla(file: &str) -> Option<Vec<u8>> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        std::fs::read(std::path::Path::new(&root).join("Meshes").join(file)).ok()
    }

    fn class_list(h: &HkxFile) -> Vec<String> {
        h.objects().iter().map(|o| o.class_name.clone()).collect()
    }

    /// Paths of every member, array elements folded, with the value's kind.
    fn shape_of(v: &HkxValue, path: String, out: &mut BTreeSet<String>) {
        match v {
            HkxValue::Object(m) => m.iter().for_each(|x| shape_of(&x.value, format!("{path}.{}", x.name), out)),
            HkxValue::Array(a) => a.iter().take(1).for_each(|x| shape_of(x, format!("{path}[]"), out)),
            other => {
                out.insert(format!("{path}:{}", format!("{other:?}").split(['(', ' ', '{']).next().unwrap()));
            }
        }
    }

    fn layout(h: &HkxFile) -> BTreeMap<String, BTreeSet<String>> {
        let mut out = BTreeMap::<String, BTreeSet<String>>::new();
        for o in h.objects() {
            for m in &o.members {
                shape_of(&m.value, m.name.clone(), out.entry(o.class_name.clone()).or_default());
            }
        }
        out
    }

    fn cloth_shape(scene: &Scene) -> usize {
        (0..scene.nodes.len()).filter(|&i| mesh_of(scene, i).is_ok()).max_by_key(|&i| cloth_vertices(scene, i)).unwrap()
    }

    /// A from-scratch cloth on the vanilla mesh has vanilla's classes in vanilla's order and every
    /// member, of the same kind, that the vanilla blob has for those classes.
    fn matches_vanilla(file: &str, options: Options, game_file: &str, collidables: &[&str]) {
        let Some(bytes) = vanilla(file) else { return };
        let game = read_scene(&vanilla(game_file).unwrap(), "").unwrap();
        let scene = read_scene(&bytes, "").unwrap();
        let (key, value) = new_cloth_prop(&scene, cloth_shape(&scene), Some(&game), &options).unwrap();
        assert_eq!(Some(key.as_str()), scene.nodes[0].props.iter().map(|(k, _)| k.as_str()).find(|k| k.starts_with("extra:BSClothExtraData:")), "vanilla's owner and name");
        let blob = nif_core_native::cloth::byte_array_to_bytes(crate::nif_extra::decode(&value).unwrap().get("Binary Data").unwrap()).unwrap();
        let mut ours = havok_native::hkx::read_packfile(&blob).unwrap();
        for bone in collidables {
            havok_native::cloth::ClothEditor::new(&mut ours).unwrap().add_capsule(bone, 3.0, [0.0; 4], [5.0, 0.0, 0.0, 0.0], 0).unwrap();
        }
        let order = bake::vanilla_object_order(ours.objects());
        ours.reorder_objects_remap_pointers(order);
        let ours = havok_native::hkx::read_packfile(&havok_native::hkx::write_hkx(&ours, &mut havok_native::hkx::descriptors::DescriptorRegistry::new())).unwrap();
        let theirs = havok_native::hkx::read_packfile(&nif_core_native::cloth::extract_cloth_blobs(&bytes).unwrap()[0]).unwrap();
        let (a, b) = (class_list(&ours), class_list(&theirs));
        assert_eq!(a, b, "class lists differ");
        let (a, b) = (layout(&ours), layout(&theirs));
        for (class, members) in &b {
            let got = &a[class];
            let missing: Vec<_> = members.difference(got).collect();
            // Blend-count arrays are empty in vanilla when no vertex uses that many bones.
            let extra: Vec<_> = got.difference(members).filter(|m| !m.contains("BlendEntries")).collect();
            assert!(missing.is_empty() && extra.is_empty(), "{class}: missing {missing:?}, extra {extra:?}");
        }
        let cd = havok_native::cloth::ClothData::from_hkx_file(&ours).unwrap();
        let result = havok_native::cloth::validate_cloth_data(Some(&cd));
        assert!(result.errors().is_empty(), "{:?}", result.errors());
    }

    /// Vanilla's own sim mesh through the setup: particles, masses and every constraint link come
    /// out as vanilla stored them. Stiffness of the stretch and bend sets are painted per cloth.
    #[test]
    fn rebaked_links_match_vanilla() {
        use crate::nif_cloth::{SIM_PROP, index, items, member, number};
        for (file, standard_stiffness) in [("actors/character/characterassets/hair/female/femalehair05_facebones.nif", 1.0f32), ("armor/dcguard/foutfit.nif", 1.0)] {
            let Some(bytes) = vanilla(file) else { return };
            let vanilla_scene = read_scene(&bytes, "").unwrap();
            let node = vanilla_scene.nodes.iter().find(|n| n.props.iter().any(|(k, _)| k == SIM_PROP)).unwrap();
            let particles = node.mesh.as_ref().unwrap();
            let identity: Tm = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];
            let plain = |name: &str, parent: Option<usize>, mesh: Option<MeshData>| SceneNode { name: name.into(), parent, local: identity, hidden: false, mesh, material: None, props: Vec::new() };
            let count = particles.vertices.len();
            let mesh = MeshData {
                vertices: particles.vertices.clone(),
                normals: particles.normals.clone(),
                uvs: particles.uvs.clone(),
                colors: Vec::new(),
                triangles: particles.triangles.clone(),
                triangle_parts: Vec::new(),
                skin: Some(Skin { bones: vec![1, 2], bind: vec![identity, identity], indices: vec![[0, 1, 0, 0]; count], weights: vec![[0.5, 0.5, 0.0, 0.0]; count] }),
            };
            let scene = Scene { nodes: vec![plain("Root", None, None), plain("Head", Some(0), None), plain("Cloth_Bone", Some(0), None), plain("Shape", Some(0), Some(mesh))], materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
            let fixed = particles.vertices.iter().zip(&particles.colors).filter(|(_, c)| c[0] < 0.5).map(|(v, _)| *v).collect();
            let setup = build_setup(&scene, 3, None, &Options { total_mass: 35.0, max_distance: 0.0, bend_links: false, fixed }).unwrap();
            let ours = bake::bake_cloth_setup(&setup).unwrap();
            let theirs = havok_native::hkx::read_packfile(&nif_core_native::cloth::extract_cloth_blobs(&bytes).unwrap()[0]).unwrap();
            let object = |h: &'_ HkxFile, class: &str| h.objects().iter().find(|o| o.class_name == class).unwrap().clone();
            let (a, b) = (object(&ours, "hclSimClothData"), object(&theirs, "hclSimClothData"));
            let mass = |o: &havok_native::hkx::HkxObject| items(member(&o.members, "particleDatas")).iter().map(|p| number(p.as_object_members().and_then(|m| member(m, "mass")))).collect::<Vec<_>>();
            for (x, y) in mass(&a).iter().zip(mass(&b)) {
                assert!((x - y).abs() < 1e-3, "{x} vs {y}");
            }
            assert!((number(member(&a.members, "totalMass")) - number(member(&b.members, "totalMass"))).abs() < 1e-3);
            let ints = |o: &havok_native::hkx::HkxObject, n: &str| items(member(&o.members, n)).iter().map(index).collect::<Vec<_>>();
            assert_eq!(ints(&a, "fixedParticles"), ints(&b, "fixedParticles"));
            // Links compare as (low, high) pairs: vanilla shuffles them.
            let links = |h: &HkxFile, class: &str, undirected: bool| {
                let mut out: Vec<(usize, usize, i32, i32)> = items(member(&object(h, class).members, "links")).iter().map(|l| {
                    let m = l.as_object_members().unwrap();
                    let (p, q) = (index(member(m, "particleA").unwrap()), index(member(m, "particleB").unwrap()));
                    let (p, q) = if undirected { (p.min(q), p.max(q)) } else { (p, q) };
                    (p, q, (number(member(m, "restLength")) * 100.0).round() as i32, (number(member(m, "stiffness")) * standard_stiffness * 100.0).round() as i32)
                }).collect();
                out.sort_unstable();
                out
            };
            assert_eq!(links(&ours, "hclStandardLinkConstraintSet", true), links(&theirs, "hclStandardLinkConstraintSet", true), "{file} standard links");
            let stretch = |h: &HkxFile| links(h, "hclStretchLinkConstraintSet", false).into_iter().map(|l| (l.0, l.1, l.2)).collect::<Vec<_>>();
            let (x, y) = (stretch(&ours), stretch(&theirs));
            let same = x.iter().filter(|l| y.contains(l)).count();
            assert!(same * 10 >= y.len() * 9 && x.len() == y.len(), "{file}: {same} of {} stretch links match ({} made)", y.len(), x.len());
        }
    }

    const SKELETON: &str = "actors/character/characterassets/skeleton.nif";

    #[test]
    fn new_cloth_matches_vanilla_hair() {
        matches_vanilla("actors/character/characterassets/hair/female/femalehair05_facebones.nif", Options { total_mass: 35.0, max_distance: 0.0, bend_links: false, fixed: Vec::new() }, SKELETON, &["Chest", "Head", "Neck"]);
    }

    #[test]
    fn new_cloth_matches_vanilla_clothing() {
        matches_vanilla("armor/dcguard/foutfit.nif", Options { total_mass: 35.0, max_distance: 15.0, bend_links: true, fixed: Vec::new() }, SKELETON, &[]);
    }
}
