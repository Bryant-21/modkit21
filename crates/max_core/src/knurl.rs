//! Knurl: covers a mesh with diamond, helical or chevron knurl, pyramids, dots, cubes, triangles, stars, hexagons,
//! grooves, bricks or basket weave (the "Modkit Knurl" modifier).
//!
//! The cells follow the topology. Every quad is cut into n x m cells, counted per edge ring (the chain of quads
//! through opposite edges), so cells of neighbouring faces meet edge to edge; triangles and n-gons are first split
//! into quads at their edge midpoints and face centres. Points lie on each face's bilinear patch, curved through the
//! vertex normals when asked (Phong tessellation, which only reads an edge's two ends, so shared edges stay shared),
//! and rise along the interpolated normal. Input uvs are interpolated over the same patch.
//!
//! The rings come in two families, U and V. On a tube the edges along its length close into rings around it; those
//! rings are V, so U runs around and V along the length on every tube, whatever its face order.

use std::collections::{HashMap, VecDeque};
use std::f64::consts::{PI, TAU};

pub const SHAPE_DIAMOND: i32 = 0;
pub const SHAPE_PYRAMID: i32 = 1;
pub const SHAPE_DOT: i32 = 2;
pub const SHAPE_CUBE: i32 = 3;
pub const SHAPE_TRIANGLE: i32 = 4;
pub const SHAPE_STAR: i32 = 5;
pub const SHAPE_GROOVES: i32 = 6;
pub const SHAPE_HELICAL: i32 = 7;
pub const SHAPE_CHEVRON: i32 = 8;
pub const SHAPE_HEXAGON: i32 = 9;
pub const SHAPE_BRICK: i32 = 10;
pub const SHAPE_BASKET: i32 = 11;

/// Fields are documented in `McKnurlParams` in `include/max_core.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KnurlParams {
    pub shape: i32,
    pub invert: i32,
    pub count_mode: i32,
    pub pitch: f32,
    pub cells: i32,
    pub size: f32,
    pub height: f32,
    pub top: f32,
    pub angle: f32,
    pub star_points: i32,
    pub star_inner: f32,
    pub stagger: i32,
    /// Grooves: 0 along V (lengthwise on a tube), 1 along U (around), 2 both (crossed). Helical: 0 right hand,
    /// 1 left.
    pub direction: i32,
    pub curve: i32,
    pub resolution: i32,
    pub support: f32,
    /// Degrees between V (a tube's length) and a cell's diagonal: cells along V are 1 / `tan` of it as long as along
    /// U (45 = square). Diamond and helical knurl lines run at this angle to the length.
    pub lattice_angle: f32,
    pub ridges: i32,
}

impl Default for KnurlParams {
    fn default() -> Self {
        Self {
            shape: SHAPE_DIAMOND,
            invert: 0,
            count_mode: 0,
            pitch: 0.1,
            cells: 4,
            size: 1.0,
            height: 0.03,
            top: 0.0,
            angle: 0.0,
            star_points: 5,
            star_inner: 0.45,
            stagger: 0,
            direction: 0,
            curve: 1,
            resolution: 2,
            support: 0.0,
            lattice_angle: 45.0,
            ridges: 3,
        }
    }
}

#[derive(Default)]
pub struct Knurl {
    pub points: Vec<[f32; 3]>,
    pub sizes: Vec<i32>,
    pub corners: Vec<u32>,
    pub source: Vec<u32>,
    pub skipped: i32,
    pub uvs: Vec<[f32; 2]>,
    pub uv_corners: Vec<u32>,
}

type P2 = [f64; 2];
type P3 = [f64; 3];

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
    if l > 1e-12 { mul(a, 1.0 / l) } else { [0.0, 0.0, 1.0] }
}
fn lerp3(a: P3, b: P3, t: f64) -> P3 {
    add(a, mul(sub(b, a), t))
}

#[derive(Default)]
struct Out {
    points: Vec<P3>,
    sizes: Vec<i32>,
    corners: Vec<u32>,
    source: Vec<u32>,
    uv: Option<UvOut>,
}

/// Uvs: the current face's corner uvs and where on it each point it uses lies, and the map built so far.
#[derive(Default)]
struct UvOut {
    face: [P2; 4],
    st: HashMap<u32, P2>,
    points: Vec<[f32; 2]>,
    corners: Vec<u32>,
    weld: HashMap<(u32, i64, i64), u32>,
}

impl Out {
    fn point(&mut self, p: P3) -> u32 {
        self.points.push(p);
        (self.points.len() - 1) as u32
    }

    fn point_at(&mut self, p: P3, st: P2) -> u32 {
        let id = self.point(p);
        self.at(id, st);
        id
    }

    fn at(&mut self, id: u32, st: P2) {
        if let Some(uv) = &mut self.uv {
            uv.st.insert(id, st);
        }
    }

    fn st(&self, id: u32) -> P2 {
        self.uv.as_ref().and_then(|uv| uv.st.get(&id).copied()).unwrap_or_default()
    }

    /// A polygon with repeated neighbouring corners collapsed (a ring that touches the one inside it).
    fn poly(&mut self, vs: &[u32], src: u32) {
        let mut v: Vec<u32> = Vec::with_capacity(vs.len());
        for &x in vs {
            if v.last() != Some(&x) {
                v.push(x);
            }
        }
        while v.len() > 1 && v.first() == v.last() {
            v.pop();
        }
        if v.len() >= 3 {
            if let Some(uv) = &mut self.uv {
                for &x in &v {
                    let [s, t] = uv.st.get(&x).copied().unwrap_or_default();
                    let w = [(1.0 - s) * (1.0 - t), s * (1.0 - t), s * t, (1.0 - s) * t];
                    let c = [0, 1].map(|k| (0..4).map(|i| uv.face[i][k] * w[i]).sum::<f64>());
                    // shortcut: map points weld by value rounded to 1e-6; a seam narrower than that would close.
                    let key = (x, (c[0] * 1e6).round() as i64, (c[1] * 1e6).round() as i64);
                    let id = *uv.weld.entry(key).or_insert_with(|| {
                        uv.points.push([c[0] as f32, c[1] as f32]);
                        (uv.points.len() - 1) as u32
                    });
                    uv.corners.push(id);
                }
            }
            self.sizes.push(v.len() as i32);
            self.corners.extend(&v);
            self.source.push(src);
        }
    }

    fn band(&mut self, outer: &[u32], inner: &[u32], src: u32) {
        let n = outer.len();
        for k in 0..n {
            let k1 = (k + 1) % n;
            self.poly(&[outer[k], outer[k1], inner[k1], inner[k]], src);
        }
    }

    /// Closes a counter-clockwise ring on `centre`: quads two ring points wide starting at `start` when `quads`,
    /// else triangles.
    fn fan(&mut self, ring: &[u32], centre: u32, quads: bool, start: usize, src: u32) {
        let n = ring.len();
        if quads && n % 2 == 0 {
            for j in (start..start + n).step_by(2) {
                self.poly(&[centre, ring[j % n], ring[(j + 1) % n], ring[(j + 2) % n]], src);
            }
        } else {
            for j in 0..n {
                self.poly(&[centre, ring[j], ring[(j + 1) % n]], src);
            }
        }
    }
}

