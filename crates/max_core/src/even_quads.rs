//! Even quads for a mesh modelled with few faces (the "Modkit Even Quads" modifier), for baking and subdividing.
//!
//! Loops are added only through whole strips of quads (the faces a loop cut would run through), each cut into as many
//! pieces as its length holds `size`, so every line still runs on and no corner of the model moves. Faces with 6, 8 or 10
//! sides (a chamfer leaves them where it ends) become the squarest grid their corners allow; those with 12 or more (the
//! ends of bars and tubes) get a ring inside their edge and a grid within it. Faces with an odd count are taken in pairs,
//! nearest first, and the edges on the way from one to the other are halved: both ends are even then, and nothing else is
//! cut. A notched face stays one face. A mesh of triangles wants Tris to quads first.
//!
//! shortcut: faces are cut flat, so a curve needs its own segments first, and texture coordinates are dropped; keep them
//! when somebody needs this under an unwrap.

use std::collections::{HashMap, HashSet, VecDeque};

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
fn len(a: P3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P3) -> P3 {
    let l = len(a);
    if l > 1e-12 { mul(a, 1.0 / l) } else { a }
}
fn lerp(a: P3, b: P3, t: f64) -> P3 {
    add(mul(a, 1.0 - t), mul(b, t))
}

/// `source`: the input face each face comes from.
#[derive(Default, Debug)]
pub struct EvenQuads {
    pub points: Vec<[f32; 3]>,
    pub sizes: Vec<i32>,
    pub corners: Vec<u32>,
    pub source: Vec<u32>,
}

struct Mesh {
    points: Vec<P3>,
    faces: Vec<(Vec<u32>, u32)>,
}

impl Mesh {
    fn push(&mut self, p: P3) -> u32 {
        self.points.push(p);
        self.points.len() as u32 - 1
    }

    fn at(&self, v: u32) -> P3 {
        self.points[v as usize]
    }

    fn centre(&self, face: &[u32]) -> P3 {
        mul(face.iter().fold([0.0; 3], |s, &v| add(s, self.at(v))), 1.0 / face.len() as f64)
    }

    /// The turn at every corner in degrees, seen along the face's normal; negative where the face is notched.
    fn turns(&self, face: &[u32]) -> Vec<f64> {
        let n = face.len();
        let c = self.centre(face);
        let normal = unit((0..n).fold([0.0; 3], |s, i| add(s, cross(sub(self.at(face[i]), c), sub(self.at(face[(i + 1) % n]), c)))));
        (0..n)
            .map(|i| {
                let a = sub(self.at(face[i]), self.at(face[(i + n - 1) % n]));
                let b = sub(self.at(face[(i + 1) % n]), self.at(face[i]));
                dot(cross(a, b), normal).atan2(dot(a, b)).to_degrees()
            })
            .collect()
    }

    /// The quads inside four lines of points that run round a face; lines 0 and 2 have the same count, so have 1 and 3.
    fn patch(&mut self, sides: [&[u32]; 4], source: u32) {
        let (nu, nv) = (sides[0].len() - 1, sides[1].len() - 1);
        let mut grid = vec![0u32; (nu + 1) * (nv + 1)];
        let at = |i: usize, j: usize| i * (nv + 1) + j;
        for i in 0..=nu {
            for j in 0..=nv {
                let (low, high, left, right) = (sides[0][i], sides[2][nu - i], sides[3][nv - j], sides[1][j]);
                grid[at(i, j)] = if j == 0 {
                    low
                } else if j == nv {
                    high
                } else if i == 0 {
                    left
                } else if i == nu {
                    right
                } else {
                    let (u, v) = (i as f64 / nu as f64, j as f64 / nv as f64);
                    let [p00, p10, p11, p01] = [sides[0][0], sides[1][0], sides[2][0], sides[3][0]].map(|q| self.at(q));
                    let across = add(lerp(self.at(low), self.at(high), v), lerp(self.at(left), self.at(right), u));
                    self.push(sub(across, lerp(lerp(p00, p10, u), lerp(p01, p11, u), v)))
                };
            }
        }
        for i in 0..nu {
            for j in 0..nv {
                self.faces.push((vec![grid[at(i, j)], grid[at(i + 1, j)], grid[at(i + 1, j + 1)], grid[at(i, j + 1)]], source));
            }
        }
    }

