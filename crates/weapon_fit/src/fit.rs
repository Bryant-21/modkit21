//! Refits a set of clips to a new weapon: moves the `Weapon*` part tracks by the pivot deltas and
//! re-solves both arms so each hand keeps its grip on whatever it holds in the source clip.
//! Everything happens on world poses; the existing writer turns them back into a clip.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use glam::Vec3;
use havok_native::animation::clip::extract_clip;
use havok_native::animation::ik::two_bone::{TwoBoneParams, solve_two_bone};
use havok_native::animation::parse_animation_metadata_from_tagxml;
use havok_native::animation::parsers::{BonePose, SkeletonRecord};
use havok_native::animation::pose::{quat_conjugate, quat_mul, quat_normalize, quat_rotate};
use havok_native::api::havok_hkx_to_xml;
use max_core::clip::{SampledClip, sample_clip};
use max_core::export::export_clip_tracks;
use max_core::skeleton_limbs::{LimbKind, Side, detect_limbs};
use max_core::xform::{self, Tm};
use serde_json::{Value, json};

use crate::parts::{NifModel, point, round3, weapon_bone};
use crate::spec::FitSpec;

/// How near the palm must be to a part's surface to count as holding it, in game units.
const HOLD_WEAPON: f32 = 8.0;
const HOLD_MOVING_PART: f32 = 6.0;
/// A moving part is held only if the palm rides with it (spread of the palm in part space) over this window.
const FOLLOW_WINDOW: usize = 2;
const FOLLOW_SPREAD: f32 = 0.75;
/// Below this a part counts as still in the window.
const PART_MOTION: f32 = 0.1;
/// Half width in frames of the triangular blur on each hand's displacement, which is what keeps
/// a change of hold (or a fast slide between fit points) from popping.
const BLEND_FRAMES: usize = 6;
/// Past this fraction of full arm length the goal eases toward the limit: the elbow swings
/// without bound as a two-bone chain straightens, so an unsoftened arm snaps at full reach.
const SOFT_REACH: f32 = 0.97;
/// Displacement below this is skipped, so a zero fit leaves the arms exactly as they were.
const NO_MOVE: f32 = 1e-4;
/// Part offset fades as the part travels away from its rest pose (a magazine carried to a pouch).
const FADE_NEAR: f32 = 10.0;
const FADE_FAR: f32 = 30.0;
/// Shepard falloff between fit points; high enough that a hand on a point takes that point's delta.
const FIELD_POWER: i32 = 4;
const SAMPLES_PER_PART: usize = 1500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    Weapon,
    Part(usize),
}

struct ArmBones {
    label: &'static str,
    upper: usize,
    mid: usize,
    hand: usize,
    knuckles: Vec<usize>,
    /// Each joint with everything it carries, minus the weapon tree (which is placed absolutely).
    carried: [Vec<usize>; 3],
    ik_target: Option<usize>,
}

pub struct Rig {
    skeleton: SkeletonRecord,
    arms: [ArmBones; 2],
    weapon: usize,
    weapon_tree: Vec<usize>,
}

fn subtree(parents: &[i32], root: usize, exclude: &[bool]) -> Vec<usize> {
    let mut inside = vec![false; parents.len()];
    let mut out = Vec::new();
    for bone in root..parents.len() {
        inside[bone] = !exclude[bone] && (bone == root || usize::try_from(parents[bone]).is_ok_and(|p| inside[p]));
        if inside[bone] {
            out.push(bone);
        }
    }
    out
}

impl Rig {
    pub fn new(skeleton: SkeletonRecord) -> Result<Rig, String> {
        let bone = |name: &str| skeleton.bone_names.iter().position(|n| n == name);
        let weapon = bone("Weapon").ok_or("the skeleton has no Weapon bone")?;
        let none = vec![false; skeleton.bone_count];
        let weapon_tree = subtree(&skeleton.parent_indices, weapon, &none);
        let mut in_tree = none;
        for b in &weapon_tree {
            in_tree[*b] = true;
        }
        let limbs = detect_limbs(&skeleton.bone_names, &skeleton.parent_indices);
        let arm = |side: Side, label: &'static str, target: &str| -> Result<ArmBones, String> {
            let limb = limbs.limbs.iter().find(|l| l.kind == LimbKind::Arm && l.side == side).ok_or(format!("no {label} arm"))?;
            let mid = *limb.mid.first().ok_or(format!("{label} arm has no forearm"))?;
            let knuckles = limb.digits.iter().filter(|d| d.finger != Some(0)).filter_map(|d| d.bones.first().copied()).collect();
            let carried = [limb.upper, mid, limb.end].map(|j| subtree(&skeleton.parent_indices, j, &in_tree));
            Ok(ArmBones { label, upper: limb.upper, mid, hand: limb.end, knuckles, carried, ik_target: bone(target) })
        };
        let arms = [arm(Side::Left, "left", "WeaponIKTargetL")?, arm(Side::Right, "right", "WeaponIKTargetR")?];
        Ok(Rig { skeleton, arms, weapon, weapon_tree })
    }
}