struct Face {
    /// Corners: s runs q0 -> q1, t runs q0 -> q3.
    q: [usize; 4],
    p: [P3; 4],
    n: [P3; 4],
    ns: usize,
    nt: usize,
    fs: Vec<f64>,
    ft: Vec<f64>,
    /// Grooves: whether the profile runs along s (else t).
    varies_s: bool,
    src: u32,
    uv: [P2; 4],
}

impl Face {
    fn surface(&self, s: f64, t: f64, curve: bool) -> (P3, P3) {
        let w = [(1.0 - s) * (1.0 - t), s * (1.0 - t), s * t, (1.0 - s) * t];
        let mut p = [0.0; 3];
        let mut n = [0.0; 3];
        for i in 0..4 {
            p = add(p, mul(self.p[i], w[i]));
            n = add(n, mul(self.n[i], w[i]));
        }
        if curve {
            // Phong tessellation: blend the point's projections onto the corners' tangent planes.
            let mut q = [0.0; 3];
            for i in 0..4 {
                let d = dot(sub(p, self.p[i]), self.n[i]);
                q = add(q, mul(sub(p, mul(self.n[i], d)), w[i]));
            }
            p = lerp3(p, q, 0.75);
        }
        (p, unit(n))
    }
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

/// The footprint ring: `k` points in cell units ([-1, 1] per axis) counter-clockwise, the first nearest the
/// cell's (-1, -1) corner; also where the outline's corners landed.
fn outline(p: &KnurlParams, k: usize) -> (Vec<P2>, Vec<usize>) {
    let shape = p.shape;
    let mut corners: Vec<P2> = match shape {
        SHAPE_DIAMOND => vec![[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]],
        SHAPE_DOT => (0..64).map(|i| -0.75 * PI + TAU * i as f64 / 64.0).map(|a| [a.cos(), a.sin()]).collect(),
        SHAPE_TRIANGLE => vec![[-1.0, -1.0], [1.0, -1.0], [0.0, 1.0]],
        SHAPE_HEXAGON => (0..6).map(|i| -PI / 2.0 + PI / 3.0 * i as f64).map(|a| [a.cos(), a.sin()]).collect(),
        SHAPE_STAR => {
            let n = p.star_points.clamp(3, 24) as usize;
            let inner = f64::from(p.star_inner).clamp(0.1, 0.95);
            (0..2 * n)
                .map(|i| {
                    let a = PI / 2.0 + PI * i as f64 / n as f64;
                    let r = if i % 2 == 0 { 1.0 } else { inner };
                    [r * a.cos(), r * a.sin()]
                })
                .collect()
        }
        _ => vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]],
    };
    if shape != SHAPE_DIAMOND {
        let (sn, cs) = f64::from(p.angle).to_radians().sin_cos();
        for c in &mut corners {
            *c = [cs * c[0] - sn * c[1], sn * c[0] + cs * c[1]];
        }
        let extent = corners.iter().fold(0.0f64, |e, c| e.max(c[0].abs()).max(c[1].abs()));
        let scale = footprint_scale(p, extent);
        for c in &mut corners {
            *c = [c[0] * scale, c[1] * scale];
        }
    }

    // Even spacing along the outline from corner 0, then every corner snapped onto its nearest sample.
    let n = corners.len();
    let seg: Vec<f64> = (0..n).map(|i| dist2(corners[i], corners[(i + 1) % n])).collect();
    let total: f64 = seg.iter().sum::<f64>().max(1e-12);
    let mut cum = vec![0.0];
    for s in &seg {
        cum.push(cum.last().unwrap() + s);
    }
    let mut pts = Vec::with_capacity(k);
    let mut i = 0;
    for j in 0..k {
        let d = total * j as f64 / k as f64;
        while i + 1 < n && cum[i + 1] <= d {
            i += 1;
        }
        let t = if seg[i] > 0.0 { (d - cum[i]) / seg[i] } else { 0.0 };
        let (a, b) = (corners[i], corners[(i + 1) % n]);
        pts.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    let mut snapped = Vec::new();
    for (i, &c) in corners.iter().enumerate() {
        let j = ((cum[i] / total * k as f64).round() as usize) % k;
        if !snapped.contains(&j) {
            pts[j] = c;
            snapped.push(j);
        }
    }
    let target = -0.75 * PI;
    let gap = |q: &P2| {
        let d = (q[1].atan2(q[0]) - target).rem_euclid(TAU);
        d.min(TAU - d)
    };
    let start = (0..k).min_by(|&a, &b| gap(&pts[a]).total_cmp(&gap(&pts[b]))).unwrap_or(0);
    pts.rotate_left(start);
    (pts, snapped.into_iter().map(|j| (j + k - start) % k).collect())
}

fn dist2(a: P2, b: P2) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// How much of the cell the footprint takes: `size`, kept inside the cell (a square at full size is the cell).
fn footprint_scale(p: &KnurlParams, extent: f64) -> f64 {
    let size = f64::from(p.size).clamp(0.05, 1.0);
    if shares_outline(p) { 1.0 } else { size.min(0.97 / extent.max(1e-9)) }
}

/// A full-size square pyramid: its footprint is the cell outline itself (touching cubes would share walls).
fn shares_outline(p: &KnurlParams) -> bool {
    p.shape == SHAPE_PYRAMID && p.size >= 0.999 && (f64::from(p.angle) / 90.0).fract().abs() < 1e-9
}

/// Profile vertices inward from the footprint as (scale of the footprint, fraction of the height, crease), and
/// the height of the centre.
fn profile(p: &KnurlParams, q: usize) -> Vec<(f64, f64, bool)> {
    let top = f64::from(p.top).clamp(0.0, 0.95);
    match p.shape {
        SHAPE_CUBE => vec![(1.0, 0.0, true), (1.0, 1.0, true)],
        SHAPE_DOT => {
            let rings = (q / 2).max(2);
            let mut v = vec![(1.0, 0.0, true)];
            v.extend((1..rings).map(|r| {
                let a = r as f64 / rings as f64 * PI / 2.0;
                (a.cos(), a.sin(), false)
            }));
            v
        }
        _ if top > 0.01 => vec![(1.0, 0.0, true), (top, 1.0, true)],
        _ => vec![(1.0, 0.0, true)],
    }
}

/// The input as quads: points, vertex normals, quads (corners, input face, corner uvs), and whether faces were
/// split (each input edge then holds two quad edges).
struct Quads {
    pts: Vec<P3>,
    vn: Vec<P3>,
    quads: Vec<([usize; 4], u32, [P2; 4])>,
    split: bool,
    skipped: i32,
}

fn mean2(a: &[P2]) -> P2 {
    let k = a.len().max(1) as f64;
    [a.iter().map(|v| v[0]).sum::<f64>() / k, a.iter().map(|v| v[1]).sum::<f64>() / k]
}

