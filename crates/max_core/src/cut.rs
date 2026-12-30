//! Quad-only cuts drawn with a shape on a flat area of a mesh (the "Modkit Cut" modifier).
//!
//! Each cutter is a closed outline with a direction into the surface (a shape drawn with AutoGrid: its local -Z).
//! The outline is projected onto the face under its centre and resampled as four sides of a, b, a, b segments, so
//! what it encloses can be a grid of quads. The flat faces around it (the patch: those within `margin`, grown until
//! they enclose it) are replaced by rings of quads from the outline out to the patch boundary, which stays so every
//! face beyond it is untouched; rings of different lengths meet through 3-to-1 transitions (strip.rs). The operation
//! is a hole, a pocket (walls and a grid floor), a boss (walls up and a grid top) or a panel line (a groove along the
//! outline). Only flat areas are cut, and the patch must be a disk with an even number of boundary edges; cutters
//! that overlap an earlier cut, run off the flat area or lie over nothing are refused.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::strip::{self, Corner};

pub const OP_HOLE: i32 = 0;
pub const OP_POCKET: i32 = 1;
pub const OP_BOSS: i32 = 2;
pub const OP_PANEL: i32 = 3;

/// Fields are documented in `McCutParams` in `include/max_core.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CutParams {
    pub op: i32,
    pub depth: f32,
    pub segments: i32,
    pub wall_segments: i32,
    pub panel_width: f32,
    pub margin: f32,
}

impl Default for CutParams {
    fn default() -> Self {
        Self { op: OP_HOLE, depth: 0.1, segments: 24, wall_segments: 1, panel_width: 0.02, margin: 0.0 }
    }
}

/// A closed outline (any points; projected onto the surface along `dir`) and the direction into the surface.
#[derive(Clone, Debug)]
pub struct Cutter {
    pub outline: Vec<[f64; 3]>,
    pub dir: [f64; 3],
}

#[derive(Default, Debug)]
pub struct Cut {
    pub points: Vec<[f32; 3]>,
    pub sizes: Vec<i32>,
    pub corners: Vec<u32>,
    pub source: Vec<u32>,
    pub smoothing: Vec<u32>,
    pub uvs: Vec<[f32; 2]>,
    pub uv_corners: Vec<u32>,
    pub cutters: i32,
}

type P3 = [f64; 3];
type P2 = [f64; 2];
type Uv = [f64; 2];

