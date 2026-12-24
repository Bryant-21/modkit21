//! Modkit Hole: round or n-gon holes at chosen vertices (or in the middle of chosen faces) of any polygon mesh,
//! built from quads only.
//!
//! Each hole rebuilds a patch: the faces within some rings of the vertex (the smallest patch the hole fits in when
//! Rings is 0). The patch's outer edge keeps its vertices, so every face outside it stays as it was; inside, a loop
//! of the hole's shape is placed at the radius and rows of quads join it to the patch edge. Two loops joined by
//! quads have side counts of the same parity; where the counts differ the row takes up the difference with fan quads
//! (three corners on one loop, one on the other), which needs no new points and makes the fewest faces: (m + n) / 2
//! for loops of m and n. Border loops, a rim bevel, the wall (blind hole, boss, or a through hole whose far end is
//! found by a ray and gets its own patch rebuilt the same way) and a quad cap hang off the loop.

use std::collections::{HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::ffi::{CString, c_char};

use crate::wrap::v3::{self, V3};

#[cfg(test)]
mod tests;

pub const CUT: i32 = 0;
pub const BLIND: i32 = 1;
pub const BOSS: i32 = 2;
pub const THROUGH: i32 = 3;

/// Largest patch Rings = 0 tries.
const AUTO_RINGS: usize = 8;
/// How far from the centre toward the patch edge the outermost loop may reach.
const FIT: f64 = 0.8;

/// Fields are documented in `McHoleParams` in `include/max_core.h`. Lengths in scene units.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct HoleParams {
    pub rings: i32,
    pub radius: f32,
    pub sides: i32,
    pub shape: i32,
    pub rotation: f32,
    pub conform: i32,
    pub border_loops: i32,
    pub border_spacing: f32,
    pub bevel: f32,
    pub bevel_segments: i32,
    pub mode: i32,
    pub depth: f32,
    pub depth_segments: i32,
    pub taper: f32,
    pub support: f32,
    pub cap: i32,
    pub wall_material: i32,
    pub cap_material: i32,
    pub corners: i32,
    pub rounding: f32,
    pub stretch: f32,
    pub use_faces: i32,
    pub average_normal: i32,
    pub outline: i32,
}

impl Default for HoleParams {
    fn default() -> Self {
        Self {
            rings: 0,
            radius: 1.0,
            sides: 0,
            shape: 0,
            rotation: 0.0,
            conform: 1,
            border_loops: 0,
            border_spacing: 0.15,
            bevel: 0.0,
            bevel_segments: 2,
            mode: CUT,
            depth: 1.0,
            depth_segments: 1,
            taper: 1.0,
            support: 0.0,
            cap: 1,
            wall_material: -1,
            cap_material: -1,
            corners: 4,
            rounding: 0.0,
            stretch: 0.0,
            use_faces: 0,
            average_normal: 1,
            outline: 0,
        }
    }
}

/// The mesh the holes go into. A face of size 0 is a dead face (kept so face numbers match the caller's).
pub struct Input<'a> {
    pub points: &'a [[f32; 3]],
    pub sizes: &'a [i32],
    pub corners: &'a [u32],
    pub materials: &'a [i32],
    pub smoothing: &'a [u32],
    pub uvs: Option<(&'a [[f32; 2]], &'a [u32])>,
}

/// What to change: delete `deleted`, append `points` (numbered after the input's) and the faces; `uvs` are new
/// map points numbered after the input's, `uv_corners` one map point per new face corner (empty without uvs).
/// Faces are wound like the faces they replace.
#[derive(Default, Debug)]
pub struct Holes {
    pub deleted: Vec<u32>,
    pub points: Vec<[f32; 3]>,
    pub sizes: Vec<i32>,
    pub corners: Vec<u32>,
    pub materials: Vec<i32>,
    pub smoothing: Vec<u32>,
    pub parts: Vec<u8>,
    pub uvs: Vec<[f32; 2]>,
    pub uv_corners: Vec<u32>,
    pub made: i32,
    pub notes: Vec<String>,
}

pub fn build(p: &HoleParams, input: &Input, selected: &[u32]) -> Holes {
    let mut b = Builder {
        topo: Topo::new(input),
        p: *p,
        conform: p.conform != 0,
        uv_corners: input.uvs.map(|(_, c)| c),
        uv_points: input.uvs.map(|(u, _)| u).unwrap_or(&[]),
        base_v: input.points.len() as u32,
        base_uv: input.uvs.map_or(0, |(u, _)| u.len() as u32),
        used: HashSet::new(),
        out: Holes::default(),
    };
    let mut order = selected.to_vec();
    order.sort_unstable();
    order.dedup();
    let targets: Vec<(String, Vec<u32>, Option<u32>)> = if p.use_faces != 0 {
        b.topo
            .groups(&order)
            .into_iter()
            .map(|g| (format!("faces from {}", g[0] + 1), g, None))
            .collect()
    } else {
        order.iter().map(|&v| (format!("vertex {}", v + 1), b.topo.faces_of.get(v as usize).cloned().unwrap_or_default(), Some(v))).collect()
    };
    for (name, seed, vertex) in targets {
        match b.hole(&seed, vertex) {
            Ok(notes) => {
                b.out.made += 1;
                b.out.notes.extend(notes.into_iter().map(|n| format!("{name}: {n}")));
            }
            Err(why) => b.out.notes.push(format!("{name}: no hole, {why}")),
        }
    }
    b.out.deleted.sort_unstable();
    b.out
}

struct Topo<'a> {
    m: &'a Input<'a>,
    start: Vec<usize>,
    faces_of: Vec<Vec<u32>>,
}

impl<'a> Topo<'a> {
    fn new(m: &'a Input<'a>) -> Self {
        let mut start = Vec::with_capacity(m.sizes.len());
        let mut faces_of = vec![Vec::new(); m.points.len()];
        let mut at = 0;
        for (f, &s) in m.sizes.iter().enumerate() {
            start.push(at);
            let s = s.max(0) as usize;
            for &v in &m.corners[at..at + s] {
                let list: &mut Vec<u32> = &mut faces_of[v as usize];
                if list.last() != Some(&(f as u32)) {
                    list.push(f as u32);
                }
            }
            at += s;
        }
        Self { m, start, faces_of }
    }

