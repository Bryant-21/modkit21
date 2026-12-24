//! A first-person clip turned into a third-person one. The gun, the hands, the fingers and the gun's moving parts
//! come from the first-person clip; the body stands as in the first frame of a third-person base clip (the stance's
//! own clip of the same name, e.g. its `wpnreload`).
//!
//! - The gun leaves the base's hold by the same turn and travel, in world axes, as the first-person gun leaves its
//!   first frame, except that its muzzle never rises above the hold's height: first-person reloads pitch the gun up
//!   35 to 60 degrees to show it to the camera, vanilla third-person ones almost never do (0 to 8 for most of 31
//!   weapons), and that pitch would drive a rifle's stock into the hip.
//! - Each hand keeps its first-person place on the gun, eased in from the base's own grip over 10 to 30 units of
//!   travel. A hand away from the gun (at a pouch) keeps its first-person place from its own shoulder instead.
//! - Where that leaves the gun in the body, or too far out for the hands on it, the gun is turned a little more and
//!   pulled toward the shoulders: per frame, the least of those, changing smoothly over the clip.
//! - The arms reach by two-bone IK from the base pose; the wrist's twist is shared in thirds by ForeArm2, ForeArm3
//!   and the hand, as in every vanilla clip. The head turns toward the gun (up to 35 degrees) while it is off the hold.
//! - A gun part off the gun rides in the hand that holds it. One with neither hand on it (a dropped magazine) is
//!   hidden with `CullBone.<bone>` until a hand takes it or it is back, as vanilla third-person reloads do.

use havok_native::animation::parsers::SkeletonRecord;

use crate::clip::{SampledClip, sample_clip};
use crate::export::export_clip;
use crate::xform::{self, Tm};

pub struct Converted {
    pub hkx: Vec<u8>,
    pub frames: usize,
    pub events: usize,
    pub warnings: Vec<String>,
}

/// A hand this near the gun (its line from the origin to the farther grip, in gun space) is on it;
/// one this far off is placed from its shoulder.
const ON_GUN: f64 = 15.0;
const OFF_GUN: f64 = 25.0;
/// Fraction of the arm's full length a hand on the gun may be from the shoulder.
const REACH: f64 = 0.95;
/// Past this fraction the IK goal eases toward the limit, so a straightening arm does not snap.
const SOFT_REACH: f64 = 0.97;
/// A hand eases from the base's grip to its first-person place over this travel from the grip.
const GRIP_NEAR: f64 = 10.0;
const GRIP_FAR: f64 = 30.0;
/// Half width in frames of the window that spreads the gun's pull and extra turn over time.
const PULL_FRAMES: usize = 6;
/// Extra turn of the gun, in degrees, tried each frame: muzzle up (negative = down) and to the left.
const PITCHES: [f64; 10] = [-20.0, -10.0, 0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0];
const YAWS: [f64; 9] = [-40.0, -30.0, -20.0, -10.0, 0.0, 10.0, 20.0, 30.0, 40.0];
/// Costs of a placement: per square unit of gun inside the body, per square unit of pull, per
/// square degree of extra turn, and per square degree the turn changes from one frame to the next.
const INSIDE_COST: f64 = 40.0;
const PULL_COST: f64 = 0.15;
const TURN_COST: f64 = 0.01;
const CHANGE_COST: f64 = 0.05;
/// The gun as a line along +Y from the stock to the muzzle, this thick.
const GUN_RADIUS: f64 = 1.5;
/// A gun part this far from its place on the gun is off it; within IN_HAND of a hand it rides in
/// that hand (fading out over HELD_FADE more), and past that from both hands it is hidden.
const LOOSE_PART: f64 = 10.0;
const IN_HAND: f64 = 12.0;
const HELD_FADE: f64 = 4.0;
const LOOK_LIMIT_DEGREES: f64 = 35.0;
const LOOK_AMOUNT: f64 = 0.7;
/// The head looks this far along the gun from its origin (the receiver of a rifle).
const LOOK_AHEAD: f64 = 15.0;

