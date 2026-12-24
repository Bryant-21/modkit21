//! Fingertip IK and anatomical joint limits for the SmartAnim finger controls (FingerIk.cpp in the Max plugin).
//!
//! Matrices use 3ds Max's row-vector layout (rows are axes, `p' = p * M`). A finger is three controls, each running
//! along its local X; joint 0 hangs on the hand control. A control's rotation is its Rotation_XYZ delta `D` on top of
//! its rest offset `O` (local = `D * O`), and it drives a game bone at a fixed offset `G` (the game bone's rotation in
//! the control's frame). Anatomy is measured on the game bones, whose Z is a clean hinge, in degrees from a straight
//! finger with flexion positive; the thumb's CMC is measured from its rest pose. Each joint's rotation relative to its
//! straight frame `B` is split as Euler XYZ: roll about the bone (x), spread (y), flexion about the hinge (z).

use std::f64::consts::PI;

type V3 = [f64; 3];
type M3 = [[f64; 3]; 3];

const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
/// Floats per finger in `Finger::new`'s input: per joint the rest local transform (12, Max Matrix3 rows) and the game
/// bone's rotation in the control's frame (9), then the fingertip end point in the last control's frame (3).
pub const RIG_FLOATS: usize = 66;

// Hard clamps, anatomical degrees (hand-animation skill, "Limits and natural bands").
const PIP: [f64; 2] = [0.0, 110.0];
const DIP: [f64; 2] = [-10.0, 90.0];
const THUMB_IP: [f64; 2] = [-15.0, 80.0];
const MCP_SPREAD: f64 = 15.0;
/// Thumb CMC about its rest pose: twist, abduction, flexion (half of the measured arcs 40, 42, 53).
const THUMB_CMC: V3 = [20.0, 21.0, 26.5];
pub const FINGER_MCP: [f64; 2] = [-20.0, 90.0];
pub const THUMB_MCP: [f64; 2] = [-10.0, 60.0];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, s: f64) -> V3 {
    a.map(|c| c * s)
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: V3) -> V3 {
    scale(a, 1.0 / norm(a).max(1e-12))
}

fn vm(v: V3, m: &M3) -> V3 {
    [0, 1, 2].map(|c| v[0] * m[0][c] + v[1] * m[1][c] + v[2] * m[2][c])
}

fn mm(a: &M3, b: &M3) -> M3 {
    a.map(|row| vm(row, b))
}

fn tr(m: &M3) -> M3 {
    [0, 1, 2].map(|r| [0, 1, 2].map(|c| m[c][r]))
}

fn rx(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[1.0, 0.0, 0.0], [0.0, c, s], [0.0, -s, c]]
}

fn ry(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[c, 0.0, -s], [0.0, 1.0, 0.0], [s, 0.0, c]]
}

fn rz(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]]
}

/// `[x, y, z]` with `r = rx(x) * ry(y) * rz(z)`.
fn euler(r: &M3) -> V3 {
    [r[1][2].atan2(r[2][2]), (-r[0][2]).clamp(-1.0, 1.0).asin(), r[0][1].atan2(r[0][0])]
}

fn from_euler(e: V3) -> M3 {
    mm(&mm(&rx(e[0]), &ry(e[1])), &rz(e[2]))
}

fn wrap(a: f64) -> f64 {
    (a + PI).rem_euclid(2.0 * PI) - PI
}

fn orthonormal(m: &M3) -> M3 {
    let x = unit(m[0]);
    let y = unit(sub(m[1], scale(x, dot(m[1], x))));
    [x, y, cross(x, y)]
}

fn sorted(r: [f64; 2]) -> [f64; 2] {
    [r[0].min(r[1]), r[0].max(r[1])]
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub dip_ratio: f64,
    pub mcp: [f64; 2],
}

struct Joint {
    rest: M3,
    origin: V3,
    game: M3,
    zero: M3,
    sign: f64,
    rest_euler: V3,
}

pub struct Finger {
    joints: [Joint; 3],
    tip: V3,
    thumb: bool,
}

