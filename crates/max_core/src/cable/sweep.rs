//! Shapes swept along a cable's centreline. Cross-sections lie in the frame's (normal, binormal) plane, the normal
//! starting as "up" (against gravity) and carried along without twist, so a flat cable lies flat. Tubes keep one
//! vertex ring per path point (no seam split); u wraps through its own uv column so subdivision stays clean.

use super::{
    hash01, CableMesh, CableParams, Path, PATTERN_FLEX, PATTERN_FOIL, PATTERN_SEAM, PROFILE_CHAIN, PROFILE_COILED, PROFILE_DUCT,
    PROFILE_FLAT, PROFILE_STRANDS,
};
use crate::knurl;
use crate::wrap::v3::*;

use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, TAU};

type Frame = (V3, V3, V3);

fn segment_dirs(pts: &[V3], closed: bool, i: usize) -> (Option<V3>, Option<V3>) {
    let m = pts.len();
    let dir = |a: V3, b: V3| (length(sub(b, a)) > 1e-12).then(|| normalize(sub(b, a)));
    let into = if i > 0 { dir(pts[i - 1], pts[i]) } else if closed { dir(pts[m - 1], pts[0]) } else { None };
    let out = if i + 1 < m { dir(pts[i], pts[i + 1]) } else if closed { dir(pts[i], pts[0]) } else { None };
    (into, out)
}

/// The bisector of the segments at each point, so a ring at a corner lies in its mitre plane.
fn tangents(pts: &[V3], closed: bool) -> Vec<V3> {
    (0..pts.len())
        .map(|i| match segment_dirs(pts, closed, i) {
            (Some(a), Some(b)) if length(add(a, b)) > 1e-9 => normalize(add(a, b)),
            (_, Some(b)) => b,
            (Some(a), None) => a,
            (None, None) => [0.0, 0.0, 1.0],
        })
        .collect()
}

/// Per point where the path turns: the in-plane direction of the turn and how much to stretch a ring along it
/// (1 / cos of half the turn, less 1), so a swept shape keeps its size through a corner.
fn mitres(pts: &[V3], closed: bool) -> Vec<Option<(V3, f64)>> {
    (0..pts.len())
        .map(|i| match segment_dirs(pts, closed, i) {
            (Some(a), Some(b)) if dot(a, b) < 0.9999 && length(add(a, b)) > 1e-9 => {
                let cos_half = dot(normalize(add(a, b)), b).max(0.25);
                Some((normalize(sub(b, a)), 1.0 / cos_half - 1.0))
            }
            _ => None,
        })
        .collect()
}

fn any_perpendicular(t: V3) -> V3 {
    normalize(cross(t, if t[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }))
}

/// Tangent, normal and binormal (t x n) per point; the normal starts toward `up` and is carried by double
/// reflection (rotation-minimising frames).
fn frames(pts: &[V3], closed: bool, up: V3) -> Vec<Frame> {
    let t = tangents(pts, closed);
    let mut n0 = sub(up, scale(t[0], dot(up, t[0])));
    n0 = if length(n0) < 1e-6 { any_perpendicular(t[0]) } else { normalize(n0) };
    let mut out = vec![(t[0], n0, cross(t[0], n0))];
    for i in 0..pts.len() - 1 {
        let (ti, ri, _) = out[i];
        let v1 = sub(pts[i + 1], pts[i]);
        let c1 = dot(v1, v1);
        let r = if c1 < 1e-20 {
            ri
        } else {
            let rl = sub(ri, scale(v1, 2.0 * dot(v1, ri) / c1));
            let tl = sub(ti, scale(v1, 2.0 * dot(v1, ti) / c1));
            let v2 = sub(t[i + 1], tl);
            let c2 = dot(v2, v2);
            if c2 < 1e-20 { rl } else { sub(rl, scale(v2, 2.0 * dot(v2, rl) / c2)) }
        };
        let r = sub(r, scale(t[i + 1], dot(r, t[i + 1])));
        let r = if length(r) < 1e-9 { any_perpendicular(t[i + 1]) } else { normalize(r) };
        out.push((t[i + 1], r, cross(t[i + 1], r)));
    }
    out
}

