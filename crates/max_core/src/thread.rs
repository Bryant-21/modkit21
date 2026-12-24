//! Thread: replaces a tube band of faces with a screw thread (the "Modkit Thread" modifier).
//!
//! The band is the selected faces, or with none selected the faces whose normals lie across the object's local Z.
//! Each connected band must be a tube: two edge rings with the same number of vertices. Its faces are replaced by
//! quads only and the rings themselves stay, so the faces around the band are untouched.
//!
//! The thread is a grid whose rows wind round as helices: column c sits under ring vertex c and its rows rise one lead
//! (pitch x starts) per turn, so the last column meets the first one k rows higher (k = rows per lead). Plain surface
//! lies between the grid and each ring, with an even number of extra rows per column (two per 3-to-1 transition) to
//! take up the k-row step. The thread fades in and out over `runout` turns. Cut threads sink into the surface (crest
//! on it), raised ones stand out of it (root on it), both along the face normals, so a bore gets a nut thread.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

pub const PROFILE_V: i32 = 0;
pub const PROFILE_TRAPEZOID: i32 = 1;
pub const PROFILE_SQUARE: i32 = 2;
pub const PROFILE_BUTTRESS: i32 = 3;
pub const PROFILE_ROUND: i32 = 4;

/// Fields are documented in `McThreadParams` in `include/max_core.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ThreadParams {
    pub profile: i32,
    pub raised: i32,
    pub pitch: f32,
    pub depth: f32,
    pub starts: i32,
    pub left_hand: i32,
    pub margin_start: f32,
    pub margin_end: f32,
    pub runout: f32,
    pub support: f32,
    pub resolution: i32,
}

impl Default for ThreadParams {
    fn default() -> Self {
        Self {
            profile: PROFILE_V,
            raised: 0,
            pitch: 0.1,
            depth: 0.054,
            starts: 1,
            left_hand: 0,
            margin_start: 0.0,
            margin_end: 0.0,
            runout: 0.5,
            support: 0.0,
            resolution: 8,
        }
    }
}

#[derive(Default, Debug)]
pub struct Thread {
    pub points: Vec<[f32; 3]>,
    pub sizes: Vec<i32>,
    pub corners: Vec<u32>,
    pub source: Vec<u32>,
    pub uvs: Vec<[f32; 2]>,
    pub uv_corners: Vec<u32>,
    pub bands: i32,
}

type P3 = [f64; 3];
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
fn lerp_uv(a: Uv, b: Uv, t: f64) -> Uv {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}
fn reject(a: P3, axis: P3) -> P3 {
    sub(a, mul(axis, dot(a, axis)))
}
fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
fn wrap_angle(a: f64) -> f64 {
    (a + PI).rem_euclid(TAU) - PI
}

fn newell(points: &[P3], face: &[u32]) -> P3 {
    let mut n = [0.0; 3];
    for (i, &a) in face.iter().enumerate() {
        let (p, q) = (points[a as usize], points[face[(i + 1) % face.len()] as usize]);
        n[0] += (p[1] - q[1]) * (p[2] + q[2]);
        n[1] += (p[2] - q[2]) * (p[0] + q[0]);
        n[2] += (p[0] - q[0]) * (p[1] + q[1]);
    }
    n
}

