//! Outline Extrude: closed outlines become a slab (the "Modkit Outline Extrude" modifier on a shape).
//!
//! Each outline is resampled from a corner as four sides of a, b, a, b segments (sharp corners kept as points, and
//! with support on, support points beside each), so a cap without holes is an a x b Coons grid. Where the usual
//! corners fold it (a long strip, whose end corners lie close together), the four that make the squarest grid are
//! searched for and the two long sides laid out in pairs, so the lines cross square and follow every bend. A hole
//! with as many corners as its outline is laid out in pairs with it the same way; other single holes get rings of
//! quads from the hole out, whose counts step through 3-to-1 transitions (strip.rs). A cap that none of these fills
//! without folding (a T, deep notches, several holes) is cut into triangles between every other outline point and
//! each triangle into three quads. Every ring of the side is an offset of the outline with its point count: the wall,
//! the chamfer or round edge and the support loops beside each crease, so the side is one strip of quads. Thickness
//! runs up local Z from the outline; draft leans the sides in toward the top.
//!
//! UVs: caps planar (the bottom mirrored so it reads the right way round from below), each side strip unrolled
//! (u = length along the outline, v = length up the profile) and cut into pieces near the caps' size; all islands
//! keep one scale and are packed into 0..1. Material IDs: 1 top, 2 bottom, 3 side, 4 edge.

use crate::cut::{OutlineRing, RingKind as Kind, RingOptions, outline_ring};
use crate::strip::{self, Corner};
use std::collections::HashMap;

type P2 = [f64; 2];
type P3 = [f64; 3];

pub const MAT_TOP: u8 = 1;
pub const MAT_BOTTOM: u8 = 2;
pub const MAT_SIDE: u8 = 3;
pub const MAT_EDGE: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Sharp,
    Chamfer,
    Round,
}

#[derive(Clone, Copy, Debug)]
pub struct OutlineParams {
    pub thickness: f64,
    pub draft: f64,
    pub edge: Edge,
    pub edge_size: f64,
    pub edge_segments: usize,
    pub support: f64,
    pub segments: usize,
}

impl Default for OutlineParams {
    fn default() -> Self {
        Self { thickness: 0.4, draft: 0.0, edge: Edge::Round, edge_size: 0.05, edge_segments: 2, support: 0.01, segments: 32 }
    }
}

#[derive(Default, Debug)]
pub struct Slab {
    pub points: Vec<P3>,
    pub quads: Vec<[u32; 4]>,
    pub mats: Vec<u8>,
    pub groups: Vec<u32>,
    pub uvs: Vec<P2>,
    pub uv_quads: Vec<[u32; 4]>,
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn add(a: P2, b: P2) -> P2 {
    [a[0] + b[0], a[1] + b[1]]
}
fn mul(a: P2, k: f64) -> P2 {
    [a[0] * k, a[1] * k]
}
fn dot(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn len(a: P2) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P2) -> P2 {
    mul(a, 1.0 / len(a).max(1e-30))
}
fn lerp(a: P2, b: P2, t: f64) -> P2 {
    add(a, mul(sub(b, a), t))
}
fn dist3(a: P3, b: P3) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn signed_area(poly: &[P2]) -> f64 {
    let n = poly.len();
    (0..n).map(|i| cross(poly[i], poly[(i + 1) % n])).sum::<f64>() / 2.0
}

fn perimeter(poly: &[P2]) -> f64 {
    let n = poly.len();
    (0..n).map(|i| len(sub(poly[(i + 1) % n], poly[i]))).sum()
}

fn inside(p: P2, poly: &[P2]) -> bool {
    let n = poly.len();
    let mut c = false;
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            c = !c;
        }
    }
    c
}

