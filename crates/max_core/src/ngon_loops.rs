//! N-gon aware edge loops for the Modkit Topology window, after the Blender add-on Ngon Loop Select. Its source is
//! not public: its pages give the behaviour (loops run round n-gons; clicking the same edge again retries with a
//! larger angle) and the straightest continuation fills in the rest. Max's own Loop stops wherever a vertex lacks
//! exactly four edges, so loops die at n-gon caps, poles and triangles. Here a loop arriving at a vertex goes on:
//! - from an open edge: along the vertex's other open edge (the border of a hole or of the mesh);
//! - through a vertex with four edges and no open edge: on the edge sharing no face with the incoming one (Max's rule);
//! - along an n-gon (more than four sides) the incoming edge borders: on that n-gon's next edge, so it walks a cap
//!   (never onto an open edge: a loop from inside the mesh stops at its border);
//! - elsewhere (poles, triangles, T-junctions): on the straightest edge, when that bends at most `angle` degrees from
//!   straight on, its crease (the angle between its two faces) is within `angle` of the incoming edge's, it is not an
//!   open edge, and no other edge scores within `FORK` degrees of it.

use std::collections::HashMap;

type P = [f64; 3];

/// Two continuations scoring (bend + crease change) within this many degrees of each other are a fork: the loop stops.
const FORK: f64 = 10.0;

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn degrees_between(u: P, v: P) -> f64 {
    let dot = |a: P, b: P| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (lu, lv) = (dot(u, u).sqrt(), dot(v, v).sqrt());
    if lu < 1e-12 || lv < 1e-12 { 0.0 } else { (dot(u, v) / (lu * lv)).clamp(-1.0, 1.0).acos().to_degrees() }
}

struct Topology<'a> {
    points: &'a [[f32; 3]],
    edges: &'a [[u32; 2]],
    faces: Vec<&'a [u32]>,
    normals: Vec<P>,
    edge_faces: Vec<Vec<usize>>,
    vertex_edges: Vec<Vec<usize>>,
}

impl<'a> Topology<'a> {
    fn new<F: AsRef<[u32]>>(points: &'a [[f32; 3]], faces: &'a [F], edges: &'a [[u32; 2]]) -> Self {
        let valid = |v: u32| (v as usize) < points.len();
        let mut edge_of = HashMap::with_capacity(edges.len());
        let mut vertex_edges = vec![Vec::new(); points.len()];
        for (i, &[a, b]) in edges.iter().enumerate() {
            // Max's dead edges come as indices past the points; a repeated pair keeps its first edge.
            if valid(a) && valid(b) && a != b && edge_of.insert((a.min(b), a.max(b)), i).is_none() {
                vertex_edges[a as usize].push(i);
                vertex_edges[b as usize].push(i);
            }
        }
        let faces: Vec<&[u32]> = faces.iter().map(AsRef::as_ref).filter(|f| f.len() >= 3 && f.iter().all(|&v| valid(v))).collect();
        let mut edge_faces = vec![Vec::new(); edges.len()];
        for (fi, f) in faces.iter().enumerate() {
            for k in 0..f.len() {
                let (a, b) = (f[k], f[(k + 1) % f.len()]);
                if let Some(&e) = edge_of.get(&(a.min(b), a.max(b))) {
                    edge_faces[e].push(fi);
                }
            }
        }
        let at = |v: u32| points[v as usize].map(f64::from);
        // Newell's normal: right for n-gons that are not quite flat.
        let normals = faces
            .iter()
            .map(|f| {
                (0..f.len()).fold([0.0; 3], |n, k| {
                    let (a, b) = (at(f[k]), at(f[(k + 1) % f.len()]));
                    [n[0] + (a[1] - b[1]) * (a[2] + b[2]), n[1] + (a[2] - b[2]) * (a[0] + b[0]), n[2] + (a[0] - b[0]) * (a[1] + b[1])]
                })
            })
            .collect();
        Self { points, edges, faces, normals, edge_faces, vertex_edges }
    }

    fn at(&self, v: u32) -> P {
        self.points[v as usize].map(f64::from)
    }

    fn other(&self, e: usize, v: u32) -> u32 {
        let [a, b] = self.edges[e];
        if a == v { b } else { a }
    }

    fn is_open(&self, e: usize) -> bool {
        self.edge_faces[e].len() == 1
    }

    fn crease(&self, e: usize) -> Option<f64> {
        match self.edge_faces[e][..] {
            [f, g] => Some(degrees_between(self.normals[f], self.normals[g])),
            _ => None,
        }
    }