fn to_quads(curve: bool, points: &[[f32; 3]], sizes: &[i32], corners: &[u32], uvs: Option<&[[f32; 2]]>) -> Quads {
    let mut pts: Vec<P3> = points.iter().map(|v| v.map(f64::from)).collect();
    let mut polys: Vec<(Vec<usize>, u32, Vec<P2>)> = Vec::new();
    let mut skipped = 0;
    let mut at = 0usize;
    for (f, &size) in sizes.iter().enumerate() {
        let size = size.max(0) as usize;
        let face = &corners[at..at + size];
        let uv: Vec<P2> = match uvs {
            Some(u) => u[at..at + size].iter().map(|c| [f64::from(c[0]), f64::from(c[1])]).collect(),
            None => vec![[0.0; 2]; size],
        };
        at += size;
        if size >= 3 && face.iter().all(|&v| (v as usize) < pts.len()) {
            polys.push((face.iter().map(|&v| v as usize).collect(), f as u32, uv));
        } else {
            skipped += 1;
        }
    }

    let mut vn = vec![[0.0; 3]; pts.len()];
    for (c, _, _) in &polys {
        let n = (0..c.len()).fold([0.0; 3], |n, i| add(n, cross(pts[c[i]], pts[c[(i + 1) % c.len()]])));
        for &v in c {
            vn[v] = add(vn[v], n);
        }
    }
    let mut vn: Vec<P3> = vn.into_iter().map(unit).collect();

    let split = polys.iter().any(|(c, _, _)| c.len() != 4);
    if !split {
        let quads = polys.into_iter().map(|(c, src, uv)| ([c[0], c[1], c[2], c[3]], src, [uv[0], uv[1], uv[2], uv[3]])).collect();
        return Quads { pts, vn, quads, split, skipped };
    }
    // One subdivision step: each face becomes a quad per corner (corner, edge midpoint, centre, edge midpoint),
    // the new points on the same Phong-curved surface the knurl uses, so the rings stay consistent everywhere.
    let place = |pts: &[P3], vn: &[P3], ids: &[usize]| -> (P3, P3) {
        let k = ids.len() as f64;
        let m = mul(ids.iter().fold([0.0; 3], |a, &i| add(a, pts[i])), 1.0 / k);
        let n = unit(ids.iter().fold([0.0; 3], |a, &i| add(a, vn[i])));
        if !curve {
            return (m, n);
        }
        let q = ids.iter().fold([0.0; 3], |q, &i| add(q, sub(m, mul(vn[i], dot(sub(m, pts[i]), vn[i])))));
        (lerp3(m, mul(q, 1.0 / k), 0.75), n)
    };
    let mut mids: HashMap<(usize, usize), usize> = HashMap::new();
    let mut quads = Vec::new();
    for (c, src, uv) in &polys {
        let k = c.len();
        let (cp, cn) = place(&pts, &vn, c);
        pts.push(cp);
        vn.push(cn);
        let centre = pts.len() - 1;
        let centre_uv = mean2(uv);
        let mid: Vec<usize> = (0..k)
            .map(|i| {
                let (a, b) = (c[i], c[(i + 1) % k]);
                let key = (a.min(b), a.max(b));
                if let Some(&m) = mids.get(&key) {
                    return m;
                }
                let (mp, mn) = place(&pts, &vn, &[a, b]);
                pts.push(mp);
                vn.push(mn);
                mids.insert(key, pts.len() - 1);
                pts.len() - 1
            })
            .collect();
        for i in 0..k {
            let prev = (i + k - 1) % k;
            quads.push((
                [c[i], mid[i], centre, mid[prev]],
                *src,
                [uv[i], mean2(&[uv[i], uv[(i + 1) % k]]), centre_uv, mean2(&[uv[prev], uv[i]])],
            ));
        }
    }
    Quads { pts, vn, quads, split, skipped }
}