    fn face(&self, f: u32) -> &'a [u32] {
        let a = self.start[f as usize];
        &self.m.corners[a..a + self.m.sizes[f as usize].max(0) as usize]
    }

    fn p(&self, v: u32) -> V3 {
        let p = self.m.points[v as usize];
        [p[0] as f64, p[1] as f64, p[2] as f64]
    }

    /// Newell normal, length = face area.
    fn area(&self, f: u32) -> V3 {
        let c = self.face(f);
        let mut n = [0.0; 3];
        for k in 0..c.len() {
            n = v3::add(n, v3::cross(self.p(c[k]), self.p(c[(k + 1) % c.len()])));
        }
        v3::scale(n, 0.5)
    }

    fn groups(&self, faces: &[u32]) -> Vec<Vec<u32>> {
        let wanted: HashSet<u32> = faces.iter().copied().filter(|&f| (f as usize) < self.m.sizes.len() && self.m.sizes[f as usize] > 0).collect();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for &f in faces {
            if !wanted.contains(&f) || !seen.insert(f) {
                continue;
            }
            let (mut group, mut todo) = (vec![f], vec![f]);
            while let Some(g) = todo.pop() {
                for &v in self.face(g) {
                    for &h in &self.faces_of[v as usize] {
                        if wanted.contains(&h) && seen.insert(h) {
                            group.push(h);
                            todo.push(h);
                        }
                    }
                }
            }
            group.sort_unstable();
            out.push(group);
        }
        out
    }

    fn grow(&self, seed: &[u32], rings: usize) -> Vec<u32> {
        let mut set: HashSet<u32> = seed.iter().copied().collect();
        let mut frontier = seed.to_vec();
        for _ in 1..rings {
            let mut next = Vec::new();
            for &f in &frontier {
                for &v in self.face(f) {
                    for &g in &self.faces_of[v as usize] {
                        if set.insert(g) {
                            next.push(g);
                        }
                    }
                }
            }
            frontier = next;
        }
        let mut faces: Vec<u32> = set.into_iter().collect();
        faces.sort_unstable();
        faces
    }

    /// The patch's outer edge as one loop in the faces' winding, with the face holding each edge (vertex k to
    /// k + 1); None when the patch is not a disc (several loops, or a loop that touches itself).
    fn boundary(&self, faces: &[u32]) -> Option<(Vec<u32>, Vec<u32>)> {
        let mut edges = HashSet::new();
        for &f in faces {
            let c = self.face(f);
            for k in 0..c.len() {
                edges.insert((c[k], c[(k + 1) % c.len()]));
            }
        }
        let mut next: HashMap<u32, (u32, u32)> = HashMap::new();
        for &f in faces {
            let c = self.face(f);
            for k in 0..c.len() {
                let (a, b) = (c[k], c[(k + 1) % c.len()]);
                if a != b && !edges.contains(&(b, a)) && next.insert(a, (b, f)).is_some() {
                    return None;
                }
            }
        }
        let count = next.len();
        let first = *next.keys().min()?;
        let (mut verts, mut owners) = (Vec::with_capacity(count), Vec::with_capacity(count));
        let mut at = first;
        loop {
            let &(b, f) = next.get(&at)?;
            verts.push(at);
            owners.push(f);
            at = b;
            if at == first || verts.len() > count {
                break;
            }
        }
        (count >= 3 && verts.len() == count && at == first).then_some((verts, owners))
    }
}

#[derive(Clone, Copy)]
struct Frame {
    c: V3,
    n: V3,
    t: V3,
    b: V3,
}

impl Frame {
    fn new(c: V3, n: V3) -> Self {
        let n = v3::normalize(n);
        let reference = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let t = v3::normalize(v3::sub(reference, v3::scale(n, v3::dot(reference, n))));
        Self { c, n, t, b: v3::cross(n, t) }
    }

    fn xy(&self, p: V3) -> (f64, f64) {
        let d = v3::sub(p, self.c);
        (v3::dot(d, self.t), v3::dot(d, self.b))
    }

    fn at(&self, (x, y): (f64, f64)) -> V3 {
        v3::add(self.c, v3::add(v3::scale(self.t, x), v3::scale(self.b, y)))
    }
}

/// The hole's outline: point i of n at a given size (radius / corner distance), in the hole's plane.
struct Shape {
    /// 0 = circle.
    corners: usize,
    rounding: f64,
    stretch: f64,
    alpha: f64,
    sense: f64,
    n: usize,
}

impl Shape {
    fn xy(&self, i: usize, size: f64) -> (f64, f64) {
        let t = (self.sense * i as f64 / self.n as f64).rem_euclid(1.0);
        let (x, y) = if self.corners >= 3 {
            ngon(t, self.corners, size, self.rounding)
        } else {
            let phi = TAU * t;
            (size * phi.cos(), size * phi.sin())
        };
        let x = x * (1.0 + self.stretch);
        let (s, c) = self.alpha.sin_cos();
        (x * c - y * s, x * s + y * c)
    }

}

/// A point a fraction `t` round a regular polygon with `corners` corners at distance `r`, evenly spaced by
/// perimeter from corner 0 (on +x). `rounding` 0..1 rounds the corners, 1 being the inscribed circle.
fn ngon(t: f64, corners: usize, r: f64, rounding: f64) -> (f64, f64) {
    let c = corners as f64;
    let h = PI / c;
    let inner = r * h.cos();
    let rho = rounding.clamp(0.0, 1.0) * inner;
    let centre = (inner - rho) / h.cos();
    let (arc, edge) = (2.0 * h * rho, 2.0 * (inner - rho) * h.tan());
    let s = (t * c * (arc + edge) + arc / 2.0).rem_euclid(c * (arc + edge));
    let j = ((s / (arc + edge)) as usize).min(corners - 1);
    let local = s - j as f64 * (arc + edge);
    let corner = |j: usize, angle: f64| {
        let theta = TAU * j as f64 / c;
        (centre * theta.cos() + rho * angle.cos(), centre * theta.sin() + rho * angle.sin())
    };
    let theta = TAU * j as f64 / c;
    if local < arc {
        return corner(j, theta - h + local / arc * 2.0 * h);
    }
    let u = (local - arc) / edge.max(1e-12);
    let (a, b) = (corner(j, theta + h), corner(j + 1, theta + TAU / c - h));
    (a.0 + (b.0 - a.0) * u, a.1 + (b.1 - a.1) * u)
}

fn wrap_angle(a: f64) -> f64 {
    (a + PI).rem_euclid(TAU) - PI
}

fn nearest(frame: &Frame, pts: &[V3], alpha: f64) -> usize {
    (0..pts.len())
        .min_by(|&a, &b| {
            let angle = |k: usize| {
                let (x, y) = frame.xy(pts[k]);
                wrap_angle(y.atan2(x) - alpha).abs()
            };
            angle(a).total_cmp(&angle(b))
        })
        .unwrap_or(0)
}