    fn bend(&self, e: usize, v: u32, out: usize) -> f64 {
        degrees_between(sub(self.at(v), self.at(self.other(e, v))), sub(self.at(self.other(out, v)), self.at(v)))
    }

    fn face_edge_at(&self, f: usize, v: u32, e: usize) -> Option<usize> {
        let corners = self.faces[f];
        let k = corners.iter().position(|&c| c == v)?;
        let n = corners.len();
        [corners[(k + n - 1) % n], corners[(k + 1) % n]]
            .into_iter()
            .filter_map(|w| self.vertex_edges[v as usize].iter().copied().find(|&x| self.other(x, v) == w))
            .find(|&x| x != e)
    }

    fn continue_at(&self, e: usize, v: u32, angle: f64) -> Option<usize> {
        let faces = &self.edge_faces[e];
        let around = &self.vertex_edges[v as usize];
        if self.is_open(e) {
            let mut others = around.iter().copied().filter(|&x| x != e && self.is_open(x));
            return match (others.next(), others.next()) {
                (Some(x), None) => Some(x),
                _ => None,
            };
        }
        if faces.len() != 2 {
            return None;
        }
        if around.len() == 4 && around.iter().all(|&x| self.edge_faces[x].len() == 2) {
            let mut apart = around.iter().copied().filter(|&x| x != e && !self.edge_faces[x].iter().any(|f| faces.contains(f)));
            if let (Some(x), None) = (apart.next(), apart.next()) {
                return Some(x);
            }
        }
        let hub = faces
            .iter()
            .filter(|&&f| self.faces[f].len() > 4)
            .filter_map(|&f| self.face_edge_at(f, v, e))
            .filter(|&x| !self.is_open(x))
            .min_by(|&a, &b| self.bend(e, v, a).total_cmp(&self.bend(e, v, b)));
        if hub.is_some() {
            return hub;
        }
        let crease = self.crease(e)?;
        let mut scored: Vec<(f64, usize)> = around
            .iter()
            .copied()
            .filter(|&x| x != e)
            .filter_map(|x| {
                let (bend, change) = (self.bend(e, v, x), (self.crease(x)? - crease).abs());
                (bend <= angle && change <= angle).then_some((bend + change, x))
            })
            .collect();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        match scored[..] {
            [(best, x), ref rest @ ..] if rest.first().is_none_or(|&(next, _)| next - best >= FORK) => Some(x),
            _ => None,
        }
    }
}

/// The edges of the loop through each seed edge (edge indices into `edges`), seeds included, each once, in walk
/// order. `faces` are polygons as vertex lists; `edges` are vertex pairs, numbered as the caller numbers them. A loop
/// stops where it finds no continuation (see the module notes) or meets an edge already taken, so a closed loop ends.
pub fn loops<F: AsRef<[u32]>>(points: &[[f32; 3]], faces: &[F], edges: &[[u32; 2]], seeds: &[u32], angle: f64) -> Vec<u32> {
    let topology = Topology::new(points, faces, edges);
    let mut taken = vec![false; edges.len()];
    let mut found = Vec::new();
    for &seed in seeds {
        let seed = seed as usize;
        if seed >= edges.len() || taken[seed] || topology.edge_faces[seed].is_empty() {
            continue;
        }
        taken[seed] = true;
        found.push(seed as u32);
        for start in edges[seed] {
            let (mut e, mut v) = (seed, start);
            while let Some(next) = topology.continue_at(e, v, angle) {
                if std::mem::replace(&mut taken[next], true) {
                    break;
                }
                found.push(next as u32);
                v = topology.other(next, v);
                e = next;
            }
        }
    }
    found
}

/// `loops`, run once more at twice the angle (at most 90) when it adds nothing to the seeds: the add-on's answer to a
/// loop that stopped too soon is clicking the same edge again.
pub fn extend<F: AsRef<[u32]>>(points: &[[f32; 3]], faces: &[F], edges: &[[u32; 2]], seeds: &[u32], angle: f64) -> Vec<u32> {
    let found = loops(points, faces, edges, seeds, angle);
    if angle >= 90.0 || found.iter().any(|e| !seeds.contains(e)) {
        return found;
    }
    loops(points, faces, edges, seeds, (angle * 2.0).min(90.0))
}

