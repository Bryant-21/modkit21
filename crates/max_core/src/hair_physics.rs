//! Hair physics for a hair NIF that has none, laid out like vanilla FO4's physics hairs: a cloth
//! sheet that follows the hanging hair (its top two rows pinned to `Head_skin`), chains of cloth
//! bones riding the sheet, the hanging vertices re-weighted to those bones, and head, neck and
//! chest capsules for the sheet to rest on. Hair NIFs keep their vertices in `Head_skin`'s space;
//! the cloth itself is in actor space, as vanilla's is.
//!
//! Two vanilla layouts: long hair (a wide sheet pinned at the head centre's height, the cloth all
//! five vanilla long hairs share) and ponytails (a narrow sheet pinned where the bundle leaves the
//! head, femalehair05/30's cloth).

use havok_native::cloth::ClothSetupObject;
use havok_native::cloth::setup::collidable_setup::{CapsuleShapeSetup, CollidableSetup};
use havok_native::cloth::setup::constraint_setup::ConstraintSetupObject;
use havok_native::cloth::setup::operator_setup::OperatorSetupObject;
use havok_native::cloth::setup::types::VertexFloatInput;

use crate::nif_cloth_new::{self, Options};
use crate::nif_import::{MeshData, Scene, SceneNode, Skin, read_scene};
use crate::xform::{self, Tm};

type P = [f64; 3];

/// Vanilla hair's head capsule centre and radius, in `Head` bone space (femalehair05).
const HEAD_CENTRE: [f32; 3] = [2.66, 1.18, 0.0];
/// Vanilla hair's three collidables: (bone, start, end, radius) in bone space.
const CAPSULES: [(&str, [f32; 3], [f32; 3], f32); 3] = [
    ("Chest", [14.697, -0.602, 2.917], [14.697, -0.602, -3.660], 8.487),
    ("Head", [2.664, 1.110, 0.0], [2.664, 1.262, 0.0], 7.871),
    ("Neck", [-2.886, 1.910, 0.0], [5.761, 0.962, 0.0], 4.536),
];
/// Hair that ends less than this far below where its sheet starts has nothing to swing.
const MIN_HANG: f64 = 8.0;
/// Strands in the lowest quarter of the hair that span at most this much arc are a ponytail's tail
/// (femalehair05 1.6, femalehair30 2.2, girlhair02 3.1; the narrowest long hair is about 9).
const PONY_SHARE: f64 = 0.75;
const PONY_ARC: f64 = 5.0;
/// ...and hang well behind the head (their median reach from its axis: 10.9, 10.9 and 11.5). A tail
/// close to the neck or a mohawk lying on the skull (about 9) is not one.
const PONY_REACH: f64 = 10.0;
/// Ponytail hair is hair at most this much nearer the head's axis than the tail's median reach;
/// the nape and scalp under it stay still.
const PONY_DROP: f64 = 2.5;
/// Going up a ponytail, its tie is where the bundle's median reach falls this far below the tail's.
const TIE_DROP: f64 = 1.0;
/// Vanilla ponytail sheets: three columns 1.5 apart, however narrow the tail.
const PONY_COLUMN: f64 = 1.5;
/// Vanilla ponytails move from just under the knot their second pinned row sits on: their fade-in
/// starts this far above that row.
const TIE_LEAD: f64 = 1.0;
/// Vanilla long hair's cloth (hairlong01, hair28, femalehair04/11/23 share it). Its particles may
/// stray from their skinned place by up to 7 units, less within 9.6 of a pin, never more than 6
/// outward or 2 inward.
const LONG_MASS: f32 = 25.0;
const LONG_RADIUS: f32 = 0.3;
const LONG_GRAVITY: f32 = -1500.0;
const LONG_DAMPING: f32 = 0.99999;
const LONG_SUBSTEPS: usize = 2;
const RANGE: f32 = 7.0;
const RANGE_RAMP: f32 = 9.6;
const RANGE_OUT: f32 = 6.0 / 7.0;
const RANGE_IN: f32 = -2.0 / 7.0;
const RANGE_STIFFNESS: f32 = 0.8;
/// Hair this far below the head centre, or this share of the way to its lowest point, decides how
/// wide the sheet is (so a ponytail's sheet is not as wide as the hair over the nape).
const SPAN_HANG: f64 = 4.0;
const SPAN_SHARE: f64 = 0.6;
/// Vanilla sheets: rows 1.5 apart, columns about 2.5 apart on long hair, 11 columns at most.
const ROW: f64 = 1.5;
const COLUMN: f64 = 2.5;
const MAX_COLUMNS: usize = 11;
/// Vanilla long hair spaces its cloth bones about 4.2 apart.
const BONE_STEP: f64 = 4.2;
/// Below where the sheet starts, the distance over which a vertex moves from the head to the cloth bones.
const BLEND: f64 = 2.5;
/// Particle radius plus a margin: sheet points start this far outside the capsules.
const CLEARANCE: f64 = 1.25;
/// Vanilla hair: 35 units of mass over the free particles.
const TOTAL_MASS: f32 = 35.0;