fn arcs(pts: &[V3], closed: bool) -> (Vec<f64>, f64) {
    let mut arc = vec![0.0; pts.len()];
    for i in 1..pts.len() {
        arc[i] = arc[i - 1] + length(sub(pts[i], pts[i - 1]));
    }
    let last = *arc.last().unwrap_or(&0.0);
    let total = if closed && pts.len() > 1 { last + length(sub(pts[0], pts[pts.len() - 1])) } else { last };
    (arc, total)
}

fn sample(pts: &[V3], arc: &[f64], total: f64, closed: bool, s: f64) -> V3 {
    let m = pts.len();
    let s = if closed { s.rem_euclid(total) } else { s.clamp(0.0, total) };
    let i = arc.partition_point(|&a| a <= s).saturating_sub(1).min(m - 1);
    let (a, b, len) = if i + 1 < m {
        (pts[i], pts[i + 1], arc[i + 1] - arc[i])
    } else if closed {
        (pts[m - 1], pts[0], total - arc[m - 1])
    } else {
        return pts[m - 1];
    };
    if len < 1e-12 { a } else { lerp(a, b, (s - arc[i]) / len) }
}

fn uniform(pts: &[V3], closed: bool, step: f64) -> Vec<V3> {
    let (arc, total) = arcs(pts, closed);
    let count = ((total / step.max(1e-9)).ceil() as usize).clamp(1, 200_000);
    let ks = if closed { 0..count } else { 0..count + 1 };
    ks.map(|k| sample(pts, &arc, total, closed, total * k as f64 / count as f64)).collect()
}

/// Points every `step` along the path, evenly spread between the ends and the corners (turns over 20 degrees),
/// which are kept so mitres stay sharp.
fn resample(path: &Path, step: f64) -> Path {
    let (pts, closed, m) = (&path.pts, path.closed, path.pts.len());
    let cos_corner = 20f64.to_radians().cos();
    let mut breaks: Vec<usize> = (0..m)
        .filter(|&i| matches!(segment_dirs(pts, closed, i), (Some(a), Some(b)) if dot(a, b) < cos_corner))
        .collect();
    if closed && breaks.is_empty() {
        return Path { pts: uniform(pts, true, step), closed };
    }
    if !closed {
        breaks.insert(0, 0);
        breaks.push(m - 1);
        breaks.dedup();
    }
    let pieces = if closed { breaks.len() } else { breaks.len() - 1 };
    let mut out = Vec::new();
    for k in 0..pieces {
        let (a, b) = (breaks[k], breaks[(k + 1) % breaks.len()]);
        let mut piece = vec![pts[a]];
        let mut i = a;
        loop {
            i = (i + 1) % m;
            piece.push(pts[i]);
            if i == b {
                break;
            }
        }
        let even = uniform(&piece, false, step);
        out.extend_from_slice(&even[..even.len() - 1]);
    }
    if !closed {
        out.push(pts[m - 1]);
    }
    Path { pts: out, closed }
}

/// Keeps a point each time the path has turned `max_angle` radians since the last one kept; ends always kept.
fn reduce(path: &Path, max_angle: f64) -> Path {
    let pts = &path.pts;
    let m = pts.len();
    if m <= 2 {
        return Path { pts: pts.clone(), closed: path.closed };
    }
    let mut out = vec![pts[0]];
    let mut turned = 0.0;
    for i in 1..m - 1 {
        let d0 = normalize(sub(pts[i], pts[i - 1]));
        let d1 = normalize(sub(pts[i + 1], pts[i]));
        turned += dot(d0, d1).clamp(-1.0, 1.0).acos();
        if turned >= max_angle {
            out.push(pts[i]);
            turned = 0.0;
        }
    }
    out.push(pts[m - 1]);
    Path { pts: out, closed: path.closed }
}

/// `sides` points counter-clockwise from the normal toward the binormal.
fn circle(r: f64, sides: usize) -> Vec<[f64; 2]> {
    (0..sides).map(|j| {
        let a = TAU * j as f64 / sides as f64;
        [r * a.cos(), r * a.sin()]
    })
    .collect()
}