impl Finger {
    pub fn new(rig: &[f64; RIG_FLOATS], thumb: bool) -> Finger {
        let rows = |s: &[f64]| [[s[0], s[1], s[2]], [s[3], s[4], s[5]], [s[6], s[7], s[8]]];
        let mut joints = [0, 1, 2].map(|j| {
            let r = &rig[j * 21..];
            Joint { rest: orthonormal(&rows(r)), origin: [r[9], r[10], r[11]], game: orthonormal(&rows(&r[12..])),
                    zero: IDENTITY, sign: 1.0, rest_euler: [0.0; 3] }
        });
        // The game has no fingertip bone: the end point SmartAnim was fitted to continues the middle phalanx, while
        // the visible distal phalanx (the game bone) is curled (28 degrees on the human index), so the tip sits as far
        // along the game bone instead.
        let tip = scale(joints[2].game[0], norm([rig[63], rig[64], rig[65]]));
        let mut parent = (IDENTITY, [0.0; 3]);
        let mut frames = Vec::new();
        for joint in &joints {
            frames.push(parent);
            parent = (mm(&joint.rest, &parent.0), add(vm(joint.origin, &parent.0), parent.1));
        }
        let at = |j: usize| if j < 3 { frames[j].1 } else { add(vm(tip, &parent.0), parent.1) };
        let (bone1, bone2, bone3) = (sub(at(1), at(0)), sub(at(2), at(1)), sub(at(3), at(2)));
        // The rest hand is curled: flexion turns the way the chain bends.
        let curl = add(cross(bone1, bone2), cross(bone2, bone3));
        for j in 0..3 {
            let rest = mm(&joints[j].game, &joints[j].rest);
            let hinge = rest[2];
            joints[j].zero = if j > 0 {
                let along = joints[j - 1].game[0];
                let x = unit(sub(along, scale(hinge, dot(along, hinge))));
                [x, cross(hinge, x), hinge]
            } else if thumb {
                rest
            } else {
                // A straight knuckle continues the metacarpal, the line from the wrist (the hand control) to it.
                let metacarpal = unit(joints[0].origin);
                let z = unit(sub(hinge, scale(metacarpal, dot(hinge, metacarpal))));
                [metacarpal, cross(z, metacarpal), z]
            };
            joints[j].sign = if dot(vm(hinge, &frames[j].0), curl) < 0.0 { -1.0 } else { 1.0 };
            joints[j].rest_euler = euler(&mm(&rest, &tr(&joints[j].zero)));
        }
        Finger { joints, tip, thumb }
    }

    pub fn tip_point(&self) -> V3 {
        self.tip
    }

    fn joint_euler(&self, j: usize, delta: &M3) -> V3 {
        let joint = &self.joints[j];
        euler(&mm(&mm(&mm(&joint.game, delta), &joint.rest), &tr(&joint.zero)))
    }

    fn delta(&self, j: usize, e: V3) -> M3 {
        let joint = &self.joints[j];
        mm(&self.local(j, e), &tr(&joint.rest))
    }

    fn local(&self, j: usize, e: V3) -> M3 {
        let joint = &self.joints[j];
        mm(&mm(&tr(&joint.game), &from_euler(e)), &joint.zero)
    }

    /// Anatomical degrees of joint `j` at rotation delta `delta`: flexion, spread, twist (the last two flip sign
    /// between the hands).
    pub fn angles(&self, j: usize, delta: &M3) -> V3 {
        let e = self.joint_euler(j, delta);
        [self.joints[j].sign * e[2], e[1], e[0]].map(f64::to_degrees)
    }

    fn flex_range(&self, j: usize, limits: &Limits) -> [f64; 2] {
        let range = match (self.thumb, j) {
            (_, 0) | (true, 1) => limits.mcp,
            (false, 1) => PIP,
            (false, _) => DIP,
            (true, _) => THUMB_IP,
        };
        sorted(range).map(f64::to_radians)
    }

    fn clamp_euler(&self, j: usize, e: V3, limits: &Limits) -> V3 {
        if self.thumb && j == 0 {
            return [0, 1, 2].map(|k| e[k].clamp(-THUMB_CMC[k].to_radians(), THUMB_CMC[k].to_radians()));
        }
        let sign = self.joints[j].sign;
        let [lo, hi] = self.flex_range(j, limits);
        let flex = (sign * e[2]).clamp(lo, hi);
        let spread = if j == 0 {
            let width = MCP_SPREAD.to_radians() * flex.cos().max(0.0);
            e[1].clamp(-width, width)
        } else {
            e[1]
        };
        [e[0], spread, sign * flex]
    }