/// Shortest distance from the centre to the patch edge in the hole's plane; None when the centre is not inside.
fn room(frame: &Frame, pts: &[V3]) -> Option<f64> {
    let q: Vec<(f64, f64)> = pts.iter().map(|&p| frame.xy(p)).collect();
    let mut inside = false;
    let mut nearest = f64::MAX;
    for k in 0..q.len() {
        let (a, b) = (q[k], q[(k + 1) % q.len()]);
        if (a.1 > 0.0) != (b.1 > 0.0) && a.0 - a.1 * (b.0 - a.0) / (b.1 - a.1) > 0.0 {
            inside = !inside;
        }
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 { (-(a.0 * dx + a.1 * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        nearest = nearest.min((a.0 + t * dx).hypot(a.1 + t * dy));
    }
    (inside && nearest > 1e-9).then_some(nearest)
}

/// Where the line through `o` along `d` crosses the triangle: (distance along d, barycentric u, v).
fn line_hit(o: V3, d: V3, [a, b, c]: [V3; 3]) -> Option<(f64, f64, f64)> {
    let (e1, e2) = (v3::sub(b, a), v3::sub(c, a));
    let h = v3::cross(d, e2);
    let det = v3::dot(e1, h);
    if det.abs() < 1e-14 {
        return None;
    }
    let s = v3::sub(o, a);
    let u = v3::dot(s, h) / det;
    let q = v3::cross(s, e1);
    let v = v3::dot(d, q) / det;
    const TOL: f64 = 1e-9;
    (u >= -TOL && v >= -TOL && u + v <= 1.0 + TOL).then(|| (v3::dot(e2, q) / det, u, v))
}

struct Tri {
    p: [V3; 3],
    uv: [[f64; 2]; 3],
}

/// The patch's own faces as triangles, for putting new points (and their uvs) on the surface they replace.
struct Surface {
    tris: Vec<Tri>,
}

impl Surface {
    fn project(&self, q: V3, n: V3) -> (V3, [f64; 2]) {
        let mut best: Option<(f64, V3, [f64; 2])> = None;
        for t in &self.tris {
            if let Some((d, u, v)) = line_hit(q, n, t.p)
                && best.is_none_or(|b| d.abs() < b.0.abs())
            {
                let w = 1.0 - u - v;
                let uv = [0, 1].map(|k| w * t.uv[0][k] + u * t.uv[1][k] + v * t.uv[2][k]);
                best = Some((d, v3::add(q, v3::scale(n, d)), uv));
            }
        }
        if let Some((_, p, uv)) = best {
            return (p, uv);
        }
        // Off the patch (a strongly curved one): keep the point, take the nearest triangle's middle uv.
        let centre = |t: &Tri| v3::scale(v3::add(v3::add(t.p[0], t.p[1]), t.p[2]), 1.0 / 3.0);
        let uv = self
            .tris
            .iter()
            .min_by(|a, b| v3::length(v3::sub(centre(a), q)).total_cmp(&v3::length(v3::sub(centre(b), q))))
            .map_or([0.0; 2], |t| [0, 1].map(|k| (t.uv[0][k] + t.uv[1][k] + t.uv[2][k]) / 3.0));
        (q, uv)
    }
}

/// One end of a hole: the patch to rebuild, its edge loop (with the face holding each edge), and how much room
/// the centre has inside it.
struct Side {
    faces: Vec<u32>,
    edge: Vec<u32>,
    owners: Vec<u32>,
    room: f64,
    frame: Frame,
    surf: Surface,
    mat: i32,
    sg: u32,
}

#[derive(Clone)]
enum Uv {
    None,
    /// One map point per loop vertex, plus the first again (or its seam copy) at the end.
    Points(Vec<u32>),
    /// Per loop edge k (vertex k to k + 1): the map points of its two ends in the face that held it.
    Edges(Vec<(u32, u32)>),
}

impl Uv {
    fn at(&self, edge: usize, end: bool) -> Option<u32> {
        match self {
            Uv::None => None,
            Uv::Points(p) => Some(p[edge + end as usize]),
            Uv::Edges(e) => Some(if end { e[edge % e.len()].1 } else { e[edge % e.len()].0 }),
        }
    }
}

/// A closed loop of vertices, all loops of one hole going round the same way. `uv_in` is used by the row on
/// its outer side, `uv_out` by the row on its inner side (they differ across a uv seam).
#[derive(Clone)]
struct Loop {
    v: Vec<u32>,
    p: Vec<V3>,
    uv_in: Uv,
    uv_out: Uv,
}

#[derive(Clone, Copy)]
struct Look {
    part: u8,
    mat: i32,
    sg: u32,
}

/// A corner of a row face: outer / inner loop (edge, its end?).
#[derive(Clone, Copy)]
enum Cn {
    O(usize, bool),
    I(usize, bool),
}

struct Builder<'a> {
    topo: Topo<'a>,
    p: HoleParams,
    conform: bool,
    uv_corners: Option<&'a [u32]>,
    uv_points: &'a [[f32; 2]],
    base_v: u32,
    base_uv: u32,
    used: HashSet<u32>,
    out: Holes,
}

impl Builder<'_> {
    fn has_uv(&self) -> bool {
        self.uv_corners.is_some()
    }

    fn point(&mut self, q: V3) -> u32 {
        self.out.points.push([q[0] as f32, q[1] as f32, q[2] as f32]);
        self.base_v + self.out.points.len() as u32 - 1
    }

    fn uv(&mut self, u: [f64; 2]) -> u32 {
        self.out.uvs.push([u[0] as f32, u[1] as f32]);
        self.base_uv + self.out.uvs.len() as u32 - 1
    }

    fn corner_uv(&self, f: u32, v: u32) -> u32 {
        let k = self.topo.face(f).iter().position(|&x| x == v).unwrap_or(0);
        self.uv_corners.map_or(0, |c| c[self.topo.start[f as usize] + k])
    }

    fn face(&mut self, corners: &[(u32, Option<u32>)], look: Look) {
        let mut c: Vec<(u32, Option<u32>)> = Vec::with_capacity(corners.len());
        for &x in corners {
            if c.last().map(|l| l.0) != Some(x.0) {
                c.push(x);
            }
        }
        while c.len() > 1 && c.first().map(|f| f.0) == c.last().map(|l| l.0) {
            c.pop();
        }
        if c.len() < 3 {
            return;
        }
        self.out.sizes.push(c.len() as i32);
        for &(v, uv) in &c {
            self.out.corners.push(v);
            if self.has_uv() {
                self.out.uv_corners.push(uv.unwrap_or(0));
            }
        }
        self.out.materials.push(look.mat);
        self.out.smoothing.push(look.sg);
        self.out.parts.push(look.part);
    }

    fn surface(&self, faces: &[u32]) -> Surface {
        let mut tris = Vec::new();
        for &f in faces {
            let c = self.topo.face(f);
            let s = self.topo.start[f as usize];
            let uv = |k: usize| {
                self.uv_corners.map_or([0.0; 2], |corners| {
                    let u = self.uv_points[corners[s + k] as usize];
                    [u[0] as f64, u[1] as f64]
                })
            };
            for k in 1..c.len().saturating_sub(1) {
                tris.push(Tri {
                    p: [self.topo.p(c[0]), self.topo.p(c[k]), self.topo.p(c[k + 1])],
                    uv: [uv(0), uv(k), uv(k + 1)],
                });
            }
        }
        Surface { tris }
    }

    /// The patch rebuilt around `seed`: `rings` rings (0 = the smallest that leaves room for `reach`), not touching
    /// faces of other holes or `avoid`. `pair`: the side count the patch edge must meet in quads.
    fn side(&self, seed: &[u32], frame: Frame, rings: usize, reach: f64, avoid: &[u32], pair: Option<usize>) -> Result<Side, String> {
        let (lo, hi) = if rings > 0 { (rings, rings) } else { (1, AUTO_RINGS) };
        let mut best = None;
        let mut why = String::from("no room around it (an open edge or another hole is in the way)");
        for k in lo..=hi {
            let faces = self.topo.grow(seed, k);
            if faces.iter().any(|f| self.used.contains(f) || avoid.contains(f)) {
                why = "too close to another hole".into();
                break;
            }
            let Some((edge, owners)) = self.topo.boundary(&faces) else {
                why = "the faces around it are not one patch (open edges?)".into();
                break;
            };
            let pts: Vec<V3> = edge.iter().map(|&b| self.topo.p(b)).collect();
            // A far side's first face can hold the centre on its edge; a larger patch then has room.
            let Some(room) = room(&frame, &pts) else {
                why = "it sits on an open edge or the patch folds over".into();
                continue;
            };
            if let Some(n) = pair {
                let m = edge.len();
                if (m + n) % 2 == 1 {
                    why = "the far side's faces cannot meet the hole in quads (change Sides)".into();
                    continue;
                }
            }
            let fits = reach <= FIT * room;
            let mat = common(faces.iter().map(|&f| self.topo.m.materials.get(f as usize).copied().unwrap_or(0)));
            let sg = common(faces.iter().map(|&f| self.topo.m.smoothing.get(f as usize).copied().unwrap_or(0)));
            let surf = self.surface(&faces);
            best = Some(Side { faces, edge, owners, room, frame, surf, mat, sg });
            if fits {
                break;
            }
        }
        best.ok_or(why)
    }

    fn ray(&self, frame: &Frame, skip: &[u32], eps: f64) -> Option<(u32, V3)> {
        let skip: HashSet<u32> = skip.iter().copied().collect();
        let d = v3::scale(frame.n, -1.0);
        let mut best: Option<(f64, u32)> = None;
        for f in 0..self.topo.m.sizes.len() as u32 {
            if skip.contains(&f) || self.used.contains(&f) {
                continue;
            }
            let c = self.topo.face(f);
            for k in 1..c.len().saturating_sub(1) {
                let tri = [self.topo.p(c[0]), self.topo.p(c[k]), self.topo.p(c[k + 1])];
                if let Some((t, _, _)) = line_hit(frame.c, d, tri)
                    && t > eps
                    && best.is_none_or(|b| t < b.0)
                {
                    best = Some((t, f));
                }
            }
        }
        best.map(|(t, f)| (f, v3::add(frame.c, v3::scale(d, t))))
    }

    /// One hole in the middle of `seed` (the faces round `vertex`, or a group of selected faces that is the whole
    /// patch); Ok carries notes about what was adjusted, Err why there is no hole.
    fn hole(&mut self, seed: &[u32], vertex: Option<u32>) -> Result<Vec<String>, String> {
        let p = self.p;
        let mut notes = Vec::new();
        if seed.is_empty() {
            return Err("it is not on any face".into());
        }
        if seed.iter().any(|f| self.used.contains(f)) {
            return Err("it is inside another hole".into());
        }
        let areas: Vec<V3> = seed.iter().map(|&f| self.topo.area(f)).collect();
        let normal = if p.average_normal != 0 {
            areas.iter().fold([0.0; 3], |a, &n| v3::add(a, n))
        } else {
            areas.iter().copied().max_by(|a, b| v3::length(*a).total_cmp(&v3::length(*b))).unwrap_or([0.0; 3])
        };
        if v3::length(normal) < 1e-12 {
            return Err("its faces have no area".into());
        }
        let centre = match vertex {
            Some(v) => self.topo.p(v),
            None => {
                let (mut sum, mut weight) = ([0.0; 3], 0.0);
                for (&f, a) in seed.iter().zip(&areas) {
                    let c = self.topo.face(f);
                    let mid = v3::scale(c.iter().fold([0.0; 3], |s, &v| v3::add(s, self.topo.p(v))), 1.0 / c.len() as f64);
                    sum = v3::add(sum, v3::scale(mid, v3::length(*a)));
                    weight += v3::length(*a);
                }
                let flat = v3::scale(sum, 1.0 / weight.max(1e-12));
                self.surface(seed).project(flat, v3::normalize(normal)).0
            }
        };
        let frame = Frame::new(centre, normal);
        let wall = p.mode != CUT;
        let radius = (p.radius as f64).max(1e-6);
        let taper = (p.taper as f64).clamp(0.01, 10.0);
        let bevel = if wall { (p.bevel as f64).max(0.0) } else { 0.0 };
        let loops = p.border_loops.clamp(0, 64) as usize;
        let spacing = (p.border_spacing as f64).max(0.0);
        let outline = p.outline != 0;
        let corners = if p.shape == 1 { p.corners.clamp(3, 64) as usize } else { 0 };
        let stretch = (p.stretch as f64).clamp(-0.95, 10.0);
        let stretch_reach = 1.0 + stretch.max(0.0);
        // Outline loops are insets of the patch edge, so they need no room past the rim.
        let reach = |r: f64| (r + bevel + if outline { 0.0 } else { loops as f64 * spacing }) * stretch_reach;

        let rings = if vertex.is_some() { p.rings.max(0) as usize } else { 1 };
        let front = self.side(seed, frame, rings, reach(radius), &[], None)?;
        let mut scale = (FIT * front.room / reach(radius)).min(1.0);

        let m = front.edge.len();
        let mut n = if p.sides > 0 { p.sides as usize } else { m };
        n = n.clamp(if m % 2 == 1 { 3 } else { 4 }, 256);
        if n % 2 != m % 2 {
            n += 1;
        }
        if p.sides > 0 && n != p.sides as usize {
            notes.push(format!("{n} sides (the patch edge has {m}; quads need both even or both odd)"));
        }

        let back = if p.mode == THROUGH {
            let (hit, at) = self.ray(&frame, &front.faces, 1e-6 * radius.max(1.0)).ok_or("there is nothing behind it to come out of")?;
            if v3::dot(self.topo.area(hit), frame.n) >= 0.0 {
                return Err("the surface behind it faces the same way (is the part closed?)".into());
            }
            let side = self.side(&[hit], Frame { c: at, ..frame }, 0, reach(radius * taper), &front.faces, Some(n))?;
            scale = scale.min(FIT * side.room / reach(radius * taper));
            Some(side)
        } else {
            None
        };
        if scale < 1.0 {
            notes.push(format!("made smaller to fit (radius {:.3})", radius * scale));
        }
        let (r, bevel, spacing) = (radius * scale, bevel * scale, spacing * scale);

        for side in std::iter::once(&front).chain(back.as_ref()) {
            self.used.extend(side.faces.iter().copied());
            self.out.deleted.extend(side.faces.iter().copied());
        }

        let pts: Vec<V3> = front.edge.iter().map(|&b| self.topo.p(b)).collect();
        let q: Vec<(f64, f64)> = pts.iter().map(|&x| frame.xy(x)).collect();
        let area: f64 = (0..q.len()).map(|k| q[k].0 * q[(k + 1) % q.len()].1 - q[(k + 1) % q.len()].0 * q[k].1).sum();
        let toward_t = nearest(&frame, &pts, 0.0);
        let (x, y) = q[toward_t];
        let shape = Shape {
            corners,
            rounding: p.rounding as f64,
            stretch,
            alpha: y.atan2(x) + (p.rotation as f64).to_radians(),
            sense: if area >= 0.0 { 1.0 } else { -1.0 },
            n,
        };

        let surface_sg = front.sg | back.as_ref().map_or(0, |b| b.sg);
        let wall_sg = free_bit(surface_sg);
        let cap_sg = free_bit(surface_sg | wall_sg);
        let wall_mat = if p.wall_material >= 0 { p.wall_material } else { front.mat };
        let cap_mat = if p.cap_material >= 0 { p.cap_material } else { wall_mat };
        let front_look = Look { part: 0, mat: front.mat, sg: front.sg };
        let wall_look = Look { part: 2, mat: wall_mat, sg: wall_sg };
        let cap_look = Look { part: 3, mat: cap_mat, sg: cap_sg };
        let bevel_look = |sg: u32| Look { part: 1, mat: wall_mat, sg: sg | wall_sg };

        let start = nearest(&frame, &pts, shape.alpha);
        let mut outer = self.edge_loop(&front, start, false);
        let rim_size = r + bevel;
        if outline {
            let edge = outer.clone();
            for k in 1..=loops {
                let ring = self.inset_loop(&front, &edge, k as f64 * spacing, rim_size * stretch_reach);
                self.row(&outer, &ring, front_look);
                outer = ring;
            }
            let ring = self.surface_loop(&front, &shape, rim_size);
            self.row(&outer, &ring, front_look);
            outer = ring;
        } else {
            for k in (0..=loops).rev() {
                let ring = self.surface_loop(&front, &shape, rim_size + k as f64 * spacing);
                self.row(&outer, &ring, front_look);
                outer = ring;
            }
        }
        if !wall {
            return Ok(notes);
        }
        let mut rim = outer;

        let w = if p.mode == BOSS { frame.n } else { v3::scale(frame.n, -1.0) };
        let segments = p.bevel_segments.clamp(1, 64) as usize;
        let rt = r * taper;
        let heights = |ring: &Loop, c: V3| -> Vec<f64> { ring.p.iter().map(|&x| v3::dot(v3::sub(x, c), frame.n)).collect() };
        let bevel_ring = |shape: &Shape, at: &Frame, heights: &[f64], size: f64, phi: f64, toward: V3| -> Vec<V3> {
            (0..shape.n)
                .map(|i| {
                    let base = v3::add(at.at(shape.xy(i, size + bevel - bevel * phi.sin())), v3::scale(frame.n, heights[i]));
                    v3::add(base, v3::scale(toward, bevel - bevel * phi.cos()))
                })
                .collect()
        };
        let mut island: Vec<(Vec<V3>, Look)> = Vec::new();
        let front_heights = heights(&rim, frame.c);
        if bevel > 0.0 {
            for s in 1..=segments {
                let phi = FRAC_PI_2 * s as f64 / segments as f64;
                island.push((bevel_ring(&shape, &frame, &front_heights, r, phi, w), bevel_look(front.sg)));
            }
        }
        let top = island.last().map_or_else(|| rim.p.clone(), |l| l.0.clone());

        let mut far_rim = None;
        let end: Vec<V3> = if let Some(back) = &back {
            let ring = self.surface_loop(back, &shape, rt + bevel);
            let back_heights = heights(&ring, back.frame.c);
            let end = if bevel > 0.0 { bevel_ring(&shape, &back.frame, &back_heights, rt, FRAC_PI_2, v3::scale(w, -1.0)) } else { ring.p.clone() };
            far_rim = Some((ring, back_heights));
            end
        } else {
            let deepest = top.iter().map(|&x| v3::dot(v3::sub(x, frame.c), w)).fold(f64::MIN, f64::max);
            let depth = (p.depth as f64).max(deepest + 0.02 * r);
            if depth > p.depth as f64 + 1e-9 {
                notes.push(format!("{} raised to {depth:.3} to clear the rim", if p.mode == BOSS { "height" } else { "depth" }));
            }
            (0..n).map(|i| v3::add(frame.at(shape.xy(i, rt)), v3::scale(w, depth))).collect()
        };
        let length = (0..n).map(|i| v3::length(v3::sub(end[i], top[i]))).sum::<f64>() / n as f64;
        for u in wall_params(length, (p.support as f64).max(0.0), p.depth_segments.clamp(1, 256) as usize) {
            island.push(((0..n).map(|i| v3::lerp(top[i], end[i], u)).collect(), wall_look));
        }
        let through_bevel = back.is_some() && bevel > 0.0;
        if back.is_none() || through_bevel {
            island.push((end, wall_look));
        }
        if let (Some(back), Some((_, back_heights))) = (&back, &far_rim)
            && through_bevel
        {
            for s in (1..segments).rev() {
                let phi = FRAC_PI_2 * s as f64 / segments as f64;
                island.push((bevel_ring(&shape, &back.frame, back_heights, rt, phi, v3::scale(w, -1.0)), bevel_look(back.sg)));
            }
        }

        // Make the island's vertices: uv U around (with a seam), V the distance from the rim over its girth.
        let girth = (0..n).map(|i| v3::length(v3::sub(rim.p[(i + 1) % n], rim.p[i]))).sum::<f64>().max(1e-9);
        let mut along = 0.0;
        rim.uv_out = self.island_uvs(n, 0.0);
        let mut prev = rim;
        let mut prev_p = prev.p.clone();
        for (ring_p, look) in island {
            along += (0..n).map(|i| v3::length(v3::sub(ring_p[i], prev_p[i]))).sum::<f64>() / n as f64;
            let v: Vec<u32> = ring_p.iter().map(|&x| self.point(x)).collect();
            let uv = self.island_uvs(n, along / girth);
            let ring = Loop { v, p: ring_p.clone(), uv_in: uv.clone(), uv_out: uv };
            self.row(&prev, &ring, look);
            prev = ring;
            prev_p = ring_p;
        }

        if let (Some(back), Some((mut ring, _))) = (back, far_rim) {
            along += (0..n).map(|i| v3::length(v3::sub(ring.p[i], prev_p[i]))).sum::<f64>() / n as f64;
            let surface_uv = std::mem::replace(&mut ring.uv_in, Uv::None);
            ring.uv_in = self.island_uvs(n, along / girth);
            let last_look = if through_bevel { bevel_look(back.sg) } else { wall_look };
            self.row(&prev, &ring, last_look);
            ring.uv_out = surface_uv;
            let back_look = Look { part: 0, mat: back.mat, sg: back.sg };
            let mut outer = ring;
            for k in 1..=loops {
                let next = self.surface_loop(&back, &shape, rt + bevel + k as f64 * spacing);
                self.row(&outer, &next, back_look);
                outer = next;
            }
            let back_pts: Vec<V3> = back.edge.iter().map(|&b| self.topo.p(b)).collect();
            let start = nearest(&back.frame, &back_pts, shape.alpha);
            let edge = self.edge_loop(&back, start, true);
            self.row(&outer, &edge, back_look);
            return Ok(notes);
        }

        if p.cap != 0 {
            let bottom_c = v3::add(frame.c, v3::scale(w, v3::dot(v3::sub(prev.p[0], frame.c), w)));
            let cap_frame = Frame { c: bottom_c, ..frame };
            prev.uv_out = self.planar_uvs(&prev.p, &cap_frame, rt);
            let support = (p.support as f64).max(0.0).min(0.45 * rt);
            if support > 0.0 {
                let ring_p: Vec<V3> = (0..n).map(|i| cap_frame.at(shape.xy(i, rt - support))).collect();
                let v: Vec<u32> = ring_p.iter().map(|&x| self.point(x)).collect();
                let uv = self.planar_uvs(&ring_p, &cap_frame, rt);
                let ring = Loop { v, p: ring_p, uv_in: uv.clone(), uv_out: uv };
                self.row(&prev, &ring, cap_look);
                prev = ring;
            }
            self.cap(&prev, &cap_frame, &shape, rt, cap_look);
        }
        Ok(notes)
    }

    /// The patch edge from vertex `start`, going round the same way as the hole's loops (`reversed` for the far
    /// side, whose faces are wound the other way round the axis).
    fn edge_loop(&self, side: &Side, start: usize, reversed: bool) -> Loop {
        let m = side.edge.len();
        let mut v = Vec::with_capacity(m);
        let mut edges = Vec::with_capacity(m);
        for k in 0..m {
            if reversed {
                let a = (start + m - k) % m;
                let e = (a + m - 1) % m;
                v.push(side.edge[a]);
                let f = side.owners[e];
                edges.push((self.corner_uv(f, side.edge[a]), self.corner_uv(f, side.edge[e])));
            } else {
                let a = (start + k) % m;
                let b = (a + 1) % m;
                v.push(side.edge[a]);
                let f = side.owners[a];
                edges.push((self.corner_uv(f, side.edge[a]), self.corner_uv(f, side.edge[b])));
            }
        }
        let p = v.iter().map(|&x| self.topo.p(x)).collect();
        let uv = if self.has_uv() { Uv::Edges(edges) } else { Uv::None };
        Loop { v, p, uv_in: uv.clone(), uv_out: uv }
    }

    /// A loop of the hole's shape on the side's surface (or its plane), its map points from the surface.
    fn surface_loop(&mut self, side: &Side, shape: &Shape, size: f64) -> Loop {
        let flat: Vec<V3> = (0..shape.n).map(|i| side.frame.at(shape.xy(i, size))).collect();
        self.projected_loop(side, &flat)
    }

    fn inset_loop(&mut self, side: &Side, edge: &Loop, distance: f64, min: f64) -> Loop {
        let flat: Vec<V3> = edge
            .p
            .iter()
            .map(|&p| {
                let (x, y) = side.frame.xy(p);
                let d = x.hypot(y).max(1e-12);
                let s = (d - distance).max(min + 0.1 * (d - min).max(0.0)) / d;
                side.frame.at((x * s, y * s))
            })
            .collect();
        self.projected_loop(side, &flat)
    }

    /// New points at `flat` dropped onto the side's surface (unless the loops stay flat), with the surface's uvs.
    fn projected_loop(&mut self, side: &Side, flat: &[V3]) -> Loop {
        let (mut v, mut pos, mut uvs) = (Vec::new(), Vec::new(), Vec::new());
        for &f in flat {
            let (hit, uv) = side.surf.project(f, side.frame.n);
            let q = if self.conform { hit } else { f };
            pos.push(q);
            v.push(self.point(q));
            if self.has_uv() {
                uvs.push(self.uv(uv));
            }
        }
        let uv = if self.has_uv() {
            uvs.push(uvs[0]);
            Uv::Points(uvs)
        } else {
            Uv::None
        };
        Loop { v, p: pos, uv_in: uv.clone(), uv_out: uv }
    }

    fn island_uvs(&mut self, n: usize, along: f64) -> Uv {
        if !self.has_uv() {
            return Uv::None;
        }
        Uv::Points((0..=n).map(|i| self.uv([i as f64 / n as f64, along])).collect())
    }

    fn planar_uvs(&mut self, pos: &[V3], frame: &Frame, size: f64) -> Uv {
        if !self.has_uv() {
            return Uv::None;
        }
        let mut uvs: Vec<u32> = pos.iter().map(|&x| self.uv(planar(frame, x, size))).collect();
        uvs.push(uvs[0]);
        Uv::Points(uvs)
    }

    /// Quads joining loop `o` to loop `i` (the next one inward), (m + k) / 2 of them and no new points: plain quads plus
    /// fans with three corners on the longer loop for the difference in counts. Fans go where the spokes are shortest;
    /// a fan whose middle corner lies flat (a quad that looks like a triangle) costs extra.
    fn row(&mut self, o: &Loop, i: &Loop, look: Look) {
        use Cn::{I, O};
        let (m, k) = (o.v.len(), i.v.len());
        let outer_fans = m > k;
        let (plain, fans) = (m.min(k), m.abs_diff(k) / 2);
        let at = |r: usize, f: usize| if outer_fans { (r + 2 * f, r) } else { (r, r + 2 * f) };
        let spoke = |r: usize, f: usize| {
            let (e, j) = at(r, f);
            { let d = v3::sub(o.p[e % m], i.p[j % k]); v3::dot(d, d) }
        };
        let flat = |pts: &[V3], a: usize| {
            let n = pts.len();
            let (p, q, s) = (pts[a % n], pts[(a + 1) % n], pts[(a + 2) % n]);
            let (u, w) = (v3::sub(p, q), v3::sub(s, q));
            let cos = v3::dot(u, w) / (v3::length(u) * v3::length(w)).max(1e-12);
            { let d = v3::sub(p, s); (-cos).max(0.0) * v3::dot(d, d) }
        };
        let w = fans + 1;
        let mut best = vec![f64::INFINITY; (plain + 1) * w];
        let mut by_fan = vec![false; (plain + 1) * w];
        best[0] = 0.0;
        for r in 0..=plain {
            for f in 0..=fans {
                if r + f == 0 {
                    continue;
                }
                let by_plain = if r > 0 { best[(r - 1) * w + f] } else { f64::INFINITY };
                let by_fan_cost = if f > 0 {
                    let (e, j) = at(r, f - 1);
                    best[r * w + f - 1] + if outer_fans { flat(&o.p, e) } else { flat(&i.p, j) }
                } else {
                    f64::INFINITY
                };
                let fan = by_fan_cost < by_plain;
                best[r * w + f] = by_fan_cost.min(by_plain) + spoke(r, f);
                by_fan[r * w + f] = fan;
            }
        }
        let mut steps = Vec::with_capacity(plain + fans);
        let (mut r, mut f) = (plain, fans);
        while r + f > 0 {
            let fan = by_fan[r * w + f];
            steps.push(fan);
            if fan { f -= 1 } else { r -= 1 }
        }
        let (mut r, mut f) = (0, 0);
        for fan in steps.into_iter().rev() {
            let (e, j) = at(r, f);
            let q = match (fan, outer_fans) {
                (false, _) => [O(e, false), O(e, true), I(j, true), I(j, false)],
                (true, true) => [O(e, false), O(e, true), O(e + 1, true), I(j, false)],
                (true, false) => [O(e, false), I(j + 1, true), I(j, true), I(j, false)],
            };
            if fan { f += 1 } else { r += 1 }
            let corners = q.map(|c| match c {
                O(e, end) => (o.v[(e + end as usize) % m], o.uv_out.at(e, end)),
                I(e, end) => (i.v[(e + end as usize) % k], i.uv_in.at(e, end)),
            });
            self.face(&corners, look);
        }
    }

    /// Fills the loop with a grid of quads: the loop walks round an a x b rectangle (2a + 2b = its count; an odd
    /// count leaves one triangle), inner points by Coons interpolation of the loop.
    fn cap(&mut self, ring: &Loop, frame: &Frame, shape: &Shape, size: f64, look: Look) {
        let n = ring.v.len();
        let mut edge: Vec<(u32, Option<u32>, V3)> = (0..n).map(|k| (ring.v[k], ring.uv_out.at(k, false), ring.p[k])).collect();
        if n % 2 == 1 {
            edge.insert(1, edge[0]);
        }
        let count = edge.len();
        let a = count / 4;
        let b = count / 2 - a;
        let offset = if shape.corners == 4 && n % 2 == 0 { (count as f64 / 8.0).round() as usize } else { 0 };
        let walk = |k: usize| {
            if k < a {
                (k, 0)
            } else if k < a + b {
                (a, k - a)
            } else if k < 2 * a + b {
                (a - (k - a - b), b)
            } else {
                (0, b - (k - 2 * a - b))
            }
        };
        let mut grid: HashMap<(usize, usize), (u32, Option<u32>, V3)> = HashMap::new();
        for k in 0..count {
            grid.insert(walk(k), edge[(offset + k) % count]);
        }
        let at = |g: &HashMap<(usize, usize), (u32, Option<u32>, V3)>, i: usize, j: usize| g[&(i, j)].2;
        let mut inner = Vec::new();
        for i in 1..a {
            for j in 1..b {
                let (u, v) = (i as f64 / a as f64, j as f64 / b as f64);
                let mix = |p: V3, q: V3, t: f64| v3::lerp(p, q, t);
                let ruled = v3::add(mix(at(&grid, i, 0), at(&grid, i, b), v), mix(at(&grid, 0, j), at(&grid, a, j), u));
                let corners = mix(mix(at(&grid, 0, 0), at(&grid, a, 0), u), mix(at(&grid, 0, b), at(&grid, a, b), u), v);
                inner.push(((i, j), v3::sub(ruled, corners)));
            }
        }
        for (g, q) in inner {
            let v = self.point(q);
            let uv = self.has_uv().then(|| self.uv(planar(frame, q, size)));
            grid.insert(g, (v, uv, q));
        }
        for i in 0..a {
            for j in 0..b {
                let c = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)].map(|g| (grid[&g].0, grid[&g].1));
                self.face(&c, look);
            }
        }
    }
}