fn segments_cross(a: P2, b: P2, c: P2, d: P2) -> bool {
    let o = |p: P2, q: P2, r: P2| cross(sub(q, p), sub(r, p));
    let (d1, d2, d3, d4) = (o(c, d, a), o(c, d, b), o(a, b, c), o(a, b, d));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

/// A resampled outline (material on its left): four sides of a, b, a, b segments from point 0.
struct Ring {
    points: Vec<P2>,
    kinds: Vec<Kind>,
    a: usize,
    b: usize,
    /// Per point, how far it may move in: under half the way to the boundary across from it (`set_reach`).
    reach: Vec<f64>,
}

fn inward(poly: &[P2], i: usize) -> P2 {
    let n = poly.len();
    let left = |e: P2| unit([-e[1], e[0]]);
    let (n1, n2) = (left(sub(poly[i], poly[(i + n - 1) % n])), left(sub(poly[(i + 1) % n], poly[i])));
    let mid = add(n1, n2);
    if len(mid) < 1e-9 { n2 } else { unit(mid) }
}

/// Distance along the ray from `o` in direction `dir` to the segment a-b, if it meets it ahead.
fn ray_hit(o: P2, dir: P2, a: P2, b: P2) -> Option<f64> {
    let e = sub(b, a);
    let den = cross(dir, e);
    if den.abs() < 1e-30 {
        return None;
    }
    let w = sub(a, o);
    let (t, u) = (cross(w, e) / den, cross(w, dir) / den);
    (t > 1e-12 && (0.0..=1.0).contains(&u)).then_some(t)
}

/// Each ring point's reach: 0.45 of the way along its inward direction to the nearest other boundary of the
/// region, so insets from either side never meet.
fn set_reach(rings: &mut [Ring]) {
    let all: Vec<Vec<P2>> = rings.iter().map(|r| r.points.clone()).collect();
    for (k, ring) in rings.iter_mut().enumerate() {
        let n = ring.points.len();
        ring.reach = (0..n)
            .map(|i| {
                let (o, dir) = (ring.points[i], inward(&ring.points, i));
                let mut best = f64::INFINITY;
                for (j, other) in all.iter().enumerate() {
                    let m = other.len();
                    for e in 0..m {
                        if j == k && (e == i || (e + 1) % m == i) {
                            continue;
                        }
                        if let Some(t) = ray_hit(o, dir, other[e], other[(e + 1) % m]) {
                            best = best.min(t);
                        }
                    }
                }
                0.45 * best
            })
            .collect();
    }
}

impl Ring {
    /// Moved `d` to the left (into the material), corners mitred. A point eases off before its reach (where the
    /// part is thinner than the inset, the bevel gets thinner rather than folding), and a support point stays its
    /// own distance from its corner along the moved edge, so the support lines follow the corner in.
    fn offset(&self, d: f64) -> Vec<P2> {
        let poly = &self.points;
        if d == 0.0 {
            return poly.clone();
        }
        let n = poly.len();
        let mut out: Vec<P2> = (0..n)
            .map(|i| {
                let (p, q, r) = (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
                let left = |e: P2| unit([-e[1], e[0]]);
                let (n1, n2) = (left(sub(q, p)), left(sub(r, q)));
                let mid = add(n1, n2);
                if len(mid) < 1e-9 {
                    return add(q, mul(n2, d));
                }
                let mid = unit(mid);
                let mut t = d / dot(mid, n2).max(0.25);
                let reach = self.reach.get(i).copied().unwrap_or(f64::INFINITY);
                if t > 0.0 && reach.is_finite() {
                    t = reach * (t / reach).tanh();
                }
                if self.kinds[i] == Kind::Sharp {
                    // A pointed corner moves in no further than keeps it short of its neighbours (a thinner bevel
                    // at the tip instead of a folded one); its support points are placed from it afterwards.
                    let back = if self.kinds[(i + n - 1) % n] == Kind::SupportBefore { 2 } else { 1 };
                    let ahead = if self.kinds[(i + 1) % n] == Kind::SupportAfter { 2 } else { 1 };
                    let (p, r) = (poly[(i + n - back) % n], poly[(i + ahead) % n]);
                    let cap = |t: f64, k: f64, bound: f64| if k * t > bound { bound / k } else { t };
                    t = cap(t, -dot(mid, unit(sub(q, p))), 0.75 * len(sub(q, p)));
                    t = cap(t, dot(mid, unit(sub(r, q))), 0.75 * len(sub(r, q)));
                }
                add(q, mul(mid, t))
            })
            .collect();
        let moved = out.clone();
        for i in 0..n {
            let (corner, other) = match self.kinds[i] {
                Kind::SupportAfter => ((i + n - 1) % n, (i + 1) % n),
                Kind::SupportBefore => ((i + 1) % n, (i + n - 1) % n),
                _ => continue,
            };
            let room = sub(moved[other], moved[corner]);
            let s = len(sub(poly[i], poly[corner])).min(0.45 * len(room));
            out[i] = add(moved[corner], mul(unit(room), s));
        }
        out
    }
}

/// False when an offset turned an edge round, i.e. it is wider than the outline there.
fn offset_ok(before: &[P2], after: &[P2]) -> bool {
    let n = before.len();
    (0..n).all(|i| {
        let (e0, e1) = (sub(before[(i + 1) % n], before[i]), sub(after[(i + 1) % n], after[i]));
        dot(e0, e1) > 0.0 || len(e0) < 1e-12
    })
}

fn clean(poly: &[P2]) -> Vec<P2> {
    let span = poly.iter().fold(0.0f64, |m, p| m.max(p[0].abs()).max(p[1].abs())).max(1e-9);
    let mut out: Vec<P2> = Vec::with_capacity(poly.len());
    for &p in poly {
        if out.last().is_none_or(|&q| len(sub(p, q)) > 1e-7 * span) {
            out.push(p);
        }
    }
    while out.len() > 1 && len(sub(out[0], out[out.len() - 1])) <= 1e-7 * span {
        out.pop();
    }
    out
}


#[derive(Clone, Copy, PartialEq)]
enum Band {
    BottomEdge,
    Wall,
    TopEdge,
}

/// The cross-section from the bottom cap's edge round to the top cap's: rows of (inset into the material, z) and
/// the kind of band between each pair.
struct Profile {
    rows: Vec<P2>,
    bands: Vec<Band>,
    support: f64,
}

fn profile(p: &OutlineParams) -> Profile {
    let t = p.thickness;
    let c0 = [0.0, 0.0];
    let c1 = [t * p.draft.to_radians().tan(), t];
    let wall = unit(sub(c1, c0));
    let wall_len = len(sub(c1, c0));
    let cap = [1.0, 0.0];
    let angle = |u: P2, v: P2| dot(u, v).clamp(-1.0, 1.0).acos();
    let (th0, th1) = (angle(cap, wall), angle(cap, mul(wall, -1.0)));
    let setback = |e: f64, th: f64| match p.edge {
        Edge::Sharp => 0.0,
        Edge::Chamfer => e,
        Edge::Round => e / (th / 2.0).tan(),
    };
    let mut e = if p.edge == Edge::Sharp { 0.0 } else { p.edge_size.max(0.0) };
    let mut s = p.support.max(0.0);
    // The two edges and the wall's support loops share the wall; shrink to fit, edges first.
    let room = 0.96 * wall_len;
    let used = |e: f64| setback(e, th0) + setback(e, th1);
    if e > 0.0 && used(e) > 0.8 * room {
        e *= 0.8 * room / used(e);
    }
    let free = room - used(e);
    s = s.min(free / 3.0);
    if p.edge == Edge::Chamfer && e > 0.0 {
        s = s.min(e / 3.0);
    }

    let edge_rows = |corner: P2, along_wall: P2, th: f64| -> Vec<P2> {
        let sb = setback(e, th);
        let p1 = add(corner, mul(cap, sb));
        let p2 = add(corner, mul(along_wall, sb));
        match p.edge {
            Edge::Sharp => vec![corner],
            Edge::Chamfer => {
                let mut r = vec![p1];
                if s > 0.0 {
                    r.push(add(p1, mul(unit(sub(p2, p1)), s)));
                    r.push(add(p2, mul(unit(sub(p1, p2)), s)));
                }
                r.push(p2);
                r
            }
            Edge::Round => {
                let k = p.edge_segments.max(1);
                let centre = add(corner, mul(unit(add(cap, along_wall)), e / (th / 2.0).sin()));
                let (a0, a1) = (sub(p1, centre), sub(p2, centre));
                let sweep = cross(a0, a1).atan2(dot(a0, a1));
                let start = a0[1].atan2(a0[0]);
                (0..=k)
                    .map(|i| {
                        let ang = start + sweep * i as f64 / k as f64;
                        add(centre, [e * ang.cos(), e * ang.sin()])
                    })
                    .collect()
            }
        }
    };
    let mut rows = Vec::new();
    let mut bands = Vec::new();
    let bottom = edge_rows(c0, wall, th0);
    for (i, &r) in bottom.iter().enumerate() {
        if i > 0 {
            bands.push(Band::BottomEdge);
        }
        rows.push(r);
    }
    let mut top = edge_rows(c1, mul(wall, -1.0), th1);
    top.reverse();
    let (w0, w1) = (*rows.last().unwrap(), top[0]);
    if s > 0.0 {
        for w in [add(w0, mul(wall, s)), sub(w1, mul(wall, s))] {
            rows.push(w);
            bands.push(Band::Wall);
        }
    }
    for (i, &r) in top.iter().enumerate() {
        bands.push(if i == 0 { Band::Wall } else { Band::TopEdge });
        rows.push(r);
    }
    Profile { rows, bands, support: s }
}

/// Fills rings (an outer counter-clockwise ring, then holes clockwise) with quads. Indices below the rings' total
/// point count are ring points (rings back to back), the rest are the returned new points. Counter-clockwise.
struct Fill {
    points: Vec<P2>,
    quads: Vec<[usize; 4]>,
}

fn quad_ok(all: &[P2], q: &[usize; 4], eps: f64) -> bool {
    (0..4).all(|i| {
        let (a, b, c) = (all[q[i]], all[q[(i + 1) % 4]], all[q[(i + 2) % 4]]);
        cross(sub(b, a), sub(c, b)) > eps
    })
}

/// A simple quad: one reflex corner at most, so a diagonal still splits it into two faces the right way up.
fn quad_simple(all: &[P2], q: &[usize; 4], eps: f64) -> bool {
    let tri = |a: usize, b: usize, c: usize| cross(sub(all[q[b]], all[q[a]]), sub(all[q[c]], all[q[b]])) > eps;
    (tri(0, 1, 2) && tri(2, 3, 0)) || (tri(1, 2, 3) && tri(3, 0, 1))
}

fn all_ok(all: &[P2], quads: &[[usize; 4]], eps: f64) -> bool {
    quads.iter().all(|q| quad_ok(all, q, eps))
}

fn smooth(all: &mut [P2], fixed: usize, quads: &[[usize; 4]], iterations: usize) {
    let mut nb: Vec<Vec<usize>> = vec![Vec::new(); all.len()];
    for q in quads {
        for i in 0..4 {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            if !nb[a].contains(&b) {
                nb[a].push(b);
                nb[b].push(a);
            }
        }
    }
    for _ in 0..iterations {
        let prev = all.to_vec();
        for v in fixed..all.len() {
            if !nb[v].is_empty() {
                let s = nb[v].iter().fold([0.0, 0.0], |s, &w| add(s, prev[w]));
                all[v] = mul(s, 1.0 / nb[v].len() as f64);
            }
        }
    }
}

/// Smooths the new points and keeps the first layout whose quads are all convex: smoothed, then as made. With
/// `simple_ok` (the last resort) a layout whose quads are only simple will do.
fn settle(base: &[P2], sizes: &[usize], points: Vec<P2>, quads: Vec<[usize; 4]>, eps: f64, simple_ok: bool) -> Option<Fill> {
    let fixed = base.len();
    let first: Vec<P2> = base.iter().copied().chain(points.iter().copied()).collect();
    let mut smoothed = first.clone();
    smooth(&mut smoothed, fixed, &quads, 60);
    let flat = |all: &[P2]| embedded(all, sizes, &quads);
    let simple = |all: &[P2]| quads.iter().all(|q| quad_simple(all, q, eps));
    let pick = [&smoothed, &first]
        .into_iter()
        .find(|all| all_ok(all, &quads, eps) && flat(all))
        .or_else(|| if simple_ok { [&smoothed, &first].into_iter().find(|all| simple(all) && flat(all)) } else { None })?;
    // A quad with a reflex corner starts at a corner whose diagonal splits it the right way up, since the quad is
    // drawn (and Max triangulates it) as a fan from its first corner.
    let fan_ok = |q: &[usize; 4]| {
        let tri = |a: usize, b: usize, c: usize| cross(sub(pick[q[b]], pick[q[a]]), sub(pick[q[c]], pick[q[b]])) > eps;
        tri(0, 1, 2) && tri(2, 3, 0)
    };
    let quads = quads.into_iter().map(|q| if fan_ok(&q) { q } else { [q[1], q[2], q[3], q[0]] }).collect();
    Some(Fill { points: pick[fixed..].to_vec(), quads })
}

/// No fold: the quads' corners add up to a full turn round every new point and to the rings' own inner angle at
/// every ring point (rings back to back at the start of `all`, `sizes` points each).
fn embedded(all: &[P2], sizes: &[usize], quads: &[[usize; 4]]) -> bool {
    use std::f64::consts::TAU;
    let corner = |prev: P2, at: P2, next: P2| {
        let (a, b) = (sub(next, at), sub(prev, at));
        cross(a, b).atan2(dot(a, b)).rem_euclid(TAU)
    };
    let mut sum = vec![0.0; all.len()];
    for q in quads {
        for i in 0..4 {
            sum[q[i]] += corner(all[q[(i + 3) % 4]], all[q[i]], all[q[(i + 1) % 4]]);
        }
    }
    let mut want = vec![TAU; all.len()];
    let mut at = 0;
    for &n in sizes {
        for i in 0..n {
            want[at + i] = corner(all[at + (i + n - 1) % n], all[at + i], all[at + (i + 1) % n]);
        }
        at += n;
    }
    (0..all.len()).all(|v| (sum[v] - want[v]).abs() < 1e-6)
}

/// A Coons grid of quads filling a ring of 2 (a + b) points whose corners are at 0, a, a + b and 2a + b.
fn grid(ring: &[P2], a: usize, b: usize) -> (Vec<P2>, Vec<[usize; 4]>) {
    let n = ring.len();
    let mut points = Vec::new();
    let mut ids = vec![0usize; (a + 1) * (b + 1)];
    let (c00, c10, c11, c01) = (ring[0], ring[a], ring[a + b], ring[2 * a + b]);
    for j in 0..=b {
        for i in 0..=a {
            ids[j * (a + 1) + i] = if j == 0 {
                i
            } else if i == a {
                a + j
            } else if j == b {
                2 * a + b - i
            } else if i == 0 {
                (2 * a + 2 * b - j) % n
            } else {
                let (u, v) = (i as f64 / a as f64, j as f64 / b as f64);
                let (bottom, top) = (ring[i], ring[2 * a + b - i]);
                let (left, right) = (ring[(2 * a + 2 * b - j) % n], ring[a + j]);
                let ruled = add(add(mul(bottom, 1.0 - v), mul(top, v)), add(mul(left, 1.0 - u), mul(right, u)));
                let corner = add(add(mul(c00, (1.0 - u) * (1.0 - v)), mul(c10, u * (1.0 - v))), add(mul(c01, (1.0 - u) * v), mul(c11, u * v)));
                points.push(sub(ruled, corner));
                n + points.len() - 1
            };
        }
    }
    let at = |i: usize, j: usize| ids[j * (a + 1) + i];
    let quads = (0..b).flat_map(|j| (0..a).map(move |i| (i, j))).map(|(i, j)| [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]).collect();
    (points, quads)
}

fn along(ring: &[P2], start: usize, frac: f64) -> P2 {
    let n = ring.len();
    let per = perimeter(ring);
    let mut s = frac.rem_euclid(1.0) * per;
    for k in 0..n {
        let (a, b) = (ring[(start + k) % n], ring[(start + k + 1) % n]);
        let l = len(sub(b, a));
        if s <= l || k == n - 1 {
            return lerp(a, b, if l > 0.0 { (s / l).min(1.0) } else { 0.0 });
        }
        s -= l;
    }
    ring[start]
}

const SQUAREST_WORST: f64 = 0.35;

/// How square a layout's quads are: the sine of the worst corner, and the mean over all corners. The grid's own
/// four corners do not count for the worst: on a round end they are flat by nature.
fn squareness(all: &[P2], quads: &[[usize; 4]], ring: &Ring) -> (f64, f64) {
    let flat = [0, ring.a, ring.a + ring.b, 2 * ring.a + ring.b];
    let (mut worst, mut sum) = (1.0f64, 0.0);
    for q in quads {
        for i in 0..4 {
            let (p, c, n) = (all[q[(i + 3) % 4]], all[q[i]], all[q[(i + 1) % 4]]);
            let s = cross(unit(sub(c, p)), unit(sub(n, c)));
            if !flat.contains(&q[i]) {
                worst = worst.min(s);
            }
            sum += s;
        }
    }
    (worst, sum / (4 * quads.len()).max(1) as f64)
}

/// The corners (distances along the outline) of the squarest grid over an outline the usual rule finds none for:
/// its convex sharp corners and even points are tried in all fours on a coarse ring, then the corners that are not
/// sharp ones slide to where the grid is squarest.
fn squarest_corners(poly: &[P2], options: &RingOptions) -> Option<[f64; 4]> {
    let n = poly.len();
    let mut cum = vec![0.0];
    for i in 0..n {
        cum.push(cum[i] + len(sub(poly[(i + 1) % n], poly[i])));
    }
    let per = cum[n];
    let turn = |i: usize| {
        let (a, b) = (sub(poly[i], poly[(i + n - 1) % n]), sub(poly[(i + 1) % n], poly[i]));
        cross(a, b).atan2(dot(a, b))
    };
    // An end's own corners turn more than 60 degrees; smaller ones may lie on a side.
    let end = |i: usize| turn(i) > 60f64.to_radians();
    let mut sharp: Vec<usize> = (0..n).filter(|&i| turn(i) > 35f64.to_radians()).collect();
    sharp.sort_by(|&x, &y| turn(y).total_cmp(&turn(x)));
    sharp.truncate(8);
    let mut places: Vec<(f64, bool, bool)> = sharp.iter().map(|&i| (cum[i], true, end(i))).collect();
    for k in 0..12 {
        let s = per * k as f64 / 12.0;
        if places.iter().all(|p| (p.0 - s).abs() > per / 48.0) {
            places.push((s, false, false));
        }
    }
    places.sort_by(|x, y| x.0.total_cmp(&y.0));
    let score = |c: [f64; 4], ends: usize| {
        let OutlineRing { points, kinds, a, b, .. } = outline_ring(poly, 32, &RingOptions { corners: Some(c), support: 0.0, ..*options });
        let ring = Ring { points, kinds, a, b, reach: Vec::new() };
        let (points, quads) = grid(&ring.points, a, b);
        let (worst, mean) = squareness(&[ring.points.as_slice(), &points].concat(), &quads, &ring);
        mean + worst.min(0.0) + 0.2 * ends as f64
    };
    let m = places.len();
    let mut best: Option<([usize; 4], f64)> = None;
    for a in 0..m {
        for b in a + 1..m {
            for c in b + 1..m {
                for d in c + 1..m {
                    let four = [a, b, c, d].map(|i| places[i]);
                    let s = score(four.map(|x| x.0), four.iter().filter(|x| x.2).count());
                    if best.is_none_or(|x| s > x.1) {
                        best = Some(([a, b, c, d], s));
                    }
                }
            }
        }
    }
    let (picked, mut most) = best?;
    let mut corners = picked.map(|i| places[i].0);
    let ends = picked.iter().filter(|&&i| places[i].2).count();
    let mut step = per / 24.0;
    while step > per / 1600.0 {
        let before = most;
        for k in (0..4).filter(|&k| !places[picked[k]].1) {
            for to in [corners[k] - step, corners[k] + step] {
                let low = if k == 0 { corners[3] - per } else { corners[k - 1] };
                let high = if k == 3 { corners[0] + per } else { corners[k + 1] };
                if to <= low || to >= high || !(0.0..per).contains(&to) {
                    continue;
                }
                let moved = std::array::from_fn(|i| if i == k { to } else { corners[i] });
                let s = score(moved, ends);
                if s > most + 1e-6 {
                    (corners, most) = (moved, s);
                }
            }
        }
        if most == before {
            step /= 2.0;
        }
    }
    Some(corners)
}

/// A point that far along an outline.
struct Track<'a> {
    poly: &'a [P2],
    cum: Vec<f64>,
}

impl<'a> Track<'a> {
    fn new(poly: &'a [P2]) -> Self {
        let mut cum = vec![0.0];
        for i in 0..poly.len() {
            cum.push(cum[i] + len(sub(poly[(i + 1) % poly.len()], poly[i])));
        }
        Self { poly, cum }
    }
    fn per(&self) -> f64 {
        self.cum[self.poly.len()]
    }
    fn at(&self, s: f64) -> P2 {
        let n = self.poly.len();
        let s = s.rem_euclid(self.per());
        let i = self.cum.partition_point(|&c| c <= s).saturating_sub(1).min(n - 1);
        let l = self.cum[i + 1] - self.cum[i];
        lerp(self.poly[i], self.poly[(i + 1) % n], if l > 0.0 { (s - self.cum[i]) / l } else { 0.0 })
    }
}

/// Steps of the walk that pairs a strip's two long sides.
const PAIRING: usize = 240;

/// Pairs two sides, both walked the same way in `PAIRING` steps, so that the lines across are short: where a strip
/// bends, the outer side moves on faster, up to twice as fast. Returns the paired positions, 0..=PAIRING each.
fn pair_sides(a: &dyn Fn(f64) -> P2, b: &dyn Fn(f64) -> P2) -> Vec<[f64; 2]> {
    let m = PAIRING;
    let (pa, pb): (Vec<P2>, Vec<P2>) = (0..=m).map(|i| (a(i as f64), b(i as f64))).unzip();
    let far = |i: usize, j: usize| {
        let d = sub(pa[i], pb[j]);
        dot(d, d)
    };
    let mut cost = vec![f64::INFINITY; (m + 1) * (m + 1)];
    let mut from = vec![(0u8, 0u8); (m + 1) * (m + 1)];
    cost[0] = 0.0;
    for i in 1..=m {
        for j in 1..=m {
            for (di, dj) in [(1, 1), (1, 2), (2, 1)] {
                if i >= di && j >= dj {
                    let c = cost[(i - di) * (m + 1) + j - dj] + far(i, j) * (di + dj) as f64;
                    if c < cost[i * (m + 1) + j] {
                        cost[i * (m + 1) + j] = c;
                        from[i * (m + 1) + j] = (di as u8, dj as u8);
                    }
                }
            }
        }
    }
    let (mut i, mut j) = (m, m);
    let mut path = vec![[m as f64, m as f64]];
    while i > 0 && j > 0 {
        let (di, dj) = from[i * (m + 1) + j];
        (i, j) = (i - di as usize, j - dj as usize);
        path.push([i as f64, j as f64]);
    }
    path.reverse();
    // The walk steps on a lattice; averaged along its length it runs evenly.
    let n = path.len();
    let w = 6;
    (0..n)
        .map(|k| {
            let r = w.min(k).min(n - 1 - k);
            let sum = path[k - r..=k + r].iter().fold([0.0, 0.0], |s, &q| add(s, q));
            mul(sum, 1.0 / (2 * r + 1) as f64)
        })
        .collect()
}

/// A stretch of an outline: from a place on, `len` along it (against it when negative).
struct Side<'a> {
    track: &'a Track<'a>,
    from: f64,
    len: f64,
}