    fn is_convex(&self, face: &[u32]) -> bool {
        self.turns(face).iter().all(|&t| t > -1.0)
    }

    /// Halves the edges between pairs of odd faces, so that every face can be filled with quads.
    fn pair_odd_faces(&mut self) {
        let key = |f: &[u32], i: usize| (f[i].min(f[(i + 1) % f.len()]), f[i].max(f[(i + 1) % f.len()]));
        let mut beside: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (n, (f, _)) in self.faces.iter().enumerate() {
            (0..f.len()).for_each(|i| beside.entry(key(f, i)).or_default().push(n));
        }
        let passable: Vec<bool> = self.faces.iter().map(|(f, _)| f.len() <= 10 && self.is_convex(f)).collect();
        let mut odd: Vec<bool> = self.faces.iter().zip(&passable).map(|((f, _), &p)| p && f.len() % 2 == 1).collect();
        let mut halved: HashSet<(u32, u32)> = HashSet::new();
        for start in 0..self.faces.len() {
            if !odd[start] {
                continue;
            }
            let mut came: HashMap<usize, (usize, (u32, u32))> = HashMap::from([(start, (start, (0, 0)))]);
            let mut queue = VecDeque::from([start]);
            while let Some(here) = queue.pop_front() {
                if here != start && odd[here] {
                    let mut at = here;
                    while at != start {
                        let (from, edge) = came[&at];
                        // An edge two ways cross needs no point: they swap partners there.
                        if !halved.insert(edge) {
                            halved.remove(&edge);
                        }
                        at = from;
                    }
                    (odd[start], odd[here]) = (false, false);
                    break;
                }
                let f = &self.faces[here].0;
                for i in 0..f.len() {
                    let edge = key(f, i);
                    for &next in beside[&edge].iter().filter(|_| beside[&edge].len() == 2) {
                        if passable[next] && !came.contains_key(&next) {
                            came.insert(next, (here, edge));
                            queue.push_back(next);
                        }
                    }
                }
            }
        }
        let mut middle: HashMap<(u32, u32), u32> = HashMap::new();
        for n in 0..self.faces.len() {
            let f = self.faces[n].0.clone();
            let mut whole = Vec::with_capacity(f.len());
            for i in 0..f.len() {
                whole.push(f[i]);
                let edge = key(&f, i);
                if halved.contains(&edge) {
                    let m = middle.get(&edge).copied().unwrap_or_else(|| self.push(lerp(self.at(edge.0), self.at(edge.1), 0.5)));
                    middle.insert(edge, m);
                    whole.push(m);
                }
            }
            self.faces[n].0 = whole;
        }
    }

    /// How far the worst corner is from square, in degrees. A flat corner and a face without area both come to 90: the
    /// share of the whole face tells them apart.
    fn off_square(&self, quads: &[(Vec<u32>, u32)]) -> f64 {
        let off = quads.iter().map(|(q, _)| self.turns(q).iter().map(|t| (t - 90.0).abs()).collect::<Vec<_>>());
        off.map(|o| o.iter().copied().fold(0.0, f64::max) + 0.01 * o.iter().sum::<f64>()).fold(0.0, f64::max)
    }