/// What the spec says about the new weapon, indexed by this rig's bones.
pub struct FitData {
    /// Own pivot delta per bone, Weapon space.
    delta: Vec<Option<Vec3>>,
    base_pivot: Vec<Option<Vec3>>,
    /// Fit point base positions and deltas.
    field: Vec<(Vec3, Vec3)>,
    /// Sampled base-weapon surface in each bone's space.
    surfaces: Vec<(usize, Vec<Vec3>)>,
}

impl FitData {
    pub fn new(spec: &FitSpec, rig: &Rig) -> Result<FitData, String> {
        let base = NifModel::load(Path::new(&spec.base_nif)).map_err(|e| format!("base_nif {}: {e}", spec.base_nif))?;
        Self::from_model(spec, rig, &base)
    }

    fn from_model(spec: &FitSpec, rig: &Rig, base: &NifModel) -> Result<FitData, String> {
        let bones = rig.skeleton.bone_count;
        let (mut delta, mut base_pivot) = (vec![None; bones], vec![None; bones]);
        for (name, measure) in &spec.pivots {
            let canonical = weapon_bone(name).ok_or(format!("pivots: {name} is not a Weapon* bone"))?;
            let Some(bone) = rig.skeleton.bone_names.iter().position(|n| n == canonical) else { continue };
            delta[bone] = measure.delta();
            base_pivot[bone] = measure.base.map(Vec3::from_array);
        }
        let field = spec.points.values().filter_map(|m| Some((Vec3::from_array(m.base?), m.delta()?))).collect();
        let mut by_bone: BTreeMap<usize, Vec<Vec3>> = BTreeMap::new();
        for part in &base.parts {
            let name = part.bone.unwrap_or("Weapon");
            let Some(bone) = rig.skeleton.bone_names.iter().position(|n| n == name) else { continue };
            let step = (part.vertices.len() / SAMPLES_PER_PART).max(1);
            by_bone.entry(bone).or_default().extend(part.vertices.iter().step_by(step).map(|v| point(*v, &part.bone_local)));
        }
        Ok(FitData { delta, base_pivot, field, surfaces: by_bone.into_iter().collect() })
    }

    /// Offset for a hand at `palm` (Weapon space) on the weapon body: the fit points' deltas,
    /// inverse-distance blended so a hand sliding along the weapon never jumps.
    fn field_at(&self, palm: Vec3) -> Vec3 {
        let (mut sum, mut total) = (Vec3::ZERO, 0.0);
        for (position, delta) in &self.field {
            let weight = 1.0 / (position.distance_squared(palm) + 1.0).powi(FIELD_POWER / 2);
            sum += *delta * weight;
            total += weight;
        }
        if total > 0.0 { sum / total } else { Vec3::ZERO }
    }
}

fn tm_position(tm: &Tm) -> Vec3 {
    Vec3::new(tm[3][0] as f32, tm[3][1] as f32, tm[3][2] as f32)
}

fn rotate(v: Vec3, tm: &Tm) -> Vec3 {
    let mut rotation = *tm;
    rotation[3] = [0.0; 3];
    point(v, &rotation)
}

fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Triangular blur with clamped ends, so a track that starts held stays full at frame 0.
fn blur<T: Copy + std::ops::Add<Output = T> + std::ops::Mul<f32, Output = T>>(track: &[T], zero: T, half: usize) -> Vec<T> {
    let n = track.len() as isize;
    let h = half as isize;
    let total = ((h + 1) * (h + 1)) as f32;
    (0..n)
        .map(|f| {
            let mut sum = zero;
            for d in -h..=h {
                sum = sum + track[(f + d).clamp(0, n - 1) as usize] * ((h + 1 - d.abs()) as f32 / total);
            }
            sum
        })
        .collect()
}

fn median_filter(labels: &[Option<Hold>]) -> Vec<Option<Hold>> {
    (0..labels.len())
        .map(|f| {
            let window = &labels[f.saturating_sub(2)..(f + 3).min(labels.len())];
            let count = |l: &Option<Hold>| window.iter().filter(|o| *o == l).count();
            window.iter().max_by_key(|l| count(l)).copied().unwrap_or(labels[f])
        })
        .collect()
}