type V = [f64; 3];

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V, s: f64) -> V {
    a.map(|v| v * s)
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V) -> V {
    scale(a, 1.0 / length(a).max(1e-12))
}
fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn rotation(tm: &Tm) -> Tm {
    [tm[0], tm[1], tm[2], [0.0; 3]]
}
fn with_position(rot: &Tm, position: V) -> Tm {
    [rot[0], rot[1], rot[2], position]
}
fn transpose(r: &Tm) -> Tm {
    let mut out = xform::IDENTITY;
    for (row, out_row) in out.iter_mut().take(3).enumerate() {
        for (col, value) in out_row.iter_mut().enumerate() {
            *value = r[col][row];
        }
    }
    out
}

/// Turn by `angle` radians about unit `axis`, as a row-vector matrix (`v' = v * R`).
fn axis_angle(axis: V, angle: f64) -> Tm {
    let (s, c) = angle.sin_cos();
    let skew = [[0.0, -axis[2], axis[1]], [axis[2], 0.0, -axis[0]], [-axis[1], axis[0], 0.0]];
    let mut out = xform::IDENTITY;
    for r in 0..3 {
        for col in 0..3 {
            out[r][col] = if r == col { c } else { 0.0 } - s * skew[r][col] + (1.0 - c) * axis[r] * axis[col];
        }
    }
    out
}

fn axis_angle_of(r: &Tm) -> (V, f64) {
    let v = [r[1][2] - r[2][1], r[2][0] - r[0][2], r[0][1] - r[1][0]];
    let angle = (length(v) / 2.0).atan2((r[0][0] + r[1][1] + r[2][2] - 1.0) / 2.0);
    (unit(v), angle)
}

fn turn_between(from: V, to: V) -> Tm {
    let (from, to) = (unit(from), unit(to));
    let axis = cross(from, to);
    if length(axis) < 1e-9 {
        return xform::IDENTITY;
    }
    axis_angle(unit(axis), length(axis).atan2(dot(from, to)))
}

fn turn_bones(pose: &mut [Tm], bones: &[usize], turn: &Tm, pivot: V) {
    for &b in bones {
        let turned = xform::mul(&rotation(&pose[b]), turn);
        let arm = xform::mul(&with_position(&xform::IDENTITY, sub(pose[b][3], pivot)), turn)[3];
        pose[b] = with_position(&turned, add(arm, pivot));
    }
}

fn bone(skeleton: &SkeletonRecord, name: &str) -> Option<usize> {
    skeleton.bone_names.iter().position(|n| n.eq_ignore_ascii_case(name))
}

fn need(skeleton: &SkeletonRecord, name: &str) -> Result<usize, String> {
    bone(skeleton, name).ok_or_else(|| format!("skeleton {} has no bone {name}", skeleton.name))
}

fn subtree(skeleton: &SkeletonRecord, root: usize, exclude: &[bool]) -> Vec<usize> {
    let mut inside = vec![false; skeleton.bone_count];
    let mut out = Vec::new();
    for b in root..skeleton.bone_count {
        inside[b] = !exclude[b] && (b == root || usize::try_from(skeleton.parent_indices[b]).is_ok_and(|p| inside[p]));
        if inside[b] {
            out.push(b);
        }
    }
    out
}

struct Arm {
    label: &'static str,
    upper: usize,
    fore1: usize,
    fore2: usize,
    fore3: usize,
    hand: usize,
    /// UpperArm's subtree and ForeArm1's, minus the gun.
    upper_tree: Vec<usize>,
    fore_tree: Vec<usize>,
    fingers: Vec<usize>,
    /// The same hand in the first-person skeleton, and each finger there.
    first_hand: usize,
    first_fingers: Vec<Option<usize>>,
}

impl Arm {
    fn new(third: &SkeletonRecord, first: &SkeletonRecord, side: char, label: &'static str, gun_tree: &[bool]) -> Result<Arm, String> {
        let name = |part: &str| format!("{side}Arm_{part}");
        let [upper, fore1, fore2, fore3, hand] = ["UpperArm", "ForeArm1", "ForeArm2", "ForeArm3", "Hand"].map(|p| need(third, &name(p)));
        let (upper, fore1, fore2, fore3, hand) = (upper?, fore1?, fore2?, fore3?, hand?);
        let fingers: Vec<usize> = subtree(third, hand, gun_tree).into_iter().filter(|&b| b != hand).collect();
        let first_fingers = fingers.iter().map(|&b| bone(first, &third.bone_names[b])).collect();
        Ok(Arm {
            label,
            upper,
            fore1,
            fore2,
            fore3,
            hand,
            upper_tree: subtree(third, upper, gun_tree),
            fore_tree: subtree(third, fore1, gun_tree),
            fingers,
            first_hand: need(first, &name("Hand"))?,
            first_fingers,
        })
    }
}