impl Side<'_> {
    /// The point `i` of `PAIRING` steps on.
    fn at(&self, i: f64) -> P2 {
        self.track.at(self.from + self.len * i / PAIRING as f64)
    }
    /// The ring's corners and support points strictly inside the stretch, in steps.
    fn fixed(&self, ring: &OutlineRing) -> Vec<(f64, Kind)> {
        let per = self.track.per();
        (0..ring.points.len())
            .filter(|&i| ring.kinds[i] != Kind::Plain)
            .map(|i| (((ring.places[i] - self.from) * self.len.signum()).rem_euclid(per), ring.kinds[i]))
            .filter(|&(d, _)| d > 1e-9 * per && d < self.len.abs() - 1e-9 * per)
            .map(|(d, kind)| (d / self.len.abs() * PAIRING as f64, kind))
            .collect()
    }
}

type Row = Vec<(P2, Kind)>;

/// Two sides laid out in pairs, about `spacing` apart: every line across meets both in a point, and a corner or
/// support point on one side has its partner on the other. `ends` are the kinds of their first and last points.
fn paired(sides: [&Side; 2], fixed: [Vec<(f64, Kind)>; 2], ends: [[Kind; 2]; 2], spacing: f64) -> [Row; 2] {
    let m = PAIRING as f64;
    let path = pair_sides(&|i| sides[0].at(i), &|j| sides[1].at(j));
    // How far along the walk a position of either side lies, and back.
    let along = |q: &[f64; 2]| (q[0] + q[1]) / 2.0;
    let find = |value: f64, key: &dyn Fn(&[f64; 2]) -> f64| -> [f64; 2] {
        let k = path.partition_point(|q| key(q) < value).clamp(1, path.len() - 1);
        let (a, b) = (path[k - 1], path[k]);
        let d = key(&b) - key(&a);
        lerp(a, b, if d > 0.0 { ((value - key(&a)) / d).clamp(0.0, 1.0) } else { 0.0 })
    };
    let step = m / ((sides[0].len.abs() + sides[1].len.abs()) / 2.0 / spacing).round().max(1.0);
    let mut marks: Vec<(f64, usize, f64, Kind)> = Vec::new();
    for w in 0..2 {
        marks.extend(fixed[w].iter().map(|&(own, kind)| (along(&find(own, &|q| q[w])), w, own, kind)));
    }
    marks.sort_by(|p, q| p.0.total_cmp(&q.0));
    // Lines across: how far along the walk, and the fixed place and kind on either side.
    let mut lines: Vec<(f64, [Option<(f64, Kind)>; 2])> = vec![(0.0, [0, 1].map(|w| Some((0.0, ends[w][0]))))];
    for (t, w, own, kind) in marks {
        match lines.last_mut() {
            Some(last) if last.0 > 0.0 && last.1[w].is_none() && t - last.0 < 0.6 * step => last.1[w] = Some((own, kind)),
            _ => lines.push((t, std::array::from_fn(|x| (x == w).then_some((own, kind))))),
        }
    }
    lines.push((m, [0, 1].map(|w| Some((m, ends[w][1])))));
    let mut out: [Row; 2] = [Vec::new(), Vec::new()];
    let mut put = |t: f64, on: [Option<(f64, Kind)>; 2]| {
        let q = find(t, &along);
        for w in 0..2 {
            let (own, kind) = on[w].unwrap_or((q[w], Kind::Plain));
            out[w].push((sides[w].at(own), kind));
        }
    };
    for pair in lines.windows(2) {
        let ((t, on), (next, then)) = (pair[0], pair[1]);
        put(t, on);
        let beside = (0..2).any(|w| {
            let kinds = (on[w].map(|f| f.1), then[w].map(|f| f.1));
            matches!(kinds, (Some(Kind::Sharp), Some(Kind::SupportAfter | Kind::SupportBefore)) | (Some(Kind::SupportAfter | Kind::SupportBefore), Some(Kind::Sharp)))
        });
        let count = if beside { 1 } else { ((next - t) / step).round().max(1.0) as usize };
        for c in 1..count {
            put(t + (next - t) * c as f64 / count as f64, [None, None]);
        }
    }
    put(m, lines[lines.len() - 1].1);
    out
}

