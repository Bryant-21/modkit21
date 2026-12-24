//! The cage the wrap follows: the input's faces that have area in UV (a Cylinder's caps have none), smoothed
//! like a subdivision cage, then looked up by UV. u runs around the cage with period 1, v along it; a Max
//! Cylinder's sides run u -0.083..0.917 (the seam wraps) and v 0..1 bottom to top.

use std::collections::HashMap;

use super::bvh::{Bvh, closest_on_triangle};
use super::v3::*;

pub struct Polys {
    pub points: Vec<V3>,
    pub faces: Vec<Vec<u32>>,
    pub uvs: Vec<Vec<[f64; 2]>>,
}

#[derive(Clone, Copy)]
pub struct Sample {
    pub p: V3,
    pub n: V3,
    /// Change of position per unit of u and of v.
    pub pu: V3,
    pub pv: V3,
}

pub struct Cage {
    pub bvh: Bvh,
    normals: Vec<V3>,
    tri_uv: Vec<[[f64; 2]; 3]>,
    tri_jac: Vec<(V3, V3)>,
    grid: Vec<Vec<u32>>,
    nu: usize,
    nv: usize,
    pub v_min: f64,
    pub v_max: f64,
    /// Average world length of one unit of u (the girth) and of v (the length).
    pub lu: f64,
    pub lv: f64,
}

fn uv_area(uv: &[[f64; 2]]) -> f64 {
    let mut a = 0.0;
    for i in 0..uv.len() {
        let (p, q) = (uv[i], uv[(i + 1) % uv.len()]);
        a += p[0] * q[1] - q[0] * p[1];
    }
    a * 0.5
}