/// A rectangle `w` across the binormal and `h` along the normal with corners of radius `r` (a flat cable: `r` =
/// h / 2), counter-clockwise from the normal toward the binormal. `sides` / 4 segments per round corner (a sharp
/// corner is one point); the straight sides split to the corners' spacing when `split` (so a curved knurl does not
/// bow them), else one edge each.
fn rounded_rect(w: f64, h: f64, r: f64, sides: usize, split: bool) -> Vec<[f64; 2]> {
    let (hw, hh) = (0.5 * w, 0.5 * h);
    let r = r.clamp(0.0, hw.min(hh));
    let sharp = r < 1e-9;
    let q = (sides / 4).max(1);
    let spacing = 0.5 * PI * r / q as f64;
    let centres = [[hh - r, hw - r], [r - hh, hw - r], [r - hh, r - hw], [hh - r, r - hw]];
    let mut out = Vec::new();
    for (k, c) in centres.iter().enumerate() {
        // The side into corner k runs along the direction its arc starts from.
        let a0 = 0.5 * PI * k as f64;
        let d = [a0.cos(), a0.sin()];
        let prev = centres[(k + 3) % 4];
        let (from, to) = ([prev[0] + r * d[0], prev[1] + r * d[1]], [c[0] + r * d[0], c[1] + r * d[1]]);
        let len = (to[0] - from[0]).hypot(to[1] - from[1]);
        let segs = if split && !sharp { ((len / spacing).round() as usize).max(1) } else { 1 };
        for j in 1..segs {
            let t = j as f64 / segs as f64;
            out.push([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]);
        }
        if sharp {
            out.push(*c);
            continue;
        }
        // Each arc ends on the point the next side starts from; a side of no length shares its arc's start.
        for j in usize::from(len < 1e-9)..=q {
            let a = a0 + 0.5 * PI * j as f64 / q as f64;
            out.push([c[0] + r * a.cos(), c[1] + r * a.sin()]);
        }
    }
    out
}

fn perimeter(ring: &[[f64; 2]]) -> f64 {
    (0..ring.len()).map(|j| {
        let (a, b) = (ring[j], ring[(j + 1) % ring.len()]);
        ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
    })
    .sum()
}

fn tube(mesh: &mut CableMesh, pts: &[V3], closed: bool, fr: &[Frame], ring: &[[f64; 2]], smoothing: u32) {
    let (k, m) = (ring.len(), pts.len());
    if k < 3 || m < 2 {
        return;
    }
    let girth = perimeter(ring).max(1e-9);
    let (arc, total) = arcs(pts, closed);
    let base = mesh.points.len() as u32;
    for (c, &(_, n, b)) in pts.iter().zip(fr) {
        for q in ring {
            mesh.point(add(*c, add(scale(n, q[0]), scale(b, q[1]))));
        }
    }
    let mut us = vec![0.0];
    for j in 0..k {
        let (a, b) = (ring[j], ring[(j + 1) % k]);
        us.push(us[j] + ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt() / girth);
    }
    for (i, mitre) in mitres(pts, closed).into_iter().enumerate() {
        if let Some((bend, stretch)) = mitre {
            for j in 0..k {
                let at = base as usize + i * k + j;
                let off = sub(mesh.points[at].map(f64::from), pts[i]);
                mesh.points[at] = add(pts[i], add(off, scale(bend, dot(off, bend) * stretch))).map(|c| c as f32);
            }
        }
    }
    let ubase = mesh.uvs.len() as u32;
    let rows = if closed { m + 1 } else { m };
    for row in 0..rows {
        let v = if row < m { arc[row] } else { total } / girth;
        for u in &us {
            mesh.uv(*u, v);
        }
    }
    let (k32, row) = (k as u32, k as u32 + 1);
    for i in 0..if closed { m } else { m - 1 } {
        let (i0, i1) = (i as u32, ((i + 1) % m) as u32);
        for j in 0..k32 {
            let j1 = (j + 1) % k32;
            let verts = vec![base + i0 * k32 + j, base + i0 * k32 + j1, base + i1 * k32 + j1, base + i1 * k32 + j];
            let r0 = ubase + i as u32 * row;
            let uvs = vec![r0 + j, r0 + j + 1, r0 + row + j + 1, r0 + row + j];
            mesh.face(verts, uvs, smoothing);
        }
    }
}