/// The ring with those four corners, its two long sides laid out in pairs.
fn paired_ring(poly: &[P2], corners: [f64; 4], segments: usize, options: &RingOptions) -> Ring {
    let track = Track::new(poly);
    let per = track.per();
    let r = outline_ring(poly, segments, &RingOptions { corners: Some(corners), ..*options });
    let span = |k: usize| (corners[(k + 1) % 4] - corners[k]).rem_euclid(per);
    let x = if span(0) + span(2) >= span(1) + span(3) { 0 } else { 1 };
    let sides = [Side { track: &track, from: corners[x], len: span(x) }, Side { track: &track, from: corners[(x + 3) % 4], len: -span(x + 2) }];
    let starts = [0, r.a, r.a + r.b, 2 * r.a + r.b, 2 * (r.a + r.b)];
    let kind = |k: usize| r.kinds[starts[k] % r.kinds.len()];
    let fixed = [sides[0].fixed(&r), sides[1].fixed(&r)];
    let [one, other] = paired([&sides[0], &sides[1]], fixed, [[kind(x), kind(x + 1)], [kind(x + 3), kind(x + 2)]], per / segments.max(4) as f64);
    let n = one.len() - 1;
    let short = |k: usize| (starts[k]..starts[k + 1]).map(|i| (r.points[i], r.kinds[i])).collect::<Row>();
    let back: Row = other[1..].iter().rev().copied().collect();
    let sides = if x == 0 { [one[..n].to_vec(), short(1), back, short(3)] } else { [short(0), one[..n].to_vec(), short(2), back] };
    let (a, b) = (sides[0].len(), sides[1].len());
    let (points, kinds) = sides.concat().into_iter().unzip();
    Ring { points, kinds, a, b, reach: Vec::new() }
}

/// An outline and its hole with the same number of corners, every stretch between two corners laid out in pairs, so
/// that the rows between them run on all the way round. The hole runs the other way round: its point across from the
/// outline's point i is the one i from its end.
fn matched(outer: &[P2], hole: &[P2], spacing: f64, options: &RingOptions) -> Option<[Ring; 2]> {
    let tracks = [Track::new(outer), Track::new(hole)];
    let rings = [0, 1].map(|w| outline_ring(tracks[w].poly, ((tracks[w].per() / spacing).round() as usize).max(12), &RingOptions { even_runs: true, ..*options }));
    let corners = [0, 1].map(|w| (0..rings[w].points.len()).filter(|&i| rings[w].kinds[i] == Kind::Sharp).map(|i| (rings[w].places[i], rings[w].points[i])).collect::<Vec<_>>());
    let k = corners[0].len();
    if corners[1].len() != k || tracks[0].per() > 4.0 * tracks[1].per() {
        return None;
    }
    let across = |shift: usize, i: usize| corners[1][(shift + 2 * k - i) % k];
    let shift = (0..k).min_by(|&x, &y| {
        let cost = |s: usize| (0..k).map(|i| len(sub(corners[0][i].1, across(s, i).1))).sum::<f64>();
        cost(x).total_cmp(&cost(y))
    })?;
    let mut rows: [Row; 2] = [Vec::new(), Vec::new()];
    let stretch = |from: f64, to: f64, per: f64| if k == 1 { per } else { (to - from).rem_euclid(per) };
    for i in 0..k {
        let (from, to) = (corners[0][i].0, corners[0][(i + 1) % k].0);
        let one = Side { track: &tracks[0], from, len: stretch(from, to, tracks[0].per()) };
        let (from, to) = (across(shift, i).0, across(shift, i + 1).0);
        let other = Side { track: &tracks[1], from, len: -stretch(to, from, tracks[1].per()) };
        let fixed = [one.fixed(&rings[0]), other.fixed(&rings[1])];
        for (row, mut part) in rows.iter_mut().zip(paired([&one, &other], fixed, [[Kind::Sharp; 2]; 2], spacing)) {
            part.pop();
            row.extend(part);
        }
    }
    rows[1].reverse();
    Some(rows.map(|row| {
        let (points, kinds) = row.into_iter().unzip();
        Ring { points, kinds, a: 0, b: 0, reach: Vec::new() }
    }))
}

/// Straight rows from an outline to a hole that `matched` laid out with it.
fn frame(outer: &[P2], hole: &[P2], eps: f64) -> Option<Fill> {
    let n = outer.len();
    let across = |i: usize| n - 1 - i % n;
    let gap = (0..n).map(|i| len(sub(outer[i], hole[across(i)]))).sum::<f64>() / n as f64;
    let bands = ((gap * n as f64 / perimeter(outer)).round() as usize).max(1);
    let mut points = Vec::new();
    for k in 1..bands {
        points.extend((0..n).map(|i| lerp(outer[i], hole[across(i)], k as f64 / bands as f64)));
    }
    let id = |k: usize, i: usize| match k {
        0 => i % n,
        k if k == bands => n + across(i),
        k => n + k * n + i % n,
    };
    let quads = (0..bands).flat_map(|k| (0..n).map(move |i| (k, i))).map(|(k, i)| [id(k, i), id(k, i + 1), id(k + 1, i + 1), id(k + 1, i)]).collect();
    settle(&[outer, hole].concat(), &[n, n], points, quads, eps, false)
}

/// Rings of quads from a hole out to the outline. Rings step their point counts through strip.rs transitions.
fn annulus(outer: &[P2], hole: &[P2], eps: f64) -> Option<Fill> {
    let (no, nh) = (outer.len(), hole.len());
    let h_ids: Vec<usize> = (0..nh).map(|i| no + (nh - i) % nh).collect();
    let h: Vec<P2> = (0..nh).map(|i| hole[(nh - i) % nh]).collect();
    let samples = 64;
    let start = (0..nh)
        .min_by(|&x, &y| {
            let cost = |s: usize| (0..samples).map(|m| len(sub(along(&h, s, m as f64 / samples as f64), along(outer, 0, m as f64 / samples as f64)))).sum::<f64>();
            cost(x).total_cmp(&cost(y))
        })
        .unwrap_or(0);
    let step = (perimeter(outer) / no as f64 + perimeter(&h) / nh as f64) / 2.0;
    let gap = h
        .iter()
        .map(|&p| (0..no).map(|j| seg_dist(p, outer[j], outer[(j + 1) % no])).fold(f64::INFINITY, f64::min))
        .sum::<f64>()
        / nh as f64;
    let mut bands = ((gap / step).round() as usize).max(1);
    let counts = loop {
        let d = no as i64 - nh as i64;
        let c: Vec<usize> = (0..=bands).map(|k| (nh as i64 + 2 * ((d / 2) as f64 * k as f64 / bands as f64).round() as i64) as usize).collect();
        if c.windows(2).all(|w| w[0].abs_diff(w[1]) <= 2 * w[0].min(w[1])) {
            break c;
        }
        bands += 1;
        if bands > 64 {
            return None;
        }
    };
    let base: Vec<P2> = outer.iter().chain(hole.iter()).copied().collect();
    let mut points: Vec<P2> = Vec::new();
    // Ring k's ids; ring 0 is the hole (from `start`), the last the outline.
    let mut rings: Vec<Vec<usize>> = vec![(0..nh).map(|i| h_ids[(start + i) % nh]).collect()];
    for (k, &c) in counts.iter().enumerate().take(bands).skip(1) {
        let f = k as f64 / bands as f64;
        rings.push(
            (0..c)
                .map(|j| {
                    let u = j as f64 / c as f64;
                    points.push(lerp(along(&h, start, u), along(outer, 0, u), f));
                    base.len() + points.len() - 1
                })
                .collect(),
        );
    }
    rings.push((0..no).collect());
    let mut quads = Vec::new();
    for pair in rings.windows(2) {
        let (inner, outer_ids) = (&pair[0], &pair[1]);
        let fill = strip::fill(inner.len(), outer_ids.len())?;
        let mut mids = Vec::new();
        for m in &fill.mids {
            let pos = |c: Corner, all: &[P2]| match c {
                Corner::Left(i) => all[inner[i % inner.len()]],
                Corner::Right(i) => all[outer_ids[i % outer_ids.len()]],
                Corner::Mid(_) => unreachable!(),
            };
            let all: Vec<P2> = base.iter().chain(points.iter()).copied().collect();
            let short = lerp(pos(m.short[0], &all), pos(m.short[1], &all), m.along);
            points.push(lerp(short, pos(m.long, &all), 0.5));
            mids.push(base.len() + points.len() - 1);
        }
        for q in &fill.quads {
            quads.push(q.map(|c| match c {
                Corner::Left(i) => inner[i % inner.len()],
                Corner::Right(i) => outer_ids[i % outer_ids.len()],
                Corner::Mid(m) => mids[m],
            }));
        }
    }
    settle(&base, &[no, nh], points, quads, eps, false)
}

fn seg_dist(p: P2, a: P2, b: P2) -> f64 {
    let ab = sub(b, a);
    let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-30)).clamp(0.0, 1.0);
    len(sub(p, add(a, mul(ab, t))))
}