pub fn build(p: &KnurlParams, points: &[[f32; 3]], sizes: &[i32], corners: &[u32], uvs: Option<&[[f32; 2]]>) -> Knurl {
    let Quads { pts, vn, quads, split, skipped } = to_quads(p.curve != 0, points, sizes, corners, uvs);

    let mut edge_id: HashMap<(usize, usize), usize> = HashMap::new();
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut quad_edges = Vec::with_capacity(quads.len());
    for (q, _, _) in &quads {
        let ids = [0, 1, 2, 3].map(|k| {
            let key = (q[k].min(q[(k + 1) % 4]), q[k].max(q[(k + 1) % 4]));
            *edge_id.entry(key).or_insert_with(|| {
                edges.push(key);
                edges.len() - 1
            })
        });
        quad_edges.push(ids);
    }
    let mut parent: Vec<usize> = (0..edges.len()).collect();
    for e in &quad_edges {
        for (a, b) in [(e[0], e[2]), (e[1], e[3])] {
            let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
            parent[ra] = rb;
        }
    }
    let ring: Vec<usize> = (0..edges.len()).map(|e| find(&mut parent, e)).collect();
    // A ring is open where one of its edges lacks a quad on either side; a tube's lengthwise edges make closed ones.
    let mut uses = vec![0u32; edges.len()];
    for e in &quad_edges {
        for &id in e {
            uses[id] += 1;
        }
    }
    let mut open = vec![false; edges.len()];
    for (e, &n) in uses.iter().enumerate() {
        if n != 2 {
            open[ring[e]] = true;
        }
    }

    // Two ring families (U and V), so "along U" and a footprint's turn mean the same on every face.
    let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); edges.len()];
    for e in &quad_edges {
        let (a, b) = (ring[e[0]], ring[e[1]]);
        if a != b {
            neighbours[a].push(b);
            neighbours[b].push(a);
        }
    }
    let mut family = vec![u8::MAX; edges.len()];
    for e in &quad_edges {
        let r0 = ring[e[0]];
        if family[r0] != u8::MAX {
            continue;
        }
        family[r0] = 0;
        let mut members = vec![r0];
        let mut queue = VecDeque::from([r0]);
        while let Some(r) = queue.pop_front() {
            for &o in &neighbours[r] {
                if family[o] == u8::MAX {
                    family[o] = 1 - family[r];
                    members.push(o);
                    queue.push_back(o);
                }
            }
        }
        // Closed rings are V, so U runs around a tube.
        let closed_in = |f: u8| members.iter().filter(|&&r| family[r] == f && !open[r]).count();
        if closed_in(0) > closed_in(1) {
            for &r in &members {
                family[r] = 1 - family[r];
            }
        }
    }

    let mut ring_len = vec![(0.0, 0usize); edges.len()];
    for (e, &(a, b)) in edges.iter().enumerate() {
        let r = &mut ring_len[ring[e]];
        r.0 += length(sub(pts[a], pts[b]));
        r.1 += 1;
    }
    let grooves = p.shape == SHAPE_GROOVES;
    let helical = p.shape == SHAPE_HELICAL;
    let chevron = p.shape == SHAPE_CHEVRON;
    // Cells cut by diagonal lines between their outline points: the same raised corners and low side
    // midpoints as diamond knurl, so any mix of them meets without cracks.
    let woven = helical || chevron;
    let brick = p.shape == SHAPE_BRICK;
    let basket = p.shape == SHAPE_BASKET;
    // Height fields over the whole grid instead of a feature per cell.
    let field = grooves || brick || basket;
    let crossed = grooves && p.direction == 2;
    let stagger = p.stagger != 0 && !field && !woven && p.shape != SHAPE_DIAMOND;
    let pitch = f64::from(p.pitch).max(1e-4);
    // Length of a cell along V over its length along U.
    let aspect = 1.0 / f64::from(p.lattice_angle).clamp(10.0, 80.0).to_radians().tan();
    let count: Vec<usize> = ring_len
        .iter()
        .enumerate()
        .map(|(r, &(total, n))| {
            let along_v = family[r] == 1;
            let mut c = if p.count_mode == 1 {
                // A split face's edge is two quad edges, so each takes half.
                let c = p.cells.max(1) as f64 / if split { 2.0 } else { 1.0 };
                (if along_v { c / aspect } else { c }).round().max(1.0) as usize
            } else if n > 0 {
                let cell = if along_v { pitch * aspect } else { pitch };
                ((total / n as f64 / cell).round() as usize).max(1)
            } else {
                1
            };
            if stagger && c % 2 == 1 {
                c += 1;
            }
            c.min(4096)
        })
        .collect();

    let q = ((p.resolution.clamp(1, 32) as usize + 1) / 2) * 2;
    let support = f64::from(p.support).max(0.0);
    // Grooves along V vary across U.
    let varying_family = p.direction.clamp(0, 1) as u8;
    let groove_width = f64::from(p.size).clamp(0.02, 1.0);
    // Bricks and basket weave: the mortar beside each cell side, as a fraction of the cell.
    let mortar = (0.5 * (1.0 - f64::from(p.size))).clamp(0.04, 0.25);
    let ridges = p.ridges.clamp(1, 12) as usize;
    // Where a ring's cells crease, as cell fractions (None: `q` even segments).
    let kinks = |r: usize| -> Option<Vec<f64>> {
        if woven {
            (support > 0.0).then(|| vec![0.0, 0.5, 1.0])
        } else if grooves {
            let w = groove_width;
            (crossed || family[r] == varying_family)
                .then(|| if w > 0.999 { vec![0.0, 0.5, 1.0] } else { vec![0.0, 0.5 - w / 2.0, 0.5, 0.5 + w / 2.0, 1.0] })
        } else if brick {
            Some(vec![0.0, mortar, 1.0 - mortar, 1.0])
        } else if basket {
            // Ridge feet and tops (cells take turns which way they run, so both families need all of them).
            let mut k: Vec<f64> = (0..=2 * ridges).map(|l| l as f64 / (2 * ridges) as f64).collect();
            k.extend([mortar, 1.0 - mortar]);
            k.sort_by(f64::total_cmp);
            k.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
            Some(k)
        } else {
            None
        }
    };
    let ring_fracs = |r: usize| -> Vec<f64> {
        if let Some(kinks) = kinks(r) {
            let mut f = kinks.clone();
            // Woven cells pair the points of neighbouring sides, so both families take the same fractions.
            let cell = if woven { pitch } else { ring_len[r].0 / ring_len[r].1.max(1) as f64 / count[r] as f64 };
            let s = if cell > 0.0 { support / cell } else { 0.0 };
            if s > 0.0 {
                let gap = kinks.windows(2).map(|w| w[1] - w[0]).fold(f64::INFINITY, f64::min);
                let s = s.min(gap / 3.0);
                for &k in &kinks {
                    f.extend([k - s, k + s].into_iter().filter(|x| *x > 0.0 && *x < 1.0));
                }
            }
            f.sort_by(f64::total_cmp);
            f.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            f
        } else {
            (0..=q).map(|i| i as f64 / q as f64).collect()
        }
    };
    let spread = |r: usize| -> Vec<f64> {
        let cell = ring_fracs(r);
        let n = count[r];
        let mut out = vec![0.0];
        for i in 0..n {
            out.extend(cell[1..].iter().map(|f| (i as f64 + f) / n as f64));
        }
        out
    };

    let mut faces: Vec<Face> = Vec::with_capacity(quads.len());
    for (index, (qc, src, quv)) in quads.iter().enumerate() {
        let e = quad_edges[index];
        let (mut c, mut uv) = (*qc, *quv);
        let (ra, rb) = (ring[e[0]], ring[e[1]]);
        let turned = family[ra] == 1 && family[rb] == 0;
        if turned {
            c.rotate_left(1);
            uv.rotate_left(1);
        }
        let (rs, rt) = if turned { (rb, ra) } else { (ra, rb) };
        faces.push(Face {
            q: c,
            p: c.map(|v| pts[v]),
            n: c.map(|v| vn[v]),
            ns: count[rs],
            nt: count[rt],
            fs: spread(rs),
            ft: spread(rt),
            varies_s: family[rs] == varying_family,
            src: *src,
            uv,
        });
    }

    // Per face, carried across shared edges: the checker parity (neighbouring cells differ) and the row parity
    // along V (rows meeting across a U edge differ, the same row continues across a V edge).
    let mut parity = vec![0usize; faces.len()];
    let mut row_parity = vec![0usize; faces.len()];
    if stagger || chevron || brick || basket {
        let mut by_edge: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
        for (f, face) in faces.iter().enumerate() {
            for side in 0..4 {
                let (a, b) = (face.q[side], face.q[(side + 1) % 4]);
                by_edge.entry((a.min(b), a.max(b))).or_default().push((f, side));
            }
        }
        let first_cell = |face: &Face, side: usize| -> (usize, usize) {
            let (a, b) = (face.q[side], face.q[(side + 1) % 4]);
            let at_start = a < b;
            let (ls, lt) = (face.ns - 1, face.nt - 1);
            match (side, at_start) {
                (0, true) | (3, false) => (0, 0),
                (0, false) | (1, true) => (ls, 0),
                (1, false) | (2, true) => (ls, lt),
                _ => (0, lt),
            }
        };
        let mut seen = vec![false; faces.len()];
        for seed in 0..faces.len() {
            if seen[seed] {
                continue;
            }
            seen[seed] = true;
            let mut queue = VecDeque::from([seed]);
            while let Some(f) = queue.pop_front() {
                for side in 0..4 {
                    let (a, b) = (faces[f].q[side], faces[f].q[(side + 1) % 4]);
                    for &(g, gside) in &by_edge[&(a.min(b), a.max(b))] {
                        if g != f && !seen[g] {
                            seen[g] = true;
                            let ((fi, fj), (gi, gj)) = (first_cell(&faces[f], side), first_cell(&faces[g], gside));
                            parity[g] = (1 + fi + fj + parity[f] + gi + gj) % 2;
                            row_parity[g] = (usize::from(side % 2 == 0) + fj + row_parity[f] + gj) % 2;
                            queue.push_back(g);
                        }
                    }
                }
            }
        }
    }

    let curve = p.curve != 0;
    let sign = if p.invert != 0 { -1.0 } else { 1.0 };
    let height = f64::from(p.height) * if grooves { -sign } else { sign };
    let diamond = p.shape == SHAPE_DIAMOND;
    let cell_of = |u: f64, n: usize| -> (usize, f64) {
        let x = u * n as f64;
        let i = (x.floor().max(0.0) as usize).min(n - 1);
        (i, x - i as f64)
    };
    let ramp = |d: f64| (d / mortar).clamp(0.0, 1.0);
    // Height of a point on a face's grid lines (cell outlines) with checker parity `par`: diamond, helical and chevron
    // knurl raise the cell corners, the height fields are the whole surface, everything else sits on the surface.
    let grid_height = |face: &Face, par: usize, s: f64, t: f64| -> f64 {
        if diamond || woven {
            let x = (2.0 * (s * face.ns as f64).fract() - 1.0).abs();
            let y = (2.0 * (t * face.nt as f64).fract() - 1.0).abs();
            height * (x + y - 1.0).abs()
        } else if grooves {
            let groove = |u: f64, n: usize| (1.0 - ((u * n as f64).fract() - 0.5).abs() / (groove_width / 2.0)).max(0.0);
            let v = if crossed {
                groove(s, face.ns).max(groove(t, face.nt))
            } else if face.varies_s {
                groove(s, face.ns)
            } else {
                groove(t, face.nt)
            };
            height * v
        } else if brick || basket {
            let ((i, x), (j, y)) = (cell_of(s, face.ns), cell_of(t, face.nt));
            let even = (i + j + par) % 2 == 0;
            if brick {
                // Bricks two cells long along U, each row half a brick along from the next: on even checker
                // squares a cell is the first half of its brick. Every side is mortar but the one inside the brick.
                let side = if even { ramp(x) } else { ramp(1.0 - x) };
                height * ramp(y).min(ramp(1.0 - y)).min(side)
            } else {
                // Ridges across the cell, a quarter turn on every other square, mortar all round.
                let (along, across) = if even { (x, y) } else { (y, x) };
                let ridge = 1.0 - (2.0 * (across * ridges as f64).fract() - 1.0).abs();
                height * ridge.min(ramp(along)).min(ramp(1.0 - along))
            }
        } else {
            0.0
        }
    };

    let mut out = Out { uv: uvs.map(|_| UvOut::default()), ..Out::default() };
    let mut vertex_point: Vec<u32> = vec![u32::MAX; pts.len()];
    let mut edge_points: HashMap<(usize, usize), Vec<u32>> = HashMap::new();
    let (outline_pts, outline_corners) = outline(p, 4 * q);
    let shared = shares_outline(p);
    let profile = profile(p, q);
    // A point fan stays in quads when every outline corner sits at the same parity.
    let sharp = profile.len() == 1;
    let corner_parity = outline_corners.first().map_or(0, |c| c % 2);
    let quad_fan = !sharp || (matches!(p.shape, SHAPE_DIAMOND | SHAPE_PYRAMID) && outline_corners.iter().all(|c| c % 2 == corner_parity));
    let square: Vec<P2> = (0..4 * q)
        .map(|k| {
            let f = 2.0 * (k % q) as f64 / q as f64;
            match k / q {
                0 => [-1.0 + f, -1.0],
                1 => [1.0, -1.0 + f],
                2 => [1.0 - f, 1.0],
                _ => [-1.0, 1.0 - f],
            }
        })
        .collect();

    for (face_index, face) in faces.iter().enumerate() {
        let (nsp, ntp) = (face.fs.len() - 1, face.ft.len() - 1);
        let par = parity[face_index];
        if let Some(uv) = &mut out.uv {
            uv.face = face.uv;
            uv.st.clear();
        }
        let place = |s: f64, t: f64, h: f64| -> P3 {
            let (pos, n) = face.surface(s, t, curve);
            add(pos, mul(n, h))
        };
        let mut edge = |out: &mut Out, side: usize| -> Vec<u32> {
            let (a, b) = (face.q[side], face.q[(side + 1) % 4]);
            let key = (a.min(b), a.max(b));
            let fracs = if side % 2 == 0 { &face.fs } else { &face.ft };
            // Side 0 runs along s at t = 0, 1 along t at s = 1, 2 back along s at t = 1, 3 back along t at s = 0.
            let st = |f: f64| -> P2 {
                match side {
                    0 => [f, 0.0],
                    1 => [1.0, f],
                    2 => [1.0 - f, 1.0],
                    _ => [0.0, 1.0 - f],
                }
            };
            let list: Vec<u32> = if let Some(v) = edge_points.get(&key) {
                if a == key.0 { v.clone() } else { v.iter().rev().copied().collect() }
            } else {
                let last = fracs.len() - 1;
                let mut list = Vec::with_capacity(fracs.len());
                for (k, &f) in fracs.iter().enumerate() {
                    let [s, t] = st(f);
                    let corner = if k == 0 { Some(a) } else if k == last { Some(b) } else { None };
                    let id = match corner {
                        Some(v) if vertex_point[v] != u32::MAX => vertex_point[v],
                        Some(v) => {
                            vertex_point[v] = out.point(add(pts[v], mul(vn[v], grid_height(face, par, s, t))));
                            vertex_point[v]
                        }
                        None => out.point(place(s, t, grid_height(face, par, s, t))),
                    };
                    list.push(id);
                }
                let stored = if a == key.0 { list.clone() } else { list.iter().rev().copied().collect() };
                edge_points.insert(key, stored);
                list
            };
            for (&id, &f) in list.iter().zip(fracs) {
                out.at(id, st(f));
            }
            list
        };
        let bottom = edge(&mut out, 0);
        let right = edge(&mut out, 1);
        let top: Vec<u32> = edge(&mut out, 2).into_iter().rev().collect();
        let left: Vec<u32> = edge(&mut out, 3).into_iter().rev().collect();
        let mut grid = vec![u32::MAX; (nsp + 1) * (ntp + 1)];
        let mut grid_at = |out: &mut Out, a: usize, b: usize| -> u32 {
            let slot = b * (nsp + 1) + a;
            if grid[slot] == u32::MAX {
                grid[slot] = if b == 0 {
                    bottom[a]
                } else if b == ntp {
                    top[a]
                } else if a == 0 {
                    left[b]
                } else if a == nsp {
                    right[b]
                } else {
                    let (s, t) = (face.fs[a], face.ft[b]);
                    out.point_at(place(s, t, grid_height(face, par, s, t)), [s, t])
                };
            }
            grid[slot]
        };
        let src = face.src;

        if field {
            let h = |a: usize, b: usize| grid_height(face, par, face.fs[a], face.ft[b]);
            for b in 0..ntp {
                for a in 0..nsp {
                    let quad = [grid_at(&mut out, a, b), grid_at(&mut out, a + 1, b), grid_at(&mut out, a + 1, b + 1), grid_at(&mut out, a, b + 1)];
                    let hs = [h(a, b), h(a + 1, b), h(a + 1, b + 1), h(a, b + 1)];
                    // A crease across the quad (a mitre, grooves crossing): split it on the diagonal the height
                    // really follows.
                    if (hs[0] + hs[2] - hs[1] - hs[3]).abs() > 1e-6 * height.abs() {
                        let mid = grid_height(face, par, (face.fs[a] + face.fs[a + 1]) / 2.0, (face.ft[b] + face.ft[b + 1]) / 2.0);
                        if ((hs[0] + hs[2]) / 2.0 - mid).abs() <= ((hs[1] + hs[3]) / 2.0 - mid).abs() {
                            out.poly(&[quad[0], quad[1], quad[2]], src);
                            out.poly(&[quad[0], quad[2], quad[3]], src);
                        } else {
                            out.poly(&[quad[0], quad[1], quad[3]], src);
                            out.poly(&[quad[1], quad[2], quad[3]], src);
                        }
                    } else {
                        out.poly(&quad, src);
                    }
                }
            }
            continue;
        }

        let cell_w = (length(sub(face.p[1], face.p[0])) + length(sub(face.p[2], face.p[3]))) / 2.0 / face.ns as f64;
        let cell_h = (length(sub(face.p[3], face.p[0])) + length(sub(face.p[2], face.p[1]))) / 2.0 / face.nt as f64;
        let half = 0.5 * (cell_w * cell_h).sqrt().max(1e-9);
        let h_abs = height.abs();
        let toward = |v: (f64, f64), w: (f64, f64)| -> (f64, f64) {
            let d = (((w.0 - v.0) * half).powi(2) + ((w.1 - v.1) * h_abs).powi(2)).sqrt();
            let t = if d > 0.0 { (support / d).min(1.0 / 3.0) } else { 0.0 };
            (v.0 + (w.0 - v.0) * t, v.1 + (w.1 - v.1) * t)
        };
        let centre_h = 1.0;
        let mut rings: Vec<(f64, f64)> = Vec::new();
        for (idx, &(sc, hf, crease)) in profile.iter().enumerate() {
            let prev = if idx > 0 { Some((profile[idx - 1].0, profile[idx - 1].1)) } else { None };
            let next = profile.get(idx + 1).map_or((0.0, centre_h), |v| (v.0, v.1));
            if crease && support > 0.0 {
                if let Some(prev) = prev {
                    rings.push(toward((sc, hf), prev));
                }
            }
            if idx > 0 {
                rings.push((sc, hf));
            }
            if crease && support > 0.0 && (next.0 - sc).abs() + (next.1 - hf).abs() > 1e-9 {
                rings.push(toward((sc, hf), next));
            }
        }

        // Segments per cell side: `q`, or a woven cell's kink and support fractions (the same on both sides).
        let m = nsp / face.ns;
        debug_assert_eq!(m, ntp / face.nt);
        for j in 0..face.nt {
            for i in 0..face.ns {
                let (a0, b0) = (i * m, j * m);
                let mut boundary = Vec::with_capacity(4 * m);
                for k in 0..m {
                    boundary.push(grid_at(&mut out, a0 + k, b0));
                }
                for k in 0..m {
                    boundary.push(grid_at(&mut out, a0 + m, b0 + k));
                }
                for k in 0..m {
                    boundary.push(grid_at(&mut out, a0 + m - k, b0 + m));
                }
                for k in 0..m {
                    boundary.push(grid_at(&mut out, a0, b0 + m - k));
                }
                if woven {
                    // Strips between outline points on lines parallel to a cell diagonal: from the (-1, -1) corner
                    // on to (1, 1), strips running along (1, -1); turned, from (1, -1), strips along (1, 1). With V
                    // along a tube (t along its length, s x t outward) strips along (1, 1) wind right handed.
                    // Chevron rows alternate.
                    let turn = if chevron { (j + row_parity[face_index]) % 2 == 1 } else { p.direction != 1 };
                    let mut ring = boundary.clone();
                    if turn {
                        ring.rotate_left(m);
                    }
                    let n = 4 * m;
                    for k in 0..m {
                        out.poly(&[ring[k], ring[k + 1], ring[(n - k - 1) % n], ring[(n - k) % n]], src);
                        out.poly(&[ring[m + k], ring[m + k + 1], ring[3 * m - k - 1], ring[3 * m - k]], src);
                    }
                    continue;
                }
                if stagger && (i + j + parity[face_index]) % 2 == 1 {
                    for b in b0..b0 + q {
                        for a in a0..a0 + q {
                            let quad = [grid_at(&mut out, a, b), grid_at(&mut out, a + 1, b), grid_at(&mut out, a + 1, b + 1), grid_at(&mut out, a, b + 1)];
                            out.poly(&quad, src);
                        }
                    }
                    continue;
                }
                let local_st = |o: P2, sc: f64| -> P2 {
                    [(i as f64 + 0.5 + 0.5 * o[0] * sc) / face.ns as f64, (j as f64 + 0.5 + 0.5 * o[1] * sc) / face.nt as f64]
                };
                let local = |out: &mut Out, o: P2, sc: f64, hf: f64| -> u32 {
                    let [s, t] = local_st(o, sc);
                    out.point_at(place(s, t, height * hf), [s, t])
                };
                let foot: Vec<u32> = if shared {
                    boundary.clone()
                } else {
                    (0..4 * q)
                        .map(|k| if dist2(outline_pts[k], square[k]) < 1e-9 { boundary[k] } else { local(&mut out, outline_pts[k], 1.0, 0.0) })
                        .collect()
                };
                let mut chain = vec![boundary.clone()];
                if !shared && support > 0.0 {
                    // Beside the cell outline where it is a crease (diamond ridges), and beside the footprint.
                    let between = |out: &mut Out, from: &[u32], to: &[u32]| -> Vec<u32> {
                        (0..from.len())
                            .map(|k| {
                                if from[k] == to[k] {
                                    return from[k];
                                }
                                let (pa, pb) = (out.points[from[k] as usize], out.points[to[k] as usize]);
                                let w = (support / length(sub(pb, pa))).min(0.4);
                                let (sa, sb) = (out.st(from[k]), out.st(to[k]));
                                out.point_at(lerp3(pa, pb, w), [sa[0] + (sb[0] - sa[0]) * w, sa[1] + (sb[1] - sa[1]) * w])
                            })
                            .collect()
                    };
                    if diamond {
                        let ridge = between(&mut out, &boundary, &foot);
                        chain.push(ridge);
                    }
                    let land = between(&mut out, &foot, &boundary);
                    chain.push(land);
                }
                if !shared {
                    chain.push(foot);
                }
                for &(sc, hf) in &rings {
                    chain.push((0..4 * q).map(|k| local(&mut out, outline_pts[k], sc, hf)).collect());
                }
                for pair in chain.windows(2) {
                    out.band(&pair[0], &pair[1], src);
                }
                let centre = local(&mut out, [0.0, 0.0], 0.0, centre_h);
                out.fan(chain.last().unwrap(), centre, quad_fan, if sharp { corner_parity } else { 0 }, src);
            }
        }
    }

    let (uvs, uv_corners) = out.uv.map_or_else(Default::default, |uv| (uv.points, uv.corners));
    Knurl {
        points: out.points.iter().map(|v| v.map(|x| x as f32)).collect(),
        sizes: out.sizes,
        corners: out.corners,
        source: out.source,
        skipped,
        uvs,
        uv_corners,
    }
}