fn cap_holes(mesh: &mut CableMesh, from: usize) {
    let mut edges: HashSet<(u32, u32)> = HashSet::new();
    for f in &mesh.faces[from..] {
        for c in 0..f.len() {
            edges.insert((f[c], f[(c + 1) % f.len()]));
        }
    }
    let next: HashMap<u32, u32> = edges.iter().filter(|&&(a, b)| !edges.contains(&(b, a))).map(|&(a, b)| (a, b)).collect();
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut used: HashSet<u32> = HashSet::new();
    for start in starts {
        if used.contains(&start) {
            continue;
        }
        let mut hole = vec![start];
        used.insert(start);
        let mut at = next[&start];
        let mut closed = false;
        while hole.len() <= next.len() {
            if at == start {
                closed = true;
                break;
            }
            hole.push(at);
            used.insert(at);
            match next.get(&at) {
                Some(&n) => at = n,
                None => break,
            }
        }
        if !closed || hole.len() < 3 {
            continue;
        }
        hole.reverse();
        let p: Vec<V3> = hole.iter().map(|&i| mesh.points[i as usize].map(f64::from)).collect();
        let centre = scale(p.iter().fold([0.0; 3], |s, q| add(s, *q)), 1.0 / p.len() as f64);
        let mut normal = [0.0; 3];
        for i in 0..p.len() {
            normal = add(normal, cross(p[i], p[(i + 1) % p.len()]));
        }
        let normal = normalize(normal);
        let u_axis = any_perpendicular(normal);
        let v_axis = cross(normal, u_axis);
        let reach = p.iter().map(|q| length(sub(*q, centre))).fold(1e-9, f64::max);
        let uvs = p.iter().map(|q| {
            let d = sub(*q, centre);
            mesh.uv(0.5 + dot(d, u_axis) / (2.0 * reach), 0.5 + dot(d, v_axis) / (2.0 * reach))
        })
        .collect();
        mesh.face(hole, uvs, 2);
    }
}

fn knurled(p: &CableParams, base: &CableMesh, mesh: &mut CableMesh) {
    let sizes: Vec<i32> = base.faces.iter().map(|f| f.len() as i32).collect();
    let corners: Vec<u32> = base.faces.iter().flatten().copied().collect();
    let uvs: Vec<[f32; 2]> = base.uv_faces.iter().flatten().map(|&i| base.uvs[i as usize]).collect();
    let kp = knurl::KnurlParams {
        shape: (p.pattern - 1).clamp(0, 11),
        invert: p.pattern_invert,
        count_mode: 0,
        pitch: p.pattern_pitch.max(0.01) * p.width,
        size: p.pattern_size.clamp(0.05, 1.0),
        height: p.pattern_height * p.width,
        direction: p.pattern_direction,
        // The knurl default (2 segments per cell side) leaves helical lines wobbly at cable pitches.
        resolution: 4,
        ..Default::default()
    };
    let k = knurl::build(&kp, &base.points, &sizes, &corners, Some(&uvs));
    let (pbase, ubase) = (mesh.points.len() as u32, mesh.uvs.len() as u32);
    mesh.points.extend(k.points);
    mesh.uvs.extend(k.uvs);
    let mut at = 0;
    for &s in &k.sizes {
        let s = s.max(0) as usize;
        let verts = k.corners[at..at + s].iter().map(|c| c + pbase).collect();
        let uvs = k.uv_corners[at..at + s].iter().map(|c| c + ubase).collect();
        mesh.face(verts, uvs, 1);
        at += s;
    }
}

fn sides(n: i32) -> usize {
    n.clamp(3, 64) as usize
}