/// Any rings with even point counts: triangles between every other point (holes bridged in), each split into
/// three quads through its centre and edge midpoints; the odd ring points are the outline edges' midpoints.
fn tri_split(rings: &[Vec<P2>], parity: &[usize], eps: f64) -> Option<Fill> {
    let base: Vec<P2> = rings.iter().flatten().copied().collect();
    let mut offsets = vec![0usize];
    for r in rings {
        offsets.push(offsets.last().unwrap() + r.len());
    }
    let evens = |r: usize| -> Vec<usize> { (parity[r]..rings[r].len()).step_by(2).map(|i| offsets[r] + i).collect() };
    let mut poly = evens(0);
    let mut holes: Vec<Vec<usize>> = (1..rings.len()).map(evens).collect();
    holes.sort_by(|x, y| {
        let mx = |h: &Vec<usize>| h.iter().map(|&v| base[v][0]).fold(f64::MIN, f64::max);
        mx(y).total_cmp(&mx(x))
    });
    for k in 0..holes.len() {
        let hole = holes[k].clone();
        let hi = (0..hole.len()).max_by(|&x, &y| base[hole[x]][0].total_cmp(&base[hole[y]][0]))?;
        let hp = base[hole[hi]];
        let mut cands: Vec<usize> = (0..poly.len()).collect();
        cands.sort_by(|&x, &y| len(sub(base[poly[x]], hp)).total_cmp(&len(sub(base[poly[y]], hp))));
        let blocked = |a: P2, b: P2, loop_: &[usize]| {
            let n = loop_.len();
            (0..n).any(|i| {
                let (c, d) = (base[loop_[i]], base[loop_[(i + 1) % n]]);
                segments_cross(a, b, c, d)
            })
        };
        let pi = *cands.iter().find(|&&ci| {
            let pp = base[poly[ci]];
            !blocked(hp, pp, &poly) && holes.iter().all(|h| !blocked(hp, pp, h))
        })?;
        let mut merged = poly[..=pi].to_vec();
        merged.extend((0..=hole.len()).map(|i| hole[(hi + i) % hole.len()]));
        merged.extend_from_slice(&poly[pi..]);
        poly = merged;
        holes[k].clear();
    }
    let mut tris = ear_clip(poly, &base, eps)?;
    // Interior points on a triangular lattice as fine as the outline's corners, so the triangles stay even inside
    // and no outline point gathers a fan of them.
    let step = {
        let mut lengths: Vec<f64> = (0..rings.len()).flat_map(|r| evens(r).windows(2).map(|w| len(sub(base[w[1]], base[w[0]]))).collect::<Vec<_>>()).collect();
        lengths.sort_by(f64::total_cmp);
        lengths[lengths.len() / 2].max(1e-9)
    };
    let (lo, hi) = bounds(&rings[0]);
    let mut verts = base.clone();
    let mut row = 0;
    let mut y = lo[1] + step * 0.5;
    while y < hi[1] {
        let mut x = lo[0] + if row % 2 == 1 { step } else { step * 0.5 };
        while x < hi[0] {
            let p = [x, y];
            let clear = inside(p, &rings[0])
                && rings[1..].iter().all(|r| !inside(p, r))
                && rings.iter().all(|r| (0..r.len()).all(|i| seg_dist(p, r[i], r[(i + 1) % r.len()]) > 0.6 * step));
            if clear && let Some(t) = tris.iter().position(|t| {
                let (a, b, c) = (verts[t[0]], verts[t[1]], verts[t[2]]);
                cross(sub(b, a), sub(p, a)) >= 0.0 && cross(sub(c, b), sub(p, b)) >= 0.0 && cross(sub(a, c), sub(p, c)) >= 0.0
            }) {
                verts.push(p);
                let v = verts.len() - 1;
                let [a, b, c] = tris[t];
                tris[t] = [a, b, v];
                tris.push([b, c, v]);
                tris.push([c, a, v]);
            }
            x += step;
        }
        y += step * 0.75f64.sqrt();
        row += 1;
    }
    delaunay_flips(&mut tris, &verts);

    let ring_of = |v: usize| (v < base.len()).then(|| offsets.partition_point(|&o| o <= v) - 1);
    let mut points: Vec<P2> = verts[base.len()..].to_vec();
    let mut mids: HashMap<(usize, usize), usize> = HashMap::new();
    let mut quads = Vec::new();
    for t in &tris {
        let mut mid = |u: usize, v: usize, points: &mut Vec<P2>| -> usize {
            if let (Some(r), Some(rv)) = (ring_of(u), ring_of(v))
                && r == rv
            {
                let n = rings[r].len();
                let (lu, lv) = (u - offsets[r], v - offsets[r]);
                if (lu + 2) % n == lv {
                    return offsets[r] + (lu + 1) % n;
                }
                if (lv + 2) % n == lu {
                    return offsets[r] + (lv + 1) % n;
                }
            }
            *mids.entry((u.min(v), u.max(v))).or_insert_with(|| {
                points.push(lerp(verts[u], verts[v], 0.5));
                base.len() + points.len() - 1
            })
        };
        let m = [mid(t[0], t[1], &mut points), mid(t[1], t[2], &mut points), mid(t[2], t[0], &mut points)];
        points.push(mul(add(add(verts[t[0]], verts[t[1]]), verts[t[2]]), 1.0 / 3.0));
        let c = base.len() + points.len() - 1;
        for i in 0..3 {
            quads.push([t[i], m[i], c, m[(i + 2) % 3]]);
        }
    }
    settle(&base, &rings.iter().map(Vec::len).collect::<Vec<_>>(), points, quads, eps, true)
}

/// Flips the diagonal between two triangles while the far corner of one lies in the other's circumcircle, so the
/// triangles are as round as their corners allow. Edges with one triangle (the outline) never flip.
fn delaunay_flips(tris: &mut [[usize; 3]], pos: &[P2]) {
    let in_circle = |a: P2, b: P2, c: P2, d: P2| {
        let r = |p: P2| [p[0] - d[0], p[1] - d[1], (p[0] - d[0]).powi(2) + (p[1] - d[1]).powi(2)];
        let (a, b, c) = (r(a), r(b), r(c));
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0]) > 1e-12
    };
    let area = |a: usize, b: usize, c: usize| cross(sub(pos[b], pos[a]), sub(pos[c], pos[b]));
    let edges = |t: [usize; 3]| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])];
    let mut owner: HashMap<(usize, usize), usize> = HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        for e in edges(*t) {
            owner.insert(e, i);
        }
    }
    let mut stack: Vec<(usize, usize)> = owner.keys().copied().collect();
    stack.sort();
    let mut budget = 100 * tris.len() + 100;
    while let Some((a, b)) = stack.pop() {
        let (Some(&t1), Some(&t2)) = (owner.get(&(a, b)), owner.get(&(b, a))) else { continue };
        let third = |t: [usize; 3]| t.iter().copied().find(|&v| v != a && v != b).unwrap_or(a);
        let (c, d) = (third(tris[t1]), third(tris[t2]));
        if c == d || !in_circle(pos[a], pos[b], pos[c], pos[d]) || area(a, d, c) <= 0.0 || area(d, b, c) <= 0.0 {
            continue;
        }
        if budget == 0 {
            break;
        }
        budget -= 1;
        for e in edges(tris[t1]).into_iter().chain(edges(tris[t2])) {
            owner.remove(&e);
        }
        tris[t1] = [a, d, c];
        tris[t2] = [d, b, c];
        for (t, tri) in [(t1, tris[t1]), (t2, tris[t2])] {
            for e in edges(tri) {
                owner.insert(e, t);
            }
        }
        stack.extend([(a, d), (d, b), (b, c), (c, a)]);
    }
}

fn ear_clip(mut v: Vec<usize>, pos: &[P2], eps: f64) -> Option<Vec<[usize; 3]>> {
    let mut tris = Vec::new();
    let in_tri = |p: P2, a: P2, b: P2, c: P2| cross(sub(b, a), sub(p, a)) >= 0.0 && cross(sub(c, b), sub(p, b)) >= 0.0 && cross(sub(a, c), sub(p, c)) >= 0.0;
    while v.len() > 3 {
        let n = v.len();
        let mut best: Option<(usize, f64)> = None;
        for i in 0..n {
            let (a, b, c) = (v[(i + n - 1) % n], v[i], v[(i + 1) % n]);
            let (pa, pb, pc) = (pos[a], pos[b], pos[c]);
            if cross(sub(pb, pa), sub(pc, pb)) <= eps {
                continue;
            }
            if v.iter().any(|&w| w != a && w != b && w != c && in_tri(pos[w], pa, pb, pc)) {
                continue;
            }
            let ang = |p: P2, q: P2, r: P2| dot(unit(sub(q, p)), unit(sub(r, p))).clamp(-1.0, 1.0).acos();
            let q = ang(pa, pb, pc).min(ang(pb, pc, pa)).min(ang(pc, pa, pb));
            if best.is_none_or(|(_, bq)| q > bq) {
                best = Some((i, q));
            }
        }
        let (i, _) = best?;
        tris.push([v[(i + n - 1) % n], v[i], v[(i + 1) % n]]);
        v.remove(i);
    }
    // A flat last triangle still closes the polygon; its quads then fail the checks instead of leaving a hole.
    tris.push([v[0], v[1], v[2]]);
    Some(tris)
}

/// How a cap is filled.
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Grid,
    Rings,
    Frame,
    Split,
}

fn lay(rings: &[Vec<P2>], outer: &Ring, layout: Layout, eps: f64) -> Option<Fill> {
    match layout {
        Layout::Grid => {
            let (points, quads) = grid(&rings[0], outer.a, outer.b);
            settle(&rings[0], &[rings[0].len()], points, quads, eps, false)
        }
        Layout::Rings => annulus(&rings[0], &rings[1], eps),
        Layout::Frame => frame(&rings[0], &rings[1], eps),
        Layout::Split => None,
    }
}

fn fill_cap(rings: &[Vec<P2>], parity: &[usize], outer: &Ring, layout: Layout, eps: f64) -> Result<Fill, String> {
    lay(rings, outer, layout, eps)
        .or_else(|| tri_split(rings, parity, eps))
        .ok_or_else(|| "a cap cannot be filled with quads: does an outline cross itself or another one?".to_string())
}

struct Region {
    outer: Vec<P2>,
    holes: Vec<Vec<P2>>,
}

/// Outlines inside an odd number of others are holes of the smallest outline around them.
fn regions(loops: &[Vec<P2>]) -> Result<Vec<Region>, String> {
    let loops: Vec<Vec<P2>> = loops.iter().map(|l| clean(l)).filter(|l| l.len() >= 3 && signed_area(l).abs() > 1e-12).collect();
    if loops.is_empty() {
        return Err("the shape has no closed outline with an area".into());
    }
    let depth: Vec<usize> = (0..loops.len()).map(|i| (0..loops.len()).filter(|&j| j != i && inside(loops[i][0], &loops[j])).count()).collect();
    let mut out: Vec<Region> = Vec::new();
    let mut index = vec![usize::MAX; loops.len()];
    for i in 0..loops.len() {
        if depth[i].is_multiple_of(2) {
            let mut l = loops[i].clone();
            if signed_area(&l) < 0.0 {
                l.reverse();
            }
            index[i] = out.len();
            out.push(Region { outer: l, holes: Vec::new() });
        }
    }
    for i in 0..loops.len() {
        if depth[i] % 2 == 1 {
            let parent = (0..loops.len())
                .filter(|&j| depth[j] + 1 == depth[i] && inside(loops[i][0], &loops[j]))
                .min_by(|&x, &y| signed_area(&loops[x]).abs().total_cmp(&signed_area(&loops[y]).abs()));
            let Some(parent) = parent else { continue };
            let mut l = loops[i].clone();
            if signed_area(&l) > 0.0 {
                l.reverse();
            }
            out[index[parent]].holes.push(l);
        }
    }
    Ok(out)
}

/// Smoothing group bit per segment of a ring: runs between sharp corners alternate 0, 1 (2 for an odd last run).
fn runs(sharp: &[bool]) -> Vec<u32> {
    let n = sharp.len();
    let mut starts: Vec<usize> = (0..n).filter(|&i| sharp[i]).collect();
    if starts.len() == 1 {
        // shortcut: a lone crease is split by a second hard edge opposite it, which low poly shading then shows.
        starts.push((starts[0] + n / 2) % n);
        starts.sort();
    }
    if starts.is_empty() {
        return vec![0; n];
    }
    let k = starts.len();
    let mut out = vec![0; n];
    for (r, &s) in starts.iter().enumerate() {
        let bit = if r == k - 1 && k % 2 == 1 { 2 } else { (r % 2) as u32 };
        let end = starts[(r + 1) % k];
        let mut i = s;
        loop {
            out[i] = bit;
            i = (i + 1) % n;
            if i == end {
                break;
            }
        }
    }
    out
}