#[derive(Debug)]
pub struct Report {
    pub ponytail: bool,
    pub chains: usize,
    pub bones: usize,
    pub particles: usize,
    pub pinned: usize,
    pub moving_vertices: usize,
}

fn world(scene: &Scene, mut node: usize) -> Tm {
    let mut w = scene.nodes[node].local;
    while let Some(p) = scene.nodes[node].parent {
        w = xform::mul(&w, &scene.nodes[p].local);
        node = p;
    }
    w
}

fn at(m: &Tm, p: P) -> P {
    std::array::from_fn(|k| p[0] * m[0][k] + p[1] * m[1][k] + p[2] * m[2][k] + m[3][k])
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn scale(a: P, s: f64) -> P {
    a.map(|x| x * s)
}

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn unit(a: P) -> P {
    let l = dot(a, a).sqrt();
    if l < 1e-9 { [0.0, 0.0, 0.0] } else { scale(a, 1.0 / l) }
}

fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn find(scene: &Scene, name: &str) -> Option<usize> {
    scene.nodes.iter().position(|n| n.name.eq_ignore_ascii_case(name))
}

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

type Capsule = (P, P, f64);

fn clear_of(capsules: &[Capsule], mut p: P) -> P {
    for &(a, b, r) in capsules {
        let ab = sub(b, a);
        let t = if dot(ab, ab) < 1e-9 { 0.0 } else { (dot(sub(p, a), ab) / dot(ab, ab)).clamp(0.0, 1.0) };
        let axis = add(a, scale(ab, t));
        let out = sub(p, axis);
        let d = dot(out, out).sqrt();
        if d < r + CLEARANCE {
            let dir = if d < 1e-6 { [0.0, -1.0, 0.0] } else { scale(out, 1.0 / d) };
            p = add(axis, scale(dir, r + CLEARANCE));
        }
    }
    p
}

struct Vertex {
    hang: f64,
    /// Angle around the head from straight behind it, negative on the actor's left (-X).
    angle: f64,
    reach: f64,
}

fn vertex(p: P, centre: P) -> Vertex {
    let r = sub(p, centre);
    Vertex { hang: -r[2], angle: r[0].atan2(-r[1]), reach: r[0].hypot(r[1]) }
}

struct Sheet {
    angles: Vec<f64>,
    columns: Vec<Vec<P>>,
    /// The level (distance below the head centre) of each column's second, last pinned row.
    top: f64,
    /// A ponytail's: the least reach of its hair.
    bundle: Option<f64>,
}

impl Sheet {
    fn level(&self, row: usize) -> f64 {
        self.top + (row as f64 - 1.0) * ROW
    }
}

/// Columns spread over the hanging hair, each a line of points at its angle, one row apart and as far out as the
/// hair near them, from just above where the hair leaves the head down to where it ends (the head centre's height,
/// or a ponytail's tie). Points never take the hair's own angle or height: columns sampling the same narrow strands
/// would collapse into sliver triangles, and a bone riding a sliver flies off.
fn sheet(verts: &[Vertex], capsules: &[Capsule], centre: P) -> Result<Sheet, String> {
    let lowest = verts.iter().map(|v| v.hang).fold(f64::MIN, f64::max);
    // first and last angle and median reach of the strands below `share` of the way down
    let span = |share: f64| -> Option<(f64, f64, f64)> {
        let long = SPAN_HANG.max(share * lowest);
        let mut angles: Vec<f64> = verts.iter().filter(|v| v.hang > long).map(|v| v.angle).collect();
        let mut reaches: Vec<f64> = verts.iter().filter(|v| v.hang > long).map(|v| v.reach).collect();
        if angles.len() < 3 {
            return None;
        }
        angles.sort_by(f64::total_cmp);
        reaches.sort_by(f64::total_cmp);
        Some((angles[angles.len() * 2 / 100], angles[(angles.len() * 98 / 100).min(angles.len() - 1)], reaches[reaches.len() / 2].max(4.0)))
    };
    let short = |hang: f64| format!("the hair hangs {hang:.1} units below where it leaves the head; physics needs {MIN_HANG} or more");
    let pony = span(PONY_SHARE).filter(|&(first, last, reach)| (last - first) * reach <= PONY_ARC && reach >= PONY_REACH);
    let (first, last, reach) = pony.or_else(|| span(SPAN_SHARE)).ok_or_else(|| short(lowest))?;
    let bundle = pony.map(|_| reach - PONY_DROP);
    let count = (((last - first) * reach / COLUMN).round() as usize + 1).clamp(3, MAX_COLUMNS);
    let step = (last - first) / (count - 1) as f64;
    let window = (step * 0.75).max(1.5 / reach);
    // a ponytail's three columns: its middle and vanilla's 1.5 to either side
    let (count, start, step) = if pony.is_some() { (3, (first + last) / 2.0 - PONY_COLUMN / reach, PONY_COLUMN / reach) } else { (count, first, step) };
    let band = ROW * 0.75;
    let near = |angle: f64, width: f64, level: f64, all: bool| -> Vec<&Vertex> {
        verts.iter().filter(|v| (v.angle - angle).abs() < width && (v.hang - level).abs() < band && (all || bundle.is_none_or(|b| v.reach >= b))).collect()
    };
    // A ponytail leaves the head where its bundle, going up, bends in to the tie: vanilla pins
    // femalehair05/30 about 3.4 above the head centre.
    let mut top = 0.0;
    if bundle.is_some() {
        let tied = |level: f64| {
            let mut reaches: Vec<f64> = near((first + last) / 2.0, (last - first) / 2.0 + window, level, false).iter().map(|v| v.reach).collect();
            reaches.sort_by(f64::total_cmp);
            reaches.len() < 3 || reaches[reaches.len() / 2] < reach - TIE_DROP
        };
        while !tied(top - ROW) {
            top -= ROW;
        }
    }
    if lowest - top < MIN_HANG {
        return Err(short(lowest - top));
    }
    // The first, pinned row is the scalp above the bundle.
    let sample = |angle: f64, level: f64, all: bool| -> Option<P> {
        let near = near(angle, window, level, all);
        (near.len() >= 3).then(|| {
            let reach = near.iter().map(|v| v.reach).sum::<f64>() / near.len() as f64;
            clear_of(capsules, add(centre, [reach * angle.sin(), -reach * angle.cos(), -level]))
        })
    };
    let mut columns: Vec<(f64, Vec<P>)> = (0..count)
        .map(|j| {
            let angle = start + step * j as f64;
            let points = (0..).map(|k| sample(angle, top + (k as f64 - 1.0) * ROW, k == 0)).take_while(Option::is_some).flatten().collect();
            (angle, points)
        })
        .collect();
    columns.retain(|(_, c)| c.len() >= 3);
    if columns.len() < 2 {
        return Err("too little hair hangs behind or beside the head to hold a cloth sheet".into());
    }
    // a row only joins the sheet beside a neighbour's row, or its particles would hang free
    let lengths: Vec<usize> = columns.iter().map(|(_, c)| c.len()).collect();
    for (j, (_, c)) in columns.iter_mut().enumerate() {
        let beside = [j.checked_sub(1), Some(j + 1)].into_iter().flatten().filter_map(|n| lengths.get(n)).copied().max().unwrap_or(0);
        c.truncate(beside + 1);
    }
    let (angles, columns) = columns.into_iter().unzip();
    Ok(Sheet { angles, columns, top, bundle })
}

fn grid(sheet: &Sheet) -> (Vec<Vec<u32>>, Vec<[u32; 3]>) {
    let mut next = 0u32;
    let index: Vec<Vec<u32>> = sheet
        .columns
        .iter()
        .map(|c| {
            (0..c.len())
                .map(|_| {
                    next += 1;
                    next - 1
                })
                .collect()
        })
        .collect();
    let mut triangles = Vec::new();
    for j in 0..index.len() - 1 {
        let (l, r) = (&index[j], &index[j + 1]);
        for k in 0..l.len().max(r.len()).saturating_sub(1) {
            let (a, b, c, d) = (l.get(k), r.get(k), r.get(k + 1), l.get(k + 1));
            match (a, b, c, d) {
                (Some(&a), Some(&b), Some(&c), Some(&d)) => triangles.extend([[a, b, c], [a, c, d]]),
                (Some(&a), Some(&b), Some(&c), None) => triangles.push([a, b, c]),
                (Some(&a), Some(&b), None, Some(&d)) => triangles.push([a, b, d]),
                _ => {}
            }
        }
    }
    (index, triangles)
}

fn along(column: &[P], depth: f64) -> P {
    let k = (depth / ROW + 1.0).clamp(0.0, (column.len() - 1) as f64);
    let (i, t) = (k.floor() as usize, k.fract());
    if i + 1 >= column.len() { column[i] } else { add(scale(column[i], 1.0 - t), scale(column[i + 1], t)) }
}

struct Chain {
    angle: f64,
    /// Per bone: its level (below the head centre), hair-space transform and name.
    levels: Vec<f64>,
    worlds: Vec<Tm>,
    names: Vec<String>,
}

/// Bones on the sheet: one chain per few columns (vanilla long hair: 3 over 11), each from the
/// sheet's second row down to most of its column, `BONE_STEP` or so apart, x down the chain.
fn chains(sheet: &Sheet, centre: P) -> Vec<Chain> {
    let n = sheet.columns.len();
    let count = ((n - 1) as f64 / 5.0).round() as usize + 1;
    let picks: Vec<usize> = if count == 1 { vec![n / 2] } else { (0..count).map(|i| (i * (n - 1) + (count - 1) / 2) / (count - 1)).collect() };
    picks
        .into_iter()
        .enumerate()
        .map(|(i, j)| {
            let column = &sheet.columns[j];
            let length = (column.len() - 2) as f64 * ROW;
            let bones = (1 + (length / BONE_STEP) as usize).clamp(2, 5);
            let depths: Vec<f64> = (0..bones).map(|m| length * m as f64 / bones as f64).collect();
            let points: Vec<P> = depths.iter().map(|&d| along(column, d)).chain([along(column, length)]).collect();
            let levels = depths.iter().map(|d| sheet.top + d).collect();
            let worlds = (0..bones)
                .map(|m| {
                    let x = unit(sub(points[m + 1], points[m]));
                    let out = unit([points[m][0] - centre[0], points[m][1] - centre[1], 0.0]);
                    let z = unit(cross(x, if dot(out, out) > 0.5 { out } else { [1.0, 0.0, 0.0] }));
                    let y = cross(z, x);
                    [x, y, z, points[m]]
                })
                .collect();
            let letter = (b'A' + i as u8) as char;
            Chain { angle: sheet.angles[j], levels, worlds, names: (0..bones).map(|m| format!("Hair{letter}_Cloth{m:02}")).collect() }
        })
        .collect()
}

/// `(chain, weight)` for a vertex at `angle`: between the two chains it lies between, all on the
/// end chain past either end.
fn chain_weights(chains: &[Chain], angle: f64) -> Vec<(usize, f64)> {
    let last = chains.len() - 1;
    if angle <= chains[0].angle {
        return vec![(0, 1.0)];
    }
    if angle >= chains[last].angle {
        return vec![(last, 1.0)];
    }
    let i = (0..last).find(|&i| angle < chains[i + 1].angle).unwrap_or(last - 1);
    let t = (angle - chains[i].angle) / (chains[i + 1].angle - chains[i].angle);
    vec![(i, 1.0 - t), (i + 1, t)]
}

fn bone_weights(chain: &Chain, hang: f64) -> Vec<(usize, f64)> {
    let last = chain.levels.len() - 1;
    if hang <= chain.levels[0] {
        return vec![(0, 1.0)];
    }
    if hang >= chain.levels[last] {
        return vec![(last, 1.0)];
    }
    let i = (0..last).find(|&i| hang < chain.levels[i + 1]).unwrap_or(last - 1);
    let t = (hang - chain.levels[i]) / (chain.levels[i + 1] - chain.levels[i]);
    vec![(i, 1.0 - t), (i + 1, t)]
}

/// Vanilla long hair's settings on a built setup: lighter, smaller particles under stronger gravity,
/// each held near its skinned place (`pins` = the pinned particles, in the setup's space).
fn long_hair(cloth: &mut ClothSetupObject, pins: &[[f32; 3]]) -> Result<(), String> {
    let sim = &mut cloth.sim_cloth_setups[0];
    sim.particle_radius = VertexFloatInput::constant(LONG_RADIUS);
    sim.gravity = [0.0, 0.0, LONG_GRAVITY, 1.0];
    sim.global_damping_per_second = LONG_DAMPING;
    let mesh = sim.simulation_mesh.as_mut().ok_or("the cloth setup has no simulation mesh")?;
    let range: Vec<f32> = mesh
        .positions
        .iter()
        .map(|p| {
            let pin = pins.iter().map(|q| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>()).fold(f32::MAX, f32::min).sqrt();
            RANGE * (pin / RANGE_RAMP).min(1.0)
        })
        .collect();
    for (name, share) in [("hairRange", 1.0), ("hairRangeOut", RANGE_OUT), ("hairRangeIn", RANGE_IN)] {
        mesh.vertex_float_channels.insert(name.into(), range.iter().map(|r| r * share).collect());
    }
    let channel = |name: &str| VertexFloatInput { kind: 1, channel_name: name.into(), ..Default::default() };
    for set in &mut sim.constraint_setups {
        if let ConstraintSetupObject::LocalRange(r) = set {
            r.maximum_distance = channel("hairRange");
            r.max_normal_distance = channel("hairRangeOut");
            r.min_normal_distance = channel("hairRangeIn");
            r.stiffness = RANGE_STIFFNESS;
        }
    }
    for op in &mut cloth.operator_setups {
        if let OperatorSetupObject::Simulate(s) = op {
            s.configs[0].num_substeps = LONG_SUBSTEPS;
        }
    }
    Ok(())
}

pub fn add_hair_physics(hair: &[u8], skeleton: &[u8]) -> Result<(Vec<u8>, Report), String> {
    let mut scene = read_scene(hair, "")?;
    let game = read_scene(skeleton, "")?;
    if scene.nodes[0].props.iter().any(|(k, _)| k.starts_with("extra:BSClothExtraData:")) {
        return Err("the hair already has physics".into());
    }
    // A hairline is a separate head part worn under its hair: its own cloth would sway apart from the hair's.
    if scene.nodes[0].name.to_lowercase().contains("hairline") {
        return Err("hairlines stay still under their hair".into());
    }
    let head_skin = find(&scene, "Head_skin").ok_or("the NIF has no Head_skin bone: not a head-part hair")?;
    let game_head_skin = find(&game, "Head_skin").ok_or("the skeleton has no Head_skin")?;
    let to_hair = xform::mul(&xform::inverse(&world(&game, game_head_skin)), &world(&scene, head_skin));
    let to_actor = xform::inverse(&to_hair);
    let game_point = |bone: &str, p: [f32; 3]| -> Result<P, String> {
        let b = find(&game, bone).ok_or_else(|| format!("the skeleton has no {bone}"))?;
        Ok(at(&to_hair, at(&world(&game, b), p.map(f64::from))))
    };
    let centre = game_point("Head", HEAD_CENTRE)?;
    let capsules: Vec<Capsule> = CAPSULES.iter().map(|&(bone, a, b, r)| Ok((game_point(bone, a)?, game_point(bone, b)?, f64::from(r)))).collect::<Result<_, String>>()?;

    let shapes: Vec<usize> = (0..scene.nodes.len())
        .filter(|&i| scene.nodes[i].mesh.as_ref().and_then(|m| m.skin.as_ref()).is_some_and(|s| s.bones.contains(&head_skin)))
        .collect();
    if shapes.is_empty() {
        return Err("no mesh is skinned to Head_skin".into());
    }
    let mut verts = Vec::new();
    for &s in &shapes {
        let w = world(&scene, s);
        verts.extend(scene.nodes[s].mesh.as_ref().unwrap().vertices.iter().map(|v| vertex(at(&w, v.map(f64::from)), centre)));
    }
    let sheet = sheet(&verts, &capsules, centre)?;
    let (index, triangles) = grid(&sheet);
    let chains = chains(&sheet, centre);
    if let Some(taken) = chains.iter().flat_map(|c| &c.names).find(|n| find(&scene, n).is_some()) {
        return Err(format!("the NIF already has a node named {taken}"));
    }

    let props = scene.nodes[head_skin].props.clone();
    let root_world = world(&scene, 0);
    let mut nodes = Vec::new();
    for chain in &chains {
        for (name, w) in chain.names.iter().zip(&chain.worlds) {
            nodes.push(scene.nodes.len());
            scene.nodes.push(SceneNode { name: name.clone(), parent: Some(0), local: xform::mul(w, &xform::inverse(&root_world)), hidden: false, mesh: None, material: None, props: props.clone() });
        }
    }
    let bone_node = |chain: usize, bone: usize| nodes[chains[..chain].iter().map(|c| c.names.len()).sum::<usize>() + bone];

    // Hanging vertices onto the chains, fading in below the sheet's start and beside the sheet
    // (a ponytail's: only the bundle).
    let edge = (sheet.angles[1] - sheet.angles[0]).abs().max(0.2);
    let (first, last) = (sheet.angles[0], sheet.angles[sheet.angles.len() - 1]);
    let mut moving = 0;
    for &s in &shapes {
        let w = world(&scene, s);
        let mesh = scene.nodes[s].mesh.as_mut().unwrap();
        let skin = mesh.skin.as_mut().unwrap();
        let slot0 = skin.bones.len();
        for (c, chain) in chains.iter().enumerate() {
            for (b, bw) in chain.worlds.iter().enumerate() {
                skin.bones.push(bone_node(c, b));
                skin.bind.push(xform::mul(bw, &xform::inverse(&w)));
            }
        }
        let slot = |c: usize, b: usize| (slot0 + chains[..c].iter().map(|x| x.names.len()).sum::<usize>() + b) as u32;
        for (v, p) in mesh.vertices.iter().enumerate() {
            let x = vertex(at(&w, p.map(f64::from)), centre);
            let outside = (first - x.angle).max(x.angle - last).max(0.0);
            let bundle = sheet.bundle.map_or(1.0, |b| smoothstep(x.reach - b));
            let lead = if sheet.bundle.is_some() { TIE_LEAD } else { 0.0 };
            let cloth = smoothstep((x.hang - sheet.top + lead) / BLEND) * (1.0 - smoothstep(outside / edge)) * bundle;
            if cloth < 0.01 {
                continue;
            }
            let mut influences: Vec<(u32, f64)> = (0..4).filter(|&k| skin.weights[v][k] > 0.0).map(|k| (skin.indices[v][k], f64::from(skin.weights[v][k]) * (1.0 - cloth))).collect();
            for (c, cw) in chain_weights(&chains, x.angle) {
                for (b, bw) in bone_weights(&chains[c], x.hang) {
                    influences.push((slot(c, b), cloth * cw * bw));
                }
            }
            influences.sort_by(|a, b| b.1.total_cmp(&a.1));
            influences.truncate(4);
            let total: f64 = influences.iter().map(|i| i.1).sum();
            skin.indices[v] = [0; 4];
            skin.weights[v] = [0.0; 4];
            for (k, (bone, weight)) in influences.into_iter().enumerate() {
                skin.indices[v][k] = bone;
                skin.weights[v][k] = (weight / total) as f32;
            }
            moving += usize::from(cloth >= 0.5);
        }
    }

    // The cloth, in actor space: particles on Head_skin in the two pinned rows, on the nearest
    // chain bone below (only so the setup knows them as free and the bones as driven).
    let head_actor = world(&game, game_head_skin);
    let mut setup = Scene { nodes: Vec::new(), materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
    setup.nodes.push(SceneNode { name: scene.nodes[head_skin].name.clone(), parent: None, local: head_actor, hidden: false, mesh: None, material: None, props: Vec::new() });
    let mut binds = vec![head_actor];
    for chain in &chains {
        for (name, w) in chain.names.iter().zip(&chain.worlds) {
            let actor = xform::mul(w, &to_actor);
            setup.nodes.push(SceneNode { name: name.clone(), parent: Some(0), local: xform::mul(&actor, &xform::inverse(&head_actor)), hidden: false, mesh: None, material: None, props: Vec::new() });
            binds.push(actor);
        }
    }
    let bone_count = binds.len();
    let mut particles = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for (j, column) in sheet.columns.iter().enumerate() {
        let chain = chain_weights(&chains, sheet.angles[j])[0].0;
        for (k, p) in column.iter().enumerate() {
            let level = sheet.level(k);
            particles.push(at(&to_actor, *p).map(|x| x as f32));
            normals.push(unit(sub(at(&to_actor, *p), at(&to_actor, centre))).map(|x| x as f32));
            let slot = if k < 2 { 0 } else { 1 + chains[..chain].iter().map(|c| c.names.len()).sum::<usize>() + bone_weights(&chains[chain], level)[0].0 };
            indices.push([slot as u32, 0, 0, 0]);
        }
    }
    debug_assert_eq!(particles.len(), index.iter().map(Vec::len).sum::<usize>());
    let count = particles.len();
    let skin = Skin { bones: (0..bone_count).collect(), bind: binds, indices, weights: vec![[1.0, 0.0, 0.0, 0.0]; count] };
    let mesh = MeshData { vertices: particles, normals, uvs: Vec::new(), colors: Vec::new(), triangles, skin: Some(skin), triangle_parts: Vec::new() };
    setup.nodes.push(SceneNode { name: "Sim_Mesh".into(), parent: None, local: xform::IDENTITY, hidden: false, mesh: Some(mesh), material: None, props: Vec::new() });
    let sim = setup.nodes.len() - 1;
    let long = sheet.bundle.is_none();
    let options = Options { total_mass: if long { LONG_MASS } else { TOTAL_MASS }, max_distance: if long { RANGE } else { 0.0 }, bend_links: false, fixed: Vec::new() };
    let mut cloth = nif_cloth_new::build_setup(&setup, sim, Some(&game), &options)?;
    if long {
        let pins: Vec<[f32; 3]> = index.iter().flat_map(|c| &c[..2]).map(|&p| setup.nodes[sim].mesh.as_ref().unwrap().vertices[p as usize]).collect();
        long_hair(&mut cloth, &pins)?;
    }
    cloth.sim_cloth_setups[0].collidable_setups = CAPSULES
        .iter()
        .filter_map(|&(bone, a, b, r)| {
            let bone = game.nodes.get(find(&game, bone)?)?.name.clone();
            Some(CollidableSetup {
                name: format!("Collidable_{bone}"),
                shape: Some(CapsuleShapeSetup { start: [a[0], a[1], a[2], 0.0], end: [b[0], b[1], b[2], 0.0], big_radius: r, small_radius: r }),
                driving_bone_name: bone,
                ..Default::default()
            })
        })
        .collect();
    let (key, value) = nif_cloth_new::setup_prop(&cloth)?;
    scene.nodes[0].props.push((key, value));
    let (bytes, _) = crate::nif_export::write_scene(&scene)?;
    let pinned = sheet.columns.len() * 2;
    Ok((bytes, Report { ponytail: !long, chains: chains.len(), bones: bone_count - 1, particles: count, pinned, moving_vertices: moving }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAIR: &str = "actors/character/characterassets/hair";

    fn vanilla(file: &str) -> Option<Vec<u8>> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        std::fs::read(std::path::Path::new(&root).join("Meshes").join(file)).ok()
    }

    fn skeleton() -> Option<Vec<u8>> {
        vanilla("actors/character/characterassets/skeleton.nif")
    }

    fn is_cloth(scene: &Scene, node: usize) -> bool {
        scene.nodes[node].name.to_lowercase().contains("cloth")
    }

    fn cloth_weights(scene: &Scene) -> Vec<f32> {
        let mesh = scene.nodes.iter().filter_map(|n| n.mesh.as_ref()).filter(|m| m.skin.is_some()).max_by_key(|m| m.vertices.len()).unwrap();
        let skin = mesh.skin.as_ref().unwrap();
        (0..mesh.vertices.len()).map(|v| (0..4).filter(|&k| is_cloth(scene, skin.bones[skin.indices[v][k] as usize])).map(|k| skin.weights[v][k]).sum()).collect()
    }

    /// The vanilla hair with its physics taken off: no cloth, cloth-bone weights back on Head_skin.
    fn stripped(bytes: &[u8]) -> Vec<u8> {
        let mut scene = read_scene(bytes, "").unwrap();
        scene.nodes[0].props.retain(|(k, _)| !k.starts_with("extra:BSClothExtraData:"));
        let head = find(&scene, "Head_skin").unwrap();
        let cloth: Vec<bool> = (0..scene.nodes.len()).map(|n| is_cloth(&scene, n)).collect();
        for node in &mut scene.nodes {
            let Some(skin) = node.mesh.as_mut().and_then(|m| m.skin.as_mut()) else { continue };
            let slot = skin.bones.iter().position(|&b| b == head).unwrap() as u32;
            for (indices, weights) in skin.indices.iter_mut().zip(&mut skin.weights) {
                let moved: f32 = (0..4).filter(|&k| cloth[skin.bones[indices[k] as usize]]).map(|k| std::mem::take(&mut weights[k])).sum();
                if moved > 0.0 {
                    let k = (0..4).find(|&k| indices[k] == slot).or_else(|| (0..4).find(|&k| weights[k] == 0.0)).unwrap();
                    indices[k] = slot;
                    weights[k] += moved;
                }
            }
        }
        crate::nif_export::write_scene(&scene).unwrap().0
    }

    /// Vanilla's physics hairs, stripped and given physics again: the cloth reads back and passes
    /// the validator, the weights stay normalized, and the hair that moves is the hair vanilla moves.
    #[test]
    fn regenerated_physics_moves_what_vanilla_moves() {
        let Some(skeleton) = skeleton() else { return };
        for (file, chains) in [("female/femalehair05", 0), ("female/femalehair30", 0), ("female/hairlong01", 3), ("male/hair28", 3), ("female/femalehair04", 3)] {
            let original = vanilla(&format!("{HAIR}/{file}.nif")).unwrap();
            let theirs = cloth_weights(&read_scene(&original, "").unwrap());
            let (bytes, report) = add_hair_physics(&stripped(&original), &skeleton).unwrap();
            let scene = read_scene(&bytes, "").unwrap();
            let ours = cloth_weights(&scene);
            let vanilla_moves = theirs.iter().filter(|&&w| w > 0.5).count();
            let ours_moves = ours.iter().filter(|&&w| w > 0.5).count();
            let both = (0..ours.len()).filter(|&v| ours[v] > 0.5 && theirs[v] > 0.5).count();
            println!("{file}: {report:?}; vanilla moves {vanilla_moves}, we move {ours_moves}, {both} in common");
            // 0 chains = a ponytail: one chain, ponytail cloth (no local range)
            assert_eq!((report.chains, report.ponytail), (chains.max(1), chains == 0), "{file}");
            assert!(both * 100 >= vanilla_moves * 85, "{file}: only {both} of vanilla's {vanilla_moves} moving vertices move");
            assert!(both * 100 >= ours_moves * 80, "{file}: {ours_moves} vertices move, {both} of them in vanilla");
            for node in scene.nodes.iter().filter_map(|n| n.mesh.as_ref()?.skin.as_ref()) {
                for w in &node.weights {
                    assert!((w.iter().sum::<f32>() - 1.0).abs() < 0.01, "{w:?}");
                }
            }
            let blobs = nif_core_native::cloth::extract_cloth_blobs(&bytes).unwrap();
            assert_eq!(blobs.len(), 1);
            let hkx = havok_native::hkx::read_packfile(&blobs[0]).unwrap();
            let data = havok_native::cloth::ClothData::from_hkx_file(&hkx).unwrap();
            let checked = havok_native::cloth::validate_cloth_data(Some(&data));
            assert!(checked.errors().is_empty(), "{file}: {:?}", checked.errors());
            let ranged = hkx.objects().iter().any(|o| o.class_name == "hclLocalRangeConstraintSet");
            assert_eq!(ranged, !report.ponytail, "{file}: local range set");
            bones_ride_whole_triangles(&hkx, file);
        }
    }

    /// Each cloth bone's transform in its riding triangle's frame stays near unit scale (vanilla
    /// 0.2 to 2.1): a sliver triangle blows it up and the bone, with its hair, flies off.
    fn bones_ride_whole_triangles(hkx: &havok_native::hkx::HkxFile, file: &str) {
        use havok_native::hkx::types::HkxValue;
        let deform = hkx.objects().iter().find(|o| o.class_name == "hclSimpleMeshBoneDeformOperator").unwrap();
        let Some(HkxValue::Array(transforms)) = deform.members.iter().find(|m| m.name == "localBoneTransforms").map(|m| &m.value) else { panic!("{file}: no localBoneTransforms") };
        for (bone, t) in transforms.iter().enumerate() {
            let HkxValue::F32List(m) = t else { panic!("{file}: {t:?}") };
            let m: Vec<f64> = m.iter().map(|&x| f64::from(x)).collect();
            let det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8]);
            println!("{file}: bone {bone} scale {det:.2}");
            assert!(det > 0.0 && det < 4.0, "{file}: bone {bone} rides a sliver (scale {det:.1})");
        }
    }

    #[test]
    fn generated_bones_ride_whole_triangles() {
        let Some(skeleton) = skeleton() else { return };
        for file in ["female/girlhair02", "female/femalehair14", "female/femalehair22", "male/hair16"] {
            let (bytes, report) = add_hair_physics(&vanilla(&format!("{HAIR}/{file}.nif")).unwrap(), &skeleton).unwrap();
            assert_eq!(report.ponytail, file.contains("girlhair02"), "{file}");
            let blob = nif_core_native::cloth::extract_cloth_blobs(&bytes).unwrap().remove(0);
            bones_ride_whole_triangles(&havok_native::hkx::read_packfile(&blob).unwrap(), file);
        }
    }

    #[test]
    fn short_hair_is_refused() {
        let Some(skeleton) = skeleton() else { return };
        let err = add_hair_physics(&vanilla(&format!("{HAIR}/male/hair01.nif")).unwrap(), &skeleton).unwrap_err();
        assert!(err.contains("hangs"), "{err}");
        let err = add_hair_physics(&vanilla(&format!("{HAIR}/female/femalehair05.nif")).unwrap(), &skeleton).unwrap_err();
        assert!(err.contains("already"), "{err}");
    }
}