/// # Safety
/// `points` holds `point_count` xyz triples; `face_sizes` holds `face_count` corner counts, the faces' vertex indices
/// following each other in `face_verts`; `edges` holds `edge_count` vertex pairs (a pair naming a vertex past the
/// points is skipped); `seeds` holds `seed_count` edge indices; `out` has room for `edge_count` edge indices.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_ngon_loops(
    points: *const [f32; 3],
    point_count: i32,
    face_sizes: *const i32,
    face_count: i32,
    face_verts: *const u32,
    edges: *const [u32; 2],
    edge_count: i32,
    seeds: *const u32,
    seed_count: i32,
    angle: f32,
    out: *mut u32,
) -> i32 {
    if point_count <= 0 || face_count <= 0 || edge_count <= 0 || seed_count <= 0 {
        return 0;
    }
    let (points, sizes, edges, seeds) = unsafe {
        (
            std::slice::from_raw_parts(points, point_count as usize),
            std::slice::from_raw_parts(face_sizes, face_count as usize),
            std::slice::from_raw_parts(edges, edge_count as usize),
            std::slice::from_raw_parts(seeds, seed_count as usize),
        )
    };
    let corners: usize = sizes.iter().map(|&s| s.max(0) as usize).sum();
    let verts = if corners > 0 { unsafe { std::slice::from_raw_parts(face_verts, corners) } } else { &[] };
    let mut faces = Vec::with_capacity(sizes.len());
    let mut at = 0;
    for &s in sizes {
        let s = s.max(0) as usize;
        faces.push(&verts[at..at + s]);
        at += s;
    }
    let found = extend(points, &faces, edges, seeds, f64::from(angle));
    unsafe { std::slice::from_raw_parts_mut(out, found.len()) }.copy_from_slice(&found);
    found.len() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    struct Mesh {
        points: Vec<[f32; 3]>,
        faces: Vec<Vec<u32>>,
        edges: Vec<[u32; 2]>,
    }

    impl Mesh {
        fn new(points: Vec<[f32; 3]>, faces: Vec<Vec<u32>>) -> Self {
            let mut edges: Vec<[u32; 2]> = Vec::new();
            for f in &faces {
                for k in 0..f.len() {
                    let (a, b) = (f[k], f[(k + 1) % f.len()]);
                    if !edges.iter().any(|e| (e[0].min(e[1]), e[0].max(e[1])) == (a.min(b), a.max(b))) {
                        edges.push([a, b]);
                    }
                }
            }
            Self { points, faces, edges }
        }

        fn edge(&self, a: u32, b: u32) -> u32 {
            self.edges.iter().position(|e| *e == [a, b] || *e == [b, a]).unwrap_or_else(|| panic!("no edge {a}-{b}")) as u32
        }

        fn run(&self, seeds: &[[u32; 2]], angle: f64) -> Vec<[u32; 2]> {
            let seeds: Vec<u32> = seeds.iter().map(|&[a, b]| self.edge(a, b)).collect();
            self.pairs(&loops(&self.points, &self.faces, &self.edges, &seeds, angle))
        }

        fn pairs(&self, found: &[u32]) -> Vec<[u32; 2]> {
            let mut pairs: Vec<[u32; 2]> = found.iter().map(|&e| self.edges[e as usize]).map(|[a, b]| [a.min(b), a.max(b)]).collect();
            pairs.sort_unstable();
            pairs
        }
    }

    fn path(vertices: &[u32]) -> Vec<[u32; 2]> {
        let mut pairs: Vec<[u32; 2]> = vertices.windows(2).map(|w| [w[0].min(w[1]), w[0].max(w[1])]).collect();
        pairs.sort_unstable();
        pairs
    }

    /// `segments` around, `rows` of side quads, z up; ring r vertex i = r * segments + i. Caps are one n-gon each,
    /// or with `fan` triangles round a centre point.
    fn cylinder(segments: u32, rows: u32, fan: bool) -> Mesh {
        let mut points = Vec::new();
        for r in 0..=rows {
            for i in 0..segments {
                let a = TAU * i as f32 / segments as f32;
                points.push([a.cos(), a.sin(), r as f32]);
            }
        }
        let at = |r: u32, i: u32| r * segments + i % segments;
        let mut faces = Vec::new();
        for r in 0..rows {
            for i in 0..segments {
                faces.push(vec![at(r, i), at(r, i + 1), at(r + 1, i + 1), at(r + 1, i)]);
            }
        }
        if fan {
            let (bottom, top) = (points.len() as u32, points.len() as u32 + 1);
            points.extend([[0.0, 0.0, 0.0], [0.0, 0.0, rows as f32]]);
            for i in 0..segments {
                faces.push(vec![bottom, at(0, i + 1), at(0, i)]);
                faces.push(vec![top, at(rows, i), at(rows, i + 1)]);
            }
        } else {
            faces.push((0..segments).rev().map(|i| at(0, i)).collect());
            faces.push((0..segments).map(|i| at(rows, i)).collect());
        }
        Mesh::new(points, faces)
    }

    /// 4 x 4 unit quads on 5 x 5 points (vertex = y * 5 + x) with the middle 2 x 2 replaced by one 8-sided n-gon,
    /// or left open as a hole.
    fn grid_around_middle(ngon: bool) -> Mesh {
        let p = |x: u32, y: u32| y * 5 + x;
        let points = (0..25).map(|v| [(v % 5) as f32, (v / 5) as f32, 0.0]).collect();
        let mut faces = Vec::new();
        for y in 0..4 {
            for x in 0..4 {
                if !((1..3).contains(&x) && (1..3).contains(&y)) {
                    faces.push(vec![p(x, y), p(x + 1, y), p(x + 1, y + 1), p(x, y + 1)]);
                }
            }
        }
        if ngon {
            faces.push(vec![p(1, 1), p(2, 1), p(3, 1), p(3, 2), p(3, 3), p(2, 3), p(1, 3), p(1, 2)]);
        }
        Mesh::new(points, faces)
    }

    #[test]
    fn ngon_caps_loop_round_their_border_and_side_loops_stop_at_them() {
        let m = cylinder(12, 3, false);
        let top: Vec<u32> = (36..48).chain([36]).collect();
        assert_eq!(m.run(&[[36, 37]], 30.0), path(&top), "loop round the top cap's border, closed");
        let ring: Vec<u32> = (12..24).chain([12]).collect();
        assert_eq!(m.run(&[[12, 13]], 30.0), path(&ring), "a side ring closes on itself");
        // The cap's border is 90 degrees off and no edge crosses the n-gon, so even at 90 the side loop ends there.
        for angle in [30.0, 90.0] {
            assert_eq!(m.run(&[[12, 24]], angle), path(&[0, 12, 24, 36]), "side loop at {angle}");
        }
    }

    #[test]
    fn a_quad_grid_loop_crosses_an_ngon_and_stops_at_its_side() {
        let m = grid_around_middle(true);
        let p = |x: u32, y: u32| y * 5 + x;
        // row y = 3 runs straight through the n-gon's four-edge corners (Max's rule)
        assert_eq!(m.run(&[[p(1, 3), p(2, 3)]], 30.0), path(&[p(0, 3), p(1, 3), p(2, 3), p(3, 3), p(4, 3)]));
        // column x = 1 rides the n-gon's side through its three-edge middle vertex
        assert_eq!(m.run(&[[p(1, 0), p(1, 1)]], 30.0), path(&[p(1, 0), p(1, 1), p(1, 2), p(1, 3), p(1, 4)]));
        // column x = 2 meets the n-gon side-on: nothing goes on, so it stops
        assert_eq!(m.run(&[[p(2, 4), p(2, 3)]], 30.0), path(&[p(2, 4), p(2, 3)]));
    }

    #[test]
    fn open_borders_loop_round_the_hole_and_the_outside() {
        let m = grid_around_middle(false);
        let p = |x: u32, y: u32| y * 5 + x;
        let hole = [p(1, 1), p(2, 1), p(3, 1), p(3, 2), p(3, 3), p(2, 3), p(1, 3), p(1, 2), p(1, 1)];
        assert_eq!(m.run(&[[p(1, 1), p(2, 1)]], 30.0), path(&hole));
        assert_eq!(m.run(&[[p(0, 0), p(1, 0)]], 30.0).len(), 16, "the whole outer border, round its corners");
        // an inside loop reaching a border stops there rather than turning onto it
        assert_eq!(m.run(&[[p(2, 0), p(2, 1)]], 90.0), path(&[p(2, 0), p(2, 1)]));
    }

    #[test]
    fn five_poles_carry_on_straight_and_stop_at_a_fork() {
        // a regular pole: 5 quads round the centre, every way on is 36 degrees off
        let mut points = vec![[0.0f32, 0.0, 0.0]];
        for i in 0..10 {
            let (a, r) = (TAU * i as f32 / 10.0, if i % 2 == 0 { 1.0 } else { 1.4 });
            points.push([r * a.cos(), r * a.sin(), 0.0]);
        }
        let faces = (0..5u32).map(|i| vec![0, 1 + 2 * i, 2 + 2 * i, 1 + (2 * i + 2) % 10]).collect();
        let m = Mesh::new(points, faces);
        for angle in [30.0, 60.0] {
            assert_eq!(m.run(&[[1, 0]], angle), path(&[1, 0]), "a fork at {angle}");
        }

        // a quad grid pole with a fifth spoke at 45 degrees: the grid lines still go straight through
        let points = vec![
            [0.0, 0.0, 0.0],   // 0 centre
            [1.0, 0.0, 0.0],   // 1 east
            [1.0, 1.0, 0.0],   // 2 north-east spoke
            [0.0, 1.0, 0.0],   // 3 north
            [-1.0, 0.0, 0.0],  // 4 west
            [0.0, -1.0, 0.0],  // 5 south
            [1.5, 0.5, 0.0],   // 6
            [0.5, 1.5, 0.0],   // 7
            [-1.0, 1.0, 0.0],  // 8
            [-1.0, -1.0, 0.0], // 9
            [1.0, -1.0, 0.0],  // 10
        ];
        let faces = vec![vec![0, 1, 6, 2], vec![0, 2, 7, 3], vec![0, 3, 8, 4], vec![0, 4, 9, 5], vec![0, 5, 10, 1]];
        let m = Mesh::new(points, faces);
        assert_eq!(m.run(&[[4, 0]], 30.0), path(&[4, 0, 1]), "west to east");
        assert_eq!(m.run(&[[5, 0]], 30.0), path(&[5, 0, 3]), "south to north");
        assert_eq!(m.run(&[[2, 0]], 60.0), path(&[2, 0]), "the spoke forks between west and south");
    }

    #[test]
    fn three_poles_stop_at_a_corner_and_carry_on_through_a_t() {
        let points = (0..8).map(|i| [(i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32]).collect();
        let cube = Mesh::new(points, vec![vec![0, 2, 3, 1], vec![4, 5, 7, 6], vec![0, 1, 5, 4], vec![2, 6, 7, 3], vec![0, 4, 6, 2], vec![1, 3, 7, 5]]);
        assert_eq!(cube.run(&[[0, 1]], 60.0), path(&[0, 1]), "a box corner turns 90 degrees both ways");

        // a loop ending in a T: 1 is a three-edge vertex where 0-1-2 runs straight on
        let points = vec![[-1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]];
        let below = [vec![4, 3, 1, 0], vec![3, 5, 2, 1]];
        let quad_top = Mesh::new(points.clone(), below.iter().cloned().chain([vec![0, 1, 2, 6]]).collect());
        assert_eq!(quad_top.run(&[[0, 1]], 30.0), path(&[0, 1, 2]), "straight on through the T");
        // the same with the top as a pentagon: the n-gon's side carries it
        let mut points = points;
        points.push([-1.0, 1.0, 0.0]);
        let ngon_top = Mesh::new(points, below.iter().cloned().chain([vec![0, 1, 2, 6, 7]]).collect());
        assert_eq!(ngon_top.run(&[[0, 1]], 30.0), path(&[0, 1, 2]));
    }

    #[test]
    fn clicking_again_widens_the_angle() {
        // a T whose straight-on edge bends 40 degrees: too far at 30, so the first try adds nothing and the second
        // runs at 60
        let bent = [40f32.to_radians().cos(), 40f32.to_radians().sin(), 0.0];
        let points = vec![[-1.0, 0.0, 0.0], [0.0, 0.0, 0.0], bent, [0.0, -1.0, 0.0], [-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]];
        let m = Mesh::new(points, vec![vec![4, 3, 1, 0], vec![3, 5, 2, 1], vec![0, 1, 2, 6]]);
        let seed = [m.edge(0, 1)];
        assert_eq!(loops(&m.points, &m.faces, &m.edges, &seed, 30.0), seed);
        assert_eq!(m.pairs(&extend(&m.points, &m.faces, &m.edges, &seed, 30.0)), path(&[0, 1, 2]));
        assert_eq!(extend(&m.points, &m.faces, &m.edges, &seed, 15.0), seed, "doubled once only");
    }

    #[test]
    fn the_c_abi_skips_dead_edges_and_takes_every_seed() {
        let m = cylinder(12, 3, false);
        let mut edges = m.edges.clone();
        edges.push([u32::MAX, u32::MAX]); // a dead edge
        let sizes: Vec<i32> = m.faces.iter().map(|f| f.len() as i32).collect();
        let verts: Vec<u32> = m.faces.concat();
        let seeds = [m.edge(36, 37), m.edge(12, 24), edges.len() as u32 - 1];
        let mut out = vec![0u32; edges.len()];
        let n = unsafe {
            mc_ngon_loops(m.points.as_ptr(), m.points.len() as i32, sizes.as_ptr(), sizes.len() as i32, verts.as_ptr(), edges.as_ptr(),
                          edges.len() as i32, seeds.as_ptr(), 3, 30.0, out.as_mut_ptr())
        };
        assert_eq!(n, 12 + 3, "the top cap's border and one side column");
    }
}
