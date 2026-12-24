//! Profiles swept along the centre lines on the cage surface, with later turns lifted over the turns under them.

use std::collections::HashMap;

use super::bvh::Bvh;
use super::cage::Cage;
use super::path::{Strand, pick};
use super::v3::*;
use super::{WrapMesh, WrapParams};

pub(super) struct Rail {
    pub uv: Vec<[f64; 2]>,
    pub s: Vec<f64>,
    pub pass: Vec<u32>,
    pub width: Vec<f64>,
    pub hand: i32,
    /// Strand order: a later strand lies over an earlier one.
    pub order: usize,
}

/// What a rail covers on the cage: rows along it, columns across, in cage UV.
pub(super) struct Footprint {
    pub rail: usize,
    pub uv: Vec<Vec<[f64; 2]>>,
}

fn falloff(d: f64) -> f64 {
    if d >= 1.0 {
        return 0.0;
    }
    let t = 1.0 - d.max(0.0);
    t * t * (3.0 - 2.0 * t)
}

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn solve(pu: V3, pv: V3, d: V3) -> [f64; 2] {
    let (a, b, c) = (dot(pu, pu), dot(pu, pv), dot(pv, pv));
    let det = a * c - b * b;
    if det.abs() < 1e-18 {
        return [0.0, 0.0];
    }
    let (r1, r2) = (dot(pu, d), dot(pv, d));
    [(c * r1 - b * r2) / det, (a * r2 - b * r1) / det]
}

/// Walks `dist` over the cage surface from `uv` along `dir`, so a strip edge lies on the cage, not on a chord.
pub(super) fn offset(cage: &Cage, uv: [f64; 2], dir: V3, dist: f64) -> [f64; 2] {
    const STEPS: usize = 3;
    let mut uv = uv;
    let mut d = dir;
    for _ in 0..STEPS {
        let s = cage.eval(uv[0], uv[1]);
        d = normalize(sub(d, scale(s.n, dot(d, s.n))));
        let duv = solve(s.pu, s.pv, scale(d, dist / STEPS as f64));
        uv = [uv[0] + duv[0], uv[1] + duv[1]];
    }
    uv
}

fn pinch(cage: &Cage, strand: &mut Strand, collider: &Bvh, influence: f64) {
    for uv in &mut strand.uv {
        let p = cage.eval(uv[0], uv[1]).p;
        let Some(hit) = collider.closest(p) else { continue };
        let f = falloff(hit.distance / influence);
        if f > 0.0 {
            if let Some(target) = cage.uv_of(hit.point) {
                uv[1] += (target[1] - uv[1]) * f;
            }
        }
    }
}

fn resample(cage: &Cage, strand: &Strand, step: f64, order: usize) -> Rail {
    let pts: Vec<V3> = strand.uv.iter().map(|uv| cage.eval(uv[0], uv[1]).p).collect();
    let mut along = vec![0.0; pts.len()];
    for i in 1..pts.len() {
        along[i] = along[i - 1] + length(sub(pts[i], pts[i - 1]));
    }
    let total = *along.last().unwrap_or(&0.0);
    let n = ((total / step).ceil() as usize).max(1);
    let mut rail = Rail { uv: Vec::with_capacity(n + 1), s: Vec::with_capacity(n + 1), pass: Vec::new(), width: Vec::new(), hand: strand.hand, order };
    let mut j = 0;
    for k in 0..=n {
        let target = total * k as f64 / n as f64;
        while j + 2 < pts.len() && along[j + 1] < target {
            j += 1;
        }
        let seg = (along[j + 1] - along[j]).max(1e-12);
        let t = ((target - along[j]) / seg).clamp(0.0, 1.0);
        let (a, b) = (strand.uv[j], strand.uv[j + 1]);
        rail.uv.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        rail.s.push(target);
        rail.pass.push(strand.pass[if t < 0.5 { j } else { j + 1 }]);
    }
    rail
}

pub(super) fn frames(cage: &Cage, rail: &Rail) -> Vec<(V3, V3, V3)> {
    let pts: Vec<V3> = rail.uv.iter().map(|uv| cage.eval(uv[0], uv[1]).p).collect();
    let n = pts.len();
    (0..n)
        .map(|i| {
            let s = cage.eval(rail.uv[i][0], rail.uv[i][1]);
            let t = normalize(sub(pts[(i + 1).min(n - 1)], pts[i.saturating_sub(1)]));
            let b = normalize(cross(s.n, t));
            (s.n, normalize(cross(b, s.n)), b)
        })
        .collect()
}