#[repr(C)]
pub struct KnurlInput {
    pub points: *const f32,
    pub point_count: i32,
    pub sizes: *const i32,
    pub face_count: i32,
    pub corners: *const u32,
    pub corner_uvs: *const f32,
}

/// # Safety
/// `params` and `input` point at valid structs whose arrays hold the counts given. Free the result with
/// `mc_knurl_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_knurl_build(params: *const KnurlParams, input: *const KnurlInput) -> *mut Knurl {
    if params.is_null() || input.is_null() {
        crate::set_error("mc_knurl_build: null argument");
        return std::ptr::null_mut();
    }
    let (p, input) = unsafe { (&*params, &*input) };
    let (np, nf) = (input.point_count.max(0) as usize, input.face_count.max(0) as usize);
    if (np > 0 && input.points.is_null()) || (nf > 0 && input.sizes.is_null()) {
        crate::set_error("mc_knurl_build: null array");
        return std::ptr::null_mut();
    }
    let points: &[[f32; 3]] = if np == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.points.cast(), np) } };
    let sizes: &[i32] = if nf == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.sizes, nf) } };
    let total: usize = sizes.iter().map(|&s| s.max(0) as usize).sum();
    if total > 0 && input.corners.is_null() {
        crate::set_error("mc_knurl_build: null corners");
        return std::ptr::null_mut();
    }
    let corners: &[u32] = if total == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.corners, total) } };
    let uvs: Option<&[[f32; 2]]> =
        if input.corner_uvs.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(input.corner_uvs.cast(), total) }) };
    Box::into_raw(Box::new(build(p, points, sizes, corners, uvs)))
}