fn palm_of(arm: &ArmBones, frame: &[Tm]) -> Vec3 {
    let hand = tm_position(&frame[arm.hand]);
    if arm.knuckles.is_empty() {
        return hand;
    }
    let knuckles = arm.knuckles.iter().map(|k| tm_position(&frame[*k])).sum::<Vec3>() / arm.knuckles.len() as f32;
    (hand + knuckles) * 0.5
}

fn hand_holds(rig: &Rig, data: &FitData, arm: &ArmBones, clip: &SampledClip) -> Vec<Option<Hold>> {
    let frames: Vec<&[Tm]> = clip.world.chunks(clip.bones).collect();
    let palms: Vec<Vec3> = frames.iter().map(|f| palm_of(arm, f)).collect();
    let n = frames.len();
    let mut distance: BTreeMap<usize, Vec<f32>> = BTreeMap::new();
    for (bone, surface) in &data.surfaces {
        let track = frames
            .iter()
            .zip(&palms)
            .map(|(f, palm)| surface.iter().map(|s| point(*s, &f[*bone]).distance_squared(*palm)).fold(f32::MAX, f32::min).sqrt())
            .collect();
        distance.insert(*bone, track);
    }
    let in_weapon = |f: usize, p: Vec3| {
        let inverse = xform::inverse_rigid(&frames[f][rig.weapon]);
        point(p, &inverse)
    };

    let mut labels: Vec<Option<Hold>> = Vec::with_capacity(n);
    for f in 0..n {
        let (from, to) = (f.saturating_sub(FOLLOW_WINDOW), (f + FOLLOW_WINDOW + 1).min(n));
        let mut best: Option<(f32, usize)> = None;
        for (bone, track) in &distance {
            if *bone == rig.weapon || track[f] > HOLD_MOVING_PART {
                continue;
            }
            let part_path: Vec<Vec3> = (from..to).map(|g| in_weapon(g, tm_position(&frames[g][*bone]))).collect();
            let moves = part_path.iter().any(|p| p.distance(part_path[0]) > PART_MOTION);
            if !moves {
                continue;
            }
            let anchor = xform::inverse_rigid(&frames[f][*bone]);
            let reference = point(palms[f], &anchor);
            let rides = (from..to).all(|g| point(palms[g], &xform::inverse_rigid(&frames[g][*bone])).distance(reference) < FOLLOW_SPREAD);
            if rides && best.is_none_or(|(d, _)| track[f] < d) {
                best = Some((track[f], *bone));
            }
        }
        labels.push(match best {
            Some((_, bone)) => Some(Hold::Part(bone)),
            None if distance.get(&rig.weapon).is_some_and(|t| t[f] < HOLD_WEAPON) => Some(Hold::Weapon),
            None => None,
        });
    }
    median_filter(&labels)
}

/// Effective offset of every weapon-tree bone on one frame, Weapon space.
fn part_offsets(rig: &Rig, data: &FitData, frame: &[Tm]) -> Vec<Vec3> {
    let mut offsets = vec![Vec3::ZERO; rig.skeleton.bone_count];
    let inverse = xform::inverse_rigid(&frame[rig.weapon]);
    for bone in &rig.weapon_tree {
        let bone = *bone;
        let inherited = usize::try_from(rig.skeleton.parent_indices[bone]).ok().filter(|_| bone != rig.weapon).map_or(Vec3::ZERO, |p| offsets[p]);
        offsets[bone] = match data.delta[bone] {
            None => inherited,
            Some(delta) if bone == rig.weapon => delta,
            Some(delta) => {
                let travel = data.base_pivot[bone].map_or(0.0, |rest| point(tm_position(&frame[bone]), &inverse).distance(rest));
                delta * (1.0 - smoothstep((travel - FADE_NEAR) / (FADE_FAR - FADE_NEAR)))
            }
        };
    }
    offsets
}

/// A hand's displacement per frame in Weapon space, blurred across changes of hold, and how
/// much of the frame it is on the weapon (0..1).
fn hand_track(rig: &Rig, data: &FitData, arm: &ArmBones, clip: &SampledClip, holds: &[Option<Hold>]) -> (Vec<Vec3>, Vec<f32>) {
    let raw: Vec<Vec3> = clip
        .world
        .chunks(clip.bones)
        .zip(holds)
        .map(|(frame, hold)| match hold {
            None => Vec3::ZERO,
            Some(hold) => {
                let offsets = part_offsets(rig, data, frame);
                match hold {
                    Hold::Weapon => offsets[rig.weapon] + data.field_at(point(palm_of(arm, frame), &xform::inverse_rigid(&frame[rig.weapon]))),
                    Hold::Part(bone) => offsets[*bone],
                }
            }
        })
        .collect();
    let on: Vec<f32> = holds.iter().map(|h| f32::from(u8::from(h.is_some()))).collect();
    (blur(&raw, Vec3::ZERO, BLEND_FRAMES), blur(&on, 0.0, BLEND_FRAMES))
}