fn planar(frame: &Frame, q: V3, size: f64) -> [f64; 2] {
    let (x, y) = frame.xy(q);
    [x / (2.0 * size) + 0.5, y / (2.0 * size) + 0.5]
}

/// Where the wall's inner loops sit, as fractions from top to bottom: the segments, plus a holding loop
/// `support` from each end.
fn wall_params(length: f64, support: f64, segments: usize) -> Vec<f64> {
    let mut u: Vec<f64> = (1..segments).map(|k| k as f64 / segments as f64).collect();
    if support > 0.0 && length > 0.0 {
        let s = (support / length).min(0.45);
        u.extend([s, 1.0 - s]);
    }
    u.retain(|&x| x > 1e-3 && x < 1.0 - 1e-3);
    u.sort_by(f64::total_cmp);
    u.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
    u
}

fn free_bit(used: u32) -> u32 {
    (0..32).map(|k| 1u32 << k).find(|b| used & b == 0).unwrap_or(0)
}

fn common<T: Copy + Eq + std::hash::Hash>(items: impl Iterator<Item = T>) -> T
where
    T: Default,
{
    let mut counts: Vec<(T, usize)> = Vec::new();
    let mut index: HashMap<T, usize> = HashMap::new();
    for x in items {
        let k = *index.entry(x).or_insert_with(|| {
            counts.push((x, 0));
            counts.len() - 1
        });
        counts[k].1 += 1;
    }
    counts.iter().fold(None::<(T, usize)>, |best, &c| if best.is_none_or(|b| c.1 > b.1) { Some(c) } else { best }).map_or_else(T::default, |b| b.0)
}


