//! Gravity droop: the resting shape of a cable of fixed length hung between two supports.
//!
//! The cable is `SEGMENTS` equal segments. Per unit weight its energy is the height it hangs at, plus bending
//! (beta / 2) |p[i-1] - 2 p[i] + p[i+1]|^2 with beta = l^3 / h^4 (h the segment length, l the bending length
//! (EI / w)^(1/3)), plus a stiff penalty on each segment's stretch. A span much longer than l hangs like a chain
//! (catenary); a shorter one keeps its shape like a hose. A support with a direction clamps the end through a fixed
//! ghost point one segment behind it, which only bending feels: a chain ignores directions.
//!
//! Newton steps with Levenberg-Marquardt damping minimise it from a sagging parabola of the right length. The
//! Hessian is banded (bending couples points two apart) and kept positive definite (a segment's sideways stiffness
//! only counts while it is stretched), so each step is a banded Cholesky solve, and every accepted step lowers the
//! energy: the cable settles into the hang below its supports instead of snapping up into an arch. A last exact
//! projection takes out the penalty's tiny stretch.

use crate::wrap::v3::*;

pub struct Span {
    pub a: V3,
    pub b: V3,
    /// Unit direction the cable leaves `a` in, if the support has one.
    pub da: Option<V3>,
    /// Unit direction the cable leaves `b` in, back toward `a`.
    pub db: Option<V3>,
}

pub const SEGMENTS: usize = 64;

type M3 = [[f64; 3]; 3];

/// Points from `a` to `b` (both included) of a cable `total` long; straight when it is no longer than the chord.
pub fn hang(span: &Span, total: f64, gravity: V3, bend_length: f64) -> Vec<V3> {
    let n = SEGMENTS;
    let distance = length(sub(span.b, span.a));
    if distance < 1e-9 || total <= distance * (1.0 + 1e-6) {
        return (0..=n).map(|i| lerp(span.a, span.b, i as f64 / n as f64)).collect();
    }
    let mut pts = initial(span, total, gravity, n);
    let h = total / n as f64;
    let problem = Problem {
        h,
        gravity,
        beta: if bend_length > 0.0 { bend_length.powi(3) / h.powi(4) } else { 0.0 },
        mu: 1e5 * n as f64 / h,
        ghost_a: span.da.map(|d| sub(span.a, scale(d, h))),
        ghost_b: span.db.map(|d| sub(span.b, scale(d, h))),
    };
    problem.minimise(&mut pts);
    project_lengths(&mut pts, h);
    pts
}

/// A parabola in the plane of the chord and gravity, as deep as the length needs.
fn initial(span: &Span, total: f64, gravity: V3, n: usize) -> Vec<V3> {
    let along = normalize(sub(span.b, span.a));
    let mut down = sub(gravity, scale(along, dot(gravity, along)));
    if length(down) < 1e-6 {
        // Hanging straight down: bulge toward whichever end direction leans off the chord, else any side.
        let lean = span.da.or(span.db).map(|d| sub(d, scale(along, dot(d, along)))).filter(|d| length(*d) > 1e-6);
        down = lean.unwrap_or_else(|| cross(along, if along[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    }
    let down = normalize(down);
    let shape = |sag: f64| -> Vec<V3> {
        (0..=n)
            .map(|i| {
                let t = i as f64 / n as f64;
                add(lerp(span.a, span.b, t), scale(down, 4.0 * sag * t * (1.0 - t)))
            })
            .collect()
    };
    let polyline = |p: &[V3]| p.windows(2).map(|w| length(sub(w[1], w[0]))).sum::<f64>();
    let (mut lo, mut hi) = (0.0, total);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if polyline(&shape(mid)) < total { lo = mid } else { hi = mid }
    }
    shape(0.5 * (lo + hi))
}

/// Lower band of a symmetric matrix over the free points' coordinates (3 per point).
struct Band {
    size: usize,
    width: usize,
    a: Vec<f64>,
}

impl Band {
    fn new(size: usize, width: usize) -> Self {
        Self { size, width, a: vec![0.0; size * (width + 1)] }
    }
    fn index(&self, r: usize, c: usize) -> usize {
        debug_assert!(c <= r && r - c <= self.width);
        r * (self.width + 1) + c + self.width - r
    }
    fn get(&self, r: usize, c: usize) -> f64 {
        self.a[self.index(r, c)]
    }
    fn add(&mut self, r: usize, c: usize, x: f64) {
        let i = self.index(r, c);
        self.a[i] += x;
    }
    /// Adds `m` at point block (v, w) and, off the diagonal, its transpose at (w, v).
    fn block(&mut self, v: usize, w: usize, m: M3) {
        for i in 0..3 {
            for j in 0..3 {
                let (r, c) = (3 * v + i, 3 * w + j);
                if r >= c {
                    self.add(r, c, m[i][j]);
                } else if v != w {
                    self.add(c, r, m[i][j]);
                }
            }
        }
    }
    /// Solves (A + damping I) x = b in place by banded Cholesky; false when that is not positive definite.
    fn solve(&self, damping: f64, b: &mut [f64]) -> bool {
        let (n, p) = (self.size, self.width);
        let mut l = Band { size: n, width: p, a: self.a.clone() };
        for i in 0..n {
            l.add(i, i, damping);
        }
        for i in 0..n {
            for j in i.saturating_sub(p)..=i {
                let mut sum = l.get(i, j);
                for k in i.saturating_sub(p)..j {
                    sum -= l.get(i, k) * l.get(j, k);
                }
                let at = l.index(i, j);
                if i == j {
                    if sum <= 0.0 || !sum.is_finite() {
                        return false;
                    }
                    l.a[at] = sum.sqrt();
                } else {
                    l.a[at] = sum / l.get(j, j);
                }
            }
        }
        for i in 0..n {
            let mut s = b[i];
            for k in i.saturating_sub(p)..i {
                s -= l.get(i, k) * b[k];
            }
            b[i] = s / l.get(i, i);
        }
        for i in (0..n).rev() {
            let mut s = b[i];
            for k in i + 1..(i + p + 1).min(n) {
                s -= l.get(k, i) * b[k];
            }
            b[i] = s / l.get(i, i);
        }
        true
    }
}

fn outer(u: V3, s: f64) -> M3 {
    let mut m = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = s * u[i] * u[j];
        }
    }
    m
}