pub fn sweep(p: &WrapParams, cage: &Cage, mut strands: Vec<Strand>, pinch_collider: Option<&Bvh>, width_collider: Option<&Bvh>) -> WrapMesh {
    let width = (p.width as f64).max(1e-4);
    let mut step = width / (p.divisions as f64).max(0.25);
    if matches!(p.profile, 2 | 3) {
        // At least eight rows per twist of a rope strand or wire.
        step = step.min(width / (8.0 * (p.twist as f64).max(0.05)));
    }
    if let Some(collider) = pinch_collider {
        for strand in &mut strands {
            pinch(cage, strand, collider, (p.pinch_influence as f64).max(1e-4));
        }
    }
    let mut rails: Vec<Rail> = strands.iter().enumerate().filter(|(_, s)| s.uv.len() >= 2).map(|(i, s)| resample(cage, s, step, i)).collect();
    for rail in &mut rails {
        rail.width = rail
            .uv
            .iter()
            .map(|uv| {
                let f = width_collider.and_then(|c| c.closest(cage.eval(uv[0], uv[1]).p)).map_or(0.0, |hit| falloff(hit.distance / (p.width_influence as f64).max(1e-4)));
                (width * (1.0 + p.width_add as f64 * f)).max(0.0)
            })
            .collect();
    }
    if p.profile == 0 { strip(p, cage, &rails, step) } else { super::tube::tubes(p, cage, &rails, step) }
}

/// Rows of each rail where the tape is torn: every so often (Tear Sparsity), never near the ends or another tear.
fn tears(p: &WrapParams, rows: usize, rail: usize) -> Vec<usize> {
    if p.tear == 0 || rows < 12 {
        return Vec::new();
    }
    let chance = p.tear_sparsity.max(1) as u32 + 1;
    let mut out: Vec<usize> = Vec::new();
    for i in 5..rows - 5 {
        if out.last().is_none_or(|&last| i - last >= 6) && pick(i as i64 + rail as i64 * 100_003, p.seed, chance) == 0 {
            out.push(i);
        }
    }
    out
}