#[repr(C)]
pub struct HoleInput {
    pub points: *const f32,
    pub point_count: i32,
    pub sizes: *const i32,
    pub face_count: i32,
    pub corners: *const u32,
    pub materials: *const i32,
    pub smoothing: *const u32,
    pub uvs: *const f32,
    pub uv_count: i32,
    pub uv_corners: *const u32,
    pub selected: *const u32,
    pub selected_count: i32,
}

pub struct McHole {
    holes: Holes,
    notes: CString,
}

unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> Option<&'a [T]> {
    if len == 0 {
        Some(&[])
    } else if ptr.is_null() {
        None
    } else {
        Some(unsafe { std::slice::from_raw_parts(ptr, len) })
    }
}

/// # Safety
/// `params` and `input` point at valid structs whose arrays hold the counts given. Free the result with
/// `mc_hole_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_hole_build(params: *const HoleParams, input: *const HoleInput) -> *mut McHole {
    if params.is_null() || input.is_null() {
        crate::set_error("mc_hole_build: null argument");
        return std::ptr::null_mut();
    }
    let (p, input) = unsafe { (&*params, &*input) };
    let (np, nf) = (input.point_count.max(0) as usize, input.face_count.max(0) as usize);
    let arrays = (|| {
        let points: &[[f32; 3]] = unsafe { slice(input.points.cast(), np)? };
        let sizes = unsafe { slice(input.sizes, nf)? };
        let total: usize = sizes.iter().map(|&s| s.max(0) as usize).sum();
        let corners = unsafe { slice(input.corners, total)? };
        let materials = unsafe { slice(input.materials, nf)? };
        let smoothing = unsafe { slice(input.smoothing, nf)? };
        let selected = unsafe { slice(input.selected, input.selected_count.max(0) as usize)? };
        let uvs = if input.uvs.is_null() {
            None
        } else {
            let points: &[[f32; 2]] = unsafe { slice(input.uvs.cast(), input.uv_count.max(0) as usize)? };
            Some((points, unsafe { slice(input.uv_corners, total)? }))
        };
        Some((points, sizes, corners, materials, smoothing, selected, uvs))
    })();
    let Some((points, sizes, corners, materials, smoothing, selected, uvs)) = arrays else {
        crate::set_error("mc_hole_build: null array");
        return std::ptr::null_mut();
    };
    let selectable = if p.use_faces != 0 { nf } else { np };
    if corners.iter().any(|&v| v as usize >= np)
        || selected.iter().any(|&s| s as usize >= selectable)
        || uvs.is_some_and(|(u, c)| c.iter().any(|&k| k as usize >= u.len())) {
        crate::set_error("mc_hole_build: an index is out of range");
        return std::ptr::null_mut();
    }
    let holes = build(p, &Input { points, sizes, corners, materials, smoothing, uvs }, selected);
    let notes = CString::new(holes.notes.join("\n").replace('\0', " ")).unwrap_or_default();
    Box::into_raw(Box::new(McHole { holes, notes }))
}