impl Cage {
    pub fn new(input: Polys, smoothing: u32) -> Result<Self, String> {
        // Side faces only; each face's u made continuous (a seam given as 0.95 -> 0.02 becomes 0.95 -> 1.02).
        let mut faces = Vec::new();
        let mut uvs = Vec::new();
        for (face, uv) in input.faces.iter().zip(&input.uvs) {
            if face.len() < 3 || uv.len() != face.len() {
                continue;
            }
            let u0 = uv[0][0];
            let uv: Vec<[f64; 2]> = uv.iter().map(|&[u, v]| [u0 + (u - u0) - (u - u0).round(), v]).collect();
            if uv_area(&uv).abs() > 1e-9 {
                faces.push(face.clone());
                uvs.push(uv);
            }
        }
        if faces.is_empty() {
            return Err("the cage has no UVs to wrap along: use a Cylinder, or unwrap the cage cylindrically (u around, v along)".into());
        }
        let mut remap = vec![u32::MAX; input.points.len()];
        let mut points = Vec::new();
        for face in &mut faces {
            for c in face.iter_mut() {
                let slot = &mut remap[*c as usize];
                if *slot == u32::MAX {
                    *slot = points.len() as u32;
                    points.push(input.points[*c as usize]);
                }
                *c = *slot;
            }
        }
        for _ in 0..smoothing.min(4) {
            (points, faces, uvs) = subdivide(&points, &faces, &uvs);
        }

        let mut tris = Vec::new();
        let mut tri_uv = Vec::new();
        for (face, uv) in faces.iter().zip(&uvs) {
            for i in 1..face.len() - 1 {
                tris.push([face[0], face[i], face[i + 1]]);
                tri_uv.push([uv[0], uv[i], uv[i + 1]]);
            }
        }
        let mut normals = vec![[0.0; 3]; points.len()];
        let mut tri_jac = Vec::with_capacity(tris.len());
        let (mut lu, mut lv, mut area_sum) = (0.0, 0.0, 0.0);
        for (t, uv) in tris.iter().zip(&tri_uv) {
            let [a, b, c] = [points[t[0] as usize], points[t[1] as usize], points[t[2] as usize]];
            let (e1, e2) = (sub(b, a), sub(c, a));
            let n = cross(e1, e2);
            for &k in t {
                normals[k as usize] = add(normals[k as usize], n);
            }
            let (d1, d2) = ([uv[1][0] - uv[0][0], uv[1][1] - uv[0][1]], [uv[2][0] - uv[0][0], uv[2][1] - uv[0][1]]);
            let det = d1[0] * d2[1] - d2[0] * d1[1];
            let jac = if det.abs() > 1e-14 {
                (scale(sub(scale(e1, d2[1]), scale(e2, d1[1])), 1.0 / det), scale(sub(scale(e2, d1[0]), scale(e1, d2[0])), 1.0 / det))
            } else {
                ([0.0; 3], [0.0; 3])
            };
            let area = length(n) * 0.5;
            lu += length(jac.0) * area;
            lv += length(jac.1) * area;
            area_sum += area;
            tri_jac.push(jac);
        }
        let normals = normals.into_iter().map(normalize).collect();
        let v_min = tri_uv.iter().flatten().map(|uv| uv[1]).fold(f64::INFINITY, f64::min);
        let v_max = tri_uv.iter().flatten().map(|uv| uv[1]).fold(f64::NEG_INFINITY, f64::max);
        let side = ((tris.len() as f64).sqrt() * 1.5).clamp(4.0, 256.0) as usize;
        let mut cage = Self {
            bvh: Bvh::new(points, tris),
            normals,
            tri_uv,
            tri_jac,
            grid: vec![Vec::new(); side * side],
            nu: side,
            nv: side,
            v_min,
            v_max: v_max.max(v_min + 1e-6),
            lu: if area_sum > 0.0 { lu / area_sum } else { 1.0 },
            lv: if area_sum > 0.0 { lv / area_sum } else { 1.0 },
        };
        for t in 0..cage.tri_uv.len() {
            let uv = cage.tri_uv[t];
            let (u_lo, u_hi) = (uv.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min), uv.iter().map(|c| c[0]).fold(f64::NEG_INFINITY, f64::max));
            let (v_lo, v_hi) = (uv.iter().map(|c| c[1]).fold(f64::INFINITY, f64::min), uv.iter().map(|c| c[1]).fold(f64::NEG_INFINITY, f64::max));
            let (r0, r1) = (cage.row(v_lo), cage.row(v_hi));
            let (c0, c1) = ((u_lo * side as f64).floor() as i64, (u_hi * side as f64).floor() as i64);
            for r in r0..=r1 {
                for c in c0..=c1.min(c0 + side as i64 - 1) {
                    let col = c.rem_euclid(side as i64) as usize;
                    cage.grid[r * side + col].push(t as u32);
                }
            }
        }
        Ok(cage)
    }

    fn row(&self, v: f64) -> usize {
        (((v - self.v_min) / (self.v_max - self.v_min) * self.nv as f64).floor().max(0.0) as usize).min(self.nv - 1)
    }

    fn locate(&self, u: f64, v: f64) -> (usize, [f64; 3]) {
        let u0 = u.rem_euclid(1.0);
        let col = ((u0 * self.nu as f64) as usize).min(self.nu - 1);
        let row = self.row(v);
        let mut best = (0usize, [1.0, 0.0, 0.0], f64::INFINITY);
        for ring in 0..=self.nu.max(self.nv) as i64 {
            for dr in -ring..=ring {
                for dc in -ring..=ring {
                    if dr.abs() != ring && dc.abs() != ring {
                        continue;
                    }
                    let r = row as i64 + dr;
                    if r < 0 || r >= self.nv as i64 {
                        continue;
                    }
                    let c = (col as i64 + dc).rem_euclid(self.nu as i64) as usize;
                    for &t in &self.grid[r as usize * self.nu + c] {
                        let uv = self.tri_uv[t as usize];
                        let centre = (uv[0][0] + uv[1][0] + uv[2][0]) / 3.0;
                        let q = [u0 + (centre - u0).round(), v, 0.0];
                        let corner = |k: usize| [uv[k][0], uv[k][1], 0.0];
                        let (hit, bary) = closest_on_triangle(q, corner(0), corner(1), corner(2));
                        let d = length(sub(hit, q));
                        if d < best.2 {
                            best = (t as usize, bary, d);
                        }
                    }
                }
            }
            if best.2 < 1e-9 || (best.2.is_finite() && ring >= 1) {
                break;
            }
        }
        (best.0, best.1)
    }

    fn sample_at(&self, t: usize, bary: [f64; 3]) -> Sample {
        let tri = self.bvh.tris[t];
        let mut p = [0.0; 3];
        let mut n = [0.0; 3];
        for k in 0..3 {
            p = add(p, scale(self.bvh.points[tri[k] as usize], bary[k]));
            n = add(n, scale(self.normals[tri[k] as usize], bary[k]));
        }
        let (pu, pv) = self.tri_jac[t];
        Sample { p, n: normalize(n), pu, pv }
    }

    /// The cage surface at (u, v); past either end of v it carries on straight along the end's v direction.
    pub fn eval(&self, u: f64, v: f64) -> Sample {
        let vb = v.clamp(self.v_min, self.v_max);
        let (t, bary) = self.locate(u, vb);
        let mut s = self.sample_at(t, bary);
        s.p = add(s.p, scale(s.pv, v - vb));
        s
    }

    pub fn uv_of(&self, p: V3) -> Option<[f64; 2]> {
        let hit = self.bvh.closest(p)?;
        let uv = self.tri_uv[hit.tri];
        Some([0, 1].map(|a| (0..3).map(|k| uv[k][a] * hit.bary[k]).sum()))
    }

    /// Cage vertices moved onto `surface` (nearest hit along each vertex normal, either way) plus `offset` along
    /// the normal; vertices whose line misses the surface stay put.
    pub fn snapped(mut self, surface: &Bvh, offset: f64) -> Self {
        let reach = {
            let pts = &self.bvh.points;
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for p in pts.iter().chain(&surface.points) {
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            length(sub(hi, lo)).max(1e-6)
        };
        let points: Vec<V3> = self
            .bvh
            .points
            .iter()
            .zip(&self.normals)
            .map(|(&p, &n)| match surface.ray_both(p, n, reach) {
                Some(hit) => add(hit.point, scale(n, offset)),
                None => p,
            })
            .collect();
        let tris = std::mem::take(&mut self.bvh.tris);
        let mut normals = vec![[0.0; 3]; points.len()];
        for (t, (jac, uv)) in tris.iter().zip(self.tri_jac.iter_mut().zip(&self.tri_uv)) {
            let [a, b, c] = [points[t[0] as usize], points[t[1] as usize], points[t[2] as usize]];
            let (e1, e2) = (sub(b, a), sub(c, a));
            let n = cross(e1, e2);
            for &k in t {
                normals[k as usize] = add(normals[k as usize], n);
            }
            let (d1, d2) = ([uv[1][0] - uv[0][0], uv[1][1] - uv[0][1]], [uv[2][0] - uv[0][0], uv[2][1] - uv[0][1]]);
            let det = d1[0] * d2[1] - d2[0] * d1[1];
            if det.abs() > 1e-14 {
                *jac = (scale(sub(scale(e1, d2[1]), scale(e2, d1[1])), 1.0 / det), scale(sub(scale(e2, d1[0]), scale(e1, d2[0])), 1.0 / det));
            }
        }
        // Keep the snapped normal's side: a vertex whose neighbours all landed on one point keeps its old normal.
        self.normals = normals.into_iter().zip(&self.normals).map(|(n, &old)| if length(n) > 1e-12 { normalize(n) } else { old }).collect();
        self.bvh = Bvh::new(points, tris);
        self
    }
}