/// Layers under each footprint point: footprints of earlier strands, and of the same strand more than its own
/// width back along it, that contain the point. Counted per run (one layer per crossing, not per quad); a
/// same-trip layer counts down instead of up on the lower trips when the bottom layers are tucked.
pub(super) fn layer_levels(p: &WrapParams, cage: &Cage, rails: &[Rail], feet: &[Footprint], step: f64) -> Vec<Vec<Vec<f64>>> {
    let width = (p.width as f64).max(1e-4);
    let (lu, lv) = (cage.lu.max(1e-9), cage.lv.max(1e-9));
    let period = lu;
    let metric = |uv: [f64; 2]| [uv[0] * lu, uv[1] * lv];
    let cell = width.max(step);
    // Columns split the girth exactly, so the same place one turn later falls in the same column.
    let cols = ((period / cell).floor() as i64).max(1);
    let cell_x = period / cols as f64;
    let key = |x: f64, y: f64| ((x / cell_x).floor() as i64).rem_euclid(cols) * 1_000_003 + (y / cell).floor() as i64;
    struct Quad {
        foot: usize,
        row: usize,
        corners: [[f64; 2]; 4],
    }
    let mut quads: Vec<Quad> = Vec::new();
    let mut grid: HashMap<i64, Vec<u32>> = HashMap::new();
    for (f, foot) in feet.iter().enumerate() {
        for i in 0..foot.uv.len().saturating_sub(1) {
            for k in 0..foot.uv[i].len().saturating_sub(1) {
                let mut corners = [foot.uv[i][k], foot.uv[i + 1][k], foot.uv[i + 1][k + 1], foot.uv[i][k + 1]].map(metric);
                let first = corners[0][0];
                for c in &mut corners[1..] {
                    c[0] -= ((c[0] - first) / period).round() * period;
                }
                let (x0, x1) = (corners.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min), corners.iter().map(|c| c[0]).fold(f64::NEG_INFINITY, f64::max));
                let (y0, y1) = (corners.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min), corners.iter().map(|c| c[1]).fold(f64::NEG_INFINITY, f64::max));
                let id = quads.len() as u32;
                quads.push(Quad { foot: f, row: i, corners });
                let mut cx = (x0 / cell_x).floor();
                while cx * cell_x <= x1 && cx * cell_x <= x0 + period {
                    let mut cy = (y0 / cell).floor();
                    while cy * cell <= y1 {
                        grid.entry(key((cx + 0.5) * cell_x, (cy + 0.5) * cell)).or_default().push(id);
                        cy += 1.0;
                    }
                    cx += 1.0;
                }
            }
        }
    }
    let inside = |q: [f64; 2], c: &[[f64; 2]; 4]| {
        let tri = |a: [f64; 2], b: [f64; 2], d: [f64; 2]| {
            let s = |p: [f64; 2], r: [f64; 2], t: [f64; 2]| (r[0] - p[0]) * (t[1] - p[1]) - (t[0] - p[0]) * (r[1] - p[1]);
            let (d1, d2, d3) = (s(a, b, q), s(b, d, q), s(d, a, q));
            !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
        };
        tri(c[0], c[1], c[2]) || tri(c[0], c[2], c[3])
    };
    let exclude = 1.5 * width + 2.0 * step;
    // A knotted net's cords meet at their knots instead of lying on one another.
    let cross = !(p.pattern == 2 && p.profile != 0);
    feet.iter()
        .map(|foot| {
            let rail = &rails[foot.rail];
            let last_pass = rail.pass.iter().copied().max().unwrap_or(0);
            foot.uv
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    row.iter()
                        .map(|&uv| {
                            let q = metric(uv);
                            let mut hits: Vec<(usize, f64, u32)> = Vec::new();
                            if let Some(ids) = grid.get(&key(q[0], q[1])) {
                                for &id in ids {
                                    let quad = &quads[id as usize];
                                    let other = &rails[feet[quad.foot].rail];
                                    let s = other.s[quad.row];
                                    let earlier = if other.order == rail.order { s < rail.s[i] - exclude } else { cross && other.order < rail.order };
                                    if !earlier {
                                        continue;
                                    }
                                    let shift = ((quad.corners[0][0] - q[0]) / period).round() * period;
                                    if inside([q[0] + shift, q[1]], &quad.corners) {
                                        hits.push((other.order, s, other.pass[quad.row]));
                                    }
                                }
                            }
                            hits.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
                            let mut level = 0.0;
                            let mut prev: Option<(usize, f64)> = None;
                            for &(order, s, pass) in &hits {
                                if prev.is_some_and(|(o, ps)| o == order && s - ps <= 2.0 * cell) {
                                    prev = Some((order, s));
                                    continue;
                                }
                                prev = Some((order, s));
                                let same_trip = order == rail.order && pass == rail.pass[i];
                                level += if same_trip && p.tuck_bottom != 0 && rail.pass[i] < last_pass { -1.0 } else { 1.0 };
                            }
                            level
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}

/// Smooths along the path only: across the width the tape keeps its step where it climbs onto the turn under it
/// (smoothing across a few columns would average the step away).
fn blur_along(grid: &mut [Vec<f64>], iterations: i32) {
    for _ in 0..iterations.max(0) {
        let old = grid.to_vec();
        for i in 0..old.len() {
            for k in 0..old[i].len() {
                let (prev, next) = (old[i.saturating_sub(1)][k], old[(i + 1).min(old.len() - 1)][k]);
                grid[i][k] = (prev + old[i][k] + next) / 3.0;
            }
        }
    }
}

/// How far each footprint point sits off the cage: layers under it (Overlap Push), its trip (Layers Push), and
/// at the end of the path the lift turns negative so the end tucks under (Tuck End).
pub(super) fn lifts(p: &WrapParams, cage: &Cage, rails: &[Rail], feet: &[Footprint], step: f64, stack: f64) -> Vec<Vec<Vec<f64>>> {
    let mut levels = layer_levels(p, cage, rails, feet, step);
    for (foot, grid) in feet.iter().zip(&mut levels) {
        blur_along(grid, p.overlap_smooth);
        let rail = &rails[foot.rail];
        let mut trips: Vec<Vec<f64>> = rail.pass.iter().map(|&t| vec![t as f64]).collect();
        blur_along(&mut trips, 12);
        let total = *rail.s.last().unwrap_or(&0.0);
        let tuck_from = total * (1.0 - (p.tuck_end as f64 / 100.0).clamp(0.0, 1.0));
        for (i, row) in grid.iter_mut().enumerate() {
            let r = if total > tuck_from { smoothstep((rail.s[i] - tuck_from) / (total - tuck_from)) } else { 0.0 };
            for level in row.iter_mut() {
                *level = stack * (p.overlap_push as f64 * *level + p.layers_push as f64 * trips[i][0]) * (1.0 - 2.0 * r);
            }
        }
    }
    levels
}

fn strip(p: &WrapParams, cage: &Cage, rails: &[Rail], step: f64) -> WrapMesh {
    let across = p.segments.clamp(1, 64) as usize;
    let width = (p.width as f64).max(1e-4);
    let thick = (p.thickness as f64).max(0.0);
    let cuts: Vec<Vec<usize>> = rails.iter().enumerate().map(|(r, rail)| tears(p, rail.uv.len(), r)).collect();
    let feet: Vec<Footprint> = rails
        .iter()
        .enumerate()
        .map(|(r, rail)| {
            let fr = frames(cage, rail);
            let uv = (0..rail.uv.len())
                .map(|i| {
                    // A tear narrows the tape on either side of it.
                    let taper = cuts[r].iter().map(|&c| 1.0 - 0.6 * (-((i as f64 - c as f64) / 1.5).powi(2)).exp()).fold(1.0, f64::min);
                    let w = rail.width[i] * taper;
                    (0..=across).map(|k| offset(cage, rail.uv[i], fr[i].2, (k as f64 / across as f64 - 0.5) * w)).collect()
                })
                .collect();
            Footprint { rail: r, uv }
        })
        .collect();
    let lift = lifts(p, cage, rails, &feet, step, thick);
    let mut mesh = WrapMesh::default();
    for (foot, lift) in feet.iter().zip(&lift) {
        let rail = &rails[foot.rail];
        let rows = foot.uv.len();
        let mut runs = Vec::new();
        let mut start = 0;
        for &c in &cuts[foot.rail] {
            runs.push((start, c - 1));
            start = c + 1;
        }
        runs.push((start, rows - 1));
        for (a, b) in runs {
            if b <= a {
                continue;
            }
            let point = |i: usize, k: usize, up: f64| {
                let s = cage.eval(foot.uv[i][k][0], foot.uv[i][k][1]);
                add(s.p, scale(s.n, lift[i][k] + up))
            };
            let uv_top = |i: usize, k: usize| [rail.s[i] / width, k as f64 / across as f64];
            let layer = |mesh: &mut WrapMesh, up: f64| -> Vec<Vec<u32>> {
                (a..=b).map(|i| (0..=across).map(|k| mesh.push_point(point(i, k, up), uv_top(i, k))).collect()).collect()
            };
            let top = layer(&mut mesh, thick * f64::from(p.solid != 0));
            for i in 0..b - a {
                for k in 0..across {
                    mesh.faces.push(vec![top[i][k], top[i + 1][k], top[i + 1][k + 1], top[i][k + 1]]);
                    mesh.smoothing.push(1);
                }
            }
            if p.solid == 0 || thick <= 0.0 {
                continue;
            }
            let bottom = layer(&mut mesh, 0.0);
            for i in 0..b - a {
                for k in 0..across {
                    mesh.faces.push(vec![bottom[i][k], bottom[i][k + 1], bottom[i + 1][k + 1], bottom[i + 1][k]]);
                    mesh.smoothing.push(1);
                }
            }
            let rim = thick / width;
            for (k, v_lo, v_hi) in [(0, -rim, 0.0), (across, 1.0, 1.0 + rim)] {
                let side: Vec<[u32; 2]> = (a..=b)
                    .map(|i| {
                        let u = rail.s[i] / width;
                        [mesh.push_point(point(i, k, 0.0), [u, v_lo]), mesh.push_point(point(i, k, thick), [u, v_hi])]
                    })
                    .collect();
                for i in 0..b - a {
                    let ([b0, t0], [b1, t1]) = (side[i], side[i + 1]);
                    mesh.faces.push(if k == 0 { vec![b0, b1, t1, t0] } else { vec![b0, t0, t1, b1] });
                    mesh.smoothing.push(2);
                }
            }
            for (i, first) in [(a, true), (b, false)] {
                let u = rail.s[i] / width;
                let end: Vec<[u32; 2]> = (0..=across)
                    .map(|k| {
                        let v = k as f64 / across as f64;
                        [mesh.push_point(point(i, k, 0.0), [u, v]), mesh.push_point(point(i, k, thick), [u + rim, v])]
                    })
                    .collect();
                for k in 0..across {
                    let ([b0, t0], [b1, t1]) = (end[k], end[k + 1]);
                    mesh.faces.push(if first { vec![b0, t0, t1, b1] } else { vec![b0, b1, t1, t0] });
                    mesh.smoothing.push(4);
                }
            }
        }
    }
    mesh
}