/// # Safety
/// `knurl` comes from `mc_knurl_build`; the pointers stay valid until `mc_knurl_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_knurl_result(
    knurl: *const Knurl,
    point_count: *mut i32,
    points: *mut *const f32,
    face_count: *mut i32,
    sizes: *mut *const i32,
    corners: *mut *const u32,
    source: *mut *const u32,
    skipped: *mut i32,
) {
    let k = unsafe { &*knurl };
    unsafe {
        *point_count = k.points.len() as i32;
        *points = k.points.as_ptr().cast();
        *face_count = k.sizes.len() as i32;
        *sizes = k.sizes.as_ptr();
        *corners = k.corners.as_ptr();
        *source = k.source.as_ptr();
        *skipped = k.skipped;
    }
}

/// # Safety
/// `knurl` comes from `mc_knurl_build`; the pointers stay valid until `mc_knurl_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_knurl_uvs(knurl: *const Knurl, uv_count: *mut i32, uvs: *mut *const f32, uv_corners: *mut *const u32) {
    let k = unsafe { &*knurl };
    unsafe {
        *uv_count = k.uvs.len() as i32;
        *uvs = k.uvs.as_ptr().cast();
        *uv_corners = k.uv_corners.as_ptr();
    }
}

/// # Safety
/// `knurl` comes from `mc_knurl_build` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_knurl_free(knurl: *mut Knurl) {
    if !knurl.is_null() {
        drop(unsafe { Box::from_raw(knurl) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A w x h plane of quads in XY facing +Z, `turn` rotating the corner order of every other face.
    fn plane(w: usize, h: usize, size: f32, turn: bool) -> (Vec<[f32; 3]>, Vec<i32>, Vec<u32>) {
        let mut points = Vec::new();
        for y in 0..=h {
            for x in 0..=w {
                points.push([x as f32 * size, y as f32 * size, 0.0]);
            }
        }
        let mut corners = Vec::new();
        let at = |x: usize, y: usize| (y * (w + 1) + x) as u32;
        for y in 0..h {
            for x in 0..w {
                let mut q = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
                if turn && (x + y) % 2 == 1 {
                    q.rotate_left(1 + (x % 3));
                }
                corners.extend(q);
            }
        }
        (points, vec![4; w * h], corners)
    }

    fn tube(sides: usize, rows: usize) -> (Vec<[f32; 3]>, Vec<i32>, Vec<u32>) {
        let mut points = Vec::new();
        for r in 0..=rows {
            for s in 0..sides {
                let a = TAU * s as f64 / sides as f64;
                points.push([a.cos() as f32, a.sin() as f32, r as f32 * 0.5]);
            }
        }
        let at = |s: usize, r: usize| (r * sides + s % sides) as u32;
        let mut corners = Vec::new();
        for r in 0..rows {
            for s in 0..sides {
                corners.extend([at(s, r), at(s + 1, r), at(s + 1, r + 1), at(s, r + 1)]);
            }
        }
        (points, vec![4; sides * rows], corners)
    }

    fn faces(k: &Knurl) -> Vec<&[u32]> {
        let mut at = 0;
        k.sizes
            .iter()
            .map(|&s| {
                let f = &k.corners[at..at + s as usize];
                at += s as usize;
                f
            })
            .collect()
    }

    /// Every directed edge once (manifold, consistently wound); returns the border edges.
    fn border(k: &Knurl) -> Vec<(u32, u32)> {
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for f in faces(k) {
            for i in 0..f.len() {
                let e = (f[i], f[(i + 1) % f.len()]);
                assert_ne!(e.0, e.1);
                *edges.entry(e).or_default() += 1;
            }
        }
        for (e, &c) in &edges {
            assert_eq!(c, 1, "edge {e:?} used {c} times the same way");
        }
        edges.keys().filter(|&&(a, b)| !edges.contains_key(&(b, a))).copied().collect()
    }

    fn projected_area(k: &Knurl) -> f64 {
        faces(k)
            .iter()
            .map(|f| {
                (0..f.len())
                    .map(|i| {
                        let (a, b) = (k.points[f[i] as usize], k.points[f[(i + 1) % f.len()] as usize]);
                        f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1])
                    })
                    .sum::<f64>()
                    / 2.0
            })
            .sum()
    }

    fn all_shapes() -> Vec<KnurlParams> {
        let mut out = Vec::new();
        for shape in 0..=11 {
            for (stagger, support, invert) in [(0, 0.0, 0), (1, 0.01, 1)] {
                for top in [0.0, 0.3] {
                    out.push(KnurlParams { shape, stagger, support, invert, top, size: if shape == SHAPE_DOT { 0.8 } else { 1.0 }, ..KnurlParams::default() });
                }
            }
            out.push(KnurlParams { shape, size: 0.6, angle: 30.0, resolution: 4, support: 0.005, ..KnurlParams::default() });
        }
        for direction in [1, 2] {
            out.push(KnurlParams { shape: SHAPE_GROOVES, direction, size: 0.5, support: 0.004, ..KnurlParams::default() });
        }
        out.push(KnurlParams { shape: SHAPE_BASKET, ridges: 2, size: 0.8, invert: 1, ..KnurlParams::default() });
        out
    }

    #[test]
    fn planes_knurl_without_cracks_and_face_up() {
        for turn in [false, true] {
            let (points, sizes, corners) = plane(3, 2, 0.4, turn);
            for p in all_shapes() {
                let k = build(&p, &points, &sizes, &corners, None);
                assert!(!k.sizes.is_empty(), "{p:?}");
                for (a, b) in border(&k) {
                    for v in [a, b] {
                        let pt = k.points[v as usize];
                        let on = pt[0].abs() < 1e-5 || (pt[0] - 1.2).abs() < 1e-5 || pt[1].abs() < 1e-5 || (pt[1] - 0.8).abs() < 1e-5;
                        assert!(on, "{p:?} turn {turn}: open edge inside at {pt:?}");
                    }
                }
                let area = projected_area(&k);
                assert!((area - 0.96).abs() < 1e-4, "{p:?} turn {turn}: projected area {area}");
                let (lo, hi) = k.points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v[2]), hi.max(v[2])));
                let h = p.height;
                let grooves = p.shape == SHAPE_GROOVES;
                let raised = (p.invert == 0) != grooves;
                if raised {
                    assert!(lo > -1e-5 && (hi - h).abs() < 1e-5, "{p:?}: z {lo}..{hi}");
                } else {
                    assert!(hi < 1e-5 && (lo + h).abs() < 1e-5, "{p:?}: z {lo}..{hi}");
                }
            }
        }
    }

    #[test]
    fn fill_counts_cells_per_ring_and_set_counts_per_edge() {
        let (points, sizes, corners) = plane(1, 1, 1.0, false);
        let apexes = |k: &Knurl| k.points.iter().filter(|v| (v[2] - 0.03).abs() < 1e-6).count();
        let fill = build(&KnurlParams { shape: SHAPE_PYRAMID, pitch: 0.25, ..KnurlParams::default() }, &points, &sizes, &corners, None);
        assert_eq!(apexes(&fill), 16);
        let set = build(&KnurlParams { shape: SHAPE_PYRAMID, count_mode: 1, cells: 3, ..KnurlParams::default() }, &points, &sizes, &corners, None);
        assert_eq!(apexes(&set), 9);
        let checker = build(&KnurlParams { shape: SHAPE_PYRAMID, count_mode: 1, cells: 3, stagger: 1, ..KnurlParams::default() }, &points, &sizes, &corners, None);
        assert_eq!(apexes(&checker), 8);
        let flat = build(&KnurlParams { shape: SHAPE_PYRAMID, pitch: 0.25, lattice_angle: 60.0, ..KnurlParams::default() }, &points, &sizes, &corners, None);
        assert_eq!(apexes(&flat), 28);
        let steep = build(&KnurlParams { shape: SHAPE_PYRAMID, pitch: 0.25, lattice_angle: 30.0, ..KnurlParams::default() }, &points, &sizes, &corners, None);
        assert_eq!(apexes(&steep), 8);
    }

    fn closed_meshes() -> Vec<(Vec<[f32; 3]>, Vec<i32>, Vec<u32>)> {
        let cube: Vec<[f32; 3]> = (0..8).map(|i| [(i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32]).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let tris: Vec<u32> = quads.iter().flat_map(|q| [q[0], q[1], q[2], q[0], q[2], q[3]]).collect();
        let (points, mut sizes, mut corners) = tube(10, 2);
        let n = 10u32;
        sizes.extend([10, 10]);
        corners.extend((0..n).rev());
        corners.extend((0..n).map(|s| 2 * n + s));
        vec![(cube, vec![3; 12], tris), (points, sizes, corners)]
    }

    #[test]
    fn triangles_and_ngons_split_into_closed_quads() {
        for (points, sizes, corners) in closed_meshes() {
            for p in all_shapes() {
                let k = build(&p, &points, &sizes, &corners, None);
                assert_eq!(k.skipped, 0);
                assert!(!k.sizes.is_empty(), "{p:?}");
                assert!(border(&k).is_empty(), "{p:?}: a closed mesh knurls closed");
                assert!(k.source.iter().all(|&s| (s as usize) < sizes.len()));
            }
        }
        let k = build(&KnurlParams::default(), &[[0.0; 3], [1.0, 0.0, 0.0]], &[2, 3], &[0, 1, 0, 1, 9], None);
        assert_eq!(k.skipped, 2);
    }

    #[test]
    fn uvs_follow_the_faces() {
        for turn in [false, true] {
            let (points, sizes, corners) = plane(3, 2, 0.4, turn);
            let uvs: Vec<[f32; 2]> = corners.iter().map(|&v| [points[v as usize][0] / 1.2, points[v as usize][1] / 0.8]).collect();
            for p in all_shapes() {
                let k = build(&p, &points, &sizes, &corners, Some(&uvs));
                assert_eq!(k.uv_corners.len(), k.corners.len(), "{p:?}");
                for (&v, &m) in k.corners.iter().zip(&k.uv_corners) {
                    let (pt, uv) = (k.points[v as usize], k.uvs[m as usize]);
                    assert!((uv[0] - pt[0] / 1.2).abs() < 1e-4 && (uv[1] - pt[1] / 0.8).abs() < 1e-4, "{p:?}: uv {uv:?} at {pt:?}");
                }
            }
        }
        let (points, sizes, corners) = tube(8, 1);
        let uvs: Vec<[f32; 2]> = (0..8).flat_map(|s| [[s as f32 / 8.0, 0.0], [(s + 1) as f32 / 8.0, 0.0], [(s + 1) as f32 / 8.0, 1.0], [s as f32 / 8.0, 1.0]]).collect();
        let k = build(&KnurlParams::default(), &points, &sizes, &corners, Some(&uvs));
        assert!(k.uvs.iter().any(|uv| uv[0] > 0.99) && k.uvs.iter().any(|uv| uv[0] < 0.01));
        assert!(build(&KnurlParams::default(), &points, &sizes, &corners, None).uvs.is_empty());
    }

    /// Hand of the helical knurl on a tube around Z: + right, - left, by the long edges of its strips.
    fn hand(k: &Knurl) -> f64 {
        let mut votes = 0.0;
        for f in faces(k) {
            let (mut best, mut e) = (0.0, [0.0; 3]);
            for i in 0..f.len() {
                let (a, b) = (k.points[f[i] as usize].map(f64::from), k.points[f[(i + 1) % f.len()] as usize].map(f64::from));
                let d = sub(b, a);
                if length(d) > best {
                    (best, e) = (length(d), d);
                }
            }
            let c = k.points[f[0] as usize].map(f64::from);
            let n = unit([c[0], c[1], 0.0]);
            let axis = [0.0, 0.0, 1.0];
            votes += (dot(cross(axis, n), e) * dot(axis, e)).signum();
        }
        votes / k.sizes.len() as f64
    }

    #[test]
    fn helical_hand_is_the_same_on_every_tube() {
        let (points, sizes, corners) = tube(12, 3);
        let quads: Vec<[u32; 4]> = corners.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
        let turned: Vec<u32> = quads.iter().flat_map(|q| [q[1], q[2], q[3], q[0]]).collect();
        let reordered: Vec<u32> = quads.iter().rev().flat_map(|q| [q[3], q[0], q[1], q[2]]).collect();
        let mirrored_points: Vec<[f32; 3]> = points.iter().map(|v| [-v[0], v[1], v[2]]).collect();
        let mirrored: Vec<u32> = quads.iter().flat_map(|q| [q[3], q[2], q[1], q[0]]).collect();
        for (points, corners) in [(&points, &corners), (&points, &turned), (&points, &reordered), (&mirrored_points, &mirrored)] {
            for (direction, sign) in [(0, 1.0), (1, -1.0)] {
                let p = KnurlParams { shape: SHAPE_HELICAL, direction, pitch: 0.12, ..KnurlParams::default() };
                let h = hand(&build(&p, points, &sizes, corners, None));
                assert!(h * sign > 0.9, "direction {direction}: hand {h}");
            }
        }
        let k = build(&KnurlParams { shape: SHAPE_GROOVES, size: 0.5, ..KnurlParams::default() }, &points, &sizes, &turned, None);
        let tall = faces(&k)
            .iter()
            .filter(|f| {
                let (mut dz, mut dxy) = (0.0f32, 0.0f32);
                for i in 0..f.len() {
                    let (a, b) = (k.points[f[i] as usize], k.points[f[(i + 1) % f.len()] as usize]);
                    dz = dz.max((b[2] - a[2]).abs());
                    dxy = dxy.max(((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt());
                }
                dz > dxy
            })
            .count();
        assert_eq!(tall, k.sizes.len());
    }
}