/// One unrolled side strip: vertex ids per row and column (column N repeats column 0), u per column, v per corner.
struct SideStrip {
    ids: Vec<Vec<u32>>,
    u: Vec<f64>,
    v: Vec<Vec<f64>>,
    quads: Vec<Vec<usize>>,
}

struct Builder {
    slab: Slab,
    uv_corners: Vec<(usize, [usize; 4])>,
    islands: Vec<Vec<P2>>,
}

impl Builder {
    fn point(&mut self, p: P2, z: f64) -> u32 {
        self.slab.points.push([p[0], p[1], z]);
        (self.slab.points.len() - 1) as u32
    }
    fn quad(&mut self, q: [u32; 4], mat: u8, group: u32) -> usize {
        self.slab.quads.push(q);
        self.slab.mats.push(mat);
        self.slab.groups.push(group);
        self.uv_corners.push((usize::MAX, [0; 4]));
        self.slab.quads.len() - 1
    }
}

pub fn build(loops: &[Vec<P2>], p: &OutlineParams) -> Result<Slab, String> {
    let regions = regions(loops)?;
    let longest = regions.iter().flat_map(|r| std::iter::once(&r.outer).chain(r.holes.iter())).map(|l| perimeter(l)).fold(0.0, f64::max);
    let spacing = longest / p.segments.clamp(8, 4096) as f64;
    let prof = profile(p);
    let s = prof.support;
    let mut b = Builder { slab: Slab::default(), uv_corners: Vec::new(), islands: Vec::new() };
    let mut strips: Vec<SideStrip> = Vec::new();
    let mut cap_quads: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
    let (row0, row_last) = (prof.rows[0], *prof.rows.last().unwrap());

    for region in &regions {
        let span = region.outer.iter().fold(0.0f64, |m, q| m.max(q[0].abs()).max(q[1].abs())).max(1e-6);
        let eps = 1e-12 * span * span;
        let outlines: Vec<&Vec<P2>> = std::iter::once(&region.outer).chain(region.holes.iter()).collect();
        let options = RingOptions { support: s, convex_corners: true, ..Default::default() };
        let count = |l: &[P2]| ((perimeter(l) / spacing).round() as usize).max(12);
        let ring_for = |l: &[P2], options: &RingOptions| {
            let OutlineRing { points, kinds, a, b, .. } = outline_ring(l, count(l), options);
            Ring { points, kinds, a, b, reach: Vec::new() }
        };
        let plain = || outlines.iter().map(|l| ring_for(l, &options)).collect::<Vec<Ring>>();
        // What a layout can do: 0 nothing, 1 fill the outline, 2 also fill what the edges leave of it.
        let inset = row0[0].max(row_last[0]) + s;
        let fit = |(rings, layout): &(Vec<Ring>, Layout)| {
            let moved = |d: f64| rings.iter().map(|r| r.offset(d)).collect::<Vec<_>>();
            let bent = |d: f64| rings.iter().zip(&moved(d)).any(|(r, m)| !offset_ok(&r.points, m));
            if bent(inset) || prof.rows.iter().any(|row| bent(row[0])) {
                return 0;
            }
            [0.0, inset].iter().take_while(|&&d| lay(&moved(d), &rings[0], *layout, eps).is_some()).count()
        };
        let laid = |mut rings: Vec<Ring>, layout: Layout| {
            set_reach(&mut rings);
            (rings, layout)
        };
        let strip = || {
            // Judged without support points: the rows beside them are thin on purpose.
            let ring = |c: [f64; 4], support: f64| paired_ring(outlines[0], c, count(outlines[0]), &RingOptions { support, ..options });
            let square = |r: &Ring| lay(std::slice::from_ref(&r.points), r, Layout::Grid, eps).is_some_and(|f| squareness(&[r.points.as_slice(), &f.points].concat(), &f.quads, r).0 > SQUAREST_WORST);
            squarest_corners(outlines[0], &options).filter(|&c| square(&ring(c, 0.0))).map(|c| laid(vec![ring(c, s)], Layout::Grid))
        };
        let (rings, layout) = match outlines.len() {
            1 => {
                let grid = laid(plain(), Layout::Grid);
                let fitted = fit(&grid);
                if fitted == 2 { Some(grid) } else { strip().filter(|c| fit(c) == 2).or((fitted == 1).then_some(grid)) }
            }
            2 => matched(outlines[0], outlines[1], spacing, &options)
                .map(|r| laid(r.into(), Layout::Frame))
                .filter(|c| fit(c) == 2)
                .or_else(|| Some(laid(plain(), Layout::Rings)).filter(|c| fit(c) > 0)),
            _ => None,
        }
        .unwrap_or_else(|| laid(outlines.iter().map(|l| ring_for(l, &RingOptions { even_runs: true, ..options })).collect(), Layout::Split));
        let mut loops_out: Vec<(Ring, Vec<Vec<u32>>)> = Vec::new();
        for ring in rings {
            let mut ids = Vec::new();
            for row in &prof.rows {
                let off = ring.offset(row[0]);
                if !offset_ok(&ring.points, &off) {
                    return Err("the edge, draft or support is wider than the outline's narrowest part: make it smaller".into());
                }
                ids.push(off.iter().map(|&q| b.point(q, row[1])).collect::<Vec<u32>>());
            }
            loops_out.push((ring, ids));
        }

        for (ring, ids) in &loops_out {
            let n = ring.points.len();
            let run = runs(&ring.kinds.iter().map(|&k| k == Kind::Sharp).collect::<Vec<bool>>());
            let mut quads = Vec::new();
            for (k, band) in prof.bands.iter().enumerate() {
                let mut row = Vec::new();
                for i in 0..n {
                    let j = (i + 1) % n;
                    let wall = 16u32 << run[i];
                    let (mat, group) = match (band, p.edge) {
                        (Band::Wall, _) => (MAT_SIDE, wall),
                        (_, Edge::Chamfer) => (MAT_EDGE, 128u32 << run[i]),
                        (Band::BottomEdge, _) => (MAT_EDGE, wall | 2),
                        (Band::TopEdge, _) => (MAT_EDGE, wall | 1),
                    };
                    row.push(b.quad([ids[k][i], ids[k][j], ids[k + 1][j], ids[k + 1][i]], mat, group));
                }
                quads.push(row);
            }
            let reference = (0..prof.rows.len()).min_by(|&x, &y| prof.rows[x][0].total_cmp(&prof.rows[y][0])).unwrap_or(0);
            let refp = ring.offset(prof.rows[reference][0]);
            let mut u = vec![0.0];
            for i in 0..n {
                u.push(u[i] + len(sub(refp[(i + 1) % n], refp[i])));
            }
            let col = |k: usize, i: usize| ids[k][i % n];
            let v: Vec<Vec<f64>> = (0..=n)
                .map(|i| {
                    let mut acc = vec![0.0];
                    for k in 1..prof.rows.len() {
                        let (pa, pb) = (b.slab.points[col(k - 1, i) as usize], b.slab.points[col(k, i) as usize]);
                        acc.push(acc[k - 1] + dist3(pa, pb));
                    }
                    acc
                })
                .collect();
            strips.push(SideStrip { ids: (0..prof.rows.len()).map(|k| (0..=n).map(|i| col(k, i)).collect()).collect(), u, v, quads });
        }

        for (c, (row, z)) in [(row_last, p.thickness), (row0, 0.0)].into_iter().enumerate() {
            let top = c == 0;
            let mut inner_ids: Vec<Vec<u32>> = Vec::new();
            let mut inner_rings: Vec<Vec<P2>> = Vec::new();
            for (ring, ids) in &loops_out {
                let edge = if top { ids.last().unwrap().clone() } else { ids[0].clone() };
                let mut inset = row[0];
                let mut cur = edge;
                if s > 0.0 {
                    let off = ring.offset(inset + s);
                    if !offset_ok(&ring.points, &off) {
                        return Err("the support is wider than the outline's narrowest part: make it smaller".into());
                    }
                    let next: Vec<u32> = off.iter().map(|&q| b.point(q, z)).collect();
                    let n = ring.points.len();
                    for i in 0..n {
                        let j = (i + 1) % n;
                        let q = [cur[i], cur[j], next[j], next[i]];
                        let q = if top { q } else { [q[3], q[2], q[1], q[0]] };
                        let qi = b.quad(q, if top { MAT_TOP } else { MAT_BOTTOM }, if top { 1 } else { 2 });
                        cap_quads[c].push(qi);
                    }
                    cur = next;
                    inset += s;
                }
                inner_rings.push(ring.offset(inset));
                inner_ids.push(cur);
            }
            // The fallback cuts triangles between every other point: the sharp corners should be among them.
            let parity: Vec<usize> = loops_out
                .iter()
                .map(|(r, _)| {
                    let odd = r.kinds.iter().enumerate().filter(|&(i, &k)| k == Kind::Sharp && i % 2 == 1).count();
                    let even = r.kinds.iter().enumerate().filter(|&(i, &k)| k == Kind::Sharp && i % 2 == 0).count();
                    usize::from(odd > even)
                })
                .collect();
            let fill = fill_cap(&inner_rings, &parity, &loops_out[0].0, layout, eps)?;
            let mut ids: Vec<u32> = inner_ids.into_iter().flatten().collect();
            for &q in &fill.points {
                ids.push(b.point(q, z));
            }
            for q in &fill.quads {
                let q = q.map(|v| ids[v]);
                let q = if top { q } else { [q[3], q[2], q[1], q[0]] };
                let qi = b.quad(q, if top { MAT_TOP } else { MAT_BOTTOM }, if top { 1 } else { 2 });
                cap_quads[c].push(qi);
            }
        }
    }

    uv_layout(&mut b, &strips, &cap_quads);
    Ok(b.slab)
}