fn to_v(a: [f32; 3]) -> Vec3 {
    Vec3::from_array(a)
}

fn rotate_bones(pose: &mut [BonePose], bones: &[usize], rotation: [f32; 4]) {
    let delta = quat_normalize(&quat_mul(&rotation, &quat_conjugate(&pose[bones[0]].q)));
    let pivot = pose[bones[0]].t;
    for bone in bones {
        let p = &mut pose[*bone];
        p.q = quat_normalize(&quat_mul(&delta, &p.q));
        let arm = [p.t[0] - pivot[0], p.t[1] - pivot[1], p.t[2] - pivot[2]];
        let turned = quat_rotate(&delta, &arm);
        p.t = [pivot[0] + turned[0], pivot[1] + turned[1], pivot[2] + turned[2]];
    }
}

/// Full arm length, and the shortfall when `goal` is outside the arm's range.
fn reach_of(pose: &[BonePose], arm: &ArmBones, goal: Vec3) -> (f32, f32) {
    let (shoulder, elbow, wrist) = (to_v(pose[arm.upper].t), to_v(pose[arm.mid].t), to_v(pose[arm.hand].t));
    let (upper, lower) = (shoulder.distance(elbow), elbow.distance(wrist));
    let distance = shoulder.distance(goal);
    (upper + lower, (distance - (upper + lower)).max((upper - lower).abs() - distance).max(0.0))
}

/// False when the solver has no usable answer; the arm is then left as it was.
fn solve_arm(pose: &mut [BonePose], arm: &ArmBones, goal: Vec3) -> bool {
    let (root, mid, end) = (pose[arm.upper].t, pose[arm.mid].t, pose[arm.hand].t);
    let (root_v, mid_v) = (to_v(root), to_v(mid));
    let full = root_v.distance(mid_v) + mid_v.distance(to_v(end));
    let (ease, distance) = (full * SOFT_REACH, root_v.distance(goal));
    let goal = if distance > ease {
        root_v + (goal - root_v) / distance * (ease + (full - ease) * (1.0 - (-(distance - ease) / (full - ease)).exp()))
    } else {
        goal
    };
    let axis = (to_v(end) - root_v).normalize_or_zero();
    let bend = mid_v - (root_v + axis * (mid_v - root_v).dot(axis));
    // A straight arm has no bend plane; elbows then drop down (world -Z), never toward the target.
    let pole = if bend.length() > 0.05 { mid_v + bend } else { mid_v + Vec3::NEG_Z * 10.0 };
    let hand_rotation = pose[arm.hand].q;
    let solved = solve_two_bone(
        &pose[arm.upper].q,
        &pose[arm.mid].q,
        &TwoBoneParams { root_ws: root, mid_ws: mid, end_ws: end, target_ws: goal.to_array(), pole_ws: pole.to_array(), gain: 1.0 },
    );
    if !solved.root_new_rot_ws.iter().chain(&solved.mid_new_rot_ws).all(|v| v.is_finite()) {
        return false;
    }
    rotate_bones(pose, &arm.carried[0], solved.root_new_rot_ws);
    rotate_bones(pose, &arm.carried[1], solved.mid_new_rot_ws);
    rotate_bones(pose, &arm.carried[2], hand_rotation);
    true
}

#[derive(Default, Clone)]
struct HandStats {
    held_frames: usize,
    goals: Vec<Option<Vec3>>,
    /// Frames whose goal is inside the soft reach limit, so the bound on hand error applies.
    in_reach: Vec<bool>,
    reach_failures: usize,
    worst_shortfall: f32,
    solver_rejected: usize,
    holds: Vec<(String, usize)>,
}

pub struct FitOutcome {
    pub hkx: Vec<u8>,
    pub report: Value,
}

pub enum ClipResult {
    Fitted(FitOutcome),
    Skipped(String),
}

fn hold_name(rig: &Rig, hold: Hold) -> String {
    match hold {
        Hold::Weapon => "Weapon".into(),
        Hold::Part(bone) => rig.skeleton.bone_names[bone].clone(),
    }
}