fn blend(a: &Tm, b: &Tm, share: f64) -> Tm {
    let (axis, angle) = axis_angle_of(&xform::mul(&transpose(&rotation(a)), &rotation(b)));
    with_position(&xform::mul(&rotation(a), &axis_angle(axis, angle * share)), add(a[3], scale(sub(b[3], a[3]), share)))
}

fn segment_distance(p: V, a: V, b: V) -> f64 {
    let ab = sub(b, a);
    let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-9)).clamp(0.0, 1.0);
    length(sub(p, add(a, scale(ab, t))))
}

fn body_capsules(third: &SkeletonRecord, pose0: &[Tm]) -> Result<Vec<(V, V, f64)>, String> {
    let at = |name: &str| need(third, name).map(|b| pose0[b][3]);
    let head = at("Head")?;
    Ok(vec![
        (at("Spine1")?, at("Neck")?, 10.0),
        (at("LLeg_Thigh")?, at("RLeg_Thigh")?, 8.0),
        (at("LLeg_Thigh")?, at("LLeg_Calf")?, 7.0),
        (at("RLeg_Thigh")?, at("RLeg_Calf")?, 7.0),
        (head, add(head, [0.0, 0.0, 10.0]), 8.5),
    ])
}

/// `gun` turned about its origin: `yaw` degrees to the left, then its muzzle `pitch` degrees up.
fn turned_gun(gun: &Tm, pitch: f64, yaw: f64) -> Tm {
    let yawed = xform::mul(&rotation(gun), &axis_angle([0.0, 0.0, 1.0], yaw.to_radians()));
    let pitched = xform::mul(&yawed, &axis_angle(unit(cross(yawed[1], [0.0, 0.0, 1.0])), pitch.to_radians()));
    with_position(&pitched, gun[3])
}

fn smooth<const N: usize>(track: &[[f64; N]]) -> Vec<[f64; N]> {
    let frames = track.len();
    (0..frames)
        .map(|f| {
            let (mut sum, mut total) = ([0.0; N], 0.0);
            for (k, value) in track.iter().enumerate().take((f + PULL_FRAMES + 1).min(frames)).skip(f.saturating_sub(PULL_FRAMES)) {
                let weight = (PULL_FRAMES + 1 - k.abs_diff(f)) as f64;
                for c in 0..N {
                    sum[c] += value[c] * weight;
                }
                total += weight;
            }
            let ends = smoothstep((f.min(frames - 1 - f) as f64 / PULL_FRAMES as f64).min(1.0));
            sum.map(|v| v * ends / total)
        })
        .collect()
}

fn frame(clip: &SampledClip, f: usize) -> &[Tm] {
    &clip.world[f * clip.bones..(f + 1) * clip.bones]
}

/// The hand's goal in gun space at a first-person frame: its first-person place, eased from the
/// base's grip (`grip3`) while it is near its own first-frame grip (`grip1`).
fn hand_goal(place: &Tm, grip1: &Tm, grip3: &Tm) -> Tm {
    let travel = length(sub(place[3], grip1[3]));
    let ease = 1.0 - smoothstep((travel - GRIP_NEAR) / (GRIP_FAR - GRIP_NEAR));
    let (axis, angle) = axis_angle_of(&xform::mul(&rotation(grip3), &transpose(grip1)));
    let rot = xform::mul(&axis_angle(axis, angle * ease), &rotation(place));
    with_position(&rot, add(place[3], scale(sub(grip3[3], grip1[3]), ease)))
}