/// Caps planar, side strips unrolled and cut into pieces about the caps' size, all at one scale packed into 0..1.
fn uv_layout(b: &mut Builder, strips: &[SideStrip], cap_quads: &[Vec<usize>; 2]) {
    let mut cap_area = 0.0;
    for (c, quads) in cap_quads.iter().enumerate() {
        let mut map: HashMap<u32, usize> = HashMap::new();
        let mut island = Vec::new();
        for &qi in quads {
            let q = b.slab.quads[qi];
            let local = q.map(|v| {
                *map.entry(v).or_insert_with(|| {
                    let p = b.slab.points[v as usize];
                    island.push(if c == 0 { [p[0], p[1]] } else { [-p[0], p[1]] });
                    island.len() - 1
                })
            });
            b.uv_corners[qi] = (b.islands.len(), local);
        }
        let (lo, hi) = bounds(&island);
        cap_area += (hi[0] - lo[0]) * (hi[1] - lo[1]);
        b.islands.push(island);
    }
    let side_area: f64 = strips.iter().map(|s| s.u.last().unwrap() * s.v.iter().map(|c| *c.last().unwrap()).fold(0.0, f64::max)).sum();
    let piece = ((cap_area + side_area) / 2.0).sqrt().max(1e-9);
    for strip in strips {
        let n = strip.u.len() - 1;
        let total = strip.u[n];
        let pieces = ((total / piece).round() as usize).clamp(1, n);
        let mut cuts = vec![0];
        for k in 1..pieces {
            let target = total * k as f64 / pieces as f64;
            let j = (1..n).min_by(|&x, &y| (strip.u[x] - target).abs().total_cmp(&(strip.u[y] - target).abs())).unwrap_or(1);
            if j > *cuts.last().unwrap() {
                cuts.push(j);
            }
        }
        cuts.push(n);
        for w in cuts.windows(2) {
            let (j0, j1) = (w[0], w[1]);
            let mut island = Vec::new();
            let rows = strip.ids.len();
            let at = |k: usize, j: usize| (j - j0) * rows + k;
            for j in j0..=j1 {
                for k in 0..rows {
                    island.push([strip.u[j], strip.v[j][k]]);
                }
            }
            for (k, row) in strip.quads.iter().enumerate() {
                for (i, &qi) in row.iter().enumerate().take(j1).skip(j0) {
                    b.uv_corners[qi] = (b.islands.len(), [at(k, i), at(k, i + 1), at(k + 1, i + 1), at(k + 1, i)]);
                }
            }
            b.islands.push(island);
        }
    }
    pack(b);
}

fn bounds(pts: &[P2]) -> (P2, P2) {
    pts.iter().fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]))
}

/// Shelf packing at one scale, tallest first, the shelf width giving the squarest result; then scaled into 0..1.
fn pack(b: &mut Builder) {
    let boxes: Vec<(P2, P2)> = b.islands.iter().map(|i| bounds(i)).collect();
    let size: Vec<P2> = boxes.iter().map(|(lo, hi)| sub(*hi, *lo)).collect();
    let area: f64 = size.iter().map(|s| s[0] * s[1]).sum();
    let gap = 0.02 * area.sqrt();
    let mut order: Vec<usize> = (0..size.len()).collect();
    order.sort_by(|&x, &y| size[y][1].total_cmp(&size[x][1]));
    let widest = size.iter().map(|s| s[0]).fold(0.0, f64::max);
    let place = |width: f64| -> (Vec<P2>, f64) {
        let mut at = vec![[0.0, 0.0]; size.len()];
        let (mut x, mut y, mut shelf, mut right) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for &i in &order {
            if x > 0.0 && x + size[i][0] > width {
                y += shelf + gap;
                x = 0.0;
                shelf = 0.0;
            }
            at[i] = [x, y];
            x += size[i][0] + gap;
            right = right.max(x - gap);
            shelf = shelf.max(size[i][1]);
        }
        (at, right.max(y + shelf))
    };
    let (at, side) = (0..24)
        .map(|k| place(widest.max(area.sqrt() * (0.8 + 0.1 * k as f64))))
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .unwrap_or_else(|| place(widest));
    let margin = 0.005;
    let scale = (1.0 - 2.0 * margin) / side.max(1e-12);
    let mut base = Vec::new();
    for (i, island) in b.islands.iter().enumerate() {
        base.push(b.slab.uvs.len());
        for &q in island {
            let local = sub(q, boxes[i].0);
            b.slab.uvs.push([margin + (at[i][0] + local[0]) * scale, margin + (at[i][1] + local[1]) * scale]);
        }
    }
    b.slab.uv_quads = b.uv_corners.iter().map(|&(island, q)| q.map(|v| (base[island] + v) as u32)).collect();
}


#[repr(C)]
pub struct OutlineExtrudeParams {
    pub thickness: f32,
    pub draft: f32,
    pub edge: i32,
    pub edge_size: f32,
    pub edge_segments: i32,
    pub support: f32,
    pub segments: i32,
}

pub struct OutlineMesh {
    points: Vec<f32>,
    quads: Vec<u32>,
    mats: Vec<u8>,
    groups: Vec<u32>,
    uvs: Vec<f32>,
    uv_quads: Vec<u32>,
}