    /// A face of few sides as a grid, its corners where the worst corner of a quad comes out nearest to square.
    fn small_grid(&mut self, face: &[u32], source: u32) {
        let n = face.len();
        let first = (self.points.len(), self.faces.len());
        let mut best: Option<(f64, Vec<P3>, Vec<(Vec<u32>, u32)>)> = None;
        for start in 0..n / 2 {
            for a in 1..n / 2 {
                let ring: Vec<u32> = (0..=n).map(|k| face[(start + k) % n]).collect();
                self.patch([&ring[..=a], &ring[a..=n / 2], &ring[n / 2..=n / 2 + a], &ring[n / 2 + a..]], source);
                let made = self.faces.split_off(first.1);
                let worst = self.off_square(&made);
                let points = self.points.split_off(first.0);
                if best.as_ref().is_none_or(|b| worst < b.0 - 1e-6) {
                    best = Some((worst, points, made));
                }
            }
        }
        // Cuts on two sides that meet: no line across uses both, three quads round a middle point do.
        for start in (0..2).filter(|_| n == 6) {
            let middle = std::array::from_fn(|k| face.iter().map(|&v| self.at(v)[k]).sum::<f64>() / 6.0);
            let c = self.push(middle);
            let made: Vec<_> = (0..3).map(|k| (vec![face[start + 2 * k], face[(start + 2 * k + 1) % 6], face[(start + 2 * k + 2) % 6], c], source)).collect();
            let worst = self.off_square(&made);
            self.points.pop();
            if best.as_ref().is_none_or(|b| worst < b.0 - 1e-6) {
                best = Some((worst, vec![middle], made));
            }
        }
        let (_, points, made) = best.unwrap_or_default();
        self.points.extend(points);
        self.faces.extend(made);
    }

    /// A face of many sides as a band of quads round a grid.
    fn cap(&mut self, face: &[u32], turns: &[f64], size: f64, source: u32) {
        let n = face.len();
        let reach = n / 8;
        let bend = |i: usize| -> f64 {
            let near = |k: usize| turns[(i + n + k - reach) % n] * (1.0 - k.abs_diff(reach) as f64 / (reach + 1) as f64);
            (0..=2 * reach).map(near).sum()
        };
        let bends: Vec<f64> = (0..n).map(bend).collect();
        let (mut start, mut a, mut best) = (0, n / 4, f64::MIN);
        for s in 0..n / 2 {
            for w in 1..n / 2 {
                let sharp: f64 = [0, w, n / 2, n / 2 + w].iter().map(|k| bends[(s + k) % n]).sum();
                let score = sharp - 1e-3 * w.abs_diff(n / 4) as f64;
                if score > best + 1e-9 {
                    (start, a, best) = (s, w, score);
                }
            }
        }
        let ring: Vec<u32> = (0..n).map(|k| face[(start + k) % n]).collect();
        let corner = [0, a, n / 2, n / 2 + a];
        let c = self.centre(&ring);
        let p: Vec<P3> = ring.iter().map(|&v| sub(self.at(v), c)).collect();
        let along = unit(sub(add(p[corner[1]], p[corner[2]]), add(p[corner[0]], p[corner[3]])));
        let normal = unit((0..n).fold([0.0; 3], |s, i| add(s, cross(p[i], p[(i + 1) % n]))));
        let across = cross(normal, along);
        let shrink = |axis: P3| {
            let half = p.iter().map(|&q| dot(q, axis).abs()).fold(0.0, f64::max);
            1.0 - (size / half.max(1e-12)).min(0.4)
        };
        let (su, sv) = (shrink(along), shrink(across));
        let shrunk: Vec<P3> = p
            .iter()
            .map(|&q| add(c, add(q, add(mul(along, dot(q, along) * (su - 1.0)), mul(across, dot(q, across) * (sv - 1.0))))))
            .collect();
        let inner: Vec<u32> = (0..n)
            .map(|k| {
                // Half way to the straight line between the corners: a corner of the grid on a round line would be flat.
                let side = (0..4).rev().find(|&s| corner[s] <= k).unwrap_or(0);
                let (from, to) = (corner[side], if side == 3 { n } else { corner[side + 1] });
                let line = lerp(shrunk[from], shrunk[to % n], (k - from) as f64 / (to - from) as f64);
                self.push(lerp(shrunk[k], line, 0.5))
            })
            .collect();
        for k in 0..n {
            let m = (k + 1) % n;
            self.faces.push((vec![ring[k], ring[m], inner[m], inner[k]], source));
        }
        let round: Vec<u32> = inner.iter().chain(&inner[..1]).copied().collect();
        self.patch([&round[..=a], &round[a..=n / 2], &round[n / 2..=n / 2 + a], &round[n / 2 + a..]], source);
    }
}

fn root(parent: &mut [usize], mut e: usize) -> usize {
    while parent[e] != e {
        parent[e] = parent[parent[e]];
        e = parent[e];
    }
    e
}