/// Fits one clip. `Skipped` means the source should be kept as it is.
pub fn fit_clip(rig: &Rig, data: &FitData, hkx: &[u8]) -> Result<ClipResult, String> {
    let xml = havok_hkx_to_xml(hkx).map_err(|e| e.to_string())?;
    let source = extract_clip(&xml, Some(&rig.skeleton)).map_err(|e| e.to_string())?;
    if source.is_additive {
        return Ok(ClipResult::Skipped("additive clip: its deltas are not hand positions".into()));
    }
    let tracks = source.channels.len();
    if tracks > rig.skeleton.bone_count {
        return Ok(ClipResult::Skipped(format!("{tracks} tracks on a {}-bone skeleton: not authored for it", rig.skeleton.bone_count)));
    }
    if source.channels.iter().zip(&rig.skeleton.bone_names).any(|(c, n)| c.bone_name != *n) {
        return Ok(ClipResult::Skipped("tracks are not in skeleton order".into()));
    }
    let needed = rig.arms.iter().flat_map(|a| [a.upper, a.mid, a.hand]).chain(rig.weapon_tree.iter().copied()).max().unwrap_or(0);
    if tracks <= needed {
        return Ok(ClipResult::Skipped(format!("{tracks} tracks do not reach the arm and Weapon bones")));
    }

    let clip = sample_clip(hkx, &rig.skeleton)?;
    let bones = clip.bones;
    let holds = [hand_holds(rig, data, &rig.arms[0], &clip), hand_holds(rig, data, &rig.arms[1], &clip)];
    let tracks_by_hand = [hand_track(rig, data, &rig.arms[0], &clip, &holds[0]), hand_track(rig, data, &rig.arms[1], &clip, &holds[1])];
    let mut stats = [HandStats::default(), HandStats::default()];
    for (s, labels) in stats.iter_mut().zip(&holds) {
        s.goals = vec![None; clip.frames];
        s.in_reach = vec![true; clip.frames];
        let mut seen: Vec<Hold> = Vec::new();
        for label in labels.iter().flatten() {
            if !seen.contains(label) {
                seen.push(*label);
            }
        }
        s.holds = seen.into_iter().map(|hold| (hold_name(rig, hold), labels.iter().filter(|l| **l == Some(hold)).count())).collect();
    }

    let mut world = clip.world.clone();
    for f in 0..clip.frames {
        let frame = &clip.world[f * bones..(f + 1) * bones];
        let offsets = part_offsets(rig, data, frame);
        let weapon_world = frame[rig.weapon];
        let mut pose: Vec<BonePose> = frame.iter().map(xform::to_pose).collect();
        let mut touched = vec![false; bones];

        for bone in &rig.weapon_tree {
            let moved = rotate(offsets[*bone], &weapon_world);
            if moved.length() > NO_MOVE {
                let t = &mut pose[*bone].t;
                *t = [t[0] + moved.x, t[1] + moved.y, t[2] + moved.z];
                touched[*bone] = true;
            }
        }

        // The Weapon subtree hangs off the right hand but is excluded from the carried sets, so
        // solving the arms cannot disturb the part positions set above.
        for (a, arm) in rig.arms.iter().enumerate() {
            if tracks_by_hand[a].1[f] <= 0.0 {
                continue;
            }
            let displacement = rotate(tracks_by_hand[a].0[f], &weapon_world);
            let source_hand = to_v(pose[arm.hand].t);
            let goal = source_hand + displacement;
            let s = &mut stats[a];
            s.held_frames += 1;
            s.goals[f] = Some(goal);
            if displacement.length() <= NO_MOVE {
                continue;
            }
            let (full, shortfall) = reach_of(&pose, arm, goal);
            s.in_reach[f] = to_v(pose[arm.upper].t).distance(goal) <= full * SOFT_REACH;
            if shortfall > 0.01 {
                s.reach_failures += 1;
                s.worst_shortfall = s.worst_shortfall.max(shortfall);
            }
            if !solve_arm(&mut pose, arm, goal) {
                s.solver_rejected += 1;
                continue;
            }
            for bones_set in &arm.carried {
                for bone in bones_set {
                    touched[*bone] = true;
                }
            }
            if let Some(target) = arm.ik_target {
                // WeaponIKTargetL/R ride with the hands in vanilla clips (left within 0.1 units).
                let achieved = to_v(pose[arm.hand].t) - source_hand;
                let t = &mut pose[target].t;
                *t = [t[0] + achieved.x, t[1] + achieved.y, t[2] + achieved.z];
                touched[target] = true;
            }
        }

        for bone in 0..bones {
            if touched[bone] {
                world[f * bones + bone] = xform::from_pose(&pose[bone]);
            }
        }
    }
    if !world.iter().flatten().flatten().all(|v| v.is_finite()) {
        return Err("the fit produced a non-finite transform".into());
    }

    let written = export_clip_tracks(&rig.skeleton, &world, clip.frames, clip.fps, &clip.events, clip.additive, tracks)?;
    let again = sample_clip(&written, &rig.skeleton)?;
    let written_tracks = parse_animation_metadata_from_tagxml(&havok_hkx_to_xml(&written).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?.transform_track_count;
    if again.frames != clip.frames || again.events.len() != clip.events.len() || written_tracks != tracks || again.additive != clip.additive {
        return Err(format!(
            "written clip differs: frames {}/{} events {}/{} tracks {written_tracks}/{tracks}",
            again.frames,
            clip.frames,
            again.events.len(),
            clip.events.len()
        ));
    }
    if !again.world.iter().flatten().flatten().all(|v| v.is_finite()) {
        return Err("the written clip reads back non-finite".into());
    }

    let at = |sampled: &SampledClip, f: usize, bone: usize| tm_position(&sampled.world[f * bones + bone]);
    let mut hands = serde_json::Map::new();
    for (arm, s) in rig.arms.iter().zip(&stats) {
        let (mut before, mut after, mut after_in_reach) = (Vec::new(), Vec::new(), Vec::new());
        for f in 0..clip.frames {
            if let Some(goal) = s.goals[f] {
                before.push(at(&clip, f, arm.hand).distance(goal));
                after.push(at(&again, f, arm.hand).distance(goal));
                if s.in_reach[f] {
                    after_in_reach.push(at(&again, f, arm.hand).distance(goal));
                }
            }
        }
        let stat = |v: &[f32]| json!({"max": v.iter().copied().fold(0.0, f32::max), "mean": if v.is_empty() { 0.0 } else { v.iter().sum::<f32>() / v.len() as f32 }});
        // In Weapon space: a hold on a weapon that swings fast is motion, not a pop.
        let added = |f: usize, bone: usize| {
            let weapon = clip.world[f * bones + rig.weapon];
            rotate(at(&again, f, bone) - at(&clip, f, bone), &xform::inverse_rigid(&weapon))
        };
        let pop = |bone: usize| (1..clip.frames).map(|f| (added(f, bone) - added(f - 1, bone)).length()).fold(0.0, f32::max);
        hands.insert(
            arm.label.into(),
            json!({
                "held_frames": s.held_frames,
                "holds": s.holds.iter().map(|(n, c)| json!({"part": n, "frames": c})).collect::<Vec<_>>(),
                "before": stat(&before),
                "after": stat(&after),
                "after_within_reach": stat(&after_in_reach),
                "reach_failures": s.reach_failures,
                "worst_reach_shortfall": s.worst_shortfall,
                "solver_rejected": s.solver_rejected,
                "max_hand_pop": pop(arm.hand),
                "max_elbow_pop": pop(arm.mid),
            }),
        );
    }
    let sample_weapon_offset = data.delta[rig.weapon].map_or([0.0; 3], round3);
    let report = json!({
        "frames": clip.frames,
        "fps": clip.fps,
        "tracks": tracks,
        "events": clip.events.len(),
        "weapon_offset": sample_weapon_offset,
        "hands": hands,
        "warnings": clip.warnings,
    });
    Ok(ClipResult::Fitted(FitOutcome { hkx: written, report }))
}

fn hkx_under(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            hkx_under(&path, out)?;
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("hkx")) {
            out.push(path);
        }
    }
    Ok(())
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