/// # Safety
/// `params` points at a valid `McOutlineParams`; `points` holds xy pairs for every loop back to back, `loop_sizes`
/// `loop_count` point counts. Free the result with `mc_outline_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_outline_extrude(params: *const OutlineExtrudeParams, points: *const f32, loop_sizes: *const i32, loop_count: i32) -> *mut OutlineMesh {
    if params.is_null() || (loop_count > 0 && (points.is_null() || loop_sizes.is_null())) {
        crate::set_error("mc_outline_extrude: null input");
        return std::ptr::null_mut();
    }
    let raw = unsafe { &*params };
    let p = OutlineParams {
        thickness: (raw.thickness as f64).max(1e-4),
        draft: (raw.draft as f64).clamp(-60.0, 60.0),
        edge: match raw.edge {
            1 => Edge::Chamfer,
            2 => Edge::Round,
            _ => Edge::Sharp,
        },
        edge_size: (raw.edge_size as f64).max(0.0),
        edge_segments: raw.edge_segments.clamp(1, 32) as usize,
        support: (raw.support as f64).max(0.0),
        segments: raw.segments.clamp(8, 4096) as usize,
    };
    let sizes = if loop_count > 0 { unsafe { std::slice::from_raw_parts(loop_sizes, loop_count as usize) } } else { &[] };
    let total: usize = sizes.iter().map(|&s| s.max(0) as usize).sum();
    let flat = if total > 0 { unsafe { std::slice::from_raw_parts(points, total * 2) } } else { &[] };
    let mut loops = Vec::new();
    let mut at = 0;
    for &s in sizes {
        let s = s.max(0) as usize;
        loops.push((at..at + s).map(|i| [flat[2 * i] as f64, flat[2 * i + 1] as f64]).collect::<Vec<P2>>());
        at += s;
    }
    match build(&loops, &p) {
        Ok(slab) => Box::into_raw(Box::new(OutlineMesh {
            points: slab.points.iter().flat_map(|q| q.map(|x| x as f32)).collect(),
            quads: slab.quads.iter().flatten().copied().collect(),
            mats: slab.mats,
            groups: slab.groups,
            uvs: slab.uvs.iter().flat_map(|q| q.map(|x| x as f32)).collect(),
            uv_quads: slab.uv_quads.iter().flatten().copied().collect(),
        })),
        Err(e) => {
            crate::set_error(e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `mesh` comes from `mc_outline_extrude`; the pointers stay valid until `mc_outline_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_outline_result(
    mesh: *const OutlineMesh,
    point_count: *mut i32,
    points: *mut *const f32,
    quad_count: *mut i32,
    quads: *mut *const u32,
    mats: *mut *const u8,
    groups: *mut *const u32,
    uv_count: *mut i32,
    uvs: *mut *const f32,
    uv_quads: *mut *const u32,
) {
    let mesh = unsafe { &*mesh };
    unsafe {
        *point_count = (mesh.points.len() / 3) as i32;
        *points = mesh.points.as_ptr();
        *quad_count = mesh.mats.len() as i32;
        *quads = mesh.quads.as_ptr();
        *mats = mesh.mats.as_ptr();
        *groups = mesh.groups.as_ptr();
        *uv_count = (mesh.uvs.len() / 2) as i32;
        *uvs = mesh.uvs.as_ptr();
        *uv_quads = mesh.uv_quads.as_ptr();
    }
}

/// # Safety
/// `mesh` comes from `mc_outline_extrude` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_outline_free(mesh: *mut OutlineMesh) {
    if !mesh.is_null() {
        drop(unsafe { Box::from_raw(mesh) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    fn circle(c: P2, r: f64, n: usize) -> Vec<P2> {
        (0..n).map(|i| add(c, [r * (TAU * i as f64 / n as f64).cos(), r * (TAU * i as f64 / n as f64).sin()])).collect()
    }

    fn rounded_rect(w: f64, h: f64, r: f64) -> Vec<P2> {
        let mut out = Vec::new();
        let cs = [[w / 2.0 - r, h / 2.0 - r], [-w / 2.0 + r, h / 2.0 - r], [-w / 2.0 + r, -h / 2.0 + r], [w / 2.0 - r, -h / 2.0 + r]];
        for (k, c) in cs.iter().enumerate() {
            for i in 0..=6 {
                let a = PI / 2.0 * (k as f64 + i as f64 / 6.0);
                out.push(add(*c, [r * a.cos(), r * a.sin()]));
            }
        }
        out
    }

    /// The shapes the tool is for: trigger blade, T-handle, wing knob, sharp-tipped fin, notched sight blade, plain
    /// rectangle and holed parts.
    fn shapes() -> Vec<(&'static str, Vec<Vec<P2>>)> {
        let trigger: Vec<P2> = {
            let mut p = vec![[-0.3, 1.0], [0.3, 1.0]];
            for i in 0..=12 {
                let a = -0.1 * PI - 0.7 * PI * i as f64 / 12.0;
                p.push(add([-0.9, 0.9], [1.2 * a.cos(), 1.2 * a.sin()]));
            }
            for i in (0..=12).rev() {
                let a = -0.1 * PI - 0.7 * PI * i as f64 / 12.0;
                p.push(add([-0.9, 0.9], [0.75 * a.cos(), 0.75 * a.sin()]));
            }
            p
        };
        let t_handle = vec![[-2.0, 0.0], [2.0, 0.0], [2.0, 0.6], [0.3, 0.6], [0.3, 2.5], [-0.3, 2.5], [-0.3, 0.6], [-2.0, 0.6]];
        let wing: Vec<P2> = (0..64)
            .map(|i| {
                let a = TAU * i as f64 / 64.0;
                let r = 1.0 + 0.6 * (2.0 * a).cos();
                [r * a.cos() * 1.5, r * a.sin()]
            })
            .collect();
        let fin: Vec<P2> = {
            let mut p: Vec<P2> = (0..=24)
                .map(|i| {
                    let a = (180.0f64 - 18.2 + 216.4 * i as f64 / 24.0).to_radians();
                    [0.5 * a.cos(), 0.5 * a.sin()]
                })
                .collect();
            p.push([0.0, 1.6]);
            p
        };
        let notch = vec![[-1.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.25, 1.0], [0.25, 0.7], [-0.25, 0.7], [-0.25, 1.0], [-1.0, 1.0]];
        vec![
            ("rect", vec![vec![[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]]]),
            ("button", vec![rounded_rect(2.0, 1.2, 0.3)]),
            ("disc", vec![circle([0.0, 0.0], 1.0, 40)]),
            ("trigger", vec![trigger]),
            ("t-handle", vec![t_handle]),
            ("wing", vec![wing]),
            ("fin", vec![fin]),
            ("sight", vec![notch]),
            ("lever", vec![rounded_rect(4.0, 1.0, 0.45), circle([-1.4, 0.0], 0.2, 24)]),
            ("guard", vec![rounded_rect(3.0, 2.0, 0.8), rounded_rect(2.4, 1.4, 0.5)]),
            ("plate", vec![rounded_rect(4.0, 2.0, 0.3), circle([-1.0, 0.0], 0.4, 24), circle([1.0, 0.0], 0.4, 24)]),
            ("strap", vec![strap()]),
            ("hook", vec![hook()]),
            ("arch", vec![arch(1.18, 0.86), arch(0.94, 0.15)]),
        ]
    }

    /// A long strap, round at one end and pointed at the other.
    fn strap() -> Vec<P2> {
        let mut p = vec![[-0.46, -8.0], [0.46, -8.0], [1.18, -7.3]];
        p.extend((0..=16).map(|i| [1.18 * (PI * i as f64 / 16.0).cos(), 1.18 * (PI * i as f64 / 16.0).sin()]));
        p.push([-1.18, -7.3]);
        p
    }

    /// A narrow strip bent in an S, twelve times as long as it is wide.
    fn hook() -> Vec<P2> {
        let edge = |x: f64| (0..=30).map(move |i| i as f64 / 5.0).map(move |z| [x + 0.5 * z.sin(), z]);
        let mut p: Vec<P2> = edge(0.25).collect();
        p.extend(edge(-0.25).collect::<Vec<P2>>().into_iter().rev());
        p
    }

    /// A sight's arch: straight at its foot, a half circle on top.
    fn arch(r: f64, foot: f64) -> Vec<P2> {
        let mut p = vec![[-r, -foot], [r, -foot]];
        p.extend((0..=16).map(|i| [r * (PI * i as f64 / 16.0).cos(), r * (PI * i as f64 / 16.0).sin()]));
        p
    }

    fn sub3(a: P3, b: P3) -> P3 {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    fn cross3(a: P3, b: P3) -> P3 {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    }

    fn volume(s: &Slab) -> f64 {
        let tri = |a: P3, b: P3, c: P3| {
            let n = cross3(b, c);
            (a[0] * n[0] + a[1] * n[1] + a[2] * n[2]) / 6.0
        };
        s.quads
            .iter()
            .map(|q| {
                let p = q.map(|v| s.points[v as usize]);
                tri(p[0], p[1], p[2]) + tri(p[0], p[2], p[3])
            })
            .sum()
    }

    fn quad_area3(s: &Slab, q: [u32; 4]) -> f64 {
        let p = q.map(|v| s.points[v as usize]);
        let n = cross3(sub3(p[2], p[0]), sub3(p[3], p[1]));
        (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() / 2.0
    }

    fn uv_area(s: &Slab, q: [u32; 4]) -> f64 {
        let p = q.map(|v| s.uvs[v as usize]);
        cross(sub(p[2], p[0]), sub(p[3], p[1])) / 2.0
    }

    fn valences(s: &Slab, mat: u8) -> HashMap<u32, usize> {
        let mut valence: HashMap<u32, usize> = HashMap::new();
        for (i, q) in s.quads.iter().enumerate() {
            if s.mats[i] == mat {
                for &v in q {
                    *valence.entry(v).or_default() += 1;
                }
            }
        }
        valence
    }

    /// Closed with every edge shared once each way; positive volume; uvs in 0..1, unflipped, not overlapping
    /// (sampled); one texel density on the caps.
    fn check(name: &str, s: &Slab) {
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for q in &s.quads {
            assert!(q.iter().collect::<std::collections::HashSet<_>>().len() == 4, "{name}: degenerate quad {q:?}");
            for i in 0..4 {
                *edges.entry((q[i], q[(i + 1) % 4])).or_default() += 1;
            }
        }
        for (&(a, b), &n) in &edges {
            assert_eq!(n, 1, "{name}: edge {a}-{b} used {n} times the same way");
            assert!(edges.contains_key(&(b, a)), "{name}: edge {a}-{b} is open");
        }
        let v = volume(s);
        assert!(v > 0.0, "{name}: volume {v} (faces turned inward)");
        assert_eq!(s.uv_quads.len(), s.quads.len());
        for (i, q) in s.uv_quads.iter().enumerate() {
            for &v in q {
                let uv = s.uvs[v as usize];
                assert!((0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]), "{name}: uv {uv:?} outside 0..1");
            }
            assert!(uv_area(s, *q) > 0.0, "{name}: uv quad {i} flipped or empty");
        }
        let res = 400;
        let mut hits = vec![0u8; res * res];
        for q in &s.uv_quads {
            for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                let p = t.map(|v| s.uvs[v as usize]);
                let (lo, hi) = bounds(&p);
                let cell = |x: f64| (x * res as f64 - 0.5).max(0.0);
                for y in cell(lo[1]).ceil() as usize..=(cell(hi[1]).floor() as usize).min(res - 1) {
                    for x in cell(lo[0]).ceil() as usize..=(cell(hi[0]).floor() as usize).min(res - 1) {
                        let c = [(x as f64 + 0.5) / res as f64, (y as f64 + 0.5) / res as f64];
                        if (0..3).all(|i| cross(sub(p[(i + 1) % 3], p[i]), sub(c, p[i])) > 1e-12) {
                            hits[y * res + x] += 1;
                        }
                    }
                }
            }
        }
        assert!(hits.iter().all(|&h| h <= 1), "{name}: uv islands overlap");
        let ratios: Vec<f64> = (0..s.quads.len())
            .filter(|&i| s.mats[i] <= MAT_BOTTOM)
            .map(|i| uv_area(s, s.uv_quads[i]) / quad_area3(s, s.quads[i]))
            .collect();
        let (lo, hi) = ratios.iter().fold((f64::MAX, 0.0f64), |(l, h), &r| (l.min(r), h.max(r)));
        assert!(hi / lo < 1.0001, "{name}: cap texel density varies {lo}..{hi}");
    }

    #[test]
    fn every_shape_and_option_is_a_closed_quad_slab_with_packed_uvs() {
        for (name, loops) in shapes() {
            for edge in [Edge::Sharp, Edge::Chamfer, Edge::Round] {
                for support in [0.0, 0.01] {
                    for draft in [0.0, 5.0] {
                        let p = OutlineParams { thickness: 0.3, edge, edge_size: 0.04, edge_segments: 3, support, draft, segments: 32 };
                        let tag = format!("{name} {edge:?} support {support} draft {draft}");
                        let s = build(&loops, &p).unwrap_or_else(|e| panic!("{tag}: {e}"));
                        check(&tag, &s);
                    }
                }
            }
        }
    }

    #[test]
    fn a_sharp_slab_holds_the_outline_area_times_its_thickness() {
        let loops = vec![rounded_rect(2.0, 1.2, 0.3), circle([0.4, 0.0], 0.25, 32)];
        let p = OutlineParams { thickness: 0.5, edge: Edge::Sharp, support: 0.0, ..Default::default() };
        let s = build(&loops, &p).unwrap();
        let area = signed_area(&loops[0]) - signed_area(&loops[1]).abs();
        let v = volume(&s);
        assert!((v - area * 0.5).abs() < 0.01 * area, "volume {v} vs {}", area * 0.5);
        assert!(s.points.iter().all(|q| q[2].abs() < 1e-9 || (q[2] - 0.5).abs() < 1e-9));
    }

    #[test]
    fn convex_caps_are_grids_and_holes_get_rings() {
        let s = build(&[rounded_rect(2.0, 1.2, 0.3)], &OutlineParams { support: 0.0, ..Default::default() }).unwrap();
        let poles = valences(&s, MAT_TOP).values().filter(|&&n| n > 4).count();
        assert_eq!(poles, 0, "button cap has {poles} poles");
        // A lever's pivot hole: rings stepping through transitions, whose points meet at most five quads.
        let s = build(&[rounded_rect(4.0, 1.0, 0.45), circle([-1.4, 0.0], 0.2, 24)], &OutlineParams { support: 0.0, ..Default::default() }).unwrap();
        assert!(valences(&s, MAT_TOP).values().all(|&n| n <= 5), "lever cap has a pole of more than 5 quads");
    }

    /// Every point inside a cap has four lines, so they run on from edge to edge. Only a grid's own four corners have
    /// three, where a row of support points goes round them.
    #[test]
    fn long_strips_and_frames_have_lines_that_run_on() {
        for (name, loops) in [("strap", vec![strap()]), ("hook", vec![hook()]), ("arch", vec![arch(1.18, 0.86), arch(0.94, 0.15)])] {
            for support in [0.0, 0.02] {
                let s = build(&loops, &OutlineParams { segments: 96, support, ..Default::default() }).unwrap();
                let rim: std::collections::HashSet<u32> = s.quads.iter().zip(&s.mats).filter(|(_, m)| **m == MAT_EDGE).flat_map(|(q, _)| *q).collect();
                let top = valences(&s, MAT_TOP);
                let with = |lines: usize| top.iter().filter(|(v, n)| !rim.contains(v) && **n == lines).count();
                let corners = if support > 0.0 && loops.len() == 1 { 4 } else { 0 };
                let inside = top.keys().filter(|v| !rim.contains(v)).count();
                assert_eq!((with(3), with(4)), (corners, inside - corners), "{name} with support {support}");
            }
        }
    }

    #[test]
    fn edges_wider_than_the_part_thin_out_instead_of_folding() {
        let thin = vec![vec![[0.0, 0.0], [3.0, 0.0], [3.0, 0.05], [0.0, 0.05]]];
        let s = build(&thin, &OutlineParams { edge_size: 1.0, ..Default::default() }).unwrap();
        check("thin strip, huge edge", &s);
        let s = build(&[circle([0.0, 0.0], 1.0, 40)], &OutlineParams { thickness: 0.1, edge_size: 0.5, ..Default::default() }).unwrap();
        check("thin disc, huge edge", &s);
        assert!(s.points.iter().all(|q| q[2] >= -1e-9 && q[2] <= 0.1 + 1e-9));
    }
}
