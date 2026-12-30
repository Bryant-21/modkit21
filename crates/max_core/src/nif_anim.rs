//! Embedded NIF animation: NiControllerManager sequences of NiTransformInterpolators, sampled to per-frame local
//! transforms on import. Export writes the source keys back where Max left them alone, and linear per-frame
//! quaternion keys otherwise.

use std::collections::{HashMap, HashSet};

use havok_native::animation::parsers::BonePose;
use indexmap::IndexMap;
use nif_core_native::model::{NifBlock, NifFile, NifValue};

use crate::nif_import::{Scene, array, link, member, number, point, text};
use crate::xform::{self, Tm};

/// Sampling rate of sequence tracks (Max's default and the BGS export rate).
pub const FPS: f64 = 30.0;
const CYCLE_LOOP: u64 = 0;
const CYCLE_CLAMP: u64 = 2;

/// Root prop per imported sequence (`<prefix><name>`, `#k` for a repeated name): the source's
/// interpolators and data, so export can write them back when Max didn't change the animation.
/// Deflated (hex) `{"length":s,"tracks":[[node, interpolator, data|null],...]}`: a long creature file
/// holds tens of MB of key JSON, too much for a Max user prop as text.
const KEPT_PREFIX: &str = "sequence_keys:";
/// Root prop per sequence whose Accum Root Name is not the root's name.
const ACCUM_PREFIX: &str = "sequence_accum:";
/// Relative difference within which a Max frame is the same pose (float noise of world/parent TMs).
const SAME_POSE: f64 = 2e-3;

#[cfg(test)]
pub(crate) fn is_kept_prop(key: &str) -> bool {
    key.starts_with(KEPT_PREFIX) || key.starts_with(ACCUM_PREFIX)
}

#[cfg(test)]
pub(crate) fn shown_kept(value: &str) -> String {
    inflate(value).unwrap_or_else(|| value.to_string())
}

fn sequence_key(prefix: &str, name: &str, nth: usize) -> String {
    if nth == 0 { format!("{prefix}{name}") } else { format!("{prefix}{name}#{nth}") }
}

pub struct Sequence {
    pub name: String,
    /// NIF CycleType: 0 loop, 2 clamp (the only two vanilla uses).
    pub cycle: u64,
    pub start: f64,
    pub stop: f64,
    /// NIF text keys (absolute times), "start" and "end" included.
    pub text_keys: Vec<(f64, String)>,
    pub tracks: Vec<Track>,
}

pub struct Track {
    pub node: usize,
    pub frames: Vec<Tm>,
}

impl Sequence {
    pub fn looping(&self) -> bool {
        self.cycle == CYCLE_LOOP
    }

    /// Frame `k` sits at `start + min(k / FPS, stop - start)`.
    pub fn frame_count(&self) -> usize {
        ((self.stop - self.start).max(0.0) * FPS).round() as usize + 1
    }

    fn frame_time(&self, k: usize) -> f64 {
        self.start + (k as f64 / FPS).min(self.stop - self.start)
    }
}

pub fn new_sequence(name: String, looping: bool, length: f64) -> Sequence {
    Sequence { name, cycle: if looping { CYCLE_LOOP } else { CYCLE_CLAMP }, start: 0.0, stop: length, text_keys: Vec::new(), tracks: Vec::new() }
}

fn values(value: Option<&NifValue>, dims: usize) -> [f64; 3] {
    if dims == 1 { [number(value, 0.0), 0.0, 0.0] } else { point(value) }
}

fn hermite(p0: f64, out0: f64, p1: f64, in1: f64, u: f64) -> f64 {
    let (u2, u3) = (u * u, u * u * u);
    (2.0 * u3 - 3.0 * u2 + 1.0) * p0 + (u3 - 2.0 * u2 + u) * out0 + (-2.0 * u3 + 3.0 * u2) * p1 + (u3 - u2) * in1
}

/// Kochanek-Bartels (in, out) tangents of key `i`, scaled to its neighbouring segments as Gamebryo does.
fn tbc_tangents(keys: &[NifValue], i: usize, dims: usize) -> ([f64; 3], [f64; 3]) {
    let value = |k: usize| values(member(&keys[k], "Value"), dims);
    let time = |k: usize| number(member(&keys[k], "Time"), 0.0);
    let tbc = member(&keys[i], "TBC");
    let [t, c, b] = ["t", "c", "b"].map(|k| number(tbc.and_then(|v| member(v, k)), 0.0));
    let (prev, next) = (i.saturating_sub(1), (i + 1).min(keys.len() - 1));
    let p = value(i);
    let d_prev: [f64; 3] = std::array::from_fn(|a| p[a] - value(prev)[a]);
    let d_next: [f64; 3] = std::array::from_fn(|a| value(next)[a] - p[a]);
    let (mut in_scale, mut out_scale) = (1.0, 1.0);
    if prev != i && next != i {
        let (dt_prev, dt_next) = (time(i) - time(prev), time(next) - time(i));
        if dt_prev + dt_next > 0.0 {
            in_scale = 2.0 * dt_prev / (dt_prev + dt_next);
            out_scale = 2.0 * dt_next / (dt_prev + dt_next);
        }
    }
    let tangent = |w_prev: f64, w_next: f64, scale: f64| std::array::from_fn(|a| (1.0 - t) * 0.5 * (w_prev * d_prev[a] + w_next * d_next[a]) * scale);
    (tangent((1.0 + c) * (1.0 + b), (1.0 - c) * (1.0 - b), in_scale), tangent((1.0 - c) * (1.0 + b), (1.0 + c) * (1.0 - b), out_scale))
}