    /// Joint `j`'s delta within the hard clamps (roll, and a hinge's off-axis turn, stay as they are); None when it
    /// is already within them.
    pub fn clamp(&self, j: usize, delta: &M3, limits: &Limits) -> Option<M3> {
        let e = self.joint_euler(j, delta);
        let clamped = self.clamp_euler(j, e, limits);
        (clamped != e).then(|| self.delta(j, clamped))
    }

    pub fn tip(&self, deltas: &[M3; 3]) -> V3 {
        self.chain_tip(&[0, 1, 2].map(|j| mm(&deltas[j], &self.joints[j].rest)))
    }

    fn chain_tip(&self, local: &[M3; 3]) -> V3 {
        add(vm(self.from_knuckle(local), &local[0]), self.joints[0].origin)
    }

    fn from_knuckle(&self, local: &[M3; 3]) -> V3 {
        let [_, j1, j2] = &self.joints;
        add(vm(add(vm(self.tip, &local[2]), j2.origin), &local[1]), j1.origin)
    }

    /// IK: the three joint deltas that put the fingertip on `target` (hand control frame), within the hard clamps.
    /// An unreachable target gets the nearest pose within them, pointing at it.
    pub fn solve(&self, target: V3, limits: &Limits) -> [M3; 3] {
        if self.thumb { self.solve_thumb(target, limits) } else { self.solve_finger(target, limits) }
    }

    fn hinge(&self, j: usize, flex: f64) -> V3 {
        [0.0, 0.0, self.joints[j].sign * flex]
    }

    /// Fingers 2-5: the reach sets the PIP (DIP = ratio x PIP, so the reach shrinks as the PIP grows), the direction
    /// the knuckle's flexion and spread.
    fn solve_finger(&self, target: V3, limits: &Limits) -> [M3; 3] {
        let [dip_lo, dip_hi] = DIP.map(f64::to_radians);
        let dip = |pip: f64| (limits.dip_ratio * pip).clamp(dip_lo, dip_hi);
        let reach = |pip: f64| {
            let local = [IDENTITY, self.local(1, self.hinge(1, pip)), self.local(2, self.hinge(2, dip(pip)))];
            self.from_knuckle(&local)
        };
        let knuckle = &self.joints[0];
        let to_target = sub(target, knuckle.origin);
        let distance = norm(to_target);
        let [mut lo, mut hi] = self.flex_range(1, limits);
        let pip = if distance >= norm(reach(lo)) {
            lo
        } else if distance <= norm(reach(hi)) {
            hi
        } else {
            for _ in 0..32 {
                let mid = 0.5 * (lo + hi);
                if norm(reach(mid)) > distance { lo = mid } else { hi = mid }
            }
            0.5 * (lo + hi)
        };
        // Knuckle: tip (game frame, rest roll) * ry(spread) * rz(flex) = target direction in the straight frame.
        let roll = knuckle.rest_euler[0];
        let a = unit(vm(vm(reach(pip), &tr(&knuckle.game)), &rx(roll)));
        let u = unit(vm(to_target, &tr(&knuckle.zero)));
        let flex_for = |spread: f64| {
            let x = a[0] * spread.cos() + a[2] * spread.sin();
            wrap(u[1].atan2(u[0]) - a[1].atan2(x))
        };
        let (radius, offset) = (a[0].hypot(a[2]), a[0].atan2(a[2]));
        let turn = if radius > 1e-9 { (u[2] / radius).clamp(-1.0, 1.0).acos() } else { 0.0 };
        let spread = [wrap(turn - offset), wrap(-turn - offset)].into_iter().min_by(|x, y| x.abs().total_cmp(&y.abs())).unwrap_or(0.0);
        let mut mcp = self.clamp_euler(0, [roll, spread, flex_for(spread)], limits);
        if mcp[1] != spread {
            mcp = self.clamp_euler(0, [roll, mcp[1], flex_for(mcp[1])], limits);
        }
        [self.delta(0, mcp), self.delta(1, self.hinge(1, pip)), self.delta(2, self.hinge(2, dip(pip)))]
    }