fn add(a: P3, b: P3) -> P3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: P3, k: f64) -> P3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(a: P3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P3) -> P3 {
    let l = length(a);
    if l > 0.0 { mul(a, 1.0 / l) } else { a }
}
fn lerp(a: P3, b: P3, t: f64) -> P3 {
    add(a, mul(sub(b, a), t))
}
fn sub2(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn add2(a: P2, b: P2) -> P2 {
    [a[0] + b[0], a[1] + b[1]]
}
fn mul2(a: P2, k: f64) -> P2 {
    [a[0] * k, a[1] * k]
}
fn dot2(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross2(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn len2(a: P2) -> f64 {
    dot2(a, a).sqrt()
}
fn lerp2(a: P2, b: P2, t: f64) -> P2 {
    add2(a, mul2(sub2(b, a), t))
}

fn signed_area(poly: &[P2]) -> f64 {
    (0..poly.len()).map(|i| cross2(poly[i], poly[(i + 1) % poly.len()])).sum::<f64>() / 2.0
}

fn inside(p: P2, poly: &[P2]) -> bool {
    let mut odd = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            odd = !odd;
        }
    }
    odd
}

fn crosses(a: P2, b: P2, c: P2, d: P2) -> bool {
    let (d1, d2) = (cross2(sub2(b, a), sub2(c, a)), cross2(sub2(b, a), sub2(d, a)));
    let (d3, d4) = (cross2(sub2(d, c), sub2(a, c)), cross2(sub2(d, c), sub2(b, c)));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

fn edges_cross(a: &[P2], b: &[P2]) -> bool {
    (0..a.len()).any(|i| (0..b.len()).any(|j| crosses(a[i], a[(i + 1) % a.len()], b[j], b[(j + 1) % b.len()])))
}

fn overlap(a: &[P2], b: &[P2]) -> bool {
    a.iter().any(|&p| inside(p, b)) || b.iter().any(|&p| inside(p, a)) || edges_cross(a, b)
}

/// The counter-clockwise polygon moved `d` outward (inward when negative), corners mitred.
fn offset(poly: &[P2], d: f64) -> Vec<P2> {
    let n = poly.len();
    (0..n)
        .map(|i| {
            let (p, q, r) = (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
            let out = |e: P2| {
                let l = len2(e).max(1e-30);
                [e[1] / l, -e[0] / l]
            };
            let (n1, n2) = (out(sub2(q, p)), out(sub2(r, q)));
            let mid = add2(n1, n2);
            let lm = len2(mid);
            if lm < 1e-9 {
                return add2(q, mul2(n2, d));
            }
            let mid = mul2(mid, 1.0 / lm);
            add2(q, mul2(mid, d / dot2(mid, n2).max(0.25)))
        })
        .collect()
}

/// Which outline points `outline_ring` placed where.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RingKind {
    Plain,
    Sharp,
    /// A support point beside the sharp corner before it in the ring.
    SupportAfter,
    /// A support point beside the sharp corner after it in the ring.
    SupportBefore,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RingOptions {
    pub support: f64,
    pub convex_corners: bool,
    pub even_runs: bool,
    /// The grid's four corners, as distances along the outline, instead of the ones the rule finds.
    pub corners: Option<[f64; 4]>,
}

pub(crate) struct OutlineRing {
    pub points: Vec<P2>,
    /// Each point's distance along the outline.
    pub places: Vec<f64>,
    pub kinds: Vec<RingKind>,
    pub a: usize,
    pub b: usize,
}

/// The outline resampled from a corner as four sides of a, b, a and b segments, `segments` in all; sharp corners
/// (turning more than 35 degrees) stay points and the grid corners are the sharpest of them, at least a tenth of
/// the outline apart, gaps split at their middles. `RingOptions::default()` is Cut's rule; Outline Extrude adds:
/// `support` > 0 keeps points that far either side of each sharp corner (not tips sharper than 60 degrees: they
/// would be slivers once inset); `convex_corners` takes only convex sharp corners for the grid, then the middles of
/// convex bends turning half as much again as a circle would over an eighth of the outline; `even_runs` drops the
/// grid (a and b are 0) and gives every run between sharp corners an even count, so the corners all fall on even
/// points, which a triangle split between every other point needs. The poly runs with the material on its left.
pub(crate) fn outline_ring(poly: &[P2], segments: usize, options: &RingOptions) -> OutlineRing {
    let RingOptions { support, convex_corners, even_runs, corners: given } = *options;
    let n = poly.len();
    let mut cum = vec![0.0; n + 1];
    for i in 0..n {
        cum[i + 1] = cum[i] + len2(sub2(poly[(i + 1) % n], poly[i]));
    }
    let per = cum[n];
    // Convex (toward the material) turns are positive.
    let turn = |i: usize| {
        let (a, b) = (sub2(poly[i], poly[(i + n - 1) % n]), sub2(poly[(i + 1) % n], poly[i]));
        cross2(a, b).atan2(dot2(a, b))
    };
    let sharp: Vec<usize> = (0..n).filter(|&i| turn(i).abs() > 35f64.to_radians()).collect();
    let apart = |a: f64, b: f64| {
        let d = (a - b).rem_euclid(per);
        d.min(per - d)
    };
    let mut corners: Vec<f64> = given.map_or_else(Vec::new, |c| c.to_vec());
    let take = |cands: Vec<(usize, f64)>, corners: &mut Vec<f64>| {
        for (i, _) in cands {
            if corners.len() < 4 && corners.iter().all(|&c| apart(c, cum[i]) > per / 10.0) {
                corners.push(cum[i]);
            }
        }
    };
    let mut by_turn: Vec<(usize, f64)> = sharp.iter().map(|&i| (i, turn(i))).filter(|x| !convex_corners || x.1 > 0.0).collect();
    by_turn.sort_by(|x, y| y.1.abs().total_cmp(&x.1.abs()));
    take(by_turn, &mut corners);
    // Bends: turning summed over a window an eighth of the outline wide, weighted toward its middle; a bend turns
    // half as much again as a circle would there (a circle's every window turns TAU / 16).
    let w = per / 16.0;
    let bend: Vec<f64> = if convex_corners {
        (0..n).map(|i| (0..n).map(|j| turn(j) * (1.0 - apart(cum[i], cum[j]) / w).max(0.0)).sum()).collect()
    } else {
        Vec::new()
    };
    let least = 1.5 * std::f64::consts::TAU / 16.0;
    let mut bends: Vec<(usize, f64)> = (0..n)
        .filter(|&i| convex_corners && bend[i] > least && bend[i] >= bend[(i + n - 1) % n] && bend[i] >= bend[(i + 1) % n])
        .map(|i| (i, bend[i]))
        .collect();
    bends.sort_by(|x, y| y.1.total_cmp(&x.1));
    take(bends, &mut corners);
    if corners.is_empty() {
        // A smooth outline starts at its point furthest along the first axis.
        let right = (0..n).max_by(|&x, &y| poly[x][0].total_cmp(&poly[y][0])).unwrap_or(0);
        corners.push(cum[right]);
    }
    while corners.len() < 4 {
        corners.sort_by(f64::total_cmp);
        let k = corners.len();
        let gap = |i: usize| {
            let g = (corners[(i + 1) % k] - corners[i]).rem_euclid(per);
            if g <= 0.0 { per } else { g }
        };
        let widest = (0..k).max_by(|&x, &y| gap(x).total_cmp(&gap(y))).unwrap_or(0);
        corners.push((corners[widest] + gap(widest) / 2.0).rem_euclid(per));
    }
    corners.sort_by(f64::total_cmp);
    let side = |k: usize| {
        let g = (corners[(k + 1) % 4] - corners[k]).rem_euclid(per);
        if g <= 0.0 { per } else { g }
    };
    let mut forced: Vec<(f64, RingKind)> = sharp.iter().map(|&i| (cum[i], RingKind::Sharp)).collect();
    if support > 0.0 && !sharp.is_empty() {
        let mut pos: Vec<(f64, usize)> = sharp.iter().map(|&i| (cum[i], i)).collect();
        pos.sort_by(|x, y| x.0.total_cmp(&y.0));
        let k = pos.len();
        let pos_at = |j: usize| pos[j % k].0;
        for (j, &(c, i)) in pos.iter().enumerate() {
            // A tip sharper than 60 degrees gets none: its support points would only be slivers once inset.
            if turn(i) > 120f64.to_radians() {
                continue;
            }
            let gap = |g: f64| if g <= 0.0 { per } else { g };
            if support < 0.3 * gap((pos_at(j + 1) - c).rem_euclid(per)) {
                forced.push(((c + support).rem_euclid(per), RingKind::SupportAfter));
            }
            if support < 0.3 * gap((c - pos_at(j + k - 1)).rem_euclid(per)) {
                forced.push(((c - support).rem_euclid(per), RingKind::SupportBefore));
            }
        }
    }
    let corner_kind = |c: f64| forced.iter().find(|f| apart(f.0, c) < 1e-9 * per).map_or(RingKind::Plain, |f| f.1);
    let inner: Vec<Vec<(f64, RingKind)>> = (0..4)
        .map(|k| {
            let mut v: Vec<(f64, RingKind)> = forced
                .iter()
                .map(|&(c, s)| ((c - corners[k]).rem_euclid(per), s))
                .filter(|&(d, _)| d > 1e-9 * per && d < side(k) - 1e-9 * per)
                .collect();
            v.sort_by(|x, y| x.0.total_cmp(&y.0));
            v
        })
        .collect();
    let l = per / segments.max(4) as f64;
    let want = |x: usize, y: usize| {
        (((side(x) + side(y)) / 2.0 / l).round() as usize).max(1).max(inner[x].len() + 1).max(inner[y].len() + 1)
    };
    let (a, b) = (want(0, 2), want(1, 3));
    let at = |s: f64| -> P2 {
        let s = s.rem_euclid(per);
        let i = cum.partition_point(|&c| c <= s).saturating_sub(1).min(n - 1);
        let seg = cum[i + 1] - cum[i];
        lerp2(poly[i], poly[(i + 1) % n], if seg > 0.0 { (s - cum[i]) / seg } else { 0.0 })
    };
    if even_runs {
        let mut f = forced.clone();
        f.sort_by(|x, y| x.0.total_cmp(&y.0));
        if f.is_empty() {
            f.push((corners[0], RingKind::Plain));
        }
        let k = f.len();
        let (mut points, mut places, mut kinds) = (Vec::new(), Vec::new(), Vec::new());
        for j in 0..k {
            let (from, to) = (f[j], f[(j + 1) % k]);
            let span = (to.0 - from.0).rem_euclid(per);
            let span = if span <= 0.0 { per } else { span };
            let count = if matches!((from.1, to.1), (RingKind::Sharp, RingKind::SupportAfter) | (RingKind::SupportBefore, RingKind::Sharp)) {
                1
            } else {
                // The part between a run's support points (or its corners) makes the run even.
                let parity = (usize::from(from.1 == RingKind::SupportAfter) + usize::from(to.1 == RingKind::SupportBefore)) % 2;
                let want = span / l;
                ((2.0 * ((want - parity as f64) / 2.0).round()) as usize + parity).max(2 - parity)
            };
            for q in 0..count {
                places.push((from.0 + span * q as f64 / count as f64).rem_euclid(per));
                points.push(at(from.0 + span * q as f64 / count as f64));
                kinds.push(if q == 0 { from.1 } else { RingKind::Plain });
            }
        }
        return OutlineRing { points, places, kinds, a: 0, b: 0 };
    }
    let mut points = Vec::with_capacity(2 * (a + b));
    let mut places = Vec::with_capacity(2 * (a + b));
    let mut kinds = Vec::with_capacity(2 * (a + b));
    for k in 0..4 {
        let count = if k % 2 == 0 { a } else { b };
        let mut cuts = vec![(0.0, corner_kind(corners[k]))];
        cuts.extend(inner[k].iter().copied());
        cuts.push((side(k), corner_kind(corners[(k + 1) % 4])));
        let lens: Vec<f64> = cuts.windows(2).map(|w| w[1].0 - w[0].0).collect();
        // A gap between a corner and its support point keeps one segment, so the support point stays next to it.
        let gap: Vec<bool> = cuts.windows(2).map(|w| matches!((w[0].1, w[1].1), (RingKind::Sharp, RingKind::SupportAfter) | (RingKind::SupportBefore, RingKind::Sharp))).collect();
        let mut alloc = vec![1usize; lens.len()];
        let spare = count - lens.len();
        let total: f64 = (0..lens.len()).filter(|&i| !gap[i]).map(|i| lens[i]).sum::<f64>().max(1e-30);
        let shares: Vec<f64> = (0..lens.len()).map(|i| if gap[i] { 0.0 } else { lens[i] / total * spare as f64 }).collect();
        for (i, s) in shares.iter().enumerate() {
            alloc[i] += s.floor() as usize;
        }
        let mut left = count - alloc.iter().sum::<usize>();
        let mut order: Vec<usize> = (0..lens.len()).filter(|&i| !gap[i]).collect();
        if order.is_empty() {
            order = (0..lens.len()).collect();
        }
        order.sort_by(|&x, &y| (shares[y] - shares[y].floor()).total_cmp(&(shares[x] - shares[x].floor())));
        for &i in order.iter().cycle() {
            if left == 0 {
                break;
            }
            alloc[i] += 1;
            left -= 1;
        }
        for (p, &m) in alloc.iter().enumerate() {
            for q in 0..m {
                places.push((corners[k] + cuts[p].0 + lens[p] * q as f64 / m as f64).rem_euclid(per));
                points.push(at(corners[k] + cuts[p].0 + lens[p] * q as f64 / m as f64));
                kinds.push(if q == 0 { cuts[p].1 } else { RingKind::Plain });
            }
        }
    }
    OutlineRing { points, places, kinds, a, b }
}

#[derive(Clone, Copy)]
struct Plane {
    origin: P3,
    n: P3,
    e1: P3,
    e2: P3,
}

impl Plane {
    fn new(origin: P3, n: P3, hint: P3) -> Self {
        let mut e1 = unit(sub(hint, mul(n, dot(hint, n))));
        if length(e1) < 0.5 {
            let any = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            e1 = unit(cross(any, n));
        }
        Self { origin, n, e1, e2: cross(n, e1) }
    }
    fn to2(&self, p: P3) -> P2 {
        let d = sub(p, self.origin);
        [dot(d, self.e1), dot(d, self.e2)]
    }
    fn at(&self, q: P2) -> P3 {
        add(self.origin, add(mul(self.e1, q[0]), mul(self.e2, q[1])))
    }
}

struct Work {
    points: Vec<P3>,
    faces: Vec<Vec<u32>>,
    uvs: Option<Vec<Vec<Uv>>>,
    source: Vec<u32>,
    smooth: Vec<u32>,
}

impl Work {
    fn normal(&self, f: usize) -> P3 {
        let face = &self.faces[f];
        let mut n = [0.0; 3];
        for (i, &a) in face.iter().enumerate() {
            let (p, q) = (self.points[a as usize], self.points[face[(i + 1) % face.len()] as usize]);
            n[0] += (p[1] - q[1]) * (p[2] + q[2]);
            n[1] += (p[2] - q[2]) * (p[0] + q[0]);
            n[2] += (p[0] - q[0]) * (p[1] + q[1]);
        }
        n
    }
    fn point(&mut self, p: P3) -> u32 {
        self.points.push(p);
        (self.points.len() - 1) as u32
    }
    fn scale(&self) -> f64 {
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in &self.points {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        length(sub(hi, lo)).max(1e-9)
    }

    /// The face a line through `origin` along `dir` meets: facing the line (`front`, nearest either way) or facing
    /// away beyond `beyond` (nearest ahead).
    fn hit(&self, origin: P3, dir: P3, front: bool, beyond: f64) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        for f in 0..self.faces.len() {
            let n = self.normal(f);
            let facing = dot(n, dir);
            if (front && facing >= 0.0) || (!front && facing <= 0.0) {
                continue;
            }
            let face = &self.faces[f];
            let p0 = self.points[face[0] as usize];
            for i in 1..face.len().saturating_sub(1) {
                let (p1, p2) = (self.points[face[i] as usize], self.points[face[i + 1] as usize]);
                let (e1, e2) = (sub(p1, p0), sub(p2, p0));
                let h = cross(dir, e2);
                let det = dot(e1, h);
                if det.abs() < 1e-30 {
                    continue;
                }
                let s = sub(origin, p0);
                let u = dot(s, h) / det;
                let q = cross(s, e1);
                let v = dot(dir, q) / det;
                if u < -1e-9 || v < -1e-9 || u + v > 1.0 + 1e-9 {
                    continue;
                }
                let t = dot(e2, q) / det;
                let better = |b: f64| if front { t.abs() < b.abs() } else { t > beyond && t < b };
                if (front || t > beyond) && best.is_none_or(|(_, b)| better(b)) {
                    best = Some((f, t));
                }
            }
        }
        best
    }
}

/// Boundary loops of a set of faces, each in the faces' winding; Err with the vertices where the set only touches
/// itself at a corner.
fn boundary_loops(work: &Work, faces: &[usize]) -> Result<Vec<Vec<u32>>, Vec<u32>> {
    let mut count: HashMap<(u32, u32), i32> = HashMap::new();
    for &f in faces {
        let face = &work.faces[f];
        for i in 0..face.len() {
            let (a, b) = (face[i], face[(i + 1) % face.len()]);
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut next: HashMap<u32, u32> = HashMap::new();
    let mut pinched = Vec::new();
    for &f in faces {
        let face = &work.faces[f];
        for i in 0..face.len() {
            let (a, b) = (face[i], face[(i + 1) % face.len()]);
            if count[&(a.min(b), a.max(b))] == 1 && next.insert(a, b).is_some() {
                pinched.push(a);
            }
        }
    }
    if !pinched.is_empty() {
        return Err(pinched);
    }
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut seen = HashSet::new();
    let mut loops = Vec::new();
    for s in starts {
        if !seen.insert(s) {
            continue;
        }
        let mut ring = vec![s];
        let mut at = next[&s];
        while at != s {
            if !seen.insert(at) {
                return Err(vec![at]);
            }
            ring.push(at);
            at = *next.get(&at).ok_or_else(|| vec![at])?;
        }
        loops.push(ring);
    }
    Ok(loops)
}

const NOT_OVER: &str = "a cutter is not over the object: draw it on the object's surface (AutoGrid)";
const FOLDS: &str = "the faces around a cut would fold over: draw it further from the edges of its flat area and from earlier cuts, or move its Modkit Cut below theirs (a cut on fresh faces has room)";
const RUNS_OFF: &str = "a cutter runs off the flat area it is drawn on, or overlaps an earlier cut: keep each cutter inside one flat area";

/// The faces of the flat area around `keep` to rebuild, and their boundary (counter-clockwise about the plane).
fn find_patch(work: &Work, f0: usize, plane: &Plane, keep: &[P2], tol: f64, fill_notches: bool) -> Result<(Vec<usize>, Vec<u32>), String> {
    let mut by_edge: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (f, face) in work.faces.iter().enumerate() {
        for i in 0..face.len() {
            let (a, b) = (face[i], face[(i + 1) % face.len()]);
            by_edge.entry((a.min(b), a.max(b))).or_default().push(f);
        }
    }
    let flat = |f: usize| {
        dot(unit(work.normal(f)), plane.n) > 1f64.to_radians().cos()
            && work.faces[f].iter().all(|&v| dot(sub(work.points[v as usize], plane.origin), plane.n).abs() <= tol)
    };
    let neighbours = |f: usize| -> Vec<usize> {
        let face = &work.faces[f];
        (0..face.len()).flat_map(|i| by_edge[&(face[i].min(face[(i + 1) % face.len()]), face[i].max(face[(i + 1) % face.len()]))].clone()).collect()
    };
    let mut area = HashSet::from([f0]);
    let mut queue = VecDeque::from([f0]);
    while let Some(f) = queue.pop_front() {
        for g in neighbours(f) {
            if !area.contains(&g) && flat(g) {
                area.insert(g);
                queue.push_back(g);
            }
        }
    }
    let poly = |f: usize| -> Vec<P2> { work.faces[f].iter().map(|&v| plane.to2(work.points[v as usize])).collect() };
    let centre = mul2(keep.iter().fold([0.0; 2], |s, &q| add2(s, q)), 1.0 / keep.len() as f64);
    let mut chosen: HashSet<usize> = area.iter().copied().filter(|&f| f == f0 || overlap(&poly(f), keep)).collect();
    for _ in 0..256 {
        let mut part = HashSet::from([f0]);
        let mut queue = VecDeque::from([f0]);
        while let Some(f) = queue.pop_front() {
            for g in neighbours(f) {
                if chosen.contains(&g) && part.insert(g) {
                    queue.push_back(g);
                }
            }
        }
        let mut faces: Vec<usize> = part.into_iter().collect();
        faces.sort_unstable();
        let touching = |verts: &HashSet<u32>| -> Vec<usize> {
            area.iter().copied().filter(|g| !chosen.contains(g) && work.faces[*g].iter().any(|v| verts.contains(v))).collect()
        };
        let grown: Vec<usize> = match boundary_loops(work, &faces) {
            Err(pinched) => touching(&pinched.into_iter().collect()),
            Ok(loops) if loops.len() == 1 => {
                let outline: Vec<P2> = loops[0].iter().map(|&v| plane.to2(work.points[v as usize])).collect();
                // Boundary edges seen edge-on or from behind from the cutter's centre get the flat faces beyond them
                // added, where there are any, or the quads fanning out from the outline would cross.
                let n = outline.len();
                let hidden = |i: usize| cross2(sub2(outline[i], centre), sub2(outline[(i + 1) % n], centre)) <= 0.0;
                let beyond: Vec<usize> = (0..n)
                    .filter(|&i| hidden(i))
                    .flat_map(|i| {
                        let (a, b) = (loops[0][i], loops[0][(i + 1) % n]);
                        by_edge[&(a.min(b), a.max(b))].iter().copied().filter(|g| area.contains(g) && !chosen.contains(g)).collect::<Vec<_>>()
                    })
                    .collect();
                let encloses = signed_area(&outline) > 0.0 && keep.iter().all(|&p| inside(p, &outline)) && !edges_cross(&outline, keep);
                // Faces at the edge's inward corners too (the staircase of a grid around a round cutter): rows run
                // into such a notch and cross, and filled in the edge comes out close to a rectangle.
                let notches: Vec<usize> = if fill_notches && encloses && beyond.is_empty() {
                    (0..n)
                        .filter(|&i| {
                            let (u, w) = (sub2(outline[i], outline[(i + n - 1) % n]), sub2(outline[(i + 1) % n], outline[i]));
                            cross2(u, w) < -1e-9 * len2(u) * len2(w)
                        })
                        .flat_map(|i| {
                            let v = loops[0][i];
                            area.iter().copied().filter(|g| !chosen.contains(g) && work.faces[*g].contains(&v)).collect::<Vec<_>>()
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                if encloses && !beyond.is_empty() {
                    beyond
                } else if encloses && !notches.is_empty() {
                    notches
                } else if encloses {
                    let boundary = loops.into_iter().next().unwrap_or_default();
                    if boundary.len() % 2 == 1 {
                        return Err("the faces around a cut have an odd number of boundary edges, so they cannot be rebuilt as quads: \
                                    make the flat area quads (Tris to quads) or move the cutter"
                            .into());
                    }
                    return Ok((faces, boundary));
                } else {
                    faces.iter().flat_map(|&f| neighbours(f)).filter(|g| area.contains(g) && !chosen.contains(g)).collect()
                }
            }
            Ok(loops) => {
                // Inner loops: gaps of flat faces get filled; a gap with nothing flat to fill it is an earlier cut.
                let outer = (0..loops.len())
                    .max_by(|&x, &y| {
                        let a = |l: &[u32]| signed_area(&l.iter().map(|&v| plane.to2(work.points[v as usize])).collect::<Vec<_>>());
                        a(&loops[x]).total_cmp(&a(&loops[y]))
                    })
                    .unwrap_or(0);
                let gaps: HashSet<u32> = loops.iter().enumerate().filter(|&(i, _)| i != outer).flat_map(|(_, l)| l.iter().copied()).collect();
                let fill = touching(&gaps);
                if fill.is_empty() {
                    return Err(RUNS_OFF.into());
                }
                fill
            }
        };
        if grown.is_empty() {
            break;
        }
        chosen.extend(grown);
        chosen.extend(faces);
    }
    Err(RUNS_OFF.into())
}

/// Planar uvs of the patch faces before they go: interpolated inside a face, extrapolated beyond.
struct UvMap {
    tris: Vec<([P2; 3], [Uv; 3], usize)>,
}

impl UvMap {
    fn new(work: &Work, faces: &[usize], plane: &Plane) -> Self {
        let mut tris = Vec::new();
        for &f in faces {
            let face = &work.faces[f];
            let q: Vec<P2> = face.iter().map(|&v| plane.to2(work.points[v as usize])).collect();
            let uv: Vec<Uv> = work.uvs.as_ref().map_or(vec![[0.0; 2]; face.len()], |u| u[f].clone());
            for i in 1..face.len().saturating_sub(1) {
                tris.push(([q[0], q[i], q[i + 1]], [uv[0], uv[i], uv[i + 1]], f));
            }
        }
        Self { tris }
    }
    fn bary(t: &[P2; 3], p: P2) -> [f64; 3] {
        let d = cross2(sub2(t[1], t[0]), sub2(t[2], t[0]));
        if d.abs() < 1e-30 {
            return [1.0, 0.0, 0.0];
        }
        let b1 = cross2(sub2(p, t[0]), sub2(t[2], t[0])) / d;
        let b2 = cross2(sub2(t[1], t[0]), sub2(p, t[0])) / d;
        [1.0 - b1 - b2, b1, b2]
    }
    fn locate(&self, p: P2) -> Option<(usize, [f64; 3])> {
        let mut best: Option<(usize, [f64; 3], f64)> = None;
        for (i, (t, _, _)) in self.tris.iter().enumerate() {
            let b = Self::bary(t, p);
            let worst = b[0].min(b[1]).min(b[2]);
            if best.is_none_or(|(_, _, w)| worst > w) {
                best = Some((i, b, worst));
            }
        }
        best.map(|(i, b, _)| (i, b))
    }
    fn uv(&self, p: P2) -> Uv {
        self.locate(p).map_or([0.0; 2], |(i, b)| {
            let uv = &self.tris[i].1;
            [b[0] * uv[0][0] + b[1] * uv[1][0] + b[2] * uv[2][0], b[0] * uv[0][1] + b[1] * uv[1][1] + b[2] * uv[2][1]]
        })
    }
    fn face(&self, p: P2) -> Option<usize> {
        self.locate(p).map(|(i, _)| self.tris[i].2)
    }
}

/// New faces of one cutter: corners, uv per corner, source face, smoothing.
#[derive(Default)]
struct Made {
    faces: Vec<(Vec<u32>, Vec<Uv>, u32, u32)>,
}

impl Made {
    /// Adds a batch of faces, all turned over when most of them face against `expect(centre)`.
    fn batch(&mut self, work: &Work, faces: Vec<Vec<u32>>, expect: impl Fn(P3) -> P3, uv: impl Fn(u32) -> Uv, source: impl Fn(P3) -> (u32, u32)) {
        let normal = |f: &[u32]| {
            let mut n = [0.0; 3];
            for (i, &a) in f.iter().enumerate() {
                let (p, q) = (work.points[a as usize], work.points[f[(i + 1) % f.len()] as usize]);
                n[0] += (p[1] - q[1]) * (p[2] + q[2]);
                n[1] += (p[2] - q[2]) * (p[0] + q[0]);
                n[2] += (p[0] - q[0]) * (p[1] + q[1]);
            }
            n
        };
        let centre = |f: &[u32]| mul(f.iter().fold([0.0; 3], |s, &v| add(s, work.points[v as usize])), 1.0 / f.len() as f64);
        let agree: f64 = faces.iter().map(|f| dot(unit(normal(f)), expect(centre(f)))).sum();
        for mut f in faces {
            if agree < 0.0 {
                f.reverse();
            }
            let (src, sg) = source(centre(&f));
            let uvs = f.iter().map(|&v| uv(v)).collect();
            self.faces.push((f, uvs, src, sg));
        }
    }
}

fn band(a: &[u32], b: &[u32]) -> Vec<Vec<u32>> {
    let n = a.len();
    (0..n).map(|i| vec![a[i], b[i], b[(i + 1) % n], a[(i + 1) % n]]).collect()
}

/// A Coons grid of quads filling a ring of 2 (a + b) points whose corners are at 0, a, a + b and 2a + b.
fn grid(work: &mut Work, ring: &[u32], a: usize, b: usize) -> Vec<Vec<u32>> {
    let n = ring.len();
    let edge = |i: usize, j: usize| -> Option<u32> {
        if j == 0 {
            Some(ring[i])
        } else if i == a {
            Some(ring[a + j])
        } else if j == b {
            Some(ring[2 * a + b - i])
        } else if i == 0 {
            Some(ring[(2 * a + 2 * b - j) % n])
        } else {
            None
        }
    };
    let p = |work: &Work, v: u32| work.points[v as usize];
    let (c00, c10, c11, c01) = (p(work, ring[0]), p(work, ring[a]), p(work, ring[a + b]), p(work, ring[2 * a + b]));
    let mut ids = vec![0u32; (a + 1) * (b + 1)];
    for j in 0..=b {
        for i in 0..=a {
            ids[j * (a + 1) + i] = match edge(i, j) {
                Some(v) => v,
                None => {
                    let (u, v) = (i as f64 / a as f64, j as f64 / b as f64);
                    let bottom = p(work, ring[i]);
                    let top = p(work, ring[2 * a + b - i]);
                    let left = p(work, ring[(2 * a + 2 * b - j) % n]);
                    let right = p(work, ring[a + j]);
                    let ruled = add(add(mul(bottom, 1.0 - v), mul(top, v)), add(mul(left, 1.0 - u), mul(right, u)));
                    let corner = add(add(mul(c00, (1.0 - u) * (1.0 - v)), mul(c10, u * (1.0 - v))), add(mul(c01, (1.0 - u) * v), mul(c11, u * v)));
                    work.point(sub(ruled, corner))
                }
            };
        }
    }
    let at = |i: usize, j: usize| ids[j * (a + 1) + i];
    let mut faces = Vec::with_capacity(a * b);
    for j in 0..b {
        for i in 0..a {
            faces.push(vec![at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
        }
    }
    faces
}

/// Quads from `inner` out to the patch boundary, both counter-clockwise about the plane. Four split points on each
/// loop, joined by straight lines, cut the ring into four regions, each filled row by row from its run of `inner`
/// to its run of the boundary, so no row cuts across a corner of the boundary.
fn annulus(work: &mut Work, plane: &Plane, inner: &[u32], boundary: &[u32], step: f64) -> Result<Vec<Vec<u32>>, String> {
    use std::f64::consts::{PI, TAU};
    let first_new = work.points.len() as u32;
    let pos2 = |work: &Work, v: u32| plane.to2(work.points[v as usize]);
    let ip: Vec<P2> = inner.iter().map(|&v| pos2(work, v)).collect();
    let bp: Vec<P2> = boundary.iter().map(|&v| pos2(work, v)).collect();
    let (nb, ni) = (bp.len(), ip.len());
    if nb < 4 || ni < 4 {
        return Err("the faces around a cut have too few edges to join to its outline with quads".into());
    }
    let c = mul2(ip.iter().fold([0.0; 2], |s, &q| add2(s, q)), 1.0 / ni as f64);
    let angle = |q: P2| (q[1] - c[1]).atan2(q[0] - c[0]);
    let apart = |x: f64, y: f64| ((x - y + PI).rem_euclid(TAU) - PI).abs();

    // Boundary split points: its sharpest convex corners at least 45 degrees apart as seen from the outline's
    // centre, judged over two segments either way so small steps don't count; the widest gaps get filled.
    let mut bcum = vec![0.0; nb + 1];
    for j in 0..nb {
        bcum[j + 1] = bcum[j] + len2(sub2(bp[(j + 1) % nb], bp[j]));
    }
    let at_arc = |s: f64| -> P2 {
        let s = s.rem_euclid(bcum[nb]);
        let j = bcum.partition_point(|&x| x <= s).saturating_sub(1).min(nb - 1);
        let seg = bcum[j + 1] - bcum[j];
        lerp2(bp[j], bp[(j + 1) % nb], if seg > 0.0 { (s - bcum[j]) / seg } else { 0.0 })
    };
    let reach = (2.0 * step).min(bcum[nb] / 8.0);
    let corner = |j: usize| {
        let (u, w) = (sub2(bp[j], at_arc(bcum[j] - reach)), sub2(at_arc(bcum[j] + reach), bp[j]));
        cross2(u, w).atan2(dot2(u, w))
    };
    let mut sharp: Vec<usize> = (0..nb).filter(|&j| corner(j) > 35f64.to_radians()).collect();
    sharp.sort_by(|&x, &y| corner(y).total_cmp(&corner(x)));
    let mut split: Vec<usize> = Vec::new();
    for j in sharp {
        if split.len() < 4 && split.iter().all(|&s| apart(angle(bp[s]), angle(bp[j])) > PI / 4.0) {
            split.push(j);
        }
    }
    if split.is_empty() {
        split.push((0..nb).min_by(|&x, &y| apart(angle(bp[x]), angle(ip[0])).total_cmp(&apart(angle(bp[y]), angle(ip[0])))).unwrap_or(0));
    }
    while split.len() < 4 {
        split.sort_unstable();
        let k = split.len();
        let gap = |i: usize| {
            let g = (angle(bp[split[(i + 1) % k]]) - angle(bp[split[i]])).rem_euclid(TAU);
            if k == 1 || g == 0.0 { TAU } else { g }
        };
        let room = |i: usize| (split[(i + 1) % k] + nb - split[i] - 1) % nb;
        let widest = (0..k).filter(|&i| room(i) > 0).max_by(|&x, &y| gap(x).total_cmp(&gap(y))).ok_or("the faces around a cut have too few edges")?;
        let mid = angle(bp[split[widest]]) + gap(widest) / 2.0;
        let pick = (1..=room(widest)).map(|o| (split[widest] + o) % nb).min_by(|&x, &y| apart(angle(bp[x]), mid).total_cmp(&apart(angle(bp[y]), mid))).unwrap();
        split.push(pick);
    }
    split.sort_unstable();
    let runs: Vec<usize> = (0..4).map(|k| (split[(k + 1) % 4] + nb - split[k] - 1) % nb + 1).collect();

    // Inner split points face them, a sharp corner of the outline nearby taking the place; each region's two runs
    // then get the same parity (a strip changes its count by twos) by moving an inner split one point over.
    let inner_turn = |i: usize| {
        let (u, w) = (sub2(ip[i], ip[(i + ni - 1) % ni]), sub2(ip[(i + 1) % ni], ip[i]));
        cross2(u, w).atan2(dot2(u, w)).abs() > 35f64.to_radians()
    };
    let near = |t: f64| -> usize {
        let i = (0..ni).min_by(|&x, &y| apart(angle(ip[x]), t).total_cmp(&apart(angle(ip[y]), t))).unwrap_or(0);
        let w = (ni / 8).max(1) as isize;
        (-w..=w).map(|o| (i as isize + o).rem_euclid(ni as isize) as usize).filter(|&q| inner_turn(q)).min_by_key(|&q| ((q + ni - i) % ni).min((i + ni - q) % ni)).unwrap_or(i)
    };
    let first = near(angle(bp[split[0]]));
    let mut offs = [0usize; 4];
    for k in 1..4 {
        offs[k] = ((near(angle(bp[split[k]])) + ni - first) % ni).max(offs[k - 1] + 1);
    }
    if offs[3] >= ni {
        return Err("a cut's outline has too few points for the faces around it".into());
    }
    for k in 0..3 {
        let m = |o: &[usize; 4], k: usize| if k < 3 { o[k + 1] - o[k] } else { ni - o[3] };
        if (m(&offs, k) + runs[k]) % 2 == 1 {
            let t = angle(bp[split[k + 1]]);
            let at = |o: usize| angle(ip[(first + o) % ni]);
            let options = [offs[k + 1] + 1, offs[k + 1].wrapping_sub(1)];
            let best = options
                .into_iter()
                .filter(|&o| o > offs[k] && o < ni && (k + 2 > 3 || o < offs[k + 2]))
                .min_by(|&x, &y| apart(at(x), t).total_cmp(&apart(at(y), t)))
                .ok_or("a cut's outline has too few points for the faces around it")?;
            offs[k + 1] = best;
        }
    }
    let starts: Vec<usize> = offs.iter().map(|&o| (first + o) % ni).collect();
    let sides: Vec<usize> = (0..4).map(|k| if k < 3 { offs[k + 1] - offs[k] } else { ni - offs[3] }).collect();

    let polyline = |pts: &[P2]| -> Vec<f64> {
        let mut cum = vec![0.0];
        for w in pts.windows(2) {
            cum.push(cum.last().unwrap() + len2(sub2(w[1], w[0])));
        }
        let total = cum.last().copied().unwrap_or(0.0).max(1e-300);
        cum.iter().map(|x| x / total).collect()
    };
    let eval = |pts: &[P2], params: &[f64], u: f64| -> P2 {
        let i = params.partition_point(|&x| x <= u).saturating_sub(1).min(pts.len() - 2);
        let span = params[i + 1] - params[i];
        lerp2(pts[i], pts[i + 1], if span > 0.0 { ((u - params[i]) / span).clamp(0.0, 1.0) } else { 0.0 })
    };
    let side_pts: Vec<Vec<P2>> = (0..4).map(|k| (0..=sides[k]).map(|i| ip[(starts[k] + i) % ni]).collect()).collect();
    let run_pts: Vec<Vec<P2>> = (0..4).map(|k| (0..=runs[k]).map(|i| bp[(split[k] + i) % nb]).collect()).collect();
    let side_params: Vec<Vec<f64>> = (0..4).map(|k| (0..=sides[k]).map(|i| i as f64 / sides[k] as f64).collect()).collect();
    let run_params: Vec<Vec<f64>> = run_pts.iter().map(|p| polyline(p)).collect();
    // Rows grow (or shrink) geometrically from the outline's segment size to the boundary's, so quads stay near
    // square from one to the other instead of turning into slivers at the far end.
    let length = |pts: &[P2]| pts.windows(2).map(|w| len2(sub2(w[1], w[0]))).sum::<f64>();
    let seg_in: Vec<f64> = (0..4).map(|k| length(&side_pts[k]) / sides[k] as f64).collect();
    let seg_out: Vec<f64> = (0..4).map(|k| length(&run_pts[k]) / runs[k] as f64).collect();
    let gap: Vec<f64> = (0..4)
        .map(|k| (0..=16).map(|q| len2(sub2(eval(&run_pts[k], &run_params[k], q as f64 / 16.0), eval(&side_pts[k], &side_params[k], q as f64 / 16.0)))).sum::<f64>() / 17.0)
        .collect();
    let ideal_rows = |k: usize| -> f64 {
        let (a, b, g) = (seg_in[k].max(1e-12), seg_out[k].max(1e-12), gap[k]);
        let q = (1.0 + (b - a) / g.max(1e-12)).max(0.25);
        if (q - 1.0).abs() < 0.05 { g / a } else { (b / a).ln() / q.ln() }
    };
    // Depth of row r within a region: the first row about as tall as the outline's segments where the gap allows
    // (each next row taller by the same ratio), evenly spaced where it does not.
    let rate = |g: f64, rows: usize| -> f64 {
        let spans = |q: f64| (0..rows).map(|i| q.powi(i as i32)).sum::<f64>();
        if g <= rows as f64 * 1.0001 {
            return 1.0;
        }
        let (mut lo, mut hi) = (1.0, 2.0);
        while spans(hi) < g && hi < 1e3 {
            hi *= 2.0;
        }
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if spans(mid) < g { lo = mid } else { hi = mid }
        }
        hi
    };
    let depth_at = |q: f64, r: usize, rows: usize| if (q - 1.0).abs() < 1e-9 { r as f64 / rows as f64 } else { (q.powi(r as i32) - 1.0) / (q.powi(rows as i32) - 1.0) };
    // Row counts keep the side's parity and follow the row's depth, so thin rows near the outline keep its count.
    let counts_for = |m: usize, k: usize, depths: &[f64]| -> Vec<usize> {
        depths
            .iter()
            .map(|&d| {
                let x = m as f64 + (k as f64 - m as f64) * d;
                let lo = if m % 2 == 1 { 1 } else { 2 };
                let near = ((x - (m % 2) as f64) / 2.0).round().max(0.0) as usize * 2 + m % 2;
                near.max(lo)
            })
            .collect()
    };
    let mut rows = (0..4).map(|k| ideal_rows(k).round().max(1.0) as usize).max().unwrap_or(1).min(512);
    let (counts, corner_depth) = loop {
        let grow: Vec<f64> = (0..4).map(|k| rate(gap[k] / seg_in[k].max(1e-12), rows)).collect();
        let corner_depth: Vec<Vec<f64>> = (0..4).map(|k| (0..=rows).map(|r| depth_at((grow[(k + 3) % 4] * grow[k]).sqrt(), r, rows)).collect()).collect();
        let all: Vec<Vec<usize>> = (0..4)
            .map(|k| {
                let depths: Vec<f64> = (0..=rows).map(|r| (corner_depth[k][r] + corner_depth[(k + 1) % 4][r]) / 2.0).collect();
                counts_for(sides[k], runs[k], &depths)
            })
            .collect();
        if all.iter().all(|c| c.windows(2).all(|w| strip::fill(w[0], w[1]).is_some())) {
            break (all, corner_depth);
        }
        rows += 1;
        if rows > 512 {
            return Err("a cut's outline and the faces around it are too different to join with quads".into());
        }
    };
    // Corner lines from each inner corner to its split point, shared by the regions on both sides. Each leaves its
    // corner along the outline's outward bisector and turns toward the split further out (its distance from the
    // outline still grows evenly): a straight line to a split lying behind one of the corner's sides crossed the
    // first quad beside it into a bow tie.
    let ccw = signed_area(&ip) > 0.0;
    let out_n = |e: P2| {
        let l = len2(e).max(1e-30);
        if ccw { [e[1] / l, -e[0] / l] } else { [-e[1] / l, e[0] / l] }
    };
    let mut radial: Vec<Vec<u32>> = Vec::with_capacity(4);
    for k in 0..4 {
        let (a, b) = (inner[starts[k] % ni], boundary[split[k] % nb]);
        let i = starts[k] % ni;
        let bis = add2(out_n(sub2(ip[i], ip[(i + ni - 1) % ni])), out_n(sub2(ip[(i + 1) % ni], ip[i])));
        let bis = if len2(bis) > 1e-9 { mul2(bis, 1.0 / len2(bis)) } else { out_n(sub2(ip[(i + 1) % ni], ip[i])) };
        let v = sub2(bp[split[k] % nb], ip[i]);
        let h = dot2(v, bis);
        let sideways = if h > 0.0 { sub2(v, mul2(bis, h)) } else { [0.0, 0.0] };
        let mut ids = vec![a];
        for r in 1..rows {
            let d = corner_depth[k][r];
            ids.push(work.point(plane.at(sub2(add2(ip[i], mul2(v, d)), mul2(sideways, d * (1.0 - d))))));
        }
        ids.push(b);
        radial.push(ids);
    }
    // Where each row's points sit along it: carried row to row through the strips' shared edges, from the outline
    // outwards and from the boundary inwards, blended by depth, so every strip pairs points at nearly the same place.
    let carry = |from: &[f64], n: usize| -> Vec<f64> {
        let m = from.len() - 1;
        if m <= n {
            let rung = strip::rungs(m, n);
            let mut to = vec![0.0; n + 1];
            for i in 0..m {
                let span = rung[i + 1] - rung[i];
                for k in 0..=span {
                    to[rung[i] + k] = from[i] + (from[i + 1] - from[i]) * k as f64 / span as f64;
                }
            }
            to
        } else {
            strip::rungs(n, m).iter().map(|&j| from[j]).collect()
        }
    };
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for k in 0..4 {
        let cs = &counts[k];
        let mut outward = vec![side_params[k].clone()];
        for r in 1..=rows {
            outward.push(carry(&outward[r - 1], cs[r]));
        }
        let mut inward = vec![run_params[k].clone()];
        for r in (0..rows).rev() {
            inward.push(carry(inward.last().unwrap(), cs[r]));
        }
        inward.reverse();
        let mut row_ids: Vec<Vec<u32>> = vec![(0..=sides[k]).map(|i| inner[(starts[k] + i) % ni]).collect()];
        for r in 1..rows {
            let v = r as f64 / rows as f64;
            let mut ids = vec![radial[k][r]];
            for i in 1..cs[r] {
                let u = outward[r][i] + (inward[r][i] - outward[r][i]) * v;
                let d = corner_depth[k][r] + (corner_depth[(k + 1) % 4][r] - corner_depth[k][r]) * u;
                let q = lerp2(eval(&side_pts[k], &side_params[k], u), eval(&run_pts[k], &run_params[k], u), d);
                ids.push(work.point(plane.at(q)));
            }
            ids.push(radial[(k + 1) % 4][r]);
            row_ids.push(ids);
        }
        row_ids.push((0..=runs[k]).map(|i| boundary[(split[k] + i) % nb]).collect());
        for r in 0..rows {
            let (a, b) = (&row_ids[r], &row_ids[r + 1]);
            let fill = strip::fill(a.len() - 1, b.len() - 1).ok_or("a cut's rows could not be joined")?;
            let corner = |c: Corner| match c {
                Corner::Left(i) => a[i],
                Corner::Right(i) => b[i],
                Corner::Mid(_) => unreachable!(),
            };
            let mid_points: Vec<P3> = fill
                .mids
                .iter()
                .map(|m| {
                    let p = |c: Corner| work.points[corner(c) as usize];
                    mul(add(lerp(p(m.short[0]), p(m.short[1]), m.along), p(m.long)), 0.5)
                })
                .collect();
            let mids: Vec<u32> = mid_points.into_iter().map(|q| work.point(q)).collect();
            for q in fill.quads {
                faces.push(q.iter().map(|&c| if let Corner::Mid(m) = c { mids[m] } else { corner(c) }).collect());
            }
        }
    }
    let tiny = 1e-12 * step * step;
    // Faces turned against the rest (the fill's own way round is whichever most of its area goes) or crossing
    // themselves; no triangulation of either lies flat.
    let bad_faces = |work: &Work| -> Vec<usize> {
        let polys: Vec<Vec<P2>> = faces.iter().map(|f| f.iter().map(|&v| pos2(work, v)).collect()).collect();
        let areas: Vec<f64> = polys.iter().map(|q| signed_area(q)).collect();
        let sign = areas.iter().sum::<f64>().signum();
        (0..faces.len()).filter(|&i| areas[i] * sign < -tiny || edges_cross(&polys[i], &polys[i])).collect()
    };
    let mut bad = bad_faces(work);
    if !bad.is_empty() {
        // Rows that meet a notch in the patch's edge (a staircase of grid faces, a spike left by an earlier cut) can
        // cross there: relax the new points of those faces and their neighbours toward their neighbours, outline
        // and boundary held, and nothing else.
        let mut near: HashMap<u32, Vec<u32>> = HashMap::new();
        for f in &faces {
            for i in 0..f.len() {
                let (x, y) = (f[i], f[(i + 1) % f.len()]);
                near.entry(x).or_default().push(y);
                near.entry(y).or_default().push(x);
            }
        }
        for n in near.values_mut() {
            n.sort_unstable();
            n.dedup();
        }
        for _ in 0..50 {
            let mut moving: Vec<u32> =
                bad.iter().flat_map(|&i| faces[i].iter().copied()).flat_map(|v| std::iter::once(v).chain(near[&v].iter().copied())).filter(|&v| v >= first_new).collect();
            moving.sort_unstable();
            moving.dedup();
            for v in moving {
                let n = &near[&v];
                let sum = n.iter().fold([0.0; 3], |s, &u| add(s, work.points[u as usize]));
                work.points[v as usize] = mul(sum, 1.0 / n.len() as f64);
            }
            bad = bad_faces(work);
            if bad.is_empty() {
                break;
            }
        }
        if !bad.is_empty() {
            return Err(FOLDS.into());
        }
    }
    Ok(faces)
}

fn apply(work: &mut Work, cutter: &Cutter, p: &CutParams) -> Result<(), String> {
    let dir = unit(cutter.dir);
    if length(dir) < 0.5 || cutter.outline.len() < 3 {
        return Err("a cutter needs a closed outline of at least three points".into());
    }
    let centre = mul(cutter.outline.iter().fold([0.0; 3], |s, &q| add(s, q)), 1.0 / cutter.outline.len() as f64);
    let scale = work.scale();
    let (f0, _) = work.hit(centre, dir, true, 0.0).ok_or(NOT_OVER)?;
    let n = unit(work.normal(f0));
    let plane = Plane::new(work.points[work.faces[f0][0] as usize], n, sub(cutter.outline[1], cutter.outline[0]));
    let project = |plane: &Plane, q: P3| add(q, mul(dir, dot(sub(plane.origin, q), plane.n) / dot(dir, plane.n)));
    let mut poly: Vec<P2> = Vec::new();
    for &q in &cutter.outline {
        let x = plane.to2(project(&plane, q));
        if poly.last().is_none_or(|&l| len2(sub2(x, l)) > 1e-7 * scale) {
            poly.push(x);
        }
    }
    while poly.len() > 3 && len2(sub2(poly[0], poly[poly.len() - 1])) <= 1e-7 * scale {
        poly.pop();
    }
    if poly.len() < 3 || signed_area(&poly).abs() < 1e-10 * scale * scale {
        return Err("a cutter's outline encloses no area on the surface".into());
    }
    if signed_area(&poly) < 0.0 {
        poly.reverse();
    }
    let OutlineRing { points: ring, a, b, .. } = outline_ring(&poly, p.segments.clamp(4, 4096) as usize, &RingOptions::default());
    let depth = f64::from(p.depth.max(0.0));
    let half = f64::from(p.panel_width.max(0.0)) / 2.0;
    let outer = if p.op == OP_PANEL { offset(&ring, half) } else { ring.clone() };
    let tol = 1e-5 * scale;
    let step = (0..ring.len()).map(|i| len2(sub2(ring[(i + 1) % ring.len()], ring[i]))).sum::<f64>() / ring.len() as f64;
    // Half a segment of room between the outline and the patch's edge, or the quads joining them come out slivers.
    let clearance = f64::from(p.margin.max(0.0)) + (step / 2.0).max(1e-4 * scale);
    let keep = offset(&outer, clearance);
    // The patch with its inward corners filled first; the tight one when that runs into an earlier cut or folds.
    let mark = work.points.len();
    let mut found = Err(String::new());
    for fill in [true, false] {
        work.points.truncate(mark);
        found = find_patch(work, f0, &plane, &keep, tol, fill).and_then(|(patch, boundary)| {
            let outer_ids: Vec<u32> = outer.iter().map(|&q| work.point(plane.at(q))).collect();
            annulus(work, &plane, &outer_ids, &boundary, step).map(|faces| (patch, outer_ids, faces))
        });
        if found.is_ok() {
            break;
        }
    }
    let (patch, outer_ids, surface_faces) = found?;
    let uvs = UvMap::new(work, &patch, &plane);
    let used: u32 = patch.iter().fold(0, |s, &f| s | work.smooth[f]);
    let wall_sg = (0..32).map(|k| 1u32 << k).find(|&bit| used & bit == 0).unwrap_or(0);
    let base_sg = work.smooth[f0];
    let base_src = work.source[f0];

    // Wall points remember the outline point above them and the way out, so their uvs unfold beside the surface.
    let mut unfold: HashMap<u32, (P2, P2)> = HashMap::new();
    let outward: Vec<P2> = (0..outer.len())
        .map(|i| {
            let d = sub2(offset(&outer, 1.0)[i], outer[i]);
            let l = len2(d);
            if l > 0.0 { mul2(d, 1.0 / l) } else { d }
        })
        .collect();
    let mut made = Made::default();
    // Faces keep their numbers until the end of the cut, so the patch's sources can be read from copies.
    let (sources, smooths) = (work.source.clone(), work.smooth.clone());
    let surf_uv = |work: &Work, v: u32| uvs.uv(plane.to2(work.points[v as usize]));
    let surf_src = |c: P3| uvs.face(plane.to2(c)).map_or((base_src, base_sg), |f| (sources[f], smooths[f]));
    {
        let w: &Work = work;
        made.batch(w, surface_faces, |_| n, |v| surf_uv(w, v), surf_src);
    }

    let walls = |work: &mut Work, unfold: &mut HashMap<u32, (P2, P2)>, top: &[u32], tops2: &[P2], ends: &[P3], rows: usize| -> (Vec<Vec<u32>>, Vec<u32>) {
        let mut rings = vec![top.to_vec()];
        for (i, &v) in top.iter().enumerate() {
            unfold.insert(v, (tops2[i], outward[i]));
        }
        for k in 1..=rows {
            let ids: Vec<u32> = (0..top.len())
                .map(|i| {
                    let v = work.point(lerp(work.points[top[i] as usize], ends[i], k as f64 / rows as f64));
                    unfold.insert(v, (tops2[i], outward[i]));
                    v
                })
                .collect();
            rings.push(ids);
        }
        let faces = rings.windows(2).flat_map(|w| band(&w[0], &w[1])).collect();
        (faces, rings.pop().unwrap_or_default())
    };
    let wall_uv = |work: &Work, unfold: &HashMap<u32, (P2, P2)>, v: u32| -> Uv {
        let q = work.points[v as usize];
        match unfold.get(&v) {
            Some(&(top, out)) => uvs.uv(add2(top, mul2(out, dot(sub(q, plane.origin), plane.n).abs()))),
            None => uvs.uv(plane.to2(q)),
        }
    };
    let rows = p.wall_segments.clamp(1, 256) as usize;
    let axis = plane.at(mul2(outer.iter().fold([0.0; 2], |s, &q| add2(s, q)), 1.0 / outer.len() as f64));
    let away = move |c: P3| {
        let d = sub(c, axis);
        sub(d, mul(n, dot(d, n)))
    };
    let toward = move |c: P3| mul(away(c), -1.0);

    let exit = if p.op == OP_HOLE { work.hit(axis, dir, false, 1e-6 * scale) } else { None };
    let mut removed: HashSet<usize> = patch.iter().copied().collect();
    match (p.op, exit) {
        (OP_HOLE, Some((fx, _))) => {
            let nx = unit(work.normal(fx));
            let back = Plane::new(work.points[work.faces[fx][0] as usize], nx, plane.e1);
            let ends: Vec<P3> = outer.iter().map(|&q| project(&back, plane.at(q))).collect();
            let mut back_ring: Vec<P2> = ends.iter().map(|&q| back.to2(q)).collect();
            back_ring.reverse();
            let back_keep = offset(&back_ring, clearance);
            let mark = work.points.len();
            let mut found = Err(String::new());
            for fill in [true, false] {
                work.points.truncate(mark);
                found = find_patch(work, fx, &back, &back_keep, tol, fill).and_then(|(back_patch, back_boundary)| {
                    if back_patch.iter().any(|f| removed.contains(f)) {
                        return Err(RUNS_OFF.to_string());
                    }
                    let (wall, exit_ids) = walls(work, &mut unfold, &outer_ids, &outer, &ends, rows);
                    let mut back_inner = exit_ids;
                    back_inner.reverse();
                    annulus(work, &back, &back_inner, &back_boundary, step).map(|faces| (back_patch, wall, faces))
                });
                if found.is_ok() {
                    break;
                }
            }
            let (back_patch, wall, back_faces) = found?;
            let back_uvs = UvMap::new(work, &back_patch, &back);
            let back_src = (sources[fx], smooths[fx]);
            let w: &Work = work;
            made.batch(w, wall, toward, |v| wall_uv(w, &unfold, v), |_| (base_src, wall_sg));
            made.batch(w, back_faces, |_| nx, |v| back_uvs.uv(back.to2(w.points[v as usize])), |c| {
                back_uvs.face(back.to2(c)).map_or(back_src, |f| (sources[f], smooths[f]))
            });
            removed.extend(back_patch);
        }
        (OP_HOLE | OP_POCKET | OP_BOSS, _) => {
            let up = if p.op == OP_BOSS { 1.0 } else { -1.0 };
            let ends: Vec<P3> = outer_ids.iter().map(|&v| add(work.points[v as usize], mul(n, up * depth))).collect();
            let (wall, last) = walls(work, &mut unfold, &outer_ids, &outer, &ends, rows);
            let cap = grid(work, &last, a, b);
            let w: &Work = work;
            if p.op == OP_BOSS {
                made.batch(w, wall, away, |v| wall_uv(w, &unfold, v), |_| (base_src, wall_sg));
            } else {
                made.batch(w, wall, toward, |v| wall_uv(w, &unfold, v), |_| (base_src, wall_sg));
            }
            made.batch(w, cap, |_| n, |v| surf_uv(w, v), |_| (base_src, base_sg));
        }
        _ => {
            // Panel line: down the outer wall, across the groove floor, up the inner wall; the inside stays surface.
            let inner = offset(&ring, -half);
            if signed_area(&inner) <= 0.0 || half <= 0.0 {
                return Err("the panel line is wider than its outline".into());
            }
            let outer_floor: Vec<P3> = outer_ids.iter().map(|&v| sub(work.points[v as usize], mul(n, depth))).collect();
            let (wall_out, floor_out) = walls(work, &mut unfold, &outer_ids, &outer, &outer_floor, rows);
            let inner_ids: Vec<u32> = inner.iter().map(|&q| work.point(plane.at(q))).collect();
            let inner_floor: Vec<u32> = inner.iter().map(|&q| work.point(sub(plane.at(q), mul(n, depth)))).collect();
            let floor = band(&floor_out, &inner_floor);
            let mut wall_in: Vec<Vec<u32>> = Vec::new();
            let mut ring_prev = inner_floor.clone();
            for k in 1..=rows {
                let ids: Vec<u32> = if k == rows {
                    inner_ids.clone()
                } else {
                    (0..inner.len()).map(|i| work.point(lerp(work.points[inner_floor[i] as usize], work.points[inner_ids[i] as usize], k as f64 / rows as f64))).collect()
                };
                wall_in.extend(band(&ring_prev, &ids));
                ring_prev = ids;
            }
            let cap = grid(work, &inner_ids, a, b);
            let w: &Work = work;
            made.batch(w, wall_out, toward, |v| wall_uv(w, &unfold, v), |_| (base_src, wall_sg));
            made.batch(w, floor, |_| n, |v| surf_uv(w, v), |_| (base_src, wall_sg));
            made.batch(w, wall_in, away, |v| surf_uv(w, v), |_| (base_src, wall_sg));
            made.batch(w, cap, |_| n, |v| surf_uv(w, v), surf_src);
        }
    }

    let mut faces = Vec::with_capacity(work.faces.len() + made.faces.len());
    let mut uvs_out: Vec<Vec<Uv>> = Vec::new();
    let (mut source, mut smooth) = (Vec::new(), Vec::new());
    for f in 0..work.faces.len() {
        if !removed.contains(&f) {
            faces.push(std::mem::take(&mut work.faces[f]));
            if let Some(u) = work.uvs.as_mut() {
                uvs_out.push(std::mem::take(&mut u[f]));
            }
            source.push(work.source[f]);
            smooth.push(work.smooth[f]);
        }
    }
    for (f, uv, src, sg) in made.faces {
        faces.push(f);
        uvs_out.push(uv);
        source.push(src);
        smooth.push(sg);
    }
    work.faces = faces;
    if work.uvs.is_some() {
        work.uvs = Some(uvs_out);
    }
    work.source = source;
    work.smooth = smooth;
    Ok(())
}

pub fn build(
    p: &CutParams,
    points: &[[f32; 3]],
    sizes: &[i32],
    corners: &[u32],
    uvs: Option<&[[f32; 2]]>,
    smoothing: Option<&[u32]>,
    cutters: &[Cutter],
) -> Result<Cut, String> {
    let mut faces = Vec::with_capacity(sizes.len());
    let mut face_uvs = uvs.map(|_| Vec::with_capacity(sizes.len()));
    let mut at = 0usize;
    for &size in sizes {
        let size = size.max(0) as usize;
        let face = corners.get(at..at + size).ok_or("face corners run past the corner list")?;
        if face.iter().any(|&v| v as usize >= points.len()) {
            return Err("a face corner names a vertex that does not exist".into());
        }
        faces.push(face.to_vec());
        if let (Some(list), Some(uv)) = (face_uvs.as_mut(), uvs) {
            list.push(uv[at..at + size].iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect());
        }
        at += size;
    }
    let n = faces.len();
    let mut work = Work {
        points: points.iter().map(|q| [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]).collect(),
        faces,
        uvs: face_uvs,
        source: (0..n as u32).collect(),
        smooth: smoothing.filter(|s| s.len() == n).map_or(vec![1; n], <[u32]>::to_vec),
    };
    for cutter in cutters {
        apply(&mut work, cutter, p)?;
    }

    let mut result = Cut { cutters: cutters.len() as i32, ..Default::default() };
    let mut remap = vec![u32::MAX; work.points.len()];
    let mut uv_index: HashMap<(u32, u32), u32> = HashMap::new();
    for (f, face) in work.faces.iter().enumerate() {
        result.sizes.push(face.len() as i32);
        result.source.push(work.source[f]);
        result.smoothing.push(work.smooth[f]);
        for (i, &v) in face.iter().enumerate() {
            let slot = &mut remap[v as usize];
            if *slot == u32::MAX {
                *slot = result.points.len() as u32;
                let q = work.points[v as usize];
                result.points.push([q[0] as f32, q[1] as f32, q[2] as f32]);
            }
            result.corners.push(*slot);
            if let Some(uvs) = work.uvs.as_ref() {
                let uv = [uvs[f][i][0] as f32, uvs[f][i][1] as f32];
                let at = *uv_index.entry((uv[0].to_bits(), uv[1].to_bits())).or_insert_with(|| {
                    result.uvs.push(uv);
                    (result.uvs.len() - 1) as u32
                });
                result.uv_corners.push(at);
            }
        }
    }
    Ok(result)
}

/// Fields are documented in `McCutInput` in `include/max_core.h`.
#[repr(C)]
pub struct CutInput {
    pub points: *const f32,
    pub point_count: i32,
    pub sizes: *const i32,
    pub face_count: i32,
    pub corners: *const u32,
    pub corner_uvs: *const f32,
    pub smoothing: *const u32,
    pub cutter_count: i32,
    pub cutter_sizes: *const i32,
    pub cutter_points: *const f32,
    pub cutter_dirs: *const f32,
}

/// # Safety
/// `params` and `input` point at valid structs whose arrays hold the counts given. Free the result with
/// `mc_cut_free`. Null (and `mc_last_error`) when a cutter cannot cut.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cut_build(params: *const CutParams, input: *const CutInput) -> *mut Cut {
    if params.is_null() || input.is_null() {
        crate::set_error("mc_cut_build: null argument");
        return std::ptr::null_mut();
    }
    let (p, input) = unsafe { (&*params, &*input) };
    let (np, nf, nc) = (input.point_count.max(0) as usize, input.face_count.max(0) as usize, input.cutter_count.max(0) as usize);
    if (np > 0 && input.points.is_null()) || (nf > 0 && input.sizes.is_null()) || (nc > 0 && (input.cutter_sizes.is_null() || input.cutter_dirs.is_null())) {
        crate::set_error("mc_cut_build: null array");
        return std::ptr::null_mut();
    }
    let points: &[[f32; 3]] = if np == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.points.cast(), np) } };
    let sizes: &[i32] = if nf == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.sizes, nf) } };
    let total: usize = sizes.iter().map(|&s| s.max(0) as usize).sum();
    if total > 0 && input.corners.is_null() {
        crate::set_error("mc_cut_build: null corners");
        return std::ptr::null_mut();
    }
    let corners: &[u32] = if total == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.corners, total) } };
    let uvs: Option<&[[f32; 2]]> =
        if input.corner_uvs.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(input.corner_uvs.cast(), total) }) };
    let smoothing: Option<&[u32]> = if input.smoothing.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(input.smoothing, nf) }) };
    let cutter_sizes: &[i32] = if nc == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.cutter_sizes, nc) } };
    let dirs: &[[f32; 3]] = if nc == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.cutter_dirs.cast(), nc) } };
    let outline_total: usize = cutter_sizes.iter().map(|&s| s.max(0) as usize).sum();
    if outline_total > 0 && input.cutter_points.is_null() {
        crate::set_error("mc_cut_build: null cutter points");
        return std::ptr::null_mut();
    }
    let outline: &[[f32; 3]] = if outline_total == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.cutter_points.cast(), outline_total) } };
    let mut at = 0;
    let cutters: Vec<Cutter> = cutter_sizes
        .iter()
        .zip(dirs)
        .map(|(&s, d)| {
            let s = s.max(0) as usize;
            let c = Cutter {
                outline: outline[at..at + s].iter().map(|q| [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]).collect(),
                dir: [f64::from(d[0]), f64::from(d[1]), f64::from(d[2])],
            };
            at += s;
            c
        })
        .collect();
    match build(p, points, sizes, corners, uvs, smoothing, &cutters) {
        Ok(cut) => Box::into_raw(Box::new(cut)),
        Err(e) => {
            crate::set_error(&e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `cut` comes from `mc_cut_build`; the pointers stay valid until `mc_cut_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cut_result(
    cut: *const Cut,
    point_count: *mut i32,
    points: *mut *const f32,
    face_count: *mut i32,
    sizes: *mut *const i32,
    corners: *mut *const u32,
    source: *mut *const u32,
    smoothing: *mut *const u32,
) {
    let c = unsafe { &*cut };
    unsafe {
        *point_count = c.points.len() as i32;
        *points = c.points.as_ptr().cast();
        *face_count = c.sizes.len() as i32;
        *sizes = c.sizes.as_ptr();
        *corners = c.corners.as_ptr();
        *source = c.source.as_ptr();
        *smoothing = c.smoothing.as_ptr();
    }
}

/// # Safety
/// `cut` comes from `mc_cut_build`; the pointers stay valid until `mc_cut_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cut_uvs(cut: *const Cut, uv_count: *mut i32, uvs: *mut *const f32, uv_corners: *mut *const u32) {
    let c = unsafe { &*cut };
    unsafe {
        *uv_count = c.uvs.len() as i32;
        *uvs = c.uvs.as_ptr().cast();
        *uv_corners = c.uv_corners.as_ptr();
    }
}

/// # Safety
/// `cut` comes from `mc_cut_build` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cut_free(cut: *mut Cut) {
    if !cut.is_null() {
        drop(unsafe { Box::from_raw(cut) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box from (-1, -1, 0) to (1, 1, h): six quads facing out, planar uvs from x and y on every face.
    fn boxed(h: f32) -> (Vec<[f32; 3]>, Vec<i32>, Vec<u32>, Vec<[f32; 2]>) {
        let points = vec![
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
            [-1.0, -1.0, h],
            [1.0, -1.0, h],
            [1.0, 1.0, h],
            [-1.0, 1.0, h],
        ];
        let faces: [[u32; 4]; 6] = [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]];
        let corners: Vec<u32> = faces.iter().flatten().copied().collect();
        let uvs = corners.iter().map(|&v| [points[v as usize][0] * 0.5 + 0.5, points[v as usize][1] * 0.5 + 0.5]).collect();
        (points, vec![4; 6], corners, uvs)
    }

    /// A flat grid of w x w quads over (-1..1)^2 facing +Z, uvs = (x, y).
    fn grid_plane(w: usize) -> (Vec<[f32; 3]>, Vec<i32>, Vec<u32>, Vec<[f32; 2]>) {
        let mut points = Vec::new();
        for j in 0..=w {
            for i in 0..=w {
                points.push([-1.0 + 2.0 * i as f32 / w as f32, -1.0 + 2.0 * j as f32 / w as f32, 0.0]);
            }
        }
        let at = |i: usize, j: usize| (j * (w + 1) + i) as u32;
        let mut corners = Vec::new();
        for j in 0..w {
            for i in 0..w {
                corners.extend([at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        let uvs = corners.iter().map(|&v| [points[v as usize][0], points[v as usize][1]]).collect();
        (points, vec![4; w * w], corners, uvs)
    }

    fn circle(cx: f64, cy: f64, z: f64, r: f64, n: usize) -> Cutter {
        Cutter {
            outline: (0..n).map(|i| {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                [cx + r * a.cos(), cy + r * a.sin(), z]
            }).collect(),
            dir: [0.0, 0.0, -1.0],
        }
    }

    fn rect(cx: f64, cy: f64, z: f64, hx: f64, hy: f64) -> Cutter {
        Cutter { outline: vec![[cx - hx, cy - hy, z], [cx + hx, cy - hy, z], [cx + hx, cy + hy, z], [cx - hx, cy + hy, z]], dir: [0.0, 0.0, -1.0] }
    }

    fn faces(c: &Cut) -> Vec<Vec<u32>> {
        let mut at = 0;
        c.sizes.iter().map(|&s| {
            let f = c.corners[at..at + s as usize].to_vec();
            at += s as usize;
            f
        }).collect()
    }

    /// No edge used twice the same way, every face of positive area; `closed` also wants each edge used both ways.
    fn assert_sound(c: &Cut, closed: bool) {
        let pts: Vec<P3> = c.points.iter().map(|q| [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]).collect();
        let mut directed: HashMap<(u32, u32), i32> = HashMap::new();
        for f in faces(c) {
            let mut n = [0.0; 3];
            for (i, &a) in f.iter().enumerate() {
                let (p, q) = (pts[a as usize], pts[f[(i + 1) % f.len()] as usize]);
                n[0] += (p[1] - q[1]) * (p[2] + q[2]);
                n[1] += (p[2] - q[2]) * (p[0] + q[0]);
                n[2] += (p[0] - q[0]) * (p[1] + q[1]);
            }
            assert!(length(n) > 1e-10, "degenerate face {f:?}");
            for i in 0..f.len() {
                *directed.entry((f[i], f[(i + 1) % f.len()])).or_default() += 1;
            }
        }
        for (&(a, b), &k) in &directed {
            assert_eq!(k, 1, "edge {a}-{b} used {k} times the same way");
            if closed {
                assert!(directed.contains_key(&(b, a)), "edge {a}-{b} is open");
            }
        }
        let crossed = crossed_faces(c);
        assert!(crossed.is_empty(), "{} faces cross themselves, first {:?}", crossed.len(), crossed.first());
    }

    /// Faces whose sides cross (a quad drawn as a bow tie): no triangulation of one lies flat.
    fn crossed_faces(c: &Cut) -> Vec<Vec<[f32; 3]>> {
        let pts: Vec<P3> = c.points.iter().map(|q| [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]).collect();
        faces(c)
            .into_iter()
            .filter(|f| {
                let p: Vec<P3> = f.iter().map(|&v| pts[v as usize]).collect();
                let n = (0..p.len()).fold([0.0; 3], |s, i| add(s, cross(p[i], p[(i + 1) % p.len()])));
                let plane = Plane::new(p[0], unit(n), sub(p[1], p[0]));
                let q: Vec<P2> = p.iter().map(|&x| plane.to2(x)).collect();
                edges_cross(&q, &q)
            })
            .map(|f| f.iter().map(|&v| c.points[v as usize]).collect())
            .collect()
    }

    fn run(mesh: &(Vec<[f32; 3]>, Vec<i32>, Vec<u32>, Vec<[f32; 2]>), p: &CutParams, cutters: &[Cutter]) -> Result<Cut, String> {
        build(p, &mesh.0, &mesh.1, &mesh.2, Some(&mesh.3), None, cutters)
    }

    fn quads_only(c: &Cut) -> bool {
        c.sizes.iter().all(|&s| s == 4)
    }

    #[test]
    fn a_round_hole_through_a_box_is_closed_and_quads_only() {
        let mesh = boxed(1.0);
        let c = run(&mesh, &CutParams::default(), &[circle(0.0, 0.0, 1.0, 0.4, 48)]).unwrap();
        assert!(quads_only(&c), "{:?}", c.sizes.iter().filter(|&&s| s != 4).collect::<Vec<_>>());
        assert_sound(&c, true);
        for z in [0.0f32, 1.0] {
            let rim = c.points.iter().filter(|q| (q[2] - z).abs() < 1e-5 && (q[0].hypot(q[1]) - 0.4).abs() < 0.01).count();
            assert!(rim >= 20, "rim at z {z}: {rim}");
        }
    }

    #[test]
    fn pockets_bosses_and_panel_lines_stay_closed_quads() {
        let mesh = boxed(1.0);
        for (op, lo, hi) in [(OP_POCKET, 0.7, 1.0), (OP_BOSS, 0.0, 1.3), (OP_PANEL, 0.0, 1.0)] {
            let p = CutParams { op, depth: 0.3, panel_width: 0.1, wall_segments: 2, ..Default::default() };
            let c = run(&mesh, &p, &[rect(0.1, -0.1, 1.0, 0.5, 0.3)]).unwrap_or_else(|e| panic!("op {op}: {e}"));
            assert!(quads_only(&c), "op {op}");
            assert_sound(&c, true);
            let inside: Vec<f32> = c.points.iter().filter(|q| q[0].abs() < 0.3 && q[1].abs() < 0.1).map(|q| q[2]).collect();
            let (zl, zh) = inside.iter().fold((f32::MAX, f32::MIN), |(l, h), &z| (l.min(z), h.max(z)));
            if op == OP_POCKET {
                assert!((zl - lo as f32).abs() < 1e-4, "pocket floor at {zl}");
            }
            if op == OP_BOSS {
                assert!((zh - hi as f32).abs() < 1e-4, "boss top at {zh}");
            }
            if op == OP_PANEL {
                let groove = c.points.iter().map(|q| q[2]).fold(f32::MAX, f32::min);
                assert!((groove - 0.0).abs() < 1e-4 && c.points.iter().any(|q| (q[2] - 0.7).abs() < 1e-4), "panel groove");
            }
        }
    }

    #[test]
    fn two_cutters_on_one_face_and_a_cut_across_several_faces() {
        let mesh = boxed(1.0);
        let c = run(&mesh, &CutParams { op: OP_POCKET, ..Default::default() }, &[circle(-0.5, 0.0, 1.0, 0.2, 32), circle(0.5, 0.2, 1.0, 0.25, 32)]).unwrap();
        assert!(quads_only(&c));
        assert_sound(&c, true);
        let plane = grid_plane(6);
        let c = run(&plane, &CutParams { op: OP_POCKET, depth: 0.1, ..Default::default() }, &[circle(0.1, 0.05, 0.0, 0.45, 40)]).unwrap();
        assert!(quads_only(&c));
        assert_sound(&c, false);
    }

    #[test]
    fn uvs_on_the_surface_keep_the_planar_mapping() {
        let plane = grid_plane(4);
        let c = run(&plane, &CutParams { op: OP_BOSS, depth: 0.2, ..Default::default() }, &[circle(0.0, 0.0, 0.0, 0.5, 32)]).unwrap();
        let fs = faces(&c);
        let mut at = 0;
        for f in &fs {
            for (i, &v) in f.iter().enumerate() {
                let q = c.points[v as usize];
                let uv = c.uvs[c.uv_corners[at + i] as usize];
                if q[2].abs() < 1e-6 && q[0].hypot(q[1]) > 0.5 + 1e-3 {
                    assert!((uv[0] - q[0]).abs() < 1e-4 && (uv[1] - q[1]).abs() < 1e-4, "uv {uv:?} at {q:?}");
                }
            }
            at += f.len();
        }
    }

    #[test]
    fn what_cannot_be_cut_says_why() {
        let mesh = boxed(1.0);
        let err = |c: Cutter| run(&mesh, &CutParams::default(), &[c]).unwrap_err();
        assert!(err(circle(5.0, 0.0, 1.0, 0.3, 24)).contains("not over"));
        assert!(err(circle(0.9, 0.0, 1.0, 0.4, 24)).contains("runs off"));
        let pocket = CutParams { op: OP_POCKET, ..Default::default() };
        assert!(run(&mesh, &pocket, &[circle(0.0, 0.0, 1.0, 0.4, 24), circle(0.3, 0.0, 1.0, 0.4, 24)]).unwrap_err().contains("runs off"));
    }

    #[test]
    fn outlines_come_back_as_four_matching_sides() {
        let square: Vec<P2> = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]];
        let OutlineRing { points: ring, a, b, .. } = outline_ring(&square, 12, &RingOptions::default());
        assert_eq!(ring.len(), 2 * (a + b));
        assert_eq!((a, b), (4, 2));
        let round: Vec<P2> = (0..64).map(|i| {
            let t = std::f64::consts::TAU * i as f64 / 64.0;
            [t.cos(), t.sin()]
        }).collect();
        let OutlineRing { points: ring, a, b, .. } = outline_ring(&round, 24, &RingOptions::default());
        assert_eq!((a, b), (6, 6));
        assert!(ring.iter().all(|q| (len2(*q) - 1.0).abs() < 0.01));
        let ell: Vec<P2> = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0], [1.0, 2.0], [0.0, 2.0]];
        let ring = outline_ring(&ell, 16, &RingOptions::default()).points;
        for c in &ell {
            assert!(ring.iter().any(|q| len2(sub2(*q, *c)) < 1e-9), "corner {c:?} kept");
        }
    }
}