fn sample_group(group: Option<&NifValue>, t: f64, dims: usize) -> Option<[f64; 3]> {
    let group = group?;
    let keys = array(member(group, "Keys"));
    let time = |k: &NifValue| number(member(k, "Time"), 0.0);
    let value = |k: &NifValue, field: &str| values(member(k, field), dims);
    let next = match keys.iter().position(|k| time(k) > t) {
        Some(0) => return Some(value(&keys[0], "Value")),
        Some(next) => next,
        None => return keys.last().map(|k| value(k, "Value")),
    };
    let i = next - 1;
    let (a, b) = (&keys[i], &keys[next]);
    let span = time(b) - time(a);
    let u = if span > 0.0 { ((t - time(a)) / span).clamp(0.0, 1.0) } else { 1.0 };
    let (p0, p1) = (value(a, "Value"), value(b, "Value"));
    Some(match number(member(group, "Interpolation"), 1.0) as u64 {
        // Gamebryo stores (in, out) tangents as Forward, Backward, pre-scaled to their segment.
        2 => {
            let (out0, in1) = (value(a, "Backward"), value(b, "Forward"));
            std::array::from_fn(|c| hermite(p0[c], out0[c], p1[c], in1[c], u))
        }
        3 => {
            let ((_, out0), (in1, _)) = (tbc_tangents(keys, i, dims), tbc_tangents(keys, next, dims));
            std::array::from_fn(|c| hermite(p0[c], out0[c], p1[c], in1[c], u))
        }
        5 => p0,
        _ => std::array::from_fn(|c| p0[c] + (p1[c] - p0[c]) * u),
    })
}

fn quat_of(value: Option<&NifValue>) -> [f64; 4] {
    match value {
        Some(NifValue::Quaternion(q)) => [q[1], q[2], q[3], q[0]].map(f64::from),
        Some(v) => [("x", 0.0), ("y", 0.0), ("z", 0.0), ("w", 1.0)].map(|(k, d)| number(member(v, k), d)),
        None => [0.0, 0.0, 0.0, 1.0],
    }
}

fn qmul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx, aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz]
}

fn slerp(a: [f64; 4], b: [f64; 4], u: f64) -> [f64; 4] {
    let mut dot: f64 = (0..4).map(|i| a[i] * b[i]).sum();
    let b = if dot < 0.0 {
        dot = -dot;
        b.map(|v| -v)
    } else {
        b
    };
    let (wa, wb) = if dot > 0.9995 {
        (1.0 - u, u)
    } else {
        let theta = dot.acos();
        (((1.0 - u) * theta).sin() / theta.sin(), (u * theta).sin() / theta.sin())
    };
    let q: [f64; 4] = std::array::from_fn(|i| wa * a[i] + wb * b[i]);
    let len = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    q.map(|v| v / len)
}