    /// Thumb: damped least squares over CMC flexion and abduction (twist stays at rest), MCP and IP, from the rest
    /// pose each time, so a frame's pose never depends on the frame before.
    fn solve_thumb(&self, target: V3, limits: &Limits) -> [M3; 3] {
        let cmc = THUMB_CMC.map(f64::to_radians);
        let mcp = self.flex_range(1, limits).map(|f| f * self.joints[1].sign);
        let ip = self.flex_range(2, limits).map(|f| f * self.joints[2].sign);
        let bounds = [[-cmc[2], cmc[2]], [-cmc[1], cmc[1]], sorted(mcp), sorted(ip)];
        let euler_of = |q: &[f64; 4]| [[0.0, q[1], q[0]], [0.0, 0.0, q[2]], [0.0, 0.0, q[3]]];
        let tip_of = |q: &[f64; 4]| {
            let e = euler_of(q);
            self.chain_tip(&[0, 1, 2].map(|j| self.local(j, e[j])))
        };
        let clamp = |q: [f64; 4]| [0, 1, 2, 3].map(|k| q[k].clamp(bounds[k][0], bounds[k][1]));
        let mut q = clamp([0.0, 0.0, self.joints[1].rest_euler[2], self.joints[2].rest_euler[2]]);
        let mut error = sub(target, tip_of(&q));
        let mut damping = 0.5;
        for _ in 0..80 {
            if norm(error) < 1e-6 {
                break;
            }
            let base = tip_of(&q);
            let columns = [0, 1, 2, 3].map(|k| {
                let mut moved = q;
                moved[k] += 1e-6;
                scale(sub(tip_of(&moved), base), 1e6)
            });
            // step = J^T (J J^T + damping^2 I)^-1 error
            let mut a = [[0.0; 3]; 3];
            for (r, row) in a.iter_mut().enumerate() {
                for (c, cell) in row.iter_mut().enumerate() {
                    *cell = columns.iter().map(|col| col[r] * col[c]).sum::<f64>() + if r == c { damping * damping } else { 0.0 };
                }
            }
            let Some(solved) = solve3(&a, error) else { break };
            let step = columns.map(|col| dot(col, solved));
            let next = clamp([0, 1, 2, 3].map(|k| q[k] + step[k]));
            let next_error = sub(target, tip_of(&next));
            if norm(next_error) < norm(error) {
                let moved = norm(sub([next[0], next[1], next[2]], [q[0], q[1], q[2]])) + (next[3] - q[3]).abs();
                (q, error, damping) = (next, next_error, (damping * 0.5).max(1e-3));
                if moved < 1e-9 {
                    break;
                }
            } else {
                damping *= 4.0;
                if damping > 1e4 {
                    break;
                }
            }
        }
        let e = euler_of(&q);
        [0, 1, 2].map(|j| self.delta(j, e[j]))
    }
}

fn solve3(a: &M3, b: V3) -> Option<V3> {
    let det = dot(a[0], cross(a[1], a[2]));
    if det.abs() < 1e-18 {
        return None;
    }
    // Cramer's rule; a is symmetric.
    let col = |k: usize, m: &M3| -> M3 {
        let mut out = *m;
        for r in 0..3 {
            out[r][k] = b[r];
        }
        out
    };
    Some([0, 1, 2].map(|k| {
        let m = col(k, a);
        dot(m[0], cross(m[1], m[2])) / det
    }))
}


pub struct McFinger(Finger);

fn read_m3(p: *const f32) -> M3 {
    let f = unsafe { std::slice::from_raw_parts(p, 9) };
    [0, 1, 2].map(|r| [0, 1, 2].map(|c| f64::from(f[r * 3 + c])))
}

fn write(values: impl IntoIterator<Item = f64>, out: *mut f32, count: usize) {
    let out = unsafe { std::slice::from_raw_parts_mut(out, count) };
    for (o, v) in out.iter_mut().zip(values) {
        *o = v as f32;
    }
}

