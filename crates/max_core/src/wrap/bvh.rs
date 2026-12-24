//! Triangle bounding-volume tree: closest point and ray hits on a collider, a snap surface or the cage.

use super::v3::*;

pub struct Hit {
    pub tri: usize,
    pub point: V3,
    pub bary: [f64; 3],
    pub distance: f64,
}

struct Node {
    lo: V3,
    hi: V3,
    /// Leaf: triangles `start..start + count` of `order`; inner: children at `start` and `start + 1`.
    start: usize,
    count: usize,
}

pub struct Bvh {
    pub points: Vec<V3>,
    pub tris: Vec<[u32; 3]>,
    nodes: Vec<Node>,
    order: Vec<usize>,
}

const LEAF: usize = 4;

impl Bvh {
    pub fn new(points: Vec<V3>, tris: Vec<[u32; 3]>) -> Self {
        let centres: Vec<V3> = tris.iter().map(|t| scale(add(add(points[t[0] as usize], points[t[1] as usize]), points[t[2] as usize]), 1.0 / 3.0)).collect();
        let mut bvh = Self { points, tris, nodes: Vec::new(), order: (0..centres.len()).collect() };
        if !bvh.tris.is_empty() {
            bvh.nodes.push(Node { lo: [0.0; 3], hi: [0.0; 3], start: 0, count: bvh.tris.len() });
            bvh.split(0, &centres);
        }
        bvh
    }

    fn bounds(&self, start: usize, count: usize) -> (V3, V3) {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for &t in &self.order[start..start + count] {
            for &c in &self.tris[t] {
                let p = self.points[c as usize];
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
        }
        (lo, hi)
    }

    fn split(&mut self, node: usize, centres: &[V3]) {
        let (start, count) = (self.nodes[node].start, self.nodes[node].count);
        let (lo, hi) = self.bounds(start, count);
        self.nodes[node].lo = lo;
        self.nodes[node].hi = hi;
        if count <= LEAF {
            return;
        }
        let ext = sub(hi, lo);
        let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] { 0 } else if ext[1] >= ext[2] { 1 } else { 2 };
        let slice = &mut self.order[start..start + count];
        let mid = count / 2;
        slice.select_nth_unstable_by(mid, |&a, &b| centres[a][axis].total_cmp(&centres[b][axis]));
        let first = self.nodes.len();
        self.nodes.push(Node { lo, hi, start, count: mid });
        self.nodes.push(Node { lo, hi, start: start + mid, count: count - mid });
        self.nodes[node].start = first;
        self.nodes[node].count = 0;
        self.split(first, centres);
        self.split(first + 1, centres);
    }

    fn corners(&self, t: usize) -> [V3; 3] {
        let c = self.tris[t];
        [self.points[c[0] as usize], self.points[c[1] as usize], self.points[c[2] as usize]]
    }

    pub fn closest(&self, p: V3) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        let mut stack = vec![0usize];
        while let Some(n) = stack.pop() {
            let Some(node) = self.nodes.get(n) else { break };
            let limit = best.as_ref().map_or(f64::INFINITY, |b| b.distance);
            if box_distance(node.lo, node.hi, p) > limit {
                continue;
            }
            if node.count == 0 {
                stack.push(node.start);
                stack.push(node.start + 1);
                continue;
            }
            for &t in &self.order[node.start..node.start + node.count] {
                let [a, b, c] = self.corners(t);
                let (q, bary) = closest_on_triangle(p, a, b, c);
                let d = length(sub(q, p));
                if d < best.as_ref().map_or(f64::INFINITY, |b| b.distance) {
                    best = Some(Hit { tri: t, point: q, bary, distance: d });
                }
            }
        }
        best
    }

    pub fn ray_both(&self, origin: V3, dir: V3, reach: f64) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        let mut stack = vec![0usize];
        while let Some(n) = stack.pop() {
            let Some(node) = self.nodes.get(n) else { break };
            let limit = best.as_ref().map_or(reach, |b| b.distance);
            if !line_hits_box(node.lo, node.hi, origin, dir, limit) {
                continue;
            }
            if node.count == 0 {
                stack.push(node.start);
                stack.push(node.start + 1);
                continue;
            }
            for &t in &self.order[node.start..node.start + node.count] {
                let [a, b, c] = self.corners(t);
                if let Some((s, bary)) = line_triangle(origin, dir, a, b, c) {
                    if s.abs() < best.as_ref().map_or(reach, |b| b.distance) {
                        best = Some(Hit { tri: t, point: add(origin, scale(dir, s)), bary, distance: s.abs() });
                    }
                }
            }
        }
        best
    }
}

fn box_distance(lo: V3, hi: V3, p: V3) -> f64 {
    let mut d2 = 0.0;
    for a in 0..3 {
        let e = (lo[a] - p[a]).max(p[a] - hi[a]).max(0.0);
        d2 += e * e;
    }
    d2.sqrt()
}

fn line_hits_box(lo: V3, hi: V3, origin: V3, dir: V3, reach: f64) -> bool {
    let (mut t0, mut t1) = (-reach, reach);
    for a in 0..3 {
        if dir[a].abs() < 1e-12 {
            if origin[a] < lo[a] || origin[a] > hi[a] {
                return false;
            }
            continue;
        }
        let (mut near, mut far) = ((lo[a] - origin[a]) / dir[a], (hi[a] - origin[a]) / dir[a]);
        if near > far {
            std::mem::swap(&mut near, &mut far);
        }
        t0 = t0.max(near);
        t1 = t1.min(far);
        if t0 > t1 {
            return false;
        }
    }
    true
}

/// Signed distance along `dir` (unit) to the triangle's plane where the line crosses it inside the triangle.
fn line_triangle(origin: V3, dir: V3, a: V3, b: V3, c: V3) -> Option<(f64, [f64; 3])> {
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let h = cross(dir, e2);
    let det = dot(e1, h);
    if det.abs() < 1e-14 {
        return None;
    }
    let f = 1.0 / det;
    let s = sub(origin, a);
    let u = f * dot(s, h);
    if !(-1e-9..=1.0 + 1e-9).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = f * dot(dir, q);
    if v < -1e-9 || u + v > 1.0 + 1e-9 {
        return None;
    }
    Some((f * dot(e2, q), [1.0 - u - v, u, v]))
}

/// Closest point of triangle abc to p, with its corner weights (Ericson, Real-Time Collision Detection 5.1.5).
pub fn closest_on_triangle(p: V3, a: V3, b: V3, c: V3) -> (V3, [f64; 3]) {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (add(a, scale(ab, v)), [1.0 - v, v, 0.0]);
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (add(a, scale(ac, w)), [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (add(b, scale(sub(c, b), w)), [0.0, 1.0 - w, w]);
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    (add(a, add(scale(ab, v), scale(ac, w))), [1.0 - v - w, v, w])
}