/// One Catmull-Clark step. Open edges follow the boundary rules (edge = midpoint, vertex = 1/8, 6/8, 1/8);
/// UVs are interpolated linearly per face corner, so seams stay where they are.
fn subdivide(points: &[V3], faces: &[Vec<u32>], uvs: &[Vec<[f64; 2]>]) -> (Vec<V3>, Vec<Vec<u32>>, Vec<Vec<[f64; 2]>>) {
    let mut edge_of: HashMap<(u32, u32), usize> = HashMap::new();
    let mut edges: Vec<(u32, u32)> = Vec::new();
    let mut edge_faces: Vec<Vec<usize>> = Vec::new();
    for (f, face) in faces.iter().enumerate() {
        for i in 0..face.len() {
            let (a, b) = (face[i], face[(i + 1) % face.len()]);
            let key = (a.min(b), a.max(b));
            let e = *edge_of.entry(key).or_insert_with(|| {
                edges.push(key);
                edge_faces.push(Vec::new());
                edges.len() - 1
            });
            edge_faces[e].push(f);
        }
    }
    let face_points: Vec<V3> = faces.iter().map(|face| scale(face.iter().fold([0.0; 3], |s, &c| add(s, points[c as usize])), 1.0 / face.len() as f64)).collect();
    let edge_points: Vec<V3> = edges
        .iter()
        .zip(&edge_faces)
        .map(|(&(a, b), fs)| {
            let mid = add(points[a as usize], points[b as usize]);
            if fs.len() == 2 { scale(add(mid, add(face_points[fs[0]], face_points[fs[1]])), 0.25) } else { scale(mid, 0.5) }
        })
        .collect();
    let mut vert_faces = vec![Vec::new(); points.len()];
    for (f, face) in faces.iter().enumerate() {
        for &c in face {
            vert_faces[c as usize].push(f);
        }
    }
    let mut vert_edges = vec![Vec::new(); points.len()];
    for (e, &(a, b)) in edges.iter().enumerate() {
        vert_edges[a as usize].push(e);
        vert_edges[b as usize].push(e);
    }
    let vertex_points: Vec<V3> = (0..points.len())
        .map(|v| {
            let p = points[v];
            let open: Vec<usize> = vert_edges[v].iter().copied().filter(|&e| edge_faces[e].len() != 2).collect();
            let other = |e: usize| {
                let (a, b) = edges[e];
                points[if a as usize == v { b } else { a } as usize]
            };
            if open.len() == 2 {
                return scale(add(scale(p, 6.0), add(other(open[0]), other(open[1]))), 0.125);
            }
            let n = vert_edges[v].len() as f64;
            if !open.is_empty() || n < 3.0 || vert_faces[v].is_empty() {
                return p;
            }
            let q = scale(vert_faces[v].iter().fold([0.0; 3], |s, &f| add(s, face_points[f])), 1.0 / vert_faces[v].len() as f64);
            let r = scale(vert_edges[v].iter().fold([0.0; 3], |s, &e| add(s, lerp(p, other(e), 0.5))), 1.0 / n);
            scale(add(add(q, scale(r, 2.0)), scale(p, n - 3.0)), 1.0 / n)
        })
        .collect();
    let (nv, ne) = (points.len() as u32, edges.len() as u32);
    let mut out_points = vertex_points;
    out_points.extend(edge_points);
    out_points.extend(face_points);
    let mut out_faces = Vec::new();
    let mut out_uvs = Vec::new();
    for (f, (face, uv)) in faces.iter().zip(uvs).enumerate() {
        let n = face.len();
        let edge = |i: usize| {
            let (a, b) = (face[i % n], face[(i + 1) % n]);
            edge_of[&(a.min(b), a.max(b))] as u32
        };
        let centre_uv = uv.iter().fold([0.0, 0.0], |s, c| [s[0] + c[0] / n as f64, s[1] + c[1] / n as f64]);
        let mid = |i: usize, j: usize| [(uv[i][0] + uv[j][0]) * 0.5, (uv[i][1] + uv[j][1]) * 0.5];
        for i in 0..n {
            let prev = (i + n - 1) % n;
            out_faces.push(vec![face[i], nv + edge(i), nv + ne + f as u32, nv + edge(prev)]);
            out_uvs.push(vec![uv[i], mid(i, (i + 1) % n), centre_uv, mid(prev, i)]);
        }
    }
    (out_points, out_faces, out_uvs)
}