fn limits(dip_ratio: f32, mcp_min: f32, mcp_max: f32) -> Limits {
    Limits { dip_ratio: f64::from(dip_ratio), mcp: [f64::from(mcp_min), f64::from(mcp_max)] }
}

/// # Safety
/// `rig` points at `RIG_FLOATS` floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_finger_new(rig: *const f32, thumb: i32) -> *mut McFinger {
    if rig.is_null() {
        return std::ptr::null_mut();
    }
    let raw = unsafe { std::slice::from_raw_parts(rig, RIG_FLOATS) };
    let mut values = [0.0; RIG_FLOATS];
    for (v, r) in values.iter_mut().zip(raw) {
        *v = f64::from(*r);
    }
    Box::into_raw(Box::new(McFinger(Finger::new(&values, thumb != 0))))
}

/// # Safety
/// `finger` comes from `mc_finger_new` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_finger_free(finger: *mut McFinger) {
    if !finger.is_null() {
        drop(unsafe { Box::from_raw(finger) });
    }
}

/// # Safety
/// `finger` is live; `out` holds 3 floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_finger_tip_point(finger: *const McFinger, out: *mut f32) -> i32 {
    let Some(finger) = (unsafe { finger.as_ref() }) else { return 0 };
    write(finger.0.tip_point(), out, 3);
    1
}

/// # Safety
/// `finger` is live; `target` holds 3 floats, `out` 27 (three 3x3 deltas).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_finger_solve(finger: *const McFinger, target: *const f32, dip_ratio: f32, mcp_min: f32,
                                         mcp_max: f32, out: *mut f32) -> i32 {
    let Some(finger) = (unsafe { finger.as_ref() }) else { return 0 };
    let t = unsafe { std::slice::from_raw_parts(target, 3) };
    let deltas = finger.0.solve([0, 1, 2].map(|k| f64::from(t[k])), &limits(dip_ratio, mcp_min, mcp_max));
    write(deltas.iter().flatten().flatten().copied(), out, 27);
    1
}

/// # Safety
/// `finger` is live; `delta` holds 9 floats, rewritten in place.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_finger_clamp(finger: *const McFinger, joint: i32, mcp_min: f32, mcp_max: f32, delta: *mut f32) -> i32 {
    let Some(finger) = (unsafe { finger.as_ref() }) else { return 0 };
    if !(0..3).contains(&joint) {
        return 0;
    }
    match finger.0.clamp(joint as usize, &read_m3(delta), &limits(0.7, mcp_min, mcp_max)) {
        Some(clamped) => {
            write(clamped.iter().flatten().copied(), delta, 9);
            1
        }
        None => 0,
    }
}