fn densify(ring: &[[f64; 2]], spacing: f64) -> Vec<[f64; 2]> {
    let k = ring.len();
    let mut out = Vec::new();
    for j in 0..k {
        let (a, b) = (ring[j], ring[(j + 1) % k]);
        let n = (((b[0] - a[0]).hypot(b[1] - a[1]) / spacing.max(1e-9)).ceil() as usize).clamp(1, 4096);
        for c in 0..n {
            let t = c as f64 / n as f64;
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    out
}

/// Value noise in [0, 1], quintic between lattice points.
fn value_noise(x: V3, seed: u64) -> f64 {
    let c = x.map(f64::floor);
    let s = [x[0] - c[0], x[1] - c[1], x[2] - c[2]].map(|t| t * t * t * (t * (t * 6.0 - 15.0) + 10.0));
    let corner = |dx: i64, dy: i64, dz: i64| {
        let h = ((c[0] as i64 + dx) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ ((c[1] as i64 + dy) as u64).wrapping_mul(0x85eb_ca77_c2b2_ae63)
            ^ ((c[2] as i64 + dz) as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
        hash01(h ^ seed)
    };
    let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let y0 = mix(mix(corner(0, 0, 0), corner(1, 0, 0), s[0]), mix(corner(0, 1, 0), corner(1, 1, 0), s[0]), s[1]);
    let y1 = mix(mix(corner(0, 0, 1), corner(1, 0, 1), s[0]), mix(corner(0, 1, 1), corner(1, 1, 1), s[0]), s[1]);
    mix(y0, y1, s[2])
}

/// Crumpled foil in [0, 1]: ridged noise over three octaves, squared so the folds are sharp ridges between broad
/// facets, creased where the noise crosses its middle.
fn foil(x: V3, seed: u64) -> f64 {
    let (mut sum, mut amp, mut freq, mut total) = (0.0, 1.0, 1.0, 0.0);
    for octave in 0..3u64 {
        let n = value_noise(scale(x, freq), seed.wrapping_add(octave));
        sum += amp * (1.0 - (2.0 * n - 1.0).abs()).powi(2);
        total += amp;
        amp *= 0.5;
        freq *= 2.17;
    }
    sum / total
}

/// Moves each point of the tube built from `first` on out along its ring's normal: crinkled foil, flex duct (a
/// wire helix with the foil sagging between turns) or a spiral seam, centred on the outline so the high poly
/// straddles the low poly.
fn displace(p: &CableParams, mesh: &mut CableMesh, first: usize, path: &Path, fr: &[Frame], ring: &[[f64; 2]]) {
    let w = p.width as f64;
    let pitch = (p.pattern_pitch as f64).max(0.01) * w;
    let height = p.pattern_height as f64 * w * if p.pattern_invert != 0 { -1.0 } else { 1.0 };
    let hand = if p.pattern_direction == 1 { -1.0 } else { 1.0 };
    let seed = (p.seed as u64).wrapping_mul(0x2545_f491_4f6c_dd1d);
    let k = ring.len();
    let girth = perimeter(ring).max(1e-9);
    let mut around = vec![0.0; k];
    for j in 1..k {
        around[j] = around[j - 1] + (ring[j][0] - ring[j - 1][0]).hypot(ring[j][1] - ring[j - 1][1]) / girth;
    }
    let normals: Vec<[f64; 2]> = (0..k)
        .map(|j| {
            let (a, b) = (ring[(j + k - 1) % k], ring[(j + 1) % k]);
            let l = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-12);
            [(b[1] - a[1]) / l, (a[0] - b[0]) / l]
        })
        .collect();
    let (arc, _) = arcs(&path.pts, path.closed);
    for (i, &(_, n, b)) in fr.iter().enumerate() {
        for j in 0..k {
            let crinkle = foil([arc[i] / pitch, ring[j][0] / pitch, ring[j][1] / pitch], seed) - 0.5;
            let phase = (arc[i] / pitch + hand * around[j]).rem_euclid(1.0);
            let d = match p.pattern {
                PATTERN_FOIL => crinkle,
                // A narrow crest on the wire, the foil sagging in broad valleys between turns.
                PATTERN_FLEX => 0.5 - (PI * phase).sin().abs().powf(1.4) + 0.2 * crinkle,
                _ => {
                    let (off, half) = (phase.min(1.0 - phase), 0.1 * p.pattern_size as f64);
                    let t = ((half - off) / (0.4 * half)).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t) - 0.5
                }
            };
            let dir = add(scale(n, normals[j][0]), scale(b, normals[j][1]));
            let at = first + i * k + j;
            mesh.points[at] = add(mesh.points[at].map(f64::from), scale(dir, height * d)).map(|c| c as f32);
        }
    }
}

fn frame_at(path: &Path, arc: &[f64], total: f64, fr: &[Frame], s: f64) -> (V3, Frame) {
    let m = path.pts.len();
    let i = arc.partition_point(|&a| a <= s).saturating_sub(1).min(m - 1);
    let (j, len) = if i + 1 < m { (i + 1, arc[i + 1] - arc[i]) } else { (0, total - arc[i]) };
    let u = if len > 1e-12 { ((s - arc[i]) / len).clamp(0.0, 1.0) } else { 0.0 };
    // Along the segment itself: a point's own tangent next to a corner is its mitre, not the run's direction.
    let t = if len > 1e-12 { normalize(sub(path.pts[j], path.pts[i])) } else { fr[i].0 };
    let n = lerp(fr[i].1, fr[j].1, u);
    let n = normalize(sub(n, scale(t, dot(n, t))));
    (lerp(path.pts[i], path.pts[j], u), (t, n, cross(t, n)))
}

/// Joints (flanges, couplings, bands) every `joint_spacing` widths, `joint_length` long: `ring` swept over that
/// stretch of the path and capped.
fn joints(p: &CableParams, mesh: &mut CableMesh, path: &Path, fr: &[Frame], ring: &[[f64; 2]]) {
    let w = p.width as f64;
    let (spacing, half) = (p.joint_spacing as f64 * w, 0.5 * (p.joint_length as f64 * w).max(1e-4));
    if spacing <= 1e-6 {
        return;
    }
    let (arc, total) = arcs(&path.pts, path.closed);
    let mut s = spacing;
    while s + half < total && s < 1e6 * spacing {
        let (s0, s1) = (s - half, s + half);
        let (p0, f0) = frame_at(path, &arc, total, fr, s0);
        let (p1, f1) = frame_at(path, &arc, total, fr, s1);
        let inside: Vec<usize> = (0..path.pts.len()).filter(|&i| arc[i] > s0 && arc[i] < s1).collect();
        let pts: Vec<V3> = std::iter::once(p0).chain(inside.iter().map(|&i| path.pts[i])).chain(std::iter::once(p1)).collect();
        let frs: Vec<Frame> = std::iter::once(f0).chain(inside.iter().map(|&i| fr[i])).chain(std::iter::once(f1)).collect();
        let start = mesh.faces.len();
        tube(mesh, &pts, false, &frs, ring, 1);
        cap_holes(mesh, start);
        s += spacing;
    }
}

pub(super) fn low(p: &CableParams, path: &Path, gravity: V3, mesh: &mut CableMesh) {
    let w = (p.width as f64).max(1e-4);
    let path = reduce(path, (p.lp_angle as f64).clamp(0.5, 90.0).to_radians());
    let fr = frames(&path.pts, path.closed, scale(gravity, -1.0));
    let t = (p.thickness as f64).max(1e-4);
    let ring = match p.profile {
        PROFILE_FLAT => rounded_rect(w, t.min(w), 0.5 * t.min(w), sides(p.lp_sides), false),
        PROFILE_DUCT => rounded_rect(w, t, 0.0, 4, false),
        _ => circle(0.5 * w, sides(p.lp_sides)),
    };
    let start = mesh.faces.len();
    tube(mesh, &path.pts, path.closed, &fr, &ring, 1);
    if p.profile == PROFILE_DUCT {
        // Sheet metal: hard edges and elbows (neighbouring sides and segments differ; 2 is the caps).
        for (f, sm) in mesh.smoothing[start..].iter_mut().enumerate() {
            *sm = [1, 4, 8, 16][f % 2 + 2 * (f / 4 % 2)];
        }
    }
    if p.caps != 0 && !path.closed {
        cap_holes(mesh, start);
    }
}

pub(super) fn high(p: &CableParams, path: &Path, gravity: V3, mesh: &mut CableMesh) {
    let w = (p.width as f64).max(1e-4);
    let r = 0.5 * w;
    let up = scale(gravity, -1.0);
    let step = (p.hp_step as f64).clamp(0.02, 10.0) * w;
    let caps = p.caps != 0 && !path.closed;
    match p.profile {
        PROFILE_STRANDS => {
            let n = p.strands.clamp(2, 12) as usize;
            let ring_count = if n >= 7 { n - 1 } else { n };
            let sin = (PI / ring_count as f64).sin();
            let rho = r * sin / (1.0 + sin);
            let twist = (p.twist as f64).max(0.0);
            let path = resample(path, if twist > 0.0 { step.min(w / twist / 16.0) } else { step });
            let fr = frames(&path.pts, path.closed, up);
            let (arc, _) = arcs(&path.pts, path.closed);
            let start = mesh.faces.len();
            for j in 0..ring_count {
                let pts: Vec<V3> = path.pts.iter().zip(&fr).zip(&arc).map(|((c, &(_, nn, bb)), s)| {
                    let phi = TAU * j as f64 / ring_count as f64 + TAU * twist * s / w;
                    add(*c, add(scale(nn, (r - rho) * phi.cos()), scale(bb, (r - rho) * phi.sin())))
                })
                .collect();
                let sf = frames(&pts, path.closed, fr[0].1);
                tube(mesh, &pts, path.closed, &sf, &circle(rho, sides(p.hp_sides)), 1);
            }
            if n >= 7 && r - 2.0 * rho > 0.05 * r {
                tube(mesh, &path.pts, path.closed, &fr, &circle(r - 2.0 * rho, sides(p.hp_sides)), 1);
            }
            if caps {
                cap_holes(mesh, start);
            }
        }
        PROFILE_COILED => {
            let rw = (p.wire as f64).clamp(0.02, 0.9) * r;
            let pitch = 2.0 * rw * (p.coil_spacing as f64).max(1.0);
            let path = resample(path, step.min(pitch / 12.0));
            let fr = frames(&path.pts, path.closed, up);
            let (arc, _) = arcs(&path.pts, path.closed);
            let pts: Vec<V3> = path.pts.iter().zip(&fr).zip(&arc).map(|((c, &(_, nn, bb)), s)| {
                let phi = TAU * s / pitch;
                add(*c, add(scale(nn, (r - rw) * phi.cos()), scale(bb, (r - rw) * phi.sin())))
            })
            .collect();
            let sf = frames(&pts, path.closed, fr[0].1);
            let start = mesh.faces.len();
            tube(mesh, &pts, path.closed, &sf, &circle(rw, sides(p.hp_sides)), 1);
            if caps {
                cap_holes(mesh, start);
            }
        }
        PROFILE_CHAIN => chain(p, path, up, mesh),
        _ => {
            let displaced = matches!(p.pattern, PATTERN_FOIL | PATTERN_FLEX | PATTERN_SEAM);
            let knurl_pattern = (1..=12).contains(&p.pattern);
            // A knurl pattern straddles the low poly: its base sits half its height inside (outside when pressed in).
            let raised = (p.pattern_invert == 0) != (p.pattern - 1 == knurl::SHAPE_GROOVES);
            let lift = if knurl_pattern { 0.5 * p.pattern_height as f64 * w * if raised { 1.0 } else { -1.0 } } else { 0.0 };
            let t = (p.thickness as f64).max(1e-4);
            let outline = |grow: f64, sides: usize, split: bool| match p.profile {
                PROFILE_FLAT => {
                    let t = (t.min(w) + 2.0 * grow).max(1e-4);
                    rounded_rect((w + 2.0 * grow).max(1e-4), t, 0.5 * t, sides, split)
                }
                PROFILE_DUCT => {
                    rounded_rect((w + 2.0 * grow).max(1e-4), (t + 2.0 * grow).max(1e-4), 0.05 * w.min(t) + grow, sides, split)
                }
                _ => circle((r + grow).max(1e-4), sides),
            };
            let spacing = (p.pattern_pitch as f64).max(0.01) * w / 8.0;
            let path = resample(path, if displaced { step.min(spacing) } else { step });
            let fr = frames(&path.pts, path.closed, up);
            let start = mesh.faces.len();
            if displaced {
                let round = p.profile != PROFILE_FLAT && p.profile != PROFILE_DUCT;
                let ring_sides = if round { sides(p.hp_sides).max((PI * w / spacing).ceil() as usize) } else { sides(p.hp_sides) };
                let ring = densify(&outline(0.0, ring_sides, false), spacing);
                let first = mesh.points.len();
                tube(mesh, &path.pts, path.closed, &fr, &ring, 1);
                displace(p, mesh, first, &path, &fr, &ring);
            } else if knurl_pattern {
                let mut base = CableMesh::default();
                tube(&mut base, &path.pts, path.closed, &fr, &outline(-lift, sides(p.hp_sides), true), 1);
                knurled(p, &base, mesh);
            } else {
                tube(mesh, &path.pts, path.closed, &fr, &outline(0.0, sides(p.hp_sides), true), 1);
            }
            if caps {
                cap_holes(mesh, start);
            }
            joints(p, mesh, &path, &fr, &outline(p.joint_height.max(0.0) as f64 * w, sides(p.hp_sides), false));
        }
    }
}

/// Rigid oval links along the path, each turned a quarter from the one before, interlocking: link centres one
/// inner length apart.
fn chain(p: &CableParams, path: &Path, up: V3, mesh: &mut CableMesh) {
    let w = (p.width as f64).max(1e-4);
    let wire = 0.22 * w;
    let len = ((p.link_length as f64).max(1.0) * w).max(w + wire);
    let pitch = len - 2.0 * wire;
    let (arc, total) = arcs(&path.pts, path.closed);
    let count = if path.closed { (total / pitch).round() as usize } else { (total / pitch).floor() as usize }.max(1);
    let offset = if path.closed { 0.0 } else { 0.5 * (total - count as f64 * pitch).max(0.0) };
    let fr = frames(&path.pts, path.closed, up);
    let e = 0.5 * (len - w);
    let rr = 0.5 * (w - wire);
    const ARC: usize = 8;
    let at = |s: f64| sample(&path.pts, &arc, total, path.closed, s);
    for i in 0..count {
        let s = offset + (i as f64 + 0.5) * pitch;
        let centre = at(s);
        let dir = normalize(sub(at(s + 0.5 * pitch), at(s - 0.5 * pitch)));
        let nearest = arc.partition_point(|&a| a < s).min(fr.len() - 1);
        let mut across = sub(fr[nearest].1, scale(dir, dot(fr[nearest].1, dir)));
        across = if length(across) < 1e-6 { any_perpendicular(dir) } else { normalize(across) };
        if i % 2 == 1 {
            across = cross(dir, across);
        }
        let mut loop_pts = Vec::with_capacity(2 * ARC);
        for k in 0..ARC {
            let a = -0.5 * PI + PI * k as f64 / ARC as f64;
            loop_pts.push(add(centre, add(scale(dir, e + rr * a.cos()), scale(across, rr * a.sin()))));
        }
        for k in 0..ARC {
            let a = 0.5 * PI + PI * k as f64 / ARC as f64;
            loop_pts.push(add(centre, add(scale(dir, -e + rr * a.cos()), scale(across, rr * a.sin()))));
        }
        let lf = frames(&loop_pts, true, cross(dir, across));
        tube(mesh, &loop_pts, true, &lf, &circle(0.5 * wire, sides(p.hp_sides).min(12)), 1);
    }
}