/// One pitch of the profile: rows as (fraction of the pitch, height 0 root..1 crest), fractions rising from 0.
fn profile_rows(p: &ThreadParams) -> Vec<(f64, f64)> {
    let mut rows: Vec<(f64, f64, bool)> = match p.profile {
        PROFILE_TRAPEZOID => {
            // 30 degree trapezoid (metric trapezoidal; Acme is 29), equal crest and root flats.
            let flank = 0.5 * 15f64.to_radians().tan();
            vec![(0.0, 0.0, true), (0.5 - flank, 0.0, true), (0.5, 1.0, true), (1.0 - flank, 1.0, true)]
        }
        // Walls drawn at 4% of the pitch so the flat first and last turns have no coincident rows.
        PROFILE_SQUARE => vec![(0.0, 0.0, true), (0.46, 0.0, true), (0.5, 1.0, true), (0.96, 1.0, true)],
        // About 7 degrees on the load flank, 45 on the back at a depth of 0.6 pitch.
        PROFILE_BUTTRESS => vec![(0.0, 0.0, true), (0.2, 0.0, true), (0.27, 1.0, true), (0.4, 1.0, true)],
        PROFILE_ROUND => {
            let res = p.resolution.clamp(4, 64) as usize;
            (0..res).map(|q| (q as f64 / res as f64, 0.5 - 0.5 * (TAU * q as f64 / res as f64).cos(), false)).collect()
        }
        // ISO metric / UTS basic profile: 60 degrees, root flat P/4, crest flat P/8.
        _ => vec![(0.0, 0.0, true), (0.25, 0.0, true), (0.5625, 1.0, true), (0.6875, 1.0, true)],
    };
    let pitch = f64::from(p.pitch);
    if p.support > 0.0 && pitch > 0.0 {
        let d = f64::from(p.support) / pitch;
        let base = rows.clone();
        let n = base.len();
        for (i, &(f, h, crease)) in base.iter().enumerate() {
            if !crease {
                continue;
            }
            let (pf, ph) = if i == 0 { (base[n - 1].0 - 1.0, base[n - 1].1) } else { (base[i - 1].0, base[i - 1].1) };
            let (nf, nh) = if i + 1 == n { (base[0].0 + 1.0, base[0].1) } else { (base[i + 1].0, base[i + 1].1) };
            // A support loop stays closer to its crease than to the next one's.
            if d < 0.5 * (f - pf) {
                rows.push(((f - d).rem_euclid(1.0), h + (ph - h) * d / (f - pf), false));
            }
            if d < 0.5 * (nf - f) {
                rows.push(((f + d).rem_euclid(1.0), h + (nh - h) * d / (nf - f), false));
            }
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    // The k-row step must be even (each quad transition takes two rows).
    if rows.len() * p.starts.clamp(1, 16) as usize % 2 == 1 {
        let n = rows.len();
        let gap = |i: usize| if i + 1 == n { 1.0 + rows[0].0 - rows[i].0 } else { rows[i + 1].0 - rows[i].0 };
        let widest = (0..n).max_by(|&a, &b| gap(a).total_cmp(&gap(b))).unwrap_or(0);
        let next_h = if widest + 1 == n { rows[0].1 } else { rows[widest + 1].1 };
        let mid = ((rows[widest].0 + 0.5 * gap(widest)).rem_euclid(1.0), 0.5 * (rows[widest].1 + next_h), false);
        rows.push(mid);
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    rows.into_iter().map(|(f, h, _)| (f, h)).collect()
}

/// A band found in the mesh: ring vertices per column (columns in the order the thread climbs).
struct Band {
    faces: Vec<usize>,
    bottom: Vec<u32>,
    top: Vec<u32>,
    phi: Vec<f64>,
    origin: P3,
    axis: P3,
    /// +1 when the band faces away from its axis, -1 for a bore.
    outward: f64,
    /// Columns run counter-clockwise about the axis.
    ccw: bool,
}

struct Mesh<'a> {
    points: Vec<P3>,
    faces: Vec<&'a [u32]>,
    starts: Vec<usize>,
    uvs: Option<&'a [[f32; 2]]>,
}

fn components(mesh: &Mesh, region: &[bool]) -> Vec<Vec<usize>> {
    let mut by_edge: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (f, face) in mesh.faces.iter().enumerate() {
        if region[f] {
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                by_edge.entry((a.min(b), a.max(b))).or_default().push(f);
            }
        }
    }
    let mut seen = vec![false; mesh.faces.len()];
    let mut out = Vec::new();
    for start in 0..mesh.faces.len() {
        if !region[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        let mut stack = vec![start];
        let mut comp = Vec::new();
        while let Some(f) = stack.pop() {
            comp.push(f);
            let face = mesh.faces[f];
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                for &g in &by_edge[&(a.min(b), a.max(b))] {
                    if !seen[g] {
                        seen[g] = true;
                        stack.push(g);
                    }
                }
            }
        }
        comp.sort_unstable();
        out.push(comp);
    }
    out
}

const NOT_A_TUBE: &str = "the faces to thread are not a tube band: select a ring of faces around the tube (two edge rings with the same \
                          number of vertices)";

fn find_band(mesh: &Mesh, faces: Vec<usize>, left_hand: bool) -> Result<Band, String> {
    let mut count: HashMap<(u32, u32), i32> = HashMap::new();
    for &f in &faces {
        let face = mesh.faces[f];
        for (i, &a) in face.iter().enumerate() {
            let b = face[(i + 1) % face.len()];
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut next: HashMap<u32, u32> = HashMap::new();
    for &f in &faces {
        let face = mesh.faces[f];
        for (i, &a) in face.iter().enumerate() {
            let b = face[(i + 1) % face.len()];
            if count[&(a.min(b), a.max(b))] == 1 && next.insert(a, b).is_some() {
                return Err(NOT_A_TUBE.into());
            }
        }
    }
    let mut keys: Vec<u32> = next.keys().copied().collect();
    keys.sort_unstable();
    let mut used: HashMap<u32, bool> = HashMap::new();
    let mut loops: Vec<Vec<u32>> = Vec::new();
    for start in keys {
        if used.contains_key(&start) {
            continue;
        }
        let mut ring = vec![start];
        used.insert(start, true);
        let mut at = next[&start];
        while at != start {
            if used.insert(at, true).is_some() || ring.len() > next.len() {
                return Err(NOT_A_TUBE.into());
            }
            ring.push(at);
            at = *next.get(&at).ok_or(NOT_A_TUBE)?;
        }
        loops.push(ring);
    }
    if loops.len() != 2 || loops[0].len() != loops[1].len() || loops[0].len() < 3 {
        return Err(NOT_A_TUBE.into());
    }
    let n = loops[0].len();
    let centre = |ring: &[u32]| mul(ring.iter().fold([0.0; 3], |s, &v| add(s, mesh.points[v as usize])), 1.0 / ring.len() as f64);
    let (ca, cb) = (centre(&loops[0]), centre(&loops[1]));
    let span = length(sub(cb, ca));
    let size = loops[0].iter().map(|&v| length(sub(mesh.points[v as usize], ca))).fold(0.0, f64::max);
    if span <= 1e-9 * size.max(1e-9) {
        return Err("the band's two rings share a centre (a flat ring of faces): select faces around a tube's side".into());
    }
    let axis = mul(sub(cb, ca), 1.0 / span);
    let e1 = unit(reject(sub(mesh.points[loops[0][0] as usize], ca), axis));
    let e2 = cross(axis, e1);
    let angle = |v: u32| {
        let d = sub(mesh.points[v as usize], ca);
        dot(d, e2).atan2(dot(d, e1))
    };
    let mut bottom = loops[0].clone();
    let turn: f64 = (0..n).map(|i| wrap_angle(angle(bottom[(i + 1) % n]) - angle(bottom[i]))).sum();
    if (turn.abs() - TAU).abs() > 0.25 * PI {
        return Err(NOT_A_TUBE.into());
    }
    // Right hand climbs counter-clockwise about the axis.
    let ccw = !left_hand;
    if (turn > 0.0) != ccw {
        bottom.reverse();
    }
    let mut phi = vec![0.0; n];
    for c in 1..n {
        phi[c] = phi[c - 1] + wrap_angle(angle(bottom[c]) - angle(bottom[c - 1])).abs() / TAU;
    }
    let mut top = Vec::with_capacity(n);
    for &v in &bottom {
        let a = angle(v);
        let best = loops[1].iter().copied().min_by(|&p, &q| wrap_angle(angle(p) - a).abs().total_cmp(&wrap_angle(angle(q) - a).abs()));
        top.push(best.ok_or(NOT_A_TUBE)?);
    }
    let pos: HashMap<u32, usize> = loops[1].iter().enumerate().map(|(i, &v)| (v, i)).collect();
    let step = (pos[&top[1]] + n - pos[&top[0]]) % n;
    if !(step == 1 || step == n - 1) || (0..n).any(|c| (pos[&top[(c + 1) % n]] + n - pos[&top[c]]) % n != step) {
        return Err("the band's two rings do not line up vertex for vertex".into());
    }
    let mut facing = 0.0;
    for &f in &faces {
        let face = mesh.faces[f];
        let mid = mul(face.iter().fold([0.0; 3], |s, &v| add(s, mesh.points[v as usize])), 1.0 / face.len() as f64);
        facing += dot(newell(&mesh.points, face), reject(sub(mid, ca), axis));
    }
    Ok(Band { faces, bottom, top, phi, origin: ca, axis, outward: if facing >= 0.0 { 1.0 } else { -1.0 }, ccw })
}

struct Ctx {
    n: usize,
    a: Vec<P3>,
    b: Vec<P3>,
    zb: Vec<f64>,
    zt: Vec<f64>,
    origin: P3,
    axis: P3,
    outward: f64,
    uvb: Vec<(Uv, Uv)>,
    uvt: Vec<(Uv, Uv)>,
    has_uv: bool,
    source: Vec<u32>,
    flip: bool,
}

impl Ctx {
    fn surf(&self, c: usize, z: f64) -> P3 {
        lerp(self.a[c], self.b[c], (z - self.zb[c]) / (self.zt[c] - self.zb[c]))
    }
    fn surf_u(&self, c: usize, u: f64, z: f64) -> P3 {
        lerp(self.surf(c, z), self.surf((c + 1) % self.n, z), u)
    }
    fn uv(&self, c: usize, u: f64, z: f64) -> Uv {
        let d = (c + 1) % self.n;
        let left = lerp_uv(self.uvb[c].0, self.uvt[c].0, (z - self.zb[c]) / (self.zt[c] - self.zb[c]));
        let right = lerp_uv(self.uvb[c].1, self.uvt[c].1, (z - self.zb[d]) / (self.zt[d] - self.zb[d]));
        lerp_uv(left, right, u)
    }
    fn normal(&self, p: P3) -> P3 {
        mul(unit(reject(sub(p, self.origin), self.axis)), self.outward)
    }
}

type Side = (u32, f64);

struct Out {
    base: usize,
    points: Vec<P3>,
    faces: Vec<Vec<u32>>,
    source: Vec<u32>,
    uvs: Vec<Vec<Uv>>,
}

impl Out {
    fn point(&mut self, p: P3) -> u32 {
        self.points.push(p);
        (self.base + self.points.len() - 1) as u32
    }

    /// A quad of strip c given counter-clockwise in (column, height); corners as (vertex, column fraction, height).
    fn quad(&mut self, ctx: &Ctx, c: usize, mut q: [(u32, f64, f64); 4]) {
        if ctx.flip {
            q.reverse();
        }
        self.faces.push(q.iter().map(|x| x.0).collect());
        self.source.push(ctx.source[c]);
        if ctx.has_uv {
            self.uvs.push(q.iter().map(|&(_, u, z)| ctx.uv(c, u, z)).collect());
        }
    }

    /// Fills strip c between its left and right sides (bottom to top, same first and last edge); the longer side has
    /// an even number of segments more, taken up by 3-to-1 transitions.
    fn fill(&mut self, ctx: &Ctx, c: usize, left: &[Side], right: &[Side]) {
        if left.len() <= right.len() {
            self.fill_core(ctx, c, (left, 0.0), (right, 1.0), false);
        } else {
            self.fill_core(ctx, c, (right, 1.0), (left, 0.0), true);
        }
    }

    fn fill_core(&mut self, ctx: &Ctx, c: usize, (short, su): (&[Side], f64), (long, lu): (&[Side], f64), mirrored: bool) {
        let (a, b) = (short.len() - 1, long.len() - 1);
        let t = (b - a) / 2;
        debug_assert!((b - a) % 2 == 0 && a >= t);
        let transitions: Vec<usize> = (0..t).map(|q| (2 * q + 1) * a / (2 * t)).collect();
        let emit = |out: &mut Out, mut q: [(u32, f64, f64); 4]| {
            if mirrored {
                q.reverse();
            }
            out.quad(ctx, c, q);
        };
        let mut r = 0;
        for l in 0..a {
            let (l0, l1) = ((short[l].0, su, short[l].1), (short[l + 1].0, su, short[l + 1].1));
            if transitions.contains(&l) {
                let z1 = (short[l].1 * 2.0 / 3.0 + short[l + 1].1 / 3.0 + long[r + 1].1) / 2.0;
                let z2 = (short[l].1 / 3.0 + short[l + 1].1 * 2.0 / 3.0 + long[r + 2].1) / 2.0;
                let m1 = (self.point(ctx.surf_u(c, 0.5, z1)), 0.5, z1);
                let m2 = (self.point(ctx.surf_u(c, 0.5, z2)), 0.5, z2);
                let rr = |i: usize| (long[r + i].0, lu, long[r + i].1);
                emit(self, [rr(0), rr(1), m1, l0]);
                emit(self, [rr(1), rr(2), m2, m1]);
                emit(self, [rr(2), rr(3), l1, m2]);
                emit(self, [m1, m2, l1, l0]);
                r += 3;
            } else {
                emit(self, [l0, (long[r].0, lu, long[r].1), (long[r + 1].0, lu, long[r + 1].1), l1]);
                r += 1;
            }
        }
    }
}

/// Plain rows per column between a ring and the grid: `base` plus or minus two per transition, at least `need`
/// segments on the shorter side of every strip.
fn plain_counts(phi: &[f64], k: usize, mut base: usize, rising: bool) -> Vec<usize> {
    let steps: Vec<usize> = phi.iter().map(|&f| 2 * (f * k as f64 / 2.0).round() as usize).collect();
    loop {
        let m: Vec<usize> = steps.iter().map(|&s| if rising { base + s } else { base - s.min(base) }).collect();
        let n = m.len();
        let fits = (0..n).all(|c| {
            let (lo, hi) = if rising {
                (m[c], if c + 1 < n { m[c + 1] } else { m[0] + k })
            } else {
                (if c + 1 < n { m[c + 1] } else { m[0] }, if c + 1 < n { m[c] } else { k + m[n - 1] })
            };
            lo >= 1 && hi >= lo && (hi - lo) % 2 == 0 && lo >= (hi - lo) / 2
        });
        if fits {
            return m;
        }
        base += 1;
    }
}

fn thread_band(p: &ThreadParams, rows: &[(f64, f64)], mesh: &Mesh, band: &Band, out: &mut Out) -> Result<(), String> {
    let n = band.bottom.len();
    let pos = |v: u32| mesh.points[v as usize];
    let height = |v: u32| dot(sub(pos(v), band.origin), band.axis);
    let a: Vec<P3> = band.bottom.iter().map(|&v| pos(v)).collect();
    let b: Vec<P3> = band.top.iter().map(|&v| pos(v)).collect();
    let zb: Vec<f64> = band.bottom.iter().map(|&v| height(v)).collect();
    let zt: Vec<f64> = band.top.iter().map(|&v| height(v)).collect();
    if (0..n).any(|c| zt[c] - zb[c] <= 0.0) {
        return Err("the band's rings overlap along its axis".into());
    }

    // The band face holding each ring edge: source of the strip's faces, and its corner uvs.
    let mut directed: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
    for &f in &band.faces {
        let face = mesh.faces[f];
        for i in 0..face.len() {
            directed.insert((face[i], face[(i + 1) % face.len()]), (f, i));
        }
    }
    let edge = |x: u32, y: u32| -> Result<(usize, usize, usize), String> {
        if let Some(&(f, i)) = directed.get(&(x, y)) {
            return Ok((f, i, (i + 1) % mesh.faces[f].len()));
        }
        directed.get(&(y, x)).map(|&(f, i)| (f, (i + 1) % mesh.faces[f].len(), i)).ok_or_else(|| NOT_A_TUBE.to_string())
    };
    let corner_uv = |f: usize, i: usize| -> Uv {
        mesh.uvs.map_or([0.0; 2], |uvs| {
            let uv = uvs[mesh.starts[f] + i];
            [f64::from(uv[0]), f64::from(uv[1])]
        })
    };
    let (mut uvb, mut uvt, mut source) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    for c in 0..n {
        let d = (c + 1) % n;
        let (fb, ib, jb) = edge(band.bottom[c], band.bottom[d])?;
        let (ft, it, jt) = edge(band.top[c], band.top[d])?;
        uvb.push((corner_uv(fb, ib), corner_uv(fb, jb)));
        uvt.push((corner_uv(ft, it), corner_uv(ft, jt)));
        source.push(fb as u32);
    }
    let flip = (if band.ccw { 1.0 } else { -1.0 }) != band.outward;
    let ctx = Ctx {
        n,
        a,
        b,
        zb,
        zt,
        origin: band.origin,
        axis: band.axis,
        outward: band.outward,
        uvb,
        uvt,
        has_uv: mesh.uvs.is_some(),
        source,
        flip,
    };

    let pitch = f64::from(p.pitch);
    let starts = p.starts.clamp(1, 16) as usize;
    let s = rows.len();
    let k = s * starts;
    let lead = pitch * starts as f64;
    let dz = pitch / s as f64;
    let rowz = |j: usize| (j / s) as f64 * pitch + rows[j % s].0 * pitch;
    let z0 = ctx.zb.iter().copied().fold(f64::MIN, f64::max) + dz + f64::from(p.margin_start.max(0.0));
    let room = (0..n).map(|c| ctx.zt[c] - lead * band.phi[c]).fold(f64::MAX, f64::min) - dz - f64::from(p.margin_end.max(0.0)) - z0;
    let too_short = || {
        format!(
            "the band is too short for this pitch: a thread needs about {:.3} of plain surface at each end (one turn's lead plus a row) \
             and at least two turns between; lengthen the band, or lower the pitch, starts or margins",
            lead + dz
        )
    };
    if room <= 0.0 {
        return Err(too_short());
    }
    let mut r = 0;
    while rowz(r + 1) <= room {
        r += 1;
        if r * n > 4_000_000 {
            return Err("the thread would have over four million faces: raise the pitch".into());
        }
    }
    let z_lo = z0 + lead;
    let z_hi = z0 + rowz(r) - lead * (1.0 - band.phi[n - 1]);
    if r < k + 1 || z_hi <= z_lo {
        return Err(too_short());
    }
    let w = (f64::from(p.runout.max(0.0)) * lead).max(1e-9 * lead);
    let fade = |z: f64| smoothstep((z - z_lo) / w) * smoothstep((z_hi - z) / w);
    let depth = f64::from(p.depth);
    let zg = |c: usize, j: usize| z0 + rowz(j) + lead * band.phi[c];

    let mut grid = vec![0u32; n * (r + 1)];
    for c in 0..n {
        for j in 0..=r {
            let z = zg(c, j);
            let h = rows[j % s].1;
            let surface = ctx.surf(c, z);
            let offset = depth * fade(z) * if p.raised != 0 { h } else { h - 1.0 };
            grid[c * (r + 1) + j] = out.point(add(surface, mul(ctx.normal(surface), offset)));
        }
    }
    let g = |c: usize, j: usize| (grid[c * (r + 1) + j], zg(c, j));
    for c in 0..n {
        let rows_here = if c + 1 < n { r } else { r - k };
        for j in 0..rows_here {
            let (l0, l1) = (g(c, j), g(c, j + 1));
            let (r0, r1) = if c + 1 < n { (g(c + 1, j), g(c + 1, j + 1)) } else { (g(0, j + k), g(0, j + k + 1)) };
            out.quad(&ctx, c, [(l0.0, 0.0, l0.1), (r0.0, 1.0, r0.1), (r1.0, 1.0, r1.1), (l1.0, 0.0, l1.1)]);
        }
    }

    let line = |out: &mut Out, c: usize, from: Side, to: Side, m: usize| -> Vec<Side> {
        let mut pts = vec![from];
        for q in 1..m {
            let z = from.1 + (to.1 - from.1) * q as f64 / m as f64;
            pts.push((out.point(ctx.surf(c, z)), z));
        }
        pts.push(to);
        pts
    };
    let base_bottom = (((z0 - ctx.zb[0]) / dz).round() as usize).max(1);
    let mb = plain_counts(&band.phi, k, base_bottom, true);
    let bottom_lines: Vec<Vec<Side>> = (0..n).map(|c| line(out, c, (band.bottom[c], ctx.zb[c]), g(c, 0), mb[c])).collect();
    for c in 0..n {
        if c + 1 < n {
            out.fill(&ctx, c, &bottom_lines[c], &bottom_lines[c + 1]);
        } else {
            let mut right = bottom_lines[0].clone();
            right.extend((1..=k).map(|j| g(0, j)));
            out.fill(&ctx, c, &bottom_lines[c], &right);
        }
    }
    let top_room = ctx.zt[0] - zg(0, r);
    let need = (band.phi.iter().map(|&f| 2 * (f * k as f64 / 2.0).round() as usize).max().unwrap_or(0)) + 1;
    let mt = plain_counts(&band.phi, k, ((top_room / dz).round() as usize).max(need), false);
    let top_lines: Vec<Vec<Side>> = (0..n).map(|c| line(out, c, g(c, r), (band.top[c], ctx.zt[c]), mt[c])).collect();
    for c in 0..n {
        if c + 1 < n {
            out.fill(&ctx, c, &top_lines[c], &top_lines[c + 1]);
        } else {
            let mut left: Vec<Side> = (r - k..r).map(|j| g(c, j)).collect();
            left.extend(top_lines[c].iter().copied());
            out.fill(&ctx, c, &left, &top_lines[0]);
        }
    }
    Ok(())
}

pub fn build(
    p: &ThreadParams,
    points: &[[f32; 3]],
    sizes: &[i32],
    corners: &[u32],
    uvs: Option<&[[f32; 2]]>,
    selected: Option<&[u8]>,
) -> Result<Thread, String> {
    if !(p.pitch > 0.0) || !p.depth.is_finite() {
        return Err("the pitch must be above zero".into());
    }
    let mut faces = Vec::with_capacity(sizes.len());
    let mut starts = Vec::with_capacity(sizes.len());
    let mut at = 0usize;
    for &size in sizes {
        let size = size.max(0) as usize;
        let face = corners.get(at..at + size).ok_or("face corners run past the corner list")?;
        if face.iter().any(|&v| v as usize >= points.len()) {
            return Err("a face corner names a vertex that does not exist".into());
        }
        faces.push(face);
        starts.push(at);
        at += size;
    }
    let mesh = Mesh { points: points.iter().map(|q| [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]).collect(), faces, starts, uvs };
    let picked = selected.filter(|s| s.len() == mesh.faces.len() && s.iter().any(|&x| x != 0));
    let region: Vec<bool> = match picked {
        Some(s) => s.iter().map(|&x| x != 0).collect(),
        None => mesh
            .faces
            .iter()
            .map(|f| {
                let n = newell(&mesh.points, f);
                let l = length(n);
                f.len() >= 3 && l > 0.0 && (n[2] / l).abs() < 0.35
            })
            .collect(),
    };
    if !region.iter().any(|&x| x) {
        return Err("no faces to thread: select the ring of faces around the tube".into());
    }
    let rows = profile_rows(p);
    let mut out = Out { base: mesh.points.len(), points: Vec::new(), faces: Vec::new(), source: Vec::new(), uvs: Vec::new() };
    let mut replaced = vec![false; mesh.faces.len()];
    let mut bands = 0;
    for comp in components(&mesh, &region) {
        let band = find_band(&mesh, comp, p.left_hand != 0)?;
        thread_band(p, &rows, &mesh, &band, &mut out)?;
        for &f in &band.faces {
            replaced[f] = true;
        }
        bands += 1;
    }

    let mut result = Thread { bands, ..Default::default() };
    let mut remap = vec![u32::MAX; mesh.points.len() + out.points.len()];
    let mut uv_index: HashMap<(u32, u32), u32> = HashMap::new();
    let mut take = |v: u32, result: &mut Thread| -> u32 {
        let slot = &mut remap[v as usize];
        if *slot == u32::MAX {
            *slot = result.points.len() as u32;
            let q = if (v as usize) < mesh.points.len() { mesh.points[v as usize] } else { out.points[v as usize - mesh.points.len()] };
            result.points.push([q[0] as f32, q[1] as f32, q[2] as f32]);
        }
        *slot
    };
    let mut take_uv = |uv: [f32; 2], result: &mut Thread| -> u32 {
        *uv_index.entry((uv[0].to_bits(), uv[1].to_bits())).or_insert_with(|| {
            result.uvs.push(uv);
            (result.uvs.len() - 1) as u32
        })
    };
    for (f, face) in mesh.faces.iter().enumerate() {
        if replaced[f] {
            continue;
        }
        result.sizes.push(face.len() as i32);
        result.source.push(f as u32);
        for (i, &v) in face.iter().enumerate() {
            let at = take(v, &mut result);
            result.corners.push(at);
            if let Some(uvs) = mesh.uvs {
                let uv = take_uv(uvs[mesh.starts[f] + i], &mut result);
                result.uv_corners.push(uv);
            }
        }
    }
    for (i, face) in out.faces.iter().enumerate() {
        result.sizes.push(face.len() as i32);
        result.source.push(out.source[i]);
        for (q, &v) in face.iter().enumerate() {
            let at = take(v, &mut result);
            result.corners.push(at);
            if mesh.uvs.is_some() {
                let uv = out.uvs[i][q];
                let at = take_uv([uv[0] as f32, uv[1] as f32], &mut result);
                result.uv_corners.push(at);
            }
        }
    }
    Ok(result)
}

#[repr(C)]
pub struct ThreadInput {
    pub points: *const f32,
    pub point_count: i32,
    pub sizes: *const i32,
    pub face_count: i32,
    pub corners: *const u32,
    pub corner_uvs: *const f32,
    pub selected: *const u8,
}

/// # Safety
/// `params` and `input` point at valid structs whose arrays hold the counts given. Free the result with
/// `mc_thread_free`. Null (and `mc_last_error`) when the faces are not a band that can be threaded.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_thread_build(params: *const ThreadParams, input: *const ThreadInput) -> *mut Thread {
    if params.is_null() || input.is_null() {
        crate::set_error("mc_thread_build: null argument");
        return std::ptr::null_mut();
    }
    let (p, input) = unsafe { (&*params, &*input) };
    let (np, nf) = (input.point_count.max(0) as usize, input.face_count.max(0) as usize);
    if (np > 0 && input.points.is_null()) || (nf > 0 && input.sizes.is_null()) {
        crate::set_error("mc_thread_build: null array");
        return std::ptr::null_mut();
    }
    let points: &[[f32; 3]] = if np == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.points.cast(), np) } };
    let sizes: &[i32] = if nf == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.sizes, nf) } };
    let total: usize = sizes.iter().map(|&s| s.max(0) as usize).sum();
    if total > 0 && input.corners.is_null() {
        crate::set_error("mc_thread_build: null corners");
        return std::ptr::null_mut();
    }
    let corners: &[u32] = if total == 0 { &[] } else { unsafe { std::slice::from_raw_parts(input.corners, total) } };
    let uvs: Option<&[[f32; 2]]> =
        if input.corner_uvs.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(input.corner_uvs.cast(), total) }) };
    let selected: Option<&[u8]> = if input.selected.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(input.selected, nf) }) };
    match build(p, points, sizes, corners, uvs, selected) {
        Ok(thread) => Box::into_raw(Box::new(thread)),
        Err(e) => {
            crate::set_error(&e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `thread` comes from `mc_thread_build`; the pointers stay valid until `mc_thread_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_thread_result(
    thread: *const Thread,
    point_count: *mut i32,
    points: *mut *const f32,
    face_count: *mut i32,
    sizes: *mut *const i32,
    corners: *mut *const u32,
    source: *mut *const u32,
    bands: *mut i32,
) {
    let t = unsafe { &*thread };
    unsafe {
        *point_count = t.points.len() as i32;
        *points = t.points.as_ptr().cast();
        *face_count = t.sizes.len() as i32;
        *sizes = t.sizes.as_ptr();
        *corners = t.corners.as_ptr();
        *source = t.source.as_ptr();
        *bands = t.bands;
    }
}

/// # Safety
/// `thread` comes from `mc_thread_build`; the pointers stay valid until `mc_thread_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_thread_uvs(thread: *const Thread, uv_count: *mut i32, uvs: *mut *const f32, uv_corners: *mut *const u32) {
    let t = unsafe { &*thread };
    unsafe {
        *uv_count = t.uvs.len() as i32;
        *uvs = t.uvs.as_ptr().cast();
        *uv_corners = t.uv_corners.as_ptr();
    }
}

/// # Safety
/// `thread` comes from `mc_thread_build` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_thread_free(thread: *mut Thread) {
    if !thread.is_null() {
        drop(unsafe { Box::from_raw(thread) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Shape {
        points: Vec<[f32; 3]>,
        sizes: Vec<i32>,
        corners: Vec<u32>,
        uvs: Vec<[f32; 2]>,
    }

    /// A Max-style cylinder about Z: `sides` around, `segs` rows, optional n-gon caps, faces counter-clockwise from
    /// outside (from inside when `inward`). `reversed` numbers the rings clockwise; `mirror` flips X (and the faces,
    /// so they still face out).
    fn cylinder(sides: usize, segs: usize, radius: f32, top_radius: f32, height: f32, caps: bool, inward: bool, reversed: bool, mirror: bool) -> Shape {
        let mut points = Vec::new();
        for row in 0..=segs {
            let t = row as f32 / segs as f32;
            let r = radius + (top_radius - radius) * t;
            for i in 0..sides {
                let a = TAU as f32 * i as f32 / sides as f32 * if reversed { -1.0 } else { 1.0 };
                let x = r * a.cos() * if mirror { -1.0 } else { 1.0 };
                points.push([x, r * a.sin(), height * t]);
            }
        }
        let at = |row: usize, i: usize| (row * sides + i % sides) as u32;
        let (mut sizes, mut corners, mut uvs) = (Vec::new(), Vec::new(), Vec::new());
        let outward_order = reversed != mirror;
        for row in 0..segs {
            for i in 0..sides {
                let mut q = [(at(row, i), i, row), (at(row, i + 1), i + 1, row), (at(row + 1, i + 1), i + 1, row + 1), (at(row + 1, i), i, row + 1)];
                if outward_order != inward {
                    q.reverse();
                }
                sizes.push(4);
                for (v, u, w) in q {
                    corners.push(v);
                    uvs.push([u as f32 / sides as f32, w as f32 / segs as f32]);
                }
            }
        }
        if caps {
            let mut bottom: Vec<u32> = (0..sides).rev().map(|i| at(0, i)).collect();
            let mut top: Vec<u32> = (0..sides).map(|i| at(segs, i)).collect();
            if outward_order {
                bottom.reverse();
                top.reverse();
            }
            for cap in [bottom, top] {
                sizes.push(sides as i32);
                for v in cap {
                    let q = points[v as usize];
                    corners.push(v);
                    uvs.push([0.5 + q[0] / (2.0 * radius), 0.5 + q[1] / (2.0 * radius)]);
                }
            }
        }
        Shape { points, sizes, corners, uvs }
    }

    fn run(shape: &Shape, p: &ThreadParams, selected: Option<&[u8]>) -> Result<Thread, String> {
        build(p, &shape.points, &shape.sizes, &shape.corners, Some(&shape.uvs), selected)
    }

    fn faces(t: &Thread) -> Vec<Vec<u32>> {
        let mut at = 0;
        t.sizes.iter().map(|&s| {
            let f = t.corners[at..at + s as usize].to_vec();
            at += s as usize;
            f
        }).collect()
    }

    /// Every edge used once each way (closed and consistently wound); no face of zero area.
    fn assert_closed(t: &Thread) {
        let mut directed: HashMap<(u32, u32), i32> = HashMap::new();
        let pts: Vec<P3> = t.points.iter().map(|q| [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]).collect();
        for f in faces(t) {
            assert!(length(newell(&pts, &f)) > 1e-12, "degenerate face {f:?}");
            for i in 0..f.len() {
                *directed.entry((f[i], f[(i + 1) % f.len()])).or_default() += 1;
            }
        }
        for (&(a, b), &n) in &directed {
            assert_eq!(n, 1, "edge {a}-{b} used {n} times the same way");
            assert_eq!(directed.get(&(b, a)), Some(&1), "edge {a}-{b} is open or wound the same way twice");
        }
    }

    fn radius(q: [f32; 3]) -> f64 {
        f64::from(q[0]).hypot(f64::from(q[1]))
    }

    /// How tightly the points' z - lead * angle / tau gather modulo the pitch (1 = all at one phase; the V root's two rows a
    /// quarter pitch apart give 0.71).
    fn gathering(points: &[[f32; 3]], lead: f64, pitch: f64) -> f64 {
        let (mut c, mut s) = (0.0, 0.0);
        for q in points {
            let a = f64::from(q[1]).atan2(f64::from(q[0])).rem_euclid(TAU);
            let phase = (f64::from(q[2]) - lead * a / TAU) / pitch * TAU;
            c += phase.cos();
            s += phase.sin();
        }
        (c * c + s * s).sqrt() / points.len() as f64
    }

    fn p(pitch: f32, depth: f32) -> ThreadParams {
        ThreadParams { pitch, depth, ..Default::default() }
    }

    #[test]
    fn cut_threads_sink_into_the_surface_and_raised_ones_stand_out() {
        let shape = cylinder(32, 1, 1.0, 1.0, 4.0, true, false, false, false);
        let cut = run(&shape, &p(0.2, 0.1), None).unwrap();
        let (lo, hi) = cut.points.iter().fold((f64::MAX, 0.0f64), |(lo, hi), &q| (lo.min(radius(q)), hi.max(radius(q))));
        assert!((lo - 0.9).abs() < 0.005 && (hi - 1.0).abs() < 1e-5, "cut {lo}..{hi}");
        let raised = run(&shape, &ThreadParams { raised: 1, ..p(0.2, 0.1) }, None).unwrap();
        let (lo, hi) = raised.points.iter().fold((f64::MAX, 0.0f64), |(lo, hi), &q| (lo.min(radius(q)), hi.max(radius(q))));
        assert!(lo > (PI / 32.0).cos() - 1e-5 && (hi - 1.1).abs() < 0.005, "raised {lo}..{hi}");
        assert_closed(&raised);
    }

    #[test]
    fn right_hand_threads_climb_counter_clockwise_whatever_the_ring_order() {
        for (reversed, mirror) in [(false, false), (true, false), (false, true), (true, true)] {
            let shape = cylinder(24, 2, 1.0, 1.0, 4.0, true, false, reversed, mirror);
            for left in [0, 1] {
                let t = run(&shape, &ThreadParams { left_hand: left, ..p(0.25, 0.1) }, None).unwrap();
                let crest: Vec<[f32; 3]> = t.points.iter().copied().filter(|&q| radius(q) < 0.905).collect();
                assert!(crest.len() > 100);
                let (right, wrong) = (gathering(&crest, 0.25, 0.25), gathering(&crest, -0.25, 0.25));
                let (right, wrong) = if left == 1 { (wrong, right) } else { (right, wrong) };
                assert!(right > 0.6 && wrong < 0.3, "reversed {reversed} mirror {mirror} left {left}: {right} vs {wrong}");
                assert_closed(&t);
            }
        }
    }

    #[test]
    fn a_bore_is_threaded_outward() {
        let shape = cylinder(24, 1, 1.0, 1.0, 3.0, false, true, false, false);
        let t = run(&shape, &p(0.2, 0.1), None).unwrap();
        let (lo, hi) = t.points.iter().fold((f64::MAX, 0.0f64), |(lo, hi), &q| (lo.min(radius(q)), hi.max(radius(q))));
        assert!(lo > (PI / 24.0).cos() - 1e-5 && (hi - 1.1).abs() < 0.005, "bore {lo}..{hi}");
        let pts: Vec<P3> = t.points.iter().map(|q| [f64::from(q[0]), f64::from(q[1]), f64::from(q[2])]).collect();
        for f in faces(&t) {
            let mid = mul(f.iter().fold([0.0; 3], |s, &v| add(s, pts[v as usize])), 0.25);
            assert!(dot(newell(&pts, &f), [mid[0], mid[1], 0.0]) < 0.0, "a bore's faces keep facing the axis");
        }
    }

    #[test]
    fn only_the_selected_band_is_threaded() {
        let shape = cylinder(16, 3, 1.0, 1.0, 6.0, true, false, false, false);
        let selected: Vec<u8> = (0..shape.sizes.len()).map(|f| u8::from((16..32).contains(&f))).collect();
        let t = run(&shape, &p(0.2, 0.08), Some(&selected)).unwrap();
        let fs = faces(&t);
        for (i, &s) in t.source.iter().enumerate() {
            if !(16..32).contains(&s) {
                for &v in &fs[i] {
                    assert!((radius(t.points[v as usize]) - 1.0).abs() < 1e-5, "untouched face {s} moved");
                }
            }
        }
        let threaded: Vec<f32> = t.points.iter().filter(|&&q| radius(q) < 0.95).map(|q| q[2]).collect();
        assert!(threaded.iter().all(|&z| z > 2.0 && z < 4.0), "the thread stays in the middle row");
        assert_closed(&t);
    }

    #[test]
    fn every_profile_hand_and_start_count_builds_closed_quads() {
        let shape = cylinder(12, 1, 1.0, 0.8, 6.0, true, false, false, false);
        for profile in 0..=4 {
            for starts in 1..=3 {
                for left in [0, 1] {
                    for support in [0.0, 0.01] {
                        let q = ThreadParams { profile, starts, left_hand: left, support, ..p(0.3, 0.12) };
                        let t = run(&shape, &q, None).unwrap_or_else(|e| panic!("profile {profile} starts {starts}: {e}"));
                        assert!(faces(&t).iter().all(|f| f.len() == 4 || f.len() == 12));
                        assert_closed(&t);
                    }
                }
            }
        }
    }

    #[test]
    fn uvs_follow_the_band_without_crossing_the_seam() {
        let shape = cylinder(20, 1, 1.0, 1.0, 4.0, true, false, false, false);
        let t = run(&shape, &p(0.2, 0.1), None).unwrap();
        assert_eq!(t.uv_corners.len(), t.corners.len());
        let mut at = 0;
        for &s in &t.sizes {
            let uv: Vec<[f32; 2]> = t.uv_corners[at..at + s as usize].iter().map(|&i| t.uvs[i as usize]).collect();
            at += s as usize;
            if s == 4 {
                let (lo, hi) = uv.iter().fold((f32::MAX, f32::MIN), |(lo, hi), q| (lo.min(q[0]), hi.max(q[0])));
                assert!(hi - lo < 0.2 && uv.iter().all(|q| (-1e-5..=1.0 + 1e-5).contains(&q[1])), "{uv:?}");
            }
        }
    }

    #[test]
    fn what_cannot_be_threaded_says_why() {
        let shape = cylinder(16, 1, 1.0, 1.0, 4.0, true, false, false, false);
        let caps: Vec<u8> = (0..shape.sizes.len()).map(|f| u8::from(f >= 16)).collect();
        assert!(run(&shape, &p(0.2, 0.1), Some(&caps)).unwrap_err().contains("tube"));
        assert!(run(&shape, &p(1.5, 0.1), None).unwrap_err().contains("too short"));
    }
}