/// Fits every `.hkx` under `clips` into `out` (same relative paths), and writes `fit_report.json`
/// and `fit_summary.txt` there. Skipped clips are copied unchanged so the set stays complete.
pub fn fit_set(spec: &FitSpec, clips: &Path, skeleton: &Path, out: &Path) -> Result<Value, String> {
    let rig = Rig::new(max_core::load_skeleton(&skeleton.display().to_string())?.record)?;
    let data = FitData::new(spec, &rig)?;
    let mut files = Vec::new();
    hkx_under(clips, &mut files)?;
    files.sort();
    if files.is_empty() {
        return Err(format!("{}: no .hkx files", clips.display()));
    }
    let (mut rows, mut skipped, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    let mut summary = String::from("clip | hand | before max/mean | after max/mean | reach failures | max hand pop\n");
    for file in &files {
        let relative = file.strip_prefix(clips).map_err(|e| e.to_string())?;
        let name = relative.to_string_lossy().replace('\\', "/");
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        match fit_clip(&rig, &data, &bytes) {
            Ok(ClipResult::Fitted(outcome)) => {
                write_file(&out.join(relative), &outcome.hkx)?;
                for (hand, h) in outcome.report["hands"].as_object().into_iter().flatten() {
                    summary.push_str(&format!(
                        "{name} | {hand} | {:.2}/{:.2} | {:.2}/{:.2} | {} | {:.2}\n",
                        number(&h["before"]["max"]),
                        number(&h["before"]["mean"]),
                        number(&h["after"]["max"]),
                        number(&h["after"]["mean"]),
                        h["reach_failures"],
                        number(&h["max_hand_pop"]),
                    ));
                }
                let mut row = outcome.report;
                row["clip"] = json!(name);
                rows.push(row);
            }
            Ok(ClipResult::Skipped(reason)) => {
                write_file(&out.join(relative), &bytes)?;
                skipped.push(json!({"clip": name, "reason": reason}));
            }
            Err(e) => {
                write_file(&out.join(relative), &bytes)?;
                failed.push(json!({"clip": name, "error": e}));
            }
        }
    }
    let worst = |key: &str| rows.iter().filter_map(|r| r["hands"].as_object()).flat_map(|h| h.values()).map(|h| number(&h[key]["max"])).fold(0.0f64, f64::max);
    let reach: u64 = rows.iter().filter_map(|r| r["hands"].as_object()).flat_map(|h| h.values()).filter_map(|h| h["reach_failures"].as_u64()).sum();
    let totals = json!({"clips": files.len(), "fitted": rows.len(), "skipped": skipped.len(), "failed": failed.len(), "worst_before": worst("before"), "worst_after": worst("after"), "reach_failure_frames": reach});
    if !skipped.is_empty() || !failed.is_empty() {
        summary.push('\n');
        for s in &skipped {
            summary.push_str(&format!("SKIPPED {}: {}\n", s["clip"].as_str().unwrap_or(""), s["reason"].as_str().unwrap_or("")));
        }
        for s in &failed {
            summary.push_str(&format!("FAILED {}: {}\n", s["clip"].as_str().unwrap_or(""), s["error"].as_str().unwrap_or("")));
        }
    }
    summary.push_str(&format!("\n{totals}\n"));
    let report = json!({"totals": totals, "clips": rows, "skipped": skipped, "failed": failed});
    let pretty = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    write_file(&out.join("fit_report.json"), pretty.as_bytes())?;
    write_file(&out.join("fit_summary.txt"), summary.as_bytes())?;
    Ok(json!({"output": out.display().to_string(), "totals": report["totals"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::Measure;

    fn extracted() -> Option<String> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        std::path::Path::new(&root).join("meshes/weapons/machinegun/machinegun01.nif").is_file().then_some(root)
    }

    fn rig(root: &str, actor: &str) -> Rig {
        Rig::new(max_core::load_skeleton(&format!("{root}/meshes/actors/{actor}/characterassets/skeleton.hkx")).unwrap().record).unwrap()
    }

    fn assembly_palms(root: &str) -> (Vec3, Vec3) {
        let rig = rig(root, "character");
        let clip = sample_clip(&std::fs::read(format!("{root}/meshes/actors/character/animations/weapon/machinegun/wpnassemblypose.hkx")).unwrap(), &rig.skeleton).unwrap();
        let frame = &clip.world[..clip.bones];
        let inverse = xform::inverse_rigid(&frame[rig.weapon]);
        (point(palm_of(&rig.arms[1], frame), &inverse), point(palm_of(&rig.arms[0], frame), &inverse))
    }

    fn spec(root: &str, grip: Vec3, foregrip: Vec3) -> FitSpec {
        let (right, left) = assembly_palms(root);
        let nif = format!("{root}/meshes/weapons/machinegun/machinegun01.nif");
        let mut spec = FitSpec { base_nif: nif.clone(), new_nif: nif, ..FitSpec::default() };
        spec.points.insert("pistol_grip".into(), Measure { base: Some(right.to_array()), new: Some((right + grip).to_array()), confidence: 1.0, source: "test".into() });
        spec.points.insert("support_hand".into(), Measure { base: Some(left.to_array()), new: Some((left + foregrip).to_array()), confidence: 1.0, source: "test".into() });
        spec
    }

    fn hkx_files(dir: &str) -> Vec<PathBuf> {
        let mut files = Vec::new();
        hkx_under(Path::new(dir), &mut files).unwrap();
        files.sort();
        files
    }

    const SETS: [(&str, &str); 4] = [
        ("character", "character/animations/weapon/machinegun"),
        ("supermutant", "supermutant/animations/machinegun"),
        ("powerarmor", "powerarmor/animations/weapons/machinegun"),
        ("character/_1stperson", "character/_1stperson/animations/rifle"),
    ];

    #[test]
    fn zero_fit_leaves_every_clip_unchanged_when_extracted() {
        let Some(root) = extracted() else { return };
        let spec = spec(&root, Vec3::ZERO, Vec3::ZERO);
        let (mut worst_position, mut worst_angle, mut fitted) = (0.0f64, 0.0f64, 0);
        for (actor, dir) in SETS {
            let rig = rig(&root, actor);
            let data = FitData::new(&spec, &rig).unwrap();
            for file in hkx_files(&format!("{root}/meshes/actors/{dir}")) {
                let bytes = std::fs::read(&file).unwrap();
                let ClipResult::Fitted(outcome) = fit_clip(&rig, &data, &bytes).unwrap_or_else(|e| panic!("{}: {e}", file.display())) else { continue };
                fitted += 1;
                let (a, b) = (sample_clip(&bytes, &rig.skeleton).unwrap(), sample_clip(&outcome.hkx, &rig.skeleton).unwrap());
                assert_eq!((a.frames, a.events.len(), a.additive), (b.frames, b.events.len(), b.additive), "{}", file.display());
                for (x, y) in a.world.iter().zip(&b.world) {
                    worst_position = worst_position.max(xform::translation_distance(x, y));
                    let (qx, qy) = (xform::to_pose(x).q, xform::to_pose(y).q);
                    let dot = (0..4).map(|i| f64::from(qx[i]) * f64::from(qy[i])).sum::<f64>().abs().min(1.0);
                    worst_angle = worst_angle.max(2.0 * dot.acos().to_degrees());
                }
            }
        }
        eprintln!("zero fit: {fitted} clips, worst {worst_position:.3} units, {worst_angle:.3} deg");
        assert!(fitted > 100, "{fitted}");
        assert!(worst_position < 0.5, "{worst_position}");
        assert!(worst_angle < 1.5, "{worst_angle}");
    }

    #[test]
    fn synthetic_fit_keeps_hands_on_the_moved_points_when_extracted() {
        let Some(root) = extracted() else { return };
        let (grip, foregrip) = (Vec3::new(0.0, -1.5, 1.0), Vec3::new(-1.0, 6.0, -1.5));
        let spec = spec(&root, grip, foregrip);
        let (mut worst_after, mut worst_pop, mut worst_elbow_pop, mut moved_left, mut clips, mut reach) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0, 0);
        for (actor, dir) in SETS {
            let rig = rig(&root, actor);
            let data = FitData::new(&spec, &rig).unwrap();
            for file in hkx_files(&format!("{root}/meshes/actors/{dir}")) {
                let ClipResult::Fitted(outcome) = fit_clip(&rig, &data, &std::fs::read(&file).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", file.display())) else { continue };
                clips += 1;
                for hand in outcome.report["hands"].as_object().unwrap().values() {
                    worst_after = worst_after.max(number(&hand["after_within_reach"]["max"]));
                    let failures = hand["reach_failures"].as_u64().unwrap();
                    if failures == 0 {
                        worst_pop = worst_pop.max(number(&hand["max_hand_pop"]));
                        worst_elbow_pop = worst_elbow_pop.max(number(&hand["max_elbow_pop"]));
                    }
                    reach += failures;
                }
                moved_left = moved_left.max(number(&outcome.report["hands"]["left"]["before"]["max"]));
            }
        }
        eprintln!("synthetic: {clips} clips, worst hand-to-target (in reach) {worst_after:.3}, pops without reach failures: hand {worst_pop:.3} elbow {worst_elbow_pop:.3}, reach failure frames {reach}, left hand moved up to {moved_left:.2}");
        assert!(clips > 100, "{clips}");
        assert!(moved_left > 5.0, "the left hand never picked up the foregrip delta: {moved_left}");
        assert!(worst_after < 0.75, "hand-to-target {worst_after}");
        // Pops are bounded for arms that never hit the reach limit; at the limit the report is the signal.
        assert!(worst_pop < 1.5, "hand pop {worst_pop}");
        assert!(worst_elbow_pop < 4.0, "elbow pop {worst_elbow_pop}");
    }

    #[test]
    fn unreachable_foregrip_reports_reach_failures_without_breaking_the_clip_when_extracted() {
        let Some(root) = extracted() else { return };
        let spec = spec(&root, Vec3::ZERO, Vec3::new(0.0, 80.0, 0.0));
        let rig = rig(&root, "character");
        let data = FitData::new(&spec, &rig).unwrap();
        let bytes = std::fs::read(format!("{root}/meshes/actors/character/animations/weapon/machinegun/wpnreload.hkx")).unwrap();
        let ClipResult::Fitted(outcome) = fit_clip(&rig, &data, &bytes).unwrap() else { panic!("skipped") };
        let left = &outcome.report["hands"]["left"];
        assert!(left["reach_failures"].as_u64().unwrap() > 0, "{left}");
        assert!(number(&left["worst_reach_shortfall"]) > 1.0, "{left}");
        let again = sample_clip(&outcome.hkx, &rig.skeleton).unwrap();
        assert!(again.world.iter().flatten().flatten().all(|v| v.is_finite()));
    }
}