/// # Safety
/// `hole` comes from `mc_hole_build`; the pointers stay valid until `mc_hole_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_hole_result(
    hole: *const McHole,
    deleted_count: *mut i32,
    deleted: *mut *const u32,
    point_count: *mut i32,
    points: *mut *const f32,
    face_count: *mut i32,
    sizes: *mut *const i32,
    corners: *mut *const u32,
    materials: *mut *const i32,
    smoothing: *mut *const u32,
    parts: *mut *const u8,
) {
    let h = unsafe { &(*hole).holes };
    unsafe {
        *deleted_count = h.deleted.len() as i32;
        *deleted = h.deleted.as_ptr();
        *point_count = h.points.len() as i32;
        *points = h.points.as_ptr().cast();
        *face_count = h.sizes.len() as i32;
        *sizes = h.sizes.as_ptr();
        *corners = h.corners.as_ptr();
        *materials = h.materials.as_ptr();
        *smoothing = h.smoothing.as_ptr();
        *parts = h.parts.as_ptr();
    }
}

/// # Safety
/// `hole` comes from `mc_hole_build`; the pointers stay valid until `mc_hole_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_hole_uvs(hole: *const McHole, uv_count: *mut i32, uvs: *mut *const f32, uv_corners: *mut *const u32) {
    let h = unsafe { &(*hole).holes };
    unsafe {
        *uv_count = h.uvs.len() as i32;
        *uvs = h.uvs.as_ptr().cast();
        *uv_corners = h.uv_corners.as_ptr();
    }
}

/// # Safety
/// `hole` comes from `mc_hole_build`; the string stays valid until `mc_hole_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_hole_notes(hole: *const McHole, made: *mut i32) -> *const c_char {
    let h = unsafe { &*hole };
    unsafe { *made = h.holes.made };
    h.notes.as_ptr()
}

/// # Safety
/// `hole` comes from `mc_hole_build` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_hole_free(hole: *mut McHole) {
    if !hole.is_null() {
        drop(unsafe { Box::from_raw(hole) });
    }
}