pub fn build(points: &[[f32; 3]], sizes: &[i32], corners: &[u32], size: f64) -> Result<EvenQuads, String> {
    if !(size > 0.0) {
        return Err("The size must be more than 0.".into());
    }
    if sizes.iter().any(|&s| s < 3) || sizes.iter().map(|&s| s as usize).sum::<usize>() != corners.len() || corners.iter().any(|&v| v as usize >= points.len()) {
        return Err("The mesh has faces without corners.".into());
    }
    let mut mesh = Mesh { points: points.iter().map(|p| p.map(f64::from)).collect(), faces: Vec::new() };
    let mut at = 0;
    for (f, &s) in sizes.iter().enumerate() {
        let face = &corners[at..at + s as usize];
        at += s as usize;
        mesh.faces.push((face.to_vec(), f as u32));
    }
    mesh.pair_odd_faces();
    for (face, f) in std::mem::take(&mut mesh.faces) {
        if face.len() < 6 || face.len() % 2 == 1 || !mesh.is_convex(&face) {
            mesh.faces.push((face, f));
        } else if face.len() < 12 {
            mesh.small_grid(&face, f);
        } else {
            let turns = mesh.turns(&face);
            mesh.cap(&face, &turns, size, f);
        }
    }

    let faces = std::mem::take(&mut mesh.faces);
    let mut number: HashMap<(u32, u32), usize> = HashMap::new();
    let mut ends: Vec<(u32, u32)> = Vec::new();
    let edges: Vec<Vec<usize>> = faces
        .iter()
        .map(|(f, _)| {
            (0..f.len())
                .map(|i| {
                    let (a, b) = (f[i], f[(i + 1) % f.len()]);
                    *number.entry((a.min(b), a.max(b))).or_insert_with(|| {
                        ends.push((a.min(b), a.max(b)));
                        ends.len() - 1
                    })
                })
                .collect()
        })
        .collect();
    let mut parent: Vec<usize> = (0..ends.len()).collect();
    for e in edges.iter().filter(|e| e.len() == 4) {
        for i in 0..2 {
            let (a, b) = (root(&mut parent, e[i]), root(&mut parent, e[i + 2]));
            parent[a] = b;
        }
    }
    let (mut sum, mut squares) = (vec![0.0; ends.len()], vec![0.0; ends.len()]);
    for (e, &(a, b)) in ends.iter().enumerate() {
        let (r, l) = (root(&mut parent, e), len(sub(mesh.at(a), mesh.at(b))));
        sum[r] += l;
        squares[r] += l * l;
    }
    let mut lines: Vec<Vec<u32>> = Vec::with_capacity(ends.len());
    for (e, &(a, b)) in ends.iter().enumerate() {
        let r = root(&mut parent, e);
        // Weighed by length: where a strip runs from wide to narrow, its wide end decides.
        let want = if sum[r] > 0.0 { squares[r] / sum[r] / size } else { 1.0 };
        let count = want.round().clamp(1.0, 4096.0) as usize;
        let (p, q) = (mesh.at(a), mesh.at(b));
        lines.push((0..=count).map(|k| if k == 0 { a } else if k == count { b } else { mesh.push(lerp(p, q, k as f64 / count as f64)) }).collect());
    }
    let line = |e: usize, from: u32| -> Vec<u32> {
        let l = &lines[e];
        if l[0] == from { l.clone() } else { l.iter().rev().copied().collect() }
    };
    for ((face, source), e) in faces.iter().zip(&edges) {
        let sides: Vec<Vec<u32>> = (0..face.len()).map(|i| line(e[i], face[i])).collect();
        if face.len() == 4 {
            mesh.patch([&sides[0], &sides[1], &sides[2], &sides[3]], *source);
        } else {
            mesh.faces.push((sides.iter().flat_map(|s| s[..s.len() - 1].iter().copied()).collect(), *source));
        }
    }

    Ok(EvenQuads {
        points: mesh.points.iter().map(|p| p.map(|x| x as f32)).collect(),
        sizes: mesh.faces.iter().map(|(f, _)| f.len() as i32).collect(),
        corners: mesh.faces.iter().flat_map(|(f, _)| f.iter().copied()).collect(),
        source: mesh.faces.iter().map(|(_, s)| *s).collect(),
    })
}