fn qconj(q: [f64; 4]) -> [f64; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn qlog(q: [f64; 4]) -> [f64; 4] {
    let theta = q[3].clamp(-1.0, 1.0).acos();
    let k = if theta.sin().abs() > 1e-9 { theta / theta.sin() } else { 1.0 };
    [q[0] * k, q[1] * k, q[2] * k, 0.0]
}

fn qexp(v: [f64; 4]) -> [f64; 4] {
    let angle = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let k = if angle > 1e-9 { angle.sin() / angle } else { 1.0 };
    [v[0] * k, v[1] * k, v[2] * k, angle.cos()]
}

/// `NiQuaternion::Slerp` as the engine computes it: a corrected nlerp that does not flip hemispheres.
fn engine_slerp(p: [f64; 4], q: [f64; 4], t: f64) -> [f64; 4] {
    let dot: f64 = (0..4).map(|i| p[i] * q[i]).sum();
    let c = (1.0 - dot * 0.82279688).powi(2) * 0.58549219;
    let ease = |u: f64| ((2.0 * u - 3.0) * (u * c) + 1.0 + c) * u;
    let k = if t > 0.5 { 1.0 - ease(1.0 - t) } else { ease(t) };
    let r: [f64; 4] = std::array::from_fn(|i| p[i] + (q[i] - p[i]) * k);
    let len = r.iter().map(|v| v * v).sum::<f64>().sqrt();
    r.map(|v| v / len)
}

/// `NiTCBRotKey::CalculateDVals`: the key's outgoing (A) and incoming (B) squad control quaternions.
fn tbc_controls(quats: &[[f64; 4]], times: &[f64], tbc: [f64; 3], i: usize) -> ([f64; 4], [f64; 4]) {
    let (prev, next) = (i.saturating_sub(1), (i + 1).min(quats.len() - 1));
    let [t, c, b] = tbc;
    let log_prev = qlog(qmul(qconj(quats[prev]), quats[i]));
    let log_next = qlog(qmul(qconj(quats[i]), quats[next]));
    let span = 1.0 / (times[next] - times[prev]);
    let blend = |scale: f64, w_prev: f64, w_next: f64| -> [f64; 4] { std::array::from_fn(|k| log_prev[k] * scale * w_prev + log_next[k] * scale * w_next) };
    let a_mix = blend((times[i] - times[prev]) * span * (1.0 - t), (1.0 + c) * (1.0 + b), (1.0 - c) * (1.0 - b));
    let b_mix = blend((times[next] - times[i]) * span * (1.0 - t), (1.0 - c) * (1.0 + b), (1.0 + c) * (1.0 - b));
    let a = qmul(quats[i], qexp(std::array::from_fn(|k| (a_mix[k] - log_next[k]) * 0.5)));
    let b = qmul(quats[i], qexp(std::array::from_fn(|k| (log_prev[k] - b_mix[k]) * 0.5)));
    (a, b)
}

/// TBC quaternion keys between `next - 1` and `next`, as `NiTCBRotKey`: every key is first moved to its
/// predecessor's hemisphere (`NiRotKey::FillDerivedVals`), then `NiQuaternion::Squad`.
fn squad_tbc(keys: &[NifValue], next: usize, u: f64) -> [f64; 4] {
    let mut quats: Vec<[f64; 4]> = keys.iter().map(|k| quat_of(member(k, "Value"))).collect();
    for i in 1..quats.len() {
        if (0..4).map(|k| quats[i - 1][k] * quats[i][k]).sum::<f64>() < 0.0 {
            quats[i] = quats[i].map(|v| -v);
        }
    }
    let times: Vec<f64> = keys.iter().map(|k| number(member(k, "Time"), 0.0)).collect();
    let tbc = |i: usize| ["t", "c", "b"].map(|f| number(member(&keys[i], "TBC").and_then(|v| member(v, f)), 0.0));
    let (a, _) = tbc_controls(&quats, &times, tbc(next - 1), next - 1);
    let (_, b) = tbc_controls(&quats, &times, tbc(next), next);
    engine_slerp(engine_slerp(quats[next - 1], quats[next], u), engine_slerp(a, b, u), 2.0 * u * (1.0 - u))
}

/// Rotation keys at `t`: XYZ Euler groups (rotate about X, then Y, then Z: matches the vanilla
/// rest poses) or quaternion keys.
fn sample_rotation(data: &NifBlock, t: f64) -> Option<[f64; 4]> {
    if number(data.get_field("Num Rotation Keys"), 0.0) == 0.0 {
        return None;
    }
    if number(data.get_field("Rotation Type"), 1.0) as u64 == 4 {
        let groups = array(data.get_field("XYZ Rotations"));
        let angles: Vec<Option<f64>> = (0..3).map(|g| sample_group(groups.get(g), t, 1).map(|v| v[0])).collect();
        if angles.iter().all(Option::is_none) {
            return None;
        }
        let about = |axis: usize| {
            let half = angles[axis].unwrap_or(0.0) / 2.0;
            let mut q = [0.0, 0.0, 0.0, half.cos()];
            q[axis] = half.sin();
            q
        };
        return Some(qmul(qmul(about(2), about(1)), about(0)));
    }
    let keys = array(data.get_field("Quaternion Keys"));
    let time = |k: &NifValue| number(member(k, "Time"), 0.0);
    let value = |k: &NifValue| quat_of(member(k, "Value"));
    let next = keys.iter().position(|k| time(k) > t);
    match next {
        Some(0) => keys.first().map(value),
        Some(n) => {
            let (a, b) = (&keys[n - 1], &keys[n]);
            let span = time(b) - time(a);
            let u = if span > 0.0 { ((t - time(a)) / span).clamp(0.0, 1.0) } else { 1.0 };
            Some(if number(data.get_field("Rotation Type"), 1.0) as u64 == 3 { squad_tbc(keys, n, u) } else { slerp(value(a), value(b), u) })
        }
        None => keys.last().map(value),
    }
}

/// FLT_MAX-ish markers mean "no pose value" in NiQuatTransform.
fn valid(v: f64) -> bool {
    v.abs() < 1e30
}

pub(crate) fn sample_transform(nif: &NifFile, interp: &nif_core_native::model::NifBlock, rest: &BonePose, t: f64) -> Tm {
    let pose = interp.get_field("Transform");
    let data = link(interp.get_field("Data")).and_then(|d| nif.get_block(d));
    let pose_t = point(pose.and_then(|p| member(p, "Translation")));
    let pose_q = quat_of(pose.and_then(|p| member(p, "Rotation")));
    let pose_s = number(pose.and_then(|p| member(p, "Scale")), f64::MAX);
    let translation = data
        .and_then(|d| sample_group(d.get_field("Translations"), t, 3))
        .or_else(|| pose_t.iter().all(|v| valid(*v)).then_some(pose_t))
        .unwrap_or(rest.t.map(f64::from));
    let rotation = data
        .and_then(|d| sample_rotation(d, t))
        .or_else(|| pose_q.iter().all(|v| valid(*v)).then_some(pose_q))
        .unwrap_or(rest.q.map(f64::from));
    let scale = data
        .and_then(|d| sample_group(d.get_field("Scales"), t, 1).map(|s| s[0]))
        .or_else(|| valid(pose_s).then_some(pose_s))
        .unwrap_or(f64::from(rest.s[0]));
    xform::from_pose(&BonePose { t: translation.map(|v| v as f32), q: rotation.map(|v| v as f32), s: [scale as f32; 3] })
}

/// Open-uniform cubic B-spline basis weights at `u` (0..1 over the curve) and the first control point.
fn bspline_weights(count: usize, u: f64) -> (usize, [f64; 4]) {
    let spans = count.saturating_sub(3).max(1);
    let x = u.clamp(0.0, 1.0) * spans as f64;
    let span = (x as usize).min(spans - 1);
    let knot = |i: usize| (i as f64 - 3.0).clamp(0.0, spans as f64);
    let k = span + 3;
    let mut n = [1.0, 0.0, 0.0, 0.0];
    for j in 1..=3usize {
        let mut saved = 0.0;
        for r in 0..j {
            let (right, left) = (knot(k + r + 1) - x, x - knot(k + 1 + r - j));
            let t = n[r] / (right + left);
            n[r] = saved + right * t;
            saved = left * t;
        }
        n[j] = saved;
    }
    (span, n)
}

fn bspline_channel(points: &[NifValue], count: usize, handle: u64, compact: Option<(f64, f64)>, dims: usize, u: f64) -> Option<[f64; 4]> {
    if handle == 0xFFFF || handle == u64::from(u32::MAX) {
        return None;
    }
    let (first, weights) = bspline_weights(count, u);
    let mut out = [0.0; 4];
    for (i, w) in weights.iter().enumerate() {
        for (d, slot) in out.iter_mut().enumerate().take(dims) {
            let raw = number(points.get(handle as usize + (first + i) * dims + d), 0.0);
            *slot += w * compact.map_or(raw, |(offset, half)| offset + raw / 32767.0 * half);
        }
    }
    Some(out)
}

fn sample_bspline(nif: &NifFile, interp: &NifBlock, rest: &BonePose, t: f64) -> Option<Tm> {
    let data = nif.get_block(link(interp.get_field("Spline Data"))?)?;
    let count = number(nif.get_block(link(interp.get_field("Basis Data"))?)?.get_field("Num Control Points"), 0.0) as usize;
    let comp = interp.type_name.contains("Comp");
    let points = array(data.get_field(if comp { "Compact Control Points" } else { "Float Control Points" }));
    let (start, stop) = (number(interp.get_field("Start Time"), 0.0), number(interp.get_field("Stop Time"), 0.0));
    let u = if stop > start { (t - start) / (stop - start) } else { 0.0 };
    let squash = |name: &str| comp.then(|| (number(interp.get_field(&format!("{name} Offset")), 0.0), number(interp.get_field(&format!("{name} Half Range")), 0.0)));
    let channel = |name: &str, dims| bspline_channel(points, count, number(interp.get_field(&format!("{name} Handle")), 65535.0) as u64, squash(name), dims, u);
    let pose = interp.get_field("Transform");
    let translation = channel("Translation", 3).map(|v| [v[0], v[1], v[2]]).or_else(|| Some(point(pose.and_then(|p| member(p, "Translation")))).filter(|p| p.iter().all(|v| valid(*v)))).unwrap_or(rest.t.map(f64::from));
    let rotation = channel("Rotation", 4).map(|[w, x, y, z]| {
        let len = (w * w + x * x + y * y + z * z).sqrt().max(1e-9);
        [x / len, y / len, z / len, w / len]
    });
    let rotation = rotation.or_else(|| Some(quat_of(pose.and_then(|p| member(p, "Rotation")))).filter(|q| q.iter().all(|v| valid(*v)))).unwrap_or(rest.q.map(f64::from));
    let scale = channel("Scale", 1).map(|v| v[0]).or_else(|| Some(number(pose.and_then(|p| member(p, "Scale")), f64::MAX)).filter(|s| valid(*s))).unwrap_or(f64::from(rest.s[0]));
    Some(xform::from_pose(&BonePose { t: translation.map(|v| v as f32), q: rotation.map(|v| v as f32), s: [scale as f32; 3] }))
}

pub(crate) const BSPLINE_TYPES: [&str; 2] = ["NiBSplineCompTransformInterpolator", "NiBSplineTransformInterpolator"];

/// The root manager's transform sequences, sampled at `FPS` onto the scene's nodes (by name); the
/// other controllers are `nif_controllers`'.
pub(crate) fn read_sequences(nif: &NifFile, scene: &mut Scene) {
    let Some(manager) = nif.blocks.iter().find(|b| b.type_name == "NiControllerManager") else { return };
    for id in array(manager.get_field("Controller Sequences")).iter().filter_map(|v| link(Some(v))) {
        let Some(block) = nif.get_block(id) else { continue };
        let mut sequence = Sequence {
            name: text(block, "Name").to_string(),
            cycle: number(block.get_field("Cycle Type"), CYCLE_CLAMP as f64) as u64,
            start: number(block.get_field("Start Time"), 0.0),
            stop: number(block.get_field("Stop Time"), 0.0),
            text_keys: Vec::new(),
            tracks: Vec::new(),
        };
        let mut kept = Vec::new();
        if let Some(keys) = link(block.get_field("Text Keys")).and_then(|k| nif.get_block(k)) {
            sequence.text_keys = array(keys.get_field("Text Keys")).iter().map(|k| (number(member(k, "Time"), 0.0), text_of_value(member(k, "Value")))).collect();
        }
        for controlled in array(block.get_field("Controlled Blocks")) {
            let node_name = text_of_value(member(controlled, "Node Name"));
            let interp = link(member(controlled, "Interpolator")).and_then(|i| nif.get_block(i));
            let controller = link(member(controlled, "Controller")).and_then(|c| nif.get_block(c));
            // Everything else on this controller (path interpolators, nodes the file lacks) rides in `nif_controllers`.
            let transform_controller = controller.is_some_and(|c| matches!(c.type_name.as_str(), "NiMultiTargetTransformController" | "NiTransformController"));
            let Some(interp) = interp.filter(|i| transform_controller && (i.type_name == "NiTransformInterpolator" || BSPLINE_TYPES.contains(&i.type_name.as_str()))) else { continue };
            let Some(node) = scene.nodes.iter().position(|n| n.name == node_name) else { continue };
            let rest = xform::to_pose(&scene.nodes[node].local);
            let frames = (0..sequence.frame_count())
                .map(|k| {
                    let t = sequence.frame_time(k);
                    if BSPLINE_TYPES.contains(&interp.type_name.as_str()) { sample_bspline(nif, interp, &rest, t).unwrap_or(scene.nodes[node].local) } else { sample_transform(nif, interp, &rest, t) }
                })
                .collect();
            sequence.tracks.push(Track { node, frames });
            if BSPLINE_TYPES.contains(&interp.type_name.as_str()) {
                continue;
            }
            let mut pose = interp.clone();
            pose.fields.shift_remove("Data");
            let data = link(interp.get_field("Data")).and_then(|d| nif.get_block(d)).map_or("null".to_string(), crate::nif_extra::encode);
            let name = serde_json::to_string(&node_name).expect("strings serialize");
            kept.push(format!("[{name},{},{data}]", crate::nif_extra::encode(&pose)));
        }
        let nth = scene.sequences.iter().filter(|s| s.name == sequence.name).count();
        let root_name = scene.nodes[0].name.clone();
        let accum = text_of_value(block.get_field("Accum Root Name"));
        let root = &mut scene.nodes[0];
        kept.sort();
        root.props.push((sequence_key(KEPT_PREFIX, &sequence.name, nth), deflate(&format!("{{\"length\":{},\"tracks\":[{}]}}", sequence.stop - sequence.start, kept.join(",")))));
        if accum != root_name {
            root.props.push((sequence_key(ACCUM_PREFIX, &sequence.name, nth), accum));
        }
        scene.sequences.push(sequence);
    }
}

fn text_of_value(value: Option<&NifValue>) -> String {
    match value {
        Some(NifValue::String(s) | NifValue::Char(s)) => s.clone(),
        _ => String::new(),
    }
}

fn st<const N: usize>(entries: [(&str, NifValue); N]) -> NifValue {
    NifValue::Struct(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<IndexMap<_, _>>())
}

fn xyz(v: [f64; 3]) -> NifValue {
    st([("x", NifValue::Float(v[0])), ("y", NifValue::Float(v[1])), ("z", NifValue::Float(v[2]))])
}

fn wxyz(q: [f64; 4]) -> NifValue {
    st([("w", NifValue::Float(q[3])), ("x", NifValue::Float(q[0])), ("y", NifValue::Float(q[1])), ("z", NifValue::Float(q[2]))])
}

fn key_group(keys: Vec<NifValue>) -> NifValue {
    if keys.is_empty() {
        return st([("Num Keys", NifValue::UInt(0)), ("Keys", NifValue::Array(keys))]);
    }
    st([("Num Keys", NifValue::UInt(keys.len() as u64)), ("Interpolation", NifValue::UInt(1)), ("Keys", NifValue::Array(keys))])
}

/// Interpolator + data for one track: channels that never change are the interpolator's pose value
/// (as vanilla); the rest are linear keys, one per frame.
fn write_track(nif: &mut NifFile, sequence: &Sequence, track: &Track) -> usize {
    let interp = nif.add_block("NiTransformInterpolator", None);
    let data = nif.add_block("NiTransformData", None);
    let times: Vec<f64> = (0..track.frames.len()).map(|k| sequence.frame_time(k) - sequence.start).collect();
    fill_track(nif, interp, data, &track.frames, &times);
    interp
}

pub(crate) fn fill_track(nif: &mut NifFile, interp: usize, data: usize, frames: &[Tm], times: &[f64]) {
    let mut poses: Vec<BonePose> = frames.iter().map(xform::to_pose).collect();
    for i in 1..poses.len() {
        if (0..4).map(|k| poses[i].q[k] * poses[i - 1].q[k]).sum::<f32>() < 0.0 {
            poses[i].q = poses[i].q.map(|v| -v);
        }
    }
    let first = &poses[0];
    let moves_t = poses.iter().any(|p| (0..3).any(|k| (p.t[k] - first.t[k]).abs() > 1e-4));
    let moves_q = poses.iter().any(|p| (0..4).map(|k| p.q[k] * first.q[k]).sum::<f32>().abs() < 1.0 - 1e-7);
    let moves_s = poses.iter().any(|p| (p.s[0] - first.s[0]).abs() > 1e-5);
    let time = |k: usize| NifValue::Float(times[k]);
    let unset = -f64::from(f32::MAX);
    let keys = |moves: bool, value: &dyn Fn(&BonePose) -> NifValue| {
        if moves { poses.iter().enumerate().map(|(k, p)| st([("Time", time(k)), ("Value", value(p))])).collect() } else { Vec::new() }
    };
    let translations = keys(moves_t, &|p| xyz(p.t.map(f64::from)));
    let rotations = keys(moves_q, &|p| wxyz(p.q.map(f64::from)));
    let scales = keys(moves_s, &|p| NifValue::Float(f64::from(p.s[0])));
    nif.blocks[interp].set_field(
        "Transform",
        st([
            ("Translation", xyz(if moves_t { [unset; 3] } else { first.t.map(f64::from) })),
            ("Rotation", wxyz(if moves_q { [unset; 4] } else { first.q.map(f64::from) })),
            ("Scale", NifValue::Float(if moves_s { unset } else { f64::from(first.s[0]) })),
        ]),
    );
    nif.blocks[interp].set_field("Data", NifValue::Ref(data as i32));
    let b = &mut nif.blocks[data];
    b.set_field("Num Rotation Keys", NifValue::UInt(rotations.len() as u64));
    if !rotations.is_empty() {
        b.set_field("Rotation Type", NifValue::UInt(1));
    }
    b.set_field("Quaternion Keys", NifValue::Array(rotations));
    b.set_field("Translations", key_group(translations));
    b.set_field("Scales", key_group(scales));
}

fn deflate(text: &str) -> String {
    use std::io::Write;
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(text.as_bytes()).expect("writing to a Vec cannot fail");
    encoder.finish().expect("writing to a Vec cannot fail").iter().map(|b| format!("{b:02x}")).collect()
}

fn inflate(hex: &str) -> Option<String> {
    use std::io::Read;
    let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect::<Option<_>>()?;
    let mut text = String::new();
    flate2::read::DeflateDecoder::new(&bytes[..]).read_to_string(&mut text).ok()?;
    Some(text)
}

struct KeptTrack {
    interpolator: IndexMap<String, NifValue>,
    data: Option<IndexMap<String, NifValue>>,
}

struct KeptSequence {
    length: f64,
    /// A vanilla sequence can animate one name twice, so several per node name.
    tracks: HashMap<String, Vec<KeptTrack>>,
}

fn kept_sequence(root: &crate::nif_import::SceneNode, name: &str, nth: usize) -> Option<KeptSequence> {
    let key = sequence_key(KEPT_PREFIX, name, nth);
    let value: serde_json::Value = serde_json::from_str(&inflate(&root.props.iter().find(|(k, _)| *k == key)?.1)?).ok()?;
    let mut tracks: HashMap<String, Vec<KeptTrack>> = HashMap::new();
    for t in value["tracks"].as_array()? {
        let interpolator = crate::nif_extra::decode(&t[1].to_string())?;
        let data = crate::nif_extra::decode(&t[2].to_string());
        tracks.entry(t[0].as_str()?.to_string()).or_default().push(KeptTrack { interpolator, data });
    }
    Some(KeptSequence { length: value["length"].as_f64()?, tracks })
}

fn same_pose(a: &Tm, b: &Tm) -> bool {
    (0..4).all(|r| (0..3).all(|c| (a[r][c] - b[r][c]).abs() <= SAME_POSE * (1.0 + a[r][c].abs())))
}

/// Whether the track's frames are what the source keys evaluate to, i.e. Max left this track alone.
fn keys_unchanged(kept: &KeptTrack, sequence: &Sequence, track: &Track, rest: &BonePose) -> bool {
    let mut blocks = NifFile::new("fo4");
    let data = kept.data.clone().map(|fields| blocks.add_block("NiTransformData", Some(fields)));
    let interpolator = blocks.add_block("NiTransformInterpolator", Some(kept.interpolator.clone()));
    if let Some(data) = data {
        blocks.blocks[interpolator].set_field("Data", NifValue::Ref(data as i32));
    }
    track.frames.iter().enumerate().all(|(k, frame)| same_pose(frame, &sample_transform(&blocks, &blocks.blocks[interpolator], rest, sequence.frame_time(k))))
}

fn write_kept_track(nif: &mut NifFile, kept: &KeptTrack) -> usize {
    let interpolator = nif.add_block("NiTransformInterpolator", Some(kept.interpolator.clone()));
    if let Some(fields) = &kept.data {
        let data = nif.add_block("NiTransformData", Some(fields.clone()));
        nif.blocks[interpolator].set_field("Data", NifValue::Ref(data as i32));
    }
    interpolator
}

/// Blocks written before the root's children; their node references are filled by `finish`.
pub(crate) struct Controllers {
    controller: usize,
    palette: usize,
    targets: Vec<usize>,
}

fn controller_defaults(nif: &mut NifFile, block: usize, flags: u64, next: i32) {
    let b = &mut nif.blocks[block];
    b.set_field("Next Controller", NifValue::Ref(next));
    b.set_field("Flags", NifValue::UInt(flags));
    b.set_field("Frequency", NifValue::Float(1.0));
    b.set_field("Phase", NifValue::Float(0.0));
    // FLT_MAX / -FLT_MAX: no fixed range, the sequences carry it.
    b.set_field("Start Time", NifValue::Float(f64::from(f32::MAX)));
    b.set_field("Stop Time", NifValue::Float(-f64::from(f32::MAX)));
    b.set_field("Target", NifValue::Ref(0));
}

/// Vanilla door layout: root Controller -> NiControllerManager -> NiMultiTargetTransformController;
/// each NiControllerSequence followed by its interpolators/data and text keys; then the palette.
pub(crate) fn write(nif: &mut NifFile, scene: &Scene) -> Option<Controllers> {
    if scene.sequences.is_empty() {
        return None;
    }
    let manager = nif.add_block("NiControllerManager", None);
    let controller = nif.add_block("NiMultiTargetTransformController", None);
    controller_defaults(nif, manager, 76, controller as i32);
    controller_defaults(nif, controller, 108, -1);
    nif.blocks[manager].set_field("Cumulative", NifValue::UInt(0));
    let kept: Vec<Option<KeptSequence>> = scene.sequences.iter().enumerate().map(|(s, q)| kept_sequence(&scene.nodes[0], &q.name, scene.sequences[..s].iter().filter(|o| o.name == q.name).count())).collect();
    // Each sequence's tracks with the source keys they still match; Max keys a node animated anywhere
    // in every sequence, so a constant track where the source had none is dropped.
    let plans: Vec<Vec<(&Track, Option<&KeptTrack>)>> = scene
        .sequences
        .iter()
        .zip(&kept)
        .map(|(sequence, kept)| {
            let mut tracks: Vec<&Track> = sequence.tracks.iter().collect();
            tracks.sort_by_key(|t| t.node);
            tracks
                .into_iter()
                .filter_map(|track| {
                    let Some(kept) = kept else { return Some((track, None)) };
                    let unchanged = (kept.length - (sequence.stop - sequence.start)).abs() < 1e-4;
                    match kept.tracks.get(&scene.nodes[track.node].name) {
                        Some(keys) => Some((track, keys.iter().find(|keys| unchanged && keys_unchanged(keys, sequence, track, &xform::to_pose(&scene.nodes[track.node].local))))),
                        // shortcut: a hold keyed by hand at one pose over a whole imported sequence is dropped too; only a new sequence keeps one.
                        None if track.frames.iter().all(|f| same_pose(&track.frames[0], f)) => None,
                        None => Some((track, None)),
                    }
                })
                .collect()
        })
        .collect();
    // Scene nodes are in block order (both depth-first), which is the order the targets, palette
    // and controlled blocks must follow.
    let mut targets: Vec<usize> = plans.iter().flatten().map(|(t, _)| t.node).collect();
    targets.sort_unstable();
    targets.dedup();
    let mut sequences = Vec::new();
    for (s, (sequence, plan)) in scene.sequences.iter().zip(&plans).enumerate() {
        let id = nif.add_block("NiControllerSequence", None);
        sequences.push(id);
        let mut controlled = Vec::new();
        for &(track, keys) in plan {
            let interp = match keys {
                Some(keys) => write_kept_track(nif, keys),
                None => write_track(nif, sequence, track),
            };
            controlled.push(st([
                ("Interpolator", NifValue::Ref(interp as i32)),
                ("Controller", NifValue::Ref(controller as i32)),
                ("Priority", NifValue::UInt(0)),
                ("Node Name", NifValue::String(scene.nodes[track.node].name.clone())),
                ("Property Type", NifValue::Null),
                ("Controller Type", NifValue::String("NiTransformController".into())),
                ("Controller ID", NifValue::Null),
                ("Interpolator ID", NifValue::Null),
            ]));
        }
        let keys = nif.add_block("NiTextKeyExtraData", None);
        let text_keys: Vec<NifValue> = sequence.text_keys.iter().map(|(t, v)| st([("Time", NifValue::Float(t - sequence.start)), ("Value", NifValue::String(v.clone()))])).collect();
        nif.blocks[keys].set_field("Name", NifValue::String(String::new()));
        nif.blocks[keys].set_field("Num Text Keys", NifValue::UInt(text_keys.len() as u64));
        nif.blocks[keys].set_field("Text Keys", NifValue::Array(text_keys));
        let b = &mut nif.blocks[id];
        b.set_field("Name", NifValue::String(sequence.name.clone()));
        b.set_field("Num Controlled Blocks", NifValue::UInt(controlled.len() as u64));
        b.set_field("Array Grow By", NifValue::UInt(1));
        b.set_field("Controlled Blocks", NifValue::Array(controlled));
        b.set_field("Weight", NifValue::Float(1.0));
        b.set_field("Text Keys", NifValue::Ref(keys as i32));
        b.set_field("Cycle Type", NifValue::UInt(sequence.cycle));
        b.set_field("Frequency", NifValue::Float(1.0));
        b.set_field("Start Time", NifValue::Float(0.0));
        b.set_field("Stop Time", NifValue::Float(sequence.stop - sequence.start));
        b.set_field("Manager", NifValue::Ref(manager as i32));
        let nth = scene.sequences[..s].iter().filter(|o| o.name == sequence.name).count();
        let accum_key = sequence_key(ACCUM_PREFIX, &sequence.name, nth);
        let accum = scene.nodes[0].props.iter().find(|(k, _)| *k == accum_key).map_or(scene.nodes[0].name.as_str(), |(_, v)| v.as_str());
        b.set_field("Accum Root Name", NifValue::String(accum.to_string()));
        b.set_field("Num Anim Note Arrays", NifValue::UInt(0));
        b.set_field("Anim Note Arrays", NifValue::Array(Vec::new()));
    }
    let palette = nif.add_block("NiDefaultAVObjectPalette", None);
    let b = &mut nif.blocks[manager];
    b.set_field("Num Controller Sequences", NifValue::UInt(sequences.len() as u64));
    b.set_field("Controller Sequences", NifValue::Array(sequences.iter().map(|&s| NifValue::Ref(s as i32)).collect()));
    b.set_field("Object Palette", NifValue::Ref(palette as i32));
    nif.blocks[0].set_field("Controller", NifValue::Ref(manager as i32));
    Some(Controllers { controller, palette, targets })
}

/// Fills the controller's targets and the palette once every scene node has its block. The engine
/// replaces the root on load, so its target slot stays empty. Vanilla's
/// palette is a name map: every node but the root, one entry per name (hash order, not reproduced).
pub(crate) fn finish(nif: &mut NifFile, scene: &Scene, controllers: &Controllers, blocks: &[Option<usize>]) {
    let animated: Vec<(usize, usize)> = controllers.targets.iter().filter_map(|&n| Some((n, blocks[n]?))).collect();
    let targets: Vec<NifValue> = animated.iter().map(|&(_, b)| NifValue::Ref(if b == 0 { -1 } else { b as i32 })).collect();
    nif.blocks[controllers.controller].set_field("Num Extra Targets", NifValue::UInt(targets.len() as u64));
    nif.blocks[controllers.controller].set_field("Extra Targets", NifValue::Array(targets));
    let mut seen = HashSet::new();
    let objects: Vec<NifValue> = scene.nodes.iter().zip(blocks).skip(1).filter_map(|(n, b)| Some((n, (*b)?))).filter(|(n, _)| seen.insert(n.name.as_str())).map(|(n, b)| st([("Name", NifValue::String(n.name.clone())), ("AV Object", NifValue::Ref(b as i32))])).collect();
    let b = &mut nif.blocks[controllers.palette];
    b.set_field("Scene", NifValue::Ref(0));
    b.set_field("Num Objs", NifValue::UInt(objects.len() as u64));
    b.set_field("Objs", NifValue::Array(objects));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bspline_channel_decompresses_and_skips_unset_handles() {
        let points: Vec<NifValue> = [32767, 32767, 32767, 32767].map(NifValue::Int).to_vec();
        assert_eq!(bspline_channel(&points, 4, 0xFFFF, None, 1, 0.5), None);
        let value = bspline_channel(&points, 4, 0, Some((1.0, 2.0)), 1, 0.5).unwrap();
        assert!((value[0] - 3.0).abs() < 1e-9, "{value:?}");
    }

    use crate::nif_export::write_scene;
    use crate::nif_import::read_scene;

    fn animated_files(dir: &std::path::Path, limit: usize, out: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort();
        let mut found = 0;
        for path in entries {
            if path.is_dir() {
                animated_files(&path, limit, out);
            } else if found < limit && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif")) && std::fs::read(&path).is_ok_and(|b| b.windows(19).any(|w| w == b"NiControllerManager")) {
                out.push(path);
                found += 1;
            }
        }
    }

    fn sequences(nif: &NifFile) -> Vec<&nif_core_native::model::NifBlock> {
        nif.blocks.iter().filter(|b| b.type_name == "NiControllerSequence").collect()
    }

    fn tracks(nif: &NifFile, sequence: &nif_core_native::model::NifBlock) -> Vec<(String, u64, Option<NifValue>, Vec<(String, NifValue)>)> {
        let mut out: Vec<_> = array(sequence.get_field("Controlled Blocks"))
            .iter()
            .filter_map(|entry| {
                let interp = nif.get_block(link(member(entry, "Interpolator"))?).filter(|i| i.type_name == "NiTransformInterpolator")?;
                let data = link(interp.get_field("Data")).and_then(|d| nif.get_block(d));
                let fields = data.map_or(Vec::new(), |d| d.fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
                Some((text_of_value(member(entry, "Node Name")), number(member(entry, "Priority"), 0.0) as u64, interp.get_field("Transform").cloned(), fields))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    #[test]
    fn source_keys_and_accum_root_come_back_block_for_block_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let meshes = std::path::Path::new(&root).join("Meshes");
        let mut files = Vec::new();
        for dir in ["Actors/Sentrybot", "Actors/Deathclaw", "Actors/Protectron", "Architecture/buildings/doors", "SetDressing/doors"] {
            animated_files(&meshes.join(dir), 3, &mut files);
        }
        assert!(files.len() >= 4, "corpus missing under {}", meshes.display());
        let (mut other_accum, mut euler) = (0, 0);
        for file in &files {
            let bytes = std::fs::read(file).unwrap();
            let (written, _) = write_scene(&read_scene(&bytes, "").unwrap()).unwrap();
            let (a, b) = (NifFile::from_bytes(&bytes, None).unwrap(), NifFile::from_bytes(&written, None).unwrap());
            let (sa, sb) = (sequences(&a), sequences(&b));
            assert_eq!(sa.len(), sb.len(), "{}", file.display());
            let palette = |n: &NifFile| -> HashSet<String> {
                let p = n.blocks.iter().find(|b| b.type_name == "NiDefaultAVObjectPalette").expect("a palette");
                array(p.get_field("Objs")).iter().map(|o| text_of_value(member(o, "Name"))).collect()
            };
            let (pa, pb) = (palette(&a), palette(&b));
            let root_name = text(&a.blocks[0], "Name").to_string();
            assert!(pa.iter().all(|n| *n == root_name || pb.contains(n)) , "{}: palette {pa:?} vs {pb:?}", file.display());
            for (x, y) in sa.iter().zip(&sb) {
                let accum = text_of_value(x.get_field("Accum Root Name"));
                assert_eq!(accum, text_of_value(y.get_field("Accum Root Name")), "{}", file.display());
                other_accum += usize::from(accum != text(&a.blocks[0], "Name"));
                let (ta, tb) = (tracks(&a, x), tracks(&b, y));
                assert_eq!(ta.len(), tb.len(), "{}", file.display());
                for (p, q) in ta.iter().zip(&tb) {
                    assert_eq!(p, q, "{} {}", file.display(), p.0);
                    euler += usize::from(p.3.iter().any(|(k, v)| k == "Rotation Type" && *v == NifValue::UInt(4)));
                }
            }
        }
        assert!(other_accum > 0 && euler > 0, "the sample must cover both: accum {other_accum}, euler {euler}");
    }

    fn door() -> Option<Scene> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        let mut files = Vec::new();
        animated_files(&std::path::Path::new(&root).join("Meshes/Architecture/buildings/doors"), 8, &mut files);
        files.iter().filter_map(|f| read_scene(&std::fs::read(f).ok()?, "").ok()).find(|s| s.sequences.len() >= 2 && s.sequences[0].tracks.len() >= 2)
    }

    #[test]
    fn a_constant_track_the_source_lacks_is_dropped_and_an_edited_one_is_written() {
        let Some(mut scene) = door() else { return };
        let held = scene.sequences[0].tracks[0].node;
        scene.sequences[1].tracks.retain(|t| t.node != held);
        let count = scene.sequences[1].frame_count();
        scene.sequences[1].tracks.push(Track { node: held, frames: vec![scene.nodes[held].local; count] });
        let key = sequence_key(KEPT_PREFIX, &scene.sequences[1].name.clone(), 0);
        let held_name = scene.nodes[held].name.clone();
        let root = &mut scene.nodes[0];
        let (_, prop) = root.props.iter_mut().find(|(k, _)| *k == key).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&inflate(prop).unwrap()).unwrap();
        value["tracks"].as_array_mut().unwrap().retain(|t| t[0].as_str() != Some(held_name.as_str()));
        *prop = deflate(&value.to_string());
        let frames = &mut scene.sequences[0].tracks[1].frames;
        frames.last_mut().unwrap()[3][0] += 5.0;
        let (edited_node, edited_last) = (scene.sequences[0].tracks[1].node, scene.sequences[0].tracks[1].frames.last().unwrap()[3][0]);
        let (written, _) = write_scene(&scene).unwrap();
        let back = read_scene(&written, "").unwrap();
        assert!(back.sequences[1].tracks.iter().all(|t| t.node != held), "the constant track is gone");
        let track = back.sequences[0].tracks.iter().find(|t| t.node == edited_node).unwrap();
        assert!((track.frames.last().unwrap()[3][0] - edited_last).abs() < 1e-3);
    }

    #[test]
    fn tbc_squad_hits_its_keys_and_matches_shoemake_for_zero_tcb() {
        let key = |t: f64, q: [f64; 4]| {
            st([
                ("Time", NifValue::Float(t)),
                ("Value", wxyz(q)),
                ("TBC", st([("t", NifValue::Float(0.0)), ("c", NifValue::Float(0.0)), ("b", NifValue::Float(0.0))])),
            ])
        };
        let axis_angle = |a: f64| [0.0, 0.0, (a / 2.0).sin(), (a / 2.0).cos()];
        let keys = vec![key(0.0, axis_angle(0.0)), key(1.0, axis_angle(1.0)), key(2.0, axis_angle(1.6)), key(3.0, axis_angle(1.0))];
        let (a, b) = (axis_angle(1.0), axis_angle(1.6));
        for (u, expected) in [(0.0, a), (1.0, b)] {
            let q = squad_tbc(&keys, 2, u);
            assert!((0..4).all(|i| (q[i] - expected[i]).abs() < 1e-9), "{q:?}");
        }
        // About one axis with symmetric neighbours, A and B and so the midpoint lie on that axis.
        let mid = squad_tbc(&keys, 2, 0.5);
        assert!(mid[0].abs() < 1e-9 && mid[1].abs() < 1e-9 && ((mid.iter().map(|v| v * v).sum::<f64>()) - 1.0).abs() < 1e-9);
    }
}