/// # Safety
/// `finger` is live; `delta` holds 9 floats, `out` 3.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_finger_angles(finger: *const McFinger, joint: i32, delta: *const f32, out: *mut f32) -> i32 {
    let Some(finger) = (unsafe { finger.as_ref() }) else { return 0 };
    if !(0..3).contains(&joint) {
        return 0;
    }
    write(finger.0.angles(joint as usize, &read_m3(delta)), out, 3);
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    // SmartAnim 1.05.01 rest controls of the FO4 human (1st and 3rd person share it), left hand, read off the rig
    // after build_smartanim + constrain: per joint the local TM, the _SADriver's rotation, then the plan's end point.
    const INDEX: [f64; RIG_FLOATS] = [
        0.735004, 0.67435, -0.070859, -0.640571, 0.72483, 0.253558, 0.222347, -0.140976, 0.964722, 7.38148, 0.977707, -2.49114,
        0.999999, -1.4e-05, 5.3e-05, -2e-05, -0.987598, 0.15701, 5.6e-05, -0.157023, -0.987594,
        0.736653, 0.66788, -0.1062, -0.671679, 0.740842, 0.0, 0.078678, 0.071332, 0.994345, 3.01844, 0.0, 0.0,
        0.999999, 4.5e-05, 5.1e-05, 3.7e-05, -0.99321, 0.11635, 5.1e-05, -0.116363, -0.993206,
        1.0, 2e-06, -1e-06, -2e-06, 1.0, 0.0, 1e-06, 0.0, 1.0, 1.85024, 4e-06, 0.0,
        0.882046, 0.467969, -0.054772, 0.471162, -0.876053, 0.102658, 5.3e-05, -0.116369, -0.993205,
        1.48018, -6e-06, -4e-06,
    ];
    const LITTLE: [f64; RIG_FLOATS] = [
        0.582229, 0.81099, 0.057487, -0.736271, 0.555934, -0.3858, -0.344839, 0.182299, 0.92079, 6.6357, 0.977715, 2.88121,
        0.999999, -1.4e-05, 4.9e-05, -4e-06, -0.978511, -0.20618, 5.3e-05, 0.206169, -0.97852,
        0.739315, 0.658743, 0.139541, -0.665251, 0.746619, 0.0, -0.104184, -0.09283, 0.990216, 2.23838, 2e-06, 4e-06,
        0.999998, 1.6e-05, 6.2e-05, 2.7e-05, -0.988119, -0.153675, 5.2e-05, 0.153665, -0.988127,
        1.0, -4e-06, 0.0, 4e-06, 1.0, 0.0, 0.0, 0.0, 1.0, 1.66586, -6e-06, 0.0,
        0.643384, 0.756489, 0.117369, 0.765541, -0.635692, -0.099201, -0.000441, 0.153665, -0.988126,
        1.33269, -4e-06, -8e-06,
    ];
    const THUMB: [f64; RIG_FLOATS] = [
        0.501277, 0.474418, -0.723636, 0.25762, 0.716543, 0.648227, 0.826047, -0.511365, 0.236967, 1.30299, 1.70126, -1.71603,
        1.0, -3.3e-05, 4e-06, -2.6e-05, -0.828642, -0.559771, 1.2e-05, 0.55978, -0.828643,
        0.71492, 0.606323, 0.348227, -0.646807, 0.762654, 0.0, -0.265576, -0.225235, 0.93741, 3.57027, -8e-06, 4e-06,
        1.0, 4.1e-05, 5.2e-05, 6.7e-05, -0.871963, -0.489568, 2.2e-05, 0.489581, -0.871961,
        1.0, 1e-06, -1e-06, -1e-06, 1.0, 0.0, 1e-06, 0.0, 1.0, 2.4019, 8e-06, 0.0,
        0.867108, 0.411981, 0.279979, 0.495716, -0.768866, -0.403874, 0.048875, 0.489005, -0.870914,
        1.92152, -8e-06, 4e-06,
    ];

    fn finger_limits(dip_ratio: f64) -> Limits {
        Limits { dip_ratio, mcp: FINGER_MCP }
    }

    fn thumb_limits() -> Limits {
        Limits { dip_ratio: 0.7, mcp: THUMB_MCP }
    }

    /// The right hand: the left mirrored through its controls' XY planes (S M S, S = diag(1, 1, -1)).
    fn mirrored(rig: &[f64; RIG_FLOATS]) -> [f64; RIG_FLOATS] {
        let mut out = *rig;
        let s = [1.0, 1.0, -1.0];
        for j in 0..3 {
            for r in 0..3 {
                for c in 0..3 {
                    out[j * 21 + r * 3 + c] *= s[r] * s[c];
                    out[j * 21 + 12 + r * 3 + c] *= s[r] * s[c];
                }
            }
            out[j * 21 + 11] = -out[j * 21 + 11];
        }
        out[65] = -out[65];
        out
    }

    fn mirror_m3(m: &M3) -> M3 {
        let s = [1.0, 1.0, -1.0];
        [0, 1, 2].map(|r| [0, 1, 2].map(|c| m[r][c] * s[r] * s[c]))
    }

    /// Deltas for anatomical angles: joint 0 (flex, spread), then the hinges' flexion.
    fn pose(finger: &Finger, mcp: [f64; 2], pip: f64, dip: f64) -> [M3; 3] {
        let roll = finger.joints[0].rest_euler[0];
        [
            finger.delta(0, [roll, mcp[1].to_radians(), finger.joints[0].sign * mcp[0].to_radians()]),
            finger.delta(1, finger.hinge(1, pip.to_radians())),
            finger.delta(2, finger.hinge(2, dip.to_radians())),
        ]
    }

    fn within(finger: &Finger, deltas: &[M3; 3], limits: &Limits) -> bool {
        (0..3).all(|j| finger.clamp(j, &deltas[j], limits).is_none_or(|c| {
            let (a, b) = (finger.angles(j, &c), finger.angles(j, &deltas[j]));
            (0..3).all(|k| (a[k] - b[k]).abs() < 1e-6)
        }))
    }

    #[test]
    fn finger_reaches_a_curl_point_with_dip_tied_to_pip() {
        for (rig, ratio) in [(&INDEX, 0.7), (&LITTLE, 0.6)] {
            let finger = Finger::new(rig, false);
            let limits = finger_limits(ratio);
            for (mcp, spread, pip) in [(40.0, 5.0, 60.0), (10.0, -8.0, 20.0), (70.0, 2.0, 95.0), (-10.0, 10.0, 5.0)] {
                let target = finger.tip(&pose(&finger, [mcp, spread], pip, ratio * pip));
                let solved = finger.solve(target, &limits);
                let miss = norm(sub(finger.tip(&solved), target));
                let a = (0..3).map(|j| finger.angles(j, &solved[j])).collect::<Vec<_>>();
                assert!(miss < 1e-4, "{mcp} {spread} {pip}: missed by {miss} ({a:?})");
                assert!((a[2][0] - ratio * a[1][0]).abs() < 1e-6, "DIP {} vs {ratio} x PIP {}", a[2][0], a[1][0]);
                assert!((a[1][0] - pip).abs() < 1e-3 && (a[0][0] - mcp).abs() < 1e-3 && (a[0][1] - spread).abs() < 1e-3, "{a:?}");
                assert!(within(&finger, &solved, &limits));
            }
        }
    }

    #[test]
    fn finger_limits_clamp_fk_and_leave_poses_within_them_alone() {
        let finger = Finger::new(&INDEX, false);
        let limits = finger_limits(0.7);
        let inside = pose(&finger, [50.0, 6.0], 70.0, 40.0);
        assert!((0..3).all(|j| finger.clamp(j, &inside[j], &limits).is_none()));
        let outside = pose(&finger, [120.0, 30.0], 150.0, -40.0);
        let clamped = [0, 1, 2].map(|j| finger.clamp(j, &outside[j], &limits).expect("out of range"));
        let a = (0..3).map(|j| finger.angles(j, &clamped[j])).collect::<Vec<_>>();
        assert!((a[0][0] - 90.0).abs() < 1e-6 && a[0][1].abs() < 1e-6, "MCP 90, no spread at 90 {:?}", a[0]);
        assert!((a[1][0] - 110.0).abs() < 1e-6 && (a[2][0] + 10.0).abs() < 1e-6, "{a:?}");
        let hyper = pose(&finger, [-60.0, 16.0], -20.0, 0.0);
        let a = (0..2).map(|j| finger.angles(j, &finger.clamp(j, &hyper[j], &limits).unwrap())).collect::<Vec<_>>();
        assert!((a[0][0] + 20.0).abs() < 1e-6 && (a[0][1] - 15.0 * 20f64.to_radians().cos()).abs() < 1e-6, "{:?}", a[0]);
        assert!(a[1][0].abs() < 1e-6, "no PIP hyperextension {:?}", a[1]);
        let tight = Limits { dip_ratio: 0.7, mcp: [0.0, 45.0] };
        let a = finger.angles(0, &finger.clamp(0, &inside[0], &tight).unwrap());
        assert!((a[0] - 45.0).abs() < 1e-6, "{a:?}");
        let rolled = finger.delta(1, [0.2, 0.1, finger.joints[1].sign * 2.5]);
        let a = finger.angles(1, &finger.clamp(1, &rolled, &limits).unwrap());
        assert!((a[2] - 0.2f64.to_degrees()).abs() < 1e-6 && (a[1] - 0.1f64.to_degrees()).abs() < 1e-6, "{a:?}");
    }

    #[test]
    fn finger_unreachable_targets_get_the_nearest_pose_pointing_at_them() {
        let finger = Finger::new(&INDEX, false);
        let limits = finger_limits(0.7);
        let knuckle = finger.joints[0].origin;
        let ahead = finger.tip(&pose(&finger, [30.0, 0.0], 0.0, 0.0));
        let far = add(knuckle, scale(sub(ahead, knuckle), 3.0));
        let solved = finger.solve(far, &limits);
        let a = (0..3).map(|j| finger.angles(j, &solved[j])).collect::<Vec<_>>();
        assert!(a[1][0].abs() < 1e-6 && a[2][0].abs() < 1e-6, "straight {a:?}");
        let pointing = unit(sub(finger.tip(&solved), knuckle));
        assert!(dot(pointing, unit(sub(far, knuckle))) > 1.0 - 1e-9, "points at it");
        let near = add(knuckle, scale(sub(ahead, knuckle), 0.05));
        let solved = finger.solve(near, &limits);
        assert!((finger.angles(1, &solved[1])[0] - 110.0).abs() < 1e-6, "fully curled");
        let back = finger.tip(&pose(&finger, [-60.0, 0.0], 0.0, 0.0));
        let solved = finger.solve(back, &limits);
        assert!((finger.angles(0, &solved[0])[0] + 20.0).abs() < 1e-6, "{:?}", finger.angles(0, &solved[0]));
        assert!(within(&finger, &solved, &limits));
    }

    #[test]
    fn finger_right_hand_mirrors_the_left() {
        for (rig, thumb) in [(&INDEX, false), (&LITTLE, false), (&THUMB, true)] {
            let (left, right) = (Finger::new(rig, thumb), Finger::new(&mirrored(rig), thumb));
            let limits = if thumb { thumb_limits() } else { finger_limits(0.7) };
            for j in 0..3 {
                assert_eq!(left.joints[j].sign, right.joints[j].sign);
                let (l, r) = (left.angles(j, &IDENTITY), right.angles(j, &IDENTITY));
                assert!((l[0] - r[0]).abs() < 1e-6 && (l[1] + r[1]).abs() < 1e-6 && (l[2] + r[2]).abs() < 1e-6, "{l:?} {r:?}");
            }
            let target = add(left.tip(&[IDENTITY; 3]), [0.6, 1.1, -0.4]);
            let (sl, sr) = (left.solve(target, &limits), right.solve([target[0], target[1], -target[2]], &limits));
            for j in 0..3 {
                let m = mirror_m3(&sl[j]);
                let worst = (0..9).map(|k| (m[k / 3][k % 3] - sr[j][k / 3][k % 3]).abs()).fold(0.0, f64::max);
                assert!(worst < 1e-4, "joint {j}: {m:?} vs {:?}", sr[j]);
            }
        }
    }

    #[test]
    fn finger_thumb_reaches_and_stays_within_its_limits() {
        let thumb = Finger::new(&THUMB, true);
        let limits = thumb_limits();
        let cmc = |flex: f64, abd: f64| thumb.delta(0, [0.0, abd.to_radians(), flex.to_radians()]);
        for (flex, abd, mcp, ip) in [(10.0, -8.0, 30.0, 20.0), (-20.0, 15.0, 5.0, 60.0), (0.0, 0.0, 55.0, -10.0)] {
            let target = thumb.tip(&[cmc(flex, abd), thumb.delta(1, thumb.hinge(1, f64::to_radians(mcp))),
                                     thumb.delta(2, thumb.hinge(2, f64::to_radians(ip)))]);
            let solved = thumb.solve(target, &limits);
            let miss = norm(sub(thumb.tip(&solved), target));
            assert!(miss < 1e-3, "{flex} {abd} {mcp} {ip}: missed by {miss}");
            assert!(within(&thumb, &solved, &limits));
        }
        let rest_tip = thumb.tip(&[IDENTITY; 3]);
        let far = add(rest_tip, scale(sub(rest_tip, thumb.joints[0].origin), 4.0));
        let solved = thumb.solve(far, &limits);
        assert!(within(&thumb, &solved, &limits));
        assert!(norm(sub(thumb.tip(&solved), far)) < norm(sub(rest_tip, far)), "closer than rest");
    }
}