fn diagonal(s: f64) -> M3 {
    [[s, 0.0, 0.0], [0.0, s, 0.0], [0.0, 0.0, s]]
}

fn combine(a: M3, b: M3, s: f64) -> M3 {
    let mut m = a;
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] += s * b[i][j];
        }
    }
    m
}

/// A point of the cable or a ghost: `Ghost(true)` behind `a`, `Ghost(false)` past `b`.
#[derive(Clone, Copy)]
enum Node {
    Point(usize),
    Ghost(bool),
}

struct Problem {
    h: f64,
    gravity: V3,
    beta: f64,
    mu: f64,
    ghost_a: Option<V3>,
    ghost_b: Option<V3>,
}

impl Problem {
    /// The bending triples, weighted 1, -2, 1.
    fn triples(&self, n: usize) -> Vec<[Node; 3]> {
        let mut t = Vec::with_capacity(n + 1);
        if self.ghost_a.is_some() {
            t.push([Node::Ghost(true), Node::Point(0), Node::Point(1)]);
        }
        t.extend((1..n).map(|i| [Node::Point(i - 1), Node::Point(i), Node::Point(i + 1)]));
        if self.ghost_b.is_some() {
            t.push([Node::Point(n - 1), Node::Point(n), Node::Ghost(false)]);
        }
        t
    }

    fn at(&self, pts: &[V3], node: Node) -> V3 {
        match node {
            Node::Point(i) => pts[i],
            Node::Ghost(true) => self.ghost_a.unwrap_or(pts[0]),
            Node::Ghost(false) => self.ghost_b.unwrap_or(pts[pts.len() - 1]),
        }
    }

    fn bend(&self, pts: &[V3], t: &[Node; 3]) -> V3 {
        add(sub(self.at(pts, t[0]), scale(self.at(pts, t[1]), 2.0)), self.at(pts, t[2]))
    }

    fn energy(&self, pts: &[V3]) -> f64 {
        let n = pts.len() - 1;
        let mut e: f64 = pts[1..n].iter().map(|p| -dot(self.gravity, *p)).sum();
        if self.beta > 0.0 {
            for t in self.triples(n) {
                let r = self.bend(pts, &t);
                e += 0.5 * self.beta * dot(r, r);
            }
        }
        for k in 0..n {
            let c = length(sub(pts[k + 1], pts[k])) - self.h;
            e += 0.5 * self.mu * c * c;
        }
        e
    }