fn reach(pose: &mut [Tm], arm: &Arm, goal: &Tm) -> f64 {
    let (s, e, w) = (pose[arm.upper][3], pose[arm.fore1][3], pose[arm.hand][3]);
    let (a, b) = (length(sub(e, s)), length(sub(w, e)));
    let to_goal = sub(goal[3], s);
    let full = a + b;
    let (ease, distance) = (full * SOFT_REACH, length(to_goal));
    let d = if distance > ease { ease + (full - ease) * (1.0 - (-(distance - ease) / (full - ease)).exp()) } else { distance };
    let d = d.max((a - b).abs() + 1e-3);
    let u = unit(to_goal);
    // The elbow stays on the side it bends to in the base pose; a straight arm drops it.
    let bend = sub(sub(e, s), scale(u, dot(sub(e, s), u)));
    let v = if length(bend) > 0.05 { unit(bend) } else { unit(sub([0.0, 0.0, -1.0], scale(u, -u[2]))) };
    let cos_a = ((a * a + d * d - b * b) / (2.0 * a * d)).clamp(-1.0, 1.0);
    let elbow = add(s, add(scale(u, a * cos_a), scale(v, a * (1.0 - cos_a * cos_a).sqrt())));
    let wrist = add(s, scale(u, d));
    turn_bones(pose, &arm.upper_tree, &turn_between(sub(e, s), sub(elbow, s)), s);
    let turned_wrist = pose[arm.hand][3];
    turn_bones(pose, &arm.fore_tree, &turn_between(sub(turned_wrist, elbow), sub(wrist, elbow)), elbow);

    // The hand takes the goal's turn; the twist about the forearm is shared in thirds.
    let f1 = rotation(&pose[arm.fore1]);
    let along = unit(xform::mul(&with_position(&xform::IDENTITY, sub(pose[arm.hand][3], elbow)), &transpose(&f1))[3]);
    let now = xform::mul(&rotation(&pose[arm.hand]), &transpose(&f1));
    let wanted = xform::mul(&rotation(goal), &transpose(&f1));
    let q = xform::to_pose(&xform::mul(&transpose(&now), &wanted)).q.map(f64::from);
    let twist = 2.0 * dot([q[0], q[1], q[2]], along).atan2(q[3]);
    let local2 = xform::mul(&rotation(&pose[arm.fore2]), &transpose(&f1));
    let local3 = xform::mul(&rotation(&pose[arm.fore3]), &transpose(&f1));
    for (b, local, share) in [(arm.fore2, local2, 1.0 / 3.0), (arm.fore3, local3, 2.0 / 3.0)] {
        let turned = xform::mul(&xform::mul(&local, &axis_angle(along, twist * share)), &f1);
        pose[b] = with_position(&turned, pose[b][3]);
    }
    pose[arm.hand] = with_position(&rotation(goal), pose[arm.hand][3]);
    length(sub(pose[arm.hand][3], goal[3]))
}