/// # Safety
/// The arrays hold the counts given (`corners` the sum of `sizes`). Free the result with `mc_even_quads_free`. Null (and
/// `mc_last_error`) when the mesh cannot be cut.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_even_quads(size: f32, points: *const f32, point_count: i32, sizes: *const i32, face_count: i32, corners: *const u32) -> *mut EvenQuads {
    if points.is_null() || sizes.is_null() || corners.is_null() || point_count <= 0 || face_count <= 0 {
        crate::set_error("There are no faces to cut.");
        return std::ptr::null_mut();
    }
    let points: &[[f32; 3]] = unsafe { std::slice::from_raw_parts(points.cast(), point_count as usize) };
    let sizes = unsafe { std::slice::from_raw_parts(sizes, face_count as usize) };
    let total = sizes.iter().map(|&s| s.max(0) as usize).sum();
    match build(points, sizes, unsafe { std::slice::from_raw_parts(corners, total) }, f64::from(size)) {
        Ok(made) => Box::into_raw(Box::new(made)),
        Err(e) => {
            crate::set_error(&e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `made` comes from `mc_even_quads`; the pointers stay valid until `mc_even_quads_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_even_quads_result(
    made: *const EvenQuads,
    point_count: *mut i32,
    points: *mut *const f32,
    face_count: *mut i32,
    sizes: *mut *const i32,
    corners: *mut *const u32,
    source: *mut *const u32,
) {
    let m = unsafe { &*made };
    unsafe {
        *point_count = m.points.len() as i32;
        *points = m.points.as_ptr().cast();
        *face_count = m.sizes.len() as i32;
        *sizes = m.sizes.as_ptr();
        *corners = m.corners.as_ptr();
        *source = m.source.as_ptr();
    }
}

/// # Safety
/// `made` comes from `mc_even_quads` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_even_quads_free(made: *mut EvenQuads) {
    if !made.is_null() {
        drop(unsafe { Box::from_raw(made) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prism from z 0 to `height` over a polygon, its ends one face each.
    fn prism(outline: &[[f64; 2]], height: f64) -> (Vec<[f32; 3]>, Vec<i32>, Vec<u32>) {
        let n = outline.len() as u32;
        let points = [0.0, height].iter().flat_map(|&z| outline.iter().map(move |p| [p[0] as f32, p[1] as f32, z as f32])).collect();
        let (mut sizes, mut corners) = (vec![n as i32; 2], (0..n).rev().chain(n..2 * n).collect::<Vec<_>>());
        for i in 0..n {
            let j = (i + 1) % n;
            sizes.push(4);
            corners.extend([i, j, j + n, i + n]);
        }
        (points, sizes, corners)
    }

    fn round(n: usize, r: f64) -> Vec<[f64; 2]> {
        (0..n).map(|k| std::f64::consts::TAU * k as f64 / n as f64).map(|a| [r * a.cos(), r * a.sin()]).collect()
    }

    /// Closed, every side shared by two faces running opposite ways; returns the volume and the side lengths.
    fn check(m: &EvenQuads, sides: Option<i32>) -> (f64, Vec<f64>) {
        let mut seen: HashMap<(u32, u32), i32> = HashMap::new();
        let (mut at, mut volume, mut lengths) = (0, 0.0, Vec::new());
        let p = |v: u32| m.points[v as usize].map(f64::from);
        for &s in &m.sizes {
            assert!(sides.is_none_or(|n| s == n), "a face of {s} sides");
            let f = &m.corners[at..at + s as usize];
            at += s as usize;
            for i in 0..f.len() {
                let (a, b) = (f[i], f[(i + 1) % f.len()]);
                *seen.entry((a, b)).or_default() += 1;
                lengths.push(len(sub(p(a), p(b))));
                volume += if i > 0 && i + 1 < f.len() { dot(p(f[0]), cross(p(a), p(b))) / 6.0 } else { 0.0 };
            }
        }
        assert!(seen.iter().all(|(&(a, b), &n)| n == 1 && seen.get(&(b, a)) == Some(&1)), "the mesh is open or a face is turned over");
        (volume, lengths)
    }

    #[test]
    fn a_long_box_gets_square_faces() {
        let (p, s, c) = prism(&[[0.0, 0.0], [4.0, 0.0], [4.0, 0.5], [0.0, 0.5]], 1.0);
        let m = build(&p, &s, &c, 0.25).unwrap();
        let (volume, lengths) = check(&m, Some(4));
        assert!((volume - 2.0).abs() < 1e-4, "{volume}");
        assert!(lengths.iter().all(|l| (l - 0.25).abs() < 1e-5));
        assert_eq!(m.sizes.len(), 2 * (16 * 2 + 16 * 4 + 2 * 4));
    }

    #[test]
    fn faces_of_any_side_count_become_quads() {
        let l_shape = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0], [1.0, 2.0], [0.0, 2.0]];
        for n in [3, 5, 6, 7, 8, 12, 20, 32] {
            let (p, s, c) = prism(&round(n, 1.0), 3.0);
            let area = 0.5 * n as f64 * (std::f64::consts::TAU / n as f64).sin();
            for size in [0.1, 0.3, 5.0] {
                let (volume, _) = check(&build(&p, &s, &c, size).unwrap(), Some(4));
                assert!((volume - 3.0 * area).abs() < 1e-3, "{n} sides at {size}: {volume} for {}", 3.0 * area);
            }
        }
        let (p, s, c) = prism(&l_shape, 1.0);
        let (volume, _) = check(&build(&p, &s, &c, 0.25).unwrap(), None);
        assert!((volume - 3.0).abs() < 1e-4, "a notched face stays one face: {volume}");
    }

    #[test]
    fn a_face_with_one_round_corner_leaves_its_neighbours_whole() {
        let corner = (0..5).map(|k| (f64::from(k) * 22.5f64).to_radians()).map(|a| [0.9 + 0.1 * a.cos(), 0.9 + 0.1 * a.sin()]);
        let outline: Vec<[f64; 2]> = corner.chain([[0.0, 1.0], [0.0, 0.0], [1.0, 0.0]]).collect();
        let (p, s, c) = prism(&outline, 1.0);
        let m = build(&p, &s, &c, 1.0).unwrap();
        check(&m, Some(4));
        assert_eq!(m.sizes.len(), 8 + 2 * 4, "four quads at each end and nothing cut beside them");

        let (p, s, c) = prism(&round(5, 1.0), 1.0);
        let m = build(&p, &s, &c, 5.0).unwrap();
        check(&m, Some(4));
        assert_eq!(m.sizes.len(), 4 + 2 + 2 * 2, "only the one side between two five-sided ends is halved");

        let (p, s, c) = prism(&[[0.0, 0.0], [1.0, 0.0], [1.0, 0.5], [1.0, 1.0], [0.5, 1.0], [0.0, 1.0]], 1.0);
        let m = build(&p, &s, &c, 5.0).unwrap();
        check(&m, Some(4));
        assert_eq!(m.sizes.len(), 6 + 2 * 3, "cuts on two sides that meet turn round a middle point");
    }

    #[test]
    fn a_side_cut_in_three_gets_no_face_of_its_own() {
        let (p, s, c) = prism(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0], [2.25, 1.0], [1.5, 2.0]], 1.0);
        let m = build(&p, &s, &c, 5.0).unwrap();
        check(&m, Some(4));
        let at = |k: usize| m.points[m.corners[k] as usize].map(f64::from);
        let area = |k: usize| len(cross(sub(at(k + 2), at(k)), sub(at(k + 3), at(k + 1)))) / 2.0;
        assert!((0..m.corners.len()).step_by(4).all(|k| area(k) > 0.1), "a face without area");
    }

    #[test]
    fn a_round_end_has_faces_like_its_rim() {
        let (p, s, c) = prism(&round(32, 1.0), 1.0);
        let m = build(&p, &s, &c, 0.196).unwrap();
        let (_, lengths) = check(&m, Some(4));
        let (low, high) = lengths.iter().fold((f64::MAX, 0.0f64), |(a, b), &l| (a.min(l), b.max(l)));
        assert!(low > 0.5 * 0.196 && high < 1.7 * 0.196, "sides from {low} to {high}");
    }
}