    fn minimise(&self, pts: &mut [V3]) {
        let n = pts.len() - 1;
        let size = 3 * (n - 1);
        // Free points 1..n-1 are unknowns 0..n-2.
        let var = |node: Node| match node {
            Node::Point(i) if i >= 1 && i < n => Some(i - 1),
            _ => None,
        };
        let triples = self.triples(n);
        let mut damping = 1.0 / self.h;
        let mut energy = self.energy(pts);
        for _ in 0..200 {
            let mut hess = Band::new(size, 3 * 2 + 2);
            let mut grad = vec![0.0; size];
            for v in 0..n - 1 {
                for c in 0..3 {
                    grad[3 * v + c] -= self.gravity[c];
                }
            }
            if self.beta > 0.0 {
                let w = [1.0, -2.0, 1.0];
                for t in &triples {
                    let r = self.bend(pts, t);
                    for a in 0..3 {
                        let Some(va) = var(t[a]) else { continue };
                        for c in 0..3 {
                            grad[3 * va + c] += self.beta * w[a] * r[c];
                        }
                        for b in 0..=a {
                            if let Some(vb) = var(t[b]) {
                                hess.block(va, vb, diagonal(self.beta * w[a] * w[b]));
                            }
                        }
                    }
                }
            }
            for k in 0..n {
                let d = sub(pts[k + 1], pts[k]);
                let l = length(d).max(1e-12);
                let u = scale(d, 1.0 / l);
                let c = l - self.h;
                // Along the segment always; sideways only while stretched, which keeps the matrix positive.
                let side = c.max(0.0) / l;
                let g = combine(diagonal(self.mu * side), outer(u, self.mu * (1.0 - side)), 1.0);
                let (v0, v1) = (var(Node::Point(k)), var(Node::Point(k + 1)));
                for (v, sign) in [(v0, -1.0), (v1, 1.0)] {
                    if let Some(v) = v {
                        for cc in 0..3 {
                            grad[3 * v + cc] += sign * self.mu * c * u[cc];
                        }
                        hess.block(v, v, g);
                    }
                }
                if let (Some(v0), Some(v1)) = (v0, v1) {
                    hess.block(v1, v0, combine(diagonal(0.0), g, -1.0));
                }
            }
            if grad.iter().all(|g| g.abs() < 1e-10) {
                return;
            }
            let mut accepted = false;
            for _ in 0..40 {
                let mut step: Vec<f64> = grad.iter().map(|g| -g).collect();
                if hess.solve(damping, &mut step) {
                    let mut trial = pts.to_vec();
                    for v in 0..n - 1 {
                        trial[v + 1] = add(trial[v + 1], [step[3 * v], step[3 * v + 1], step[3 * v + 2]]);
                    }
                    let e = self.energy(&trial);
                    if e < energy {
                        let moved = step.iter().fold(0.0f64, |m, s| m.max(s.abs()));
                        pts.copy_from_slice(&trial);
                        energy = e;
                        damping = (damping / 3.0).max(1e-9);
                        accepted = true;
                        if moved < 1e-8 * self.h {
                            return;
                        }
                        break;
                    }
                }
                damping *= 4.0;
            }
            if !accepted {
                return;
            }
        }
    }
}

fn weight(i: usize, n: usize) -> f64 {
    if i == 0 || i == n { 0.0 } else { 1.0 }
}

/// Every segment back to length `h` at once: Newton steps on C_k = |p[k+1] - p[k]| - h, each solving the
/// tridiagonal system (J W J^T) lambda = -C (fast projection).
fn project_lengths(pts: &mut [V3], h: f64) {
    let n = pts.len() - 1;
    let mut u = vec![[0.0; 3]; n];
    let (mut lower, mut diag, mut upper, mut lambda) = (vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    for _ in 0..3 {
        for k in 0..n {
            let d = sub(pts[k + 1], pts[k]);
            let l = length(d).max(1e-12);
            u[k] = scale(d, 1.0 / l);
            lambda[k] = h - l;
        }
        for k in 0..n {
            diag[k] = weight(k, n) + weight(k + 1, n);
            lower[k] = if k > 0 { -weight(k, n) * dot(u[k - 1], u[k]) } else { 0.0 };
            upper[k] = if k + 1 < n { -weight(k + 1, n) * dot(u[k], u[k + 1]) } else { 0.0 };
        }
        // Thomas algorithm (the matrix is symmetric positive definite while an end is fixed).
        for k in 1..n {
            let m = lower[k] / diag[k - 1];
            diag[k] -= m * upper[k - 1];
            lambda[k] -= m * lambda[k - 1];
        }
        lambda[n - 1] /= diag[n - 1];
        for k in (0..n - 1).rev() {
            lambda[k] = (lambda[k] - upper[k] * lambda[k + 1]) / diag[k];
        }
        for i in 1..n {
            let dx = sub(scale(u[i - 1], lambda[i - 1]), scale(u[i], lambda[i]));
            pts[i] = add(pts[i], scale(dx, weight(i, n)));
        }
    }
}