pub fn to_third_person(first: &SkeletonRecord, third: &SkeletonRecord, clip_hkx: &[u8], base_hkx: &[u8]) -> Result<Converted, String> {
    let clip = sample_clip(clip_hkx, first)?;
    let base = sample_clip(base_hkx, third)?;
    if clip.additive || base.additive {
        return Err("additive clips are layered on others in game and are not converted".into());
    }
    let (gun1, gun3) = (need(first, "Weapon")?, need(third, "Weapon")?);
    let mut gun_tree = vec![false; third.bone_count];
    for b in subtree(third, gun3, &vec![false; third.bone_count]) {
        gun_tree[b] = true;
    }
    let arms = [Arm::new(third, first, 'L', "left", &gun_tree)?, Arm::new(third, first, 'R', "right", &gun_tree)?];
    let head = need(third, "Head")?;
    let head_tree = subtree(third, head, &gun_tree);
    let pose0 = frame(&base, 0).to_vec();
    let mut warnings = clip.warnings.clone();

    // Each gun part: its first-person bone, or none (it keeps the base's place on the gun). The
    // IK targets follow their hands, keeping the base's offset from them.
    let parts: Vec<usize> = (0..third.bone_count).filter(|&b| gun_tree[b] && b != gun3).collect();
    let part_source: Vec<Option<usize>> = parts.iter().map(|&b| bone(first, &third.bone_names[b])).collect();
    let target_hand = |b: usize| {
        let name = third.bone_names[b].to_ascii_lowercase();
        name.strip_prefix("weaponiktarget").and_then(|rest| rest.chars().next()).and_then(|side| match side {
            'l' => Some(arms[0].hand),
            'r' => Some(arms[1].hand),
            _ => None,
        })
    };

    let first0 = frame(&clip, 0);
    let (hold1, hold3) = (first0[gun1], pose0[gun3]);
    let elevation = |tm: &Tm| unit(tm[1])[2].clamp(-1.0, 1.0).asin();
    let place = |f: usize| -> Tm {
        let now = frame(&clip, f)[gun1];
        let turn = xform::mul(&transpose(&rotation(&hold1)), &rotation(&now));
        let turned = xform::mul(&rotation(&hold3), &turn);
        // The muzzle comes back down to the hold's height; yaw, roll and any dip stay.
        let raised = (elevation(&now) - elevation(&hold1)).max(0.0);
        let level = axis_angle(unit(cross(turned[1], [0.0, 0.0, 1.0])), -raised);
        with_position(&xform::mul(&turned, &level), add(hold3[3], sub(now[3], hold1[3])))
    };
    let grips: Vec<(Tm, Tm)> = arms
        .iter()
        .map(|arm| (xform::local(&first0[arm.first_hand], &hold1), xform::local(&pose0[arm.hand], &hold3)))
        .collect();
    let gun_length = grips.iter().map(|(grip, _)| grip[3][1]).fold(10.0, f64::max);
    let first_upper: Vec<usize> = arms.iter().map(|arm| need(first, &third.bone_names[arm.upper])).collect::<Result<_, _>>()?;
    let goals: Vec<[(Tm, Tm, f64); 2]> = (0..clip.frames)
        .map(|f| {
            let now = frame(&clip, f);
            [0, 1].map(|i| {
                let on_gun = xform::local(&now[arms[i].first_hand], &now[gun1]);
                let along = on_gun[3][1].clamp(0.0, gun_length);
                let off = length(sub(on_gun[3], [0.0, along, 0.0]));
                let from_shoulder = sub(now[arms[i].first_hand][3], now[first_upper[i]][3]);
                let off_gun = with_position(&rotation(&now[arms[i].first_hand]), add(pose0[arms[i].upper][3], from_shoulder));
                (hand_goal(&on_gun, &grips[i].0, &grips[i].1), off_gun, 1.0 - smoothstep((off - ON_GUN) / (OFF_GUN - ON_GUN)))
            })
        })
        .collect();

    let pull_for = |f: usize, gun: &Tm| -> V {
        let mut pull = [0.0; 3];
        for _ in 0..4 {
            for (i, arm) in arms.iter().enumerate() {
                let (goal, _, on) = goals[f][i];
                if on < 0.5 {
                    continue;
                }
                let shoulder = pose0[arm.upper][3];
                let full = length(sub(pose0[arm.fore1][3], shoulder)) + length(sub(pose0[arm.hand][3], pose0[arm.fore1][3]));
                // The base's own hold may already stretch the arm past REACH.
                let limit = (full * REACH).max(length(sub(pose0[arm.hand][3], shoulder)));
                let out = sub(add(xform::mul(&goal, gun)[3], pull), shoulder);
                let excess = length(out) - limit;
                if excess > 0.0 {
                    pull = sub(pull, scale(unit(out), excess));
                }
            }
        }
        pull
    };
    // How deep the gun's line (a stock behind the grip on a two-handed gun) goes into the body.
    let body = body_capsules(third, &pose0)?;
    let (stock, muzzle) = (if gun_length > 12.0 { 20.0 } else { 4.0 }, gun_length + 20.0);
    let inside = |gun: &Tm| -> f64 {
        let mut deepest = f64::NEG_INFINITY;
        let mut along = -stock;
        while along <= muzzle {
            let point = add(gun[3], scale(unit(gun[1]), along));
            for &(a, b, radius) in &body {
                deepest = deepest.max(radius + GUN_RADIUS - segment_distance(point, a, b));
            }
            along += 2.0;
        }
        deepest
    };
    let allowed = inside(&hold3).max(0.5);

    // The extra turn per frame: the cheapest smooth path over the tried turns, level at both ends.
    let turns: Vec<(f64, f64)> = PITCHES.iter().flat_map(|&p| YAWS.iter().map(move |&y| (p, y))).collect();
    let level = turns.iter().position(|&t| t == (0.0, 0.0)).ok_or("no level turn")?;
    let mut best: Vec<f64> = Vec::new();
    let mut back: Vec<Vec<usize>> = Vec::with_capacity(clip.frames);
    for f in 0..clip.frames {
        let here: Vec<f64> = turns
            .iter()
            .enumerate()
            .map(|(t, &(p, y))| {
                if (f == 0 || f + 1 == clip.frames) && t != level {
                    return f64::INFINITY;
                }
                let mut gun = turned_gun(&place(f), p, y);
                let pull = pull_for(f, &gun);
                gun[3] = add(gun[3], pull);
                let depth = (inside(&gun) - allowed).max(0.0);
                INSIDE_COST * depth * depth + PULL_COST * dot(pull, pull) + TURN_COST * (p * p + y * y)
            })
            .collect();
        if f == 0 {
            best = here;
            back.push(vec![level; turns.len()]);
            continue;
        }
        let mut from = vec![level; turns.len()];
        let next: Vec<f64> = turns
            .iter()
            .enumerate()
            .map(|(t, &(p, y))| {
                let (k, cost) = turns
                    .iter()
                    .enumerate()
                    .map(|(k, &(q, z))| (k, best[k] + CHANGE_COST * ((p - q).powi(2) + (y - z).powi(2))))
                    .fold((level, f64::INFINITY), |a, b| if b.1 < a.1 { b } else { a });
                from[t] = k;
                here[t] + cost
            })
            .collect();
        best = next;
        back.push(from);
    }
    let mut path = vec![level; clip.frames];
    for f in (1..clip.frames).rev() {
        path[f - 1] = back[f][path[f]];
    }
    let extra = smooth(&path.iter().map(|&t| [turns[t].0, turns[t].1]).collect::<Vec<_>>());
    let guns: Vec<Tm> = (0..clip.frames).map(|f| turned_gun(&place(f), extra[f][0], extra[f][1])).collect();
    // The pull, widened before the blur so it is not thinned where it peaks.
    let pull: Vec<V> = (0..clip.frames).map(|f| pull_for(f, &guns[f])).collect();
    let widest: Vec<V> = (0..clip.frames)
        .map(|f| {
            let window = f.saturating_sub(PULL_FRAMES)..(f + PULL_FRAMES + 1).min(clip.frames);
            pull[window].iter().copied().fold([0.0; 3], |best, p| if length(p) > length(best) { p } else { best })
        })
        .collect();
    let pull = smooth(&widest);

    let loose: Vec<Option<(usize, V)>> = parts
        .iter()
        .zip(&part_source)
        .map(|(&b, source)| match source {
            Some(source) if third.parent_indices[b] == gun3 as i32 && target_hand(b).is_none() => Some((*source, xform::local(&first0[*source], &hold1)[3])),
            _ => None,
        })
        .collect();
    let nearest_hand = |now: &[Tm], source: usize| {
        let distance = |i: usize| length(sub(now[source][3], now[arms[i].first_hand][3]));
        if distance(0) <= distance(1) { (0, distance(0)) } else { (1, distance(1)) }
    };
    let mut events = clip.events.clone();
    for (k, &b) in parts.iter().enumerate() {
        let Some((source, rest)) = loose[k] else { continue };
        let mut hidden = false;
        for f in 0..clip.frames {
            let now = frame(&clip, f);
            let off = length(sub(xform::local(&now[source], &now[gun1])[3], rest)) > LOOSE_PART;
            let free = nearest_hand(now, source).1 > IN_HAND + HELD_FADE;
            if (off && free) != hidden {
                hidden = !hidden;
                events.push((f as f32 / clip.fps, format!("{}Bone.{}", if hidden { "Cull" } else { "Uncull" }, third.bone_names[b])));
            }
        }
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut world = Vec::with_capacity(clip.frames * third.bone_count);
    let mut misses = [(0usize, 0.0f64); 2];
    for f in 0..clip.frames {
        let now = frame(&clip, f);
        let mut pose = pose0.clone();
        let mut gun = guns[f];
        gun[3] = add(gun[3], pull[f]);
        pose[gun3] = gun;
        for (i, arm) in arms.iter().enumerate() {
            let (on_gun, off_gun, on) = goals[f][i];
            let goal = blend(&off_gun, &xform::mul(&on_gun, &gun), on);
            let miss = reach(&mut pose, arm, &goal);
            if miss > 0.5 {
                misses[i] = (misses[i].0 + 1, misses[i].1.max(miss));
            }
            for (k, &b) in arm.fingers.iter().enumerate() {
                let on_hand = match arm.first_fingers[k] {
                    Some(source) => xform::local(&now[source], &now[arm.first_hand]),
                    None => xform::local(&pose0[b], &pose0[arm.hand]),
                };
                pose[b] = xform::mul(&on_hand, &pose[arm.hand]);
            }
        }
        for (k, &b) in parts.iter().enumerate() {
            let parent = third.parent_indices[b] as usize;
            pose[b] = if let Some(hand) = target_hand(b) {
                xform::mul(&xform::local(&pose0[b], &pose0[hand]), &pose[hand])
            } else if let Some((source, rest)) = loose[k] {
                let on_gun = xform::local(&now[source], &now[gun1]);
                let (i, distance) = nearest_hand(now, source);
                let held = smoothstep((length(sub(on_gun[3], rest)) - 2.0) / (LOOSE_PART - 2.0)) * (1.0 - smoothstep((distance - IN_HAND) / HELD_FADE));
                let in_hand = xform::mul(&xform::local(&now[source], &now[arms[i].first_hand]), &pose[arms[i].hand]);
                blend(&xform::mul(&on_gun, &gun), &in_hand, held)
            } else if let Some(source) = part_source[k].filter(|&s| first.parent_indices[s] >= 0) {
                xform::mul(&xform::local(&now[source], &now[first.parent_indices[source] as usize]), &pose[parent])
            } else {
                xform::mul(&xform::local(&pose0[b], &pose0[parent]), &pose[parent])
            };
        }

        let moved = length(sub(gun[3], hold3[3])) + 0.3 * axis_angle_of(&xform::mul(&transpose(&rotation(&hold3)), &rotation(&gun))).1.to_degrees();
        let amount = LOOK_AMOUNT * smoothstep((moved - 3.0) / 10.0);
        if amount > 0.0 {
            let eye = pose[head][3];
            let at = add(gun[3], scale(unit(gun[1]), LOOK_AHEAD));
            let (axis, angle) = axis_angle_of(&turn_between(pose[head][1], sub(at, eye)));
            turn_bones(&mut pose, &head_tree, &axis_angle(axis, angle.min(LOOK_LIMIT_DEGREES.to_radians()) * amount), eye);
        }
        world.extend(pose);
    }
    for (arm, (frames, worst)) in arms.iter().zip(misses) {
        if frames > 0 {
            warnings.push(format!("the {} hand misses its place by up to {worst:.1} units on {frames} frames (out of reach)", arm.label));
        }
    }
    let most = pull.iter().map(|p| length(*p)).fold(0.0, f64::max);
    if most > 0.5 {
        warnings.push(format!("the gun is pulled up to {most:.1} units toward the shoulders so the hands reach it"));
    }
    let (pitch, yaw) = extra.iter().fold((0.0f64, 0.0f64), |(p, y), e| (p.max(e[0].abs()), y.max(e[1].abs())));
    if pitch > 5.0 || yaw > 5.0 {
        warnings.push(format!("the gun is turned up to {pitch:.0} degrees up or down and {yaw:.0} sideways more than in first person, to keep it out of the body and in reach"));
    }
    let deepest = guns.iter().zip(&pull).map(|(gun, p)| inside(&with_position(gun, add(gun[3], *p))) - allowed).fold(0.0, f64::max);
    if deepest > 1.0 {
        warnings.push(format!("the gun still goes up to {deepest:.1} units into the body"));
    }
    let last = frame(&clip, clip.frames - 1)[gun1];
    if length(sub(last[3], hold1[3])) > 5.0 {
        warnings.push("the clip ends with the gun 5+ units from where it starts (an equip or unequip?): it is placed from its first frame".into());
    }

    let hkx = export_clip(third, &world, clip.frames, clip.fps, &events, false)?;
    Ok(Converted { hkx, frames: clip.frames, events: events.len(), warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retarget::load_record;

    #[test]
    fn the_combat_rifle_reload_converts_onto_its_third_person_stance_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/fo4").to_string());
        let dir = format!("{root}/Meshes/Actors/Character");
        let clip_path = format!("{dir}/_1stPerson/Animations/CombatShotgun/wpnreload.hkx");
        if !std::path::Path::new(&clip_path).is_file() {
            return;
        }
        let first = load_record(&root, &format!("{dir}/_1stPerson/CharacterAssets/skeleton.hkx")).unwrap();
        let third = load_record(&root, &format!("{dir}/CharacterAssets/skeleton.hkx")).unwrap();
        let clip_bytes = std::fs::read(&clip_path).unwrap();
        let base_bytes = std::fs::read(format!("{dir}/Animations/Weapon/CombatShotgun/wpnreload.hkx")).unwrap();
        let converted = to_third_person(&first, &third, &clip_bytes, &base_bytes).unwrap();
        let (clip, base) = (sample_clip(&clip_bytes, &first).unwrap(), sample_clip(&base_bytes, &third).unwrap());
        let out = sample_clip(&converted.hkx, &third).unwrap();
        assert_eq!(out.frames, clip.frames);
        assert!(clip.events.iter().all(|e| out.events.iter().any(|o| o.1 == e.1)), "every first-person event is kept");
        assert!(out.events.iter().all(|e| !e.1.contains("Bone.")), "the magazine never leaves the left hand, so nothing is hidden");
        let id = |name: &str| bone(&third, name).unwrap();
        let (gun, chest, right, left, pelvis) = (id("Weapon"), id("Chest"), id("RArm_Hand"), id("LArm_Hand"), id("Pelvis"));
        let (b0, o0) = (frame(&base, 0), frame(&out, 0));
        for b in [gun, right, left] {
            let gap = xform::translation_distance(&b0[b], &o0[b]);
            assert!(gap < 0.2, "frame 0 is the base's hold: {} {gap:.3} off; {:?}", third.bone_names[b], converted.warnings);
        }
        let grip = xform::local(&o0[right], &o0[gun]);
        for f in 0..out.frames {
            let o = frame(&out, f);
            assert!(xform::translation_distance(&o[chest], &b0[chest]) < 0.05 && xform::translation_distance(&o[pelvis], &b0[pelvis]) < 0.05, "the body stands still");
            assert!(xform::translation_distance(&xform::local(&o[right], &o[gun]), &grip) < 0.3, "frame {f}: right hand off the grip");
        }
        assert!(converted.warnings.iter().all(|w| !w.contains("misses")), "{:?}", converted.warnings);
        let (mag1, left1, gun1) = (bone(&first, "WeaponMagazine").unwrap(), bone(&first, "LArm_Hand").unwrap(), bone(&first, "Weapon").unwrap());
        let mag = id("WeaponMagazine");
        let rest = xform::local(&frame(&clip, 0)[mag1], &frame(&clip, 0)[gun1])[3];
        let mut carried = 0;
        for f in 0..out.frames {
            let (c, o) = (frame(&clip, f), frame(&out, f));
            let (off, held) = (length(sub(xform::local(&c[mag1], &c[gun1])[3], rest)), length(sub(c[mag1][3], c[left1][3])));
            if off > LOOSE_PART && held < IN_HAND {
                carried += 1;
                assert!((length(sub(o[mag][3], o[left][3])) - held).abs() < 0.5, "frame {f}: the magazine left the hand");
            }
        }
        assert!(carried > 10, "{carried} frames carried");
    }

    #[test]
    fn a_dropped_magazine_is_hidden_until_the_hand_brings_one_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/fo4").to_string());
        let dir = format!("{root}/Meshes/Actors/Character");
        let clip_path = format!("{dir}/_1stPerson/Animations/Pistol/wpnreload.hkx");
        if !std::path::Path::new(&clip_path).is_file() {
            return;
        }
        let first = load_record(&root, &format!("{dir}/_1stPerson/CharacterAssets/skeleton.hkx")).unwrap();
        let third = load_record(&root, &format!("{dir}/CharacterAssets/skeleton.hkx")).unwrap();
        let base = std::fs::read(format!("{dir}/Animations/Weapon/Pistol10mm/wpnreload.hkx")).unwrap();
        let converted = to_third_person(&first, &third, &std::fs::read(&clip_path).unwrap(), &base).unwrap();
        let out = sample_clip(&converted.hkx, &third).unwrap();
        let culls: Vec<(f32, &str)> = out.events.iter().filter(|e| e.1.contains("Bone.")).map(|e| (e.0, e.1.as_str())).collect();
        assert!(culls.len() >= 2 && culls[0].1 == "CullBone.WeaponMagazine" && culls[culls.len() - 1].1 == "UncullBone.WeaponMagazine", "{culls:?}");
    }
}
