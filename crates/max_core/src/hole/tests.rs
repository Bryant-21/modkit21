use super::*;

struct Mesh {
    points: Vec<[f32; 3]>,
    sizes: Vec<i32>,
    corners: Vec<u32>,
    mats: Vec<i32>,
    smooth: Vec<u32>,
    uvs: Vec<[f32; 2]>,
}

impl Mesh {
    fn new(points: Vec<[f32; 3]>, faces: Vec<Vec<u32>>) -> Self {
        let span = points.iter().fold(1e-6f32, |m, p| m.max(p[0].abs()).max(p[1].abs()));
        let uvs = points.iter().map(|p| [p[0] / span, p[1] / span]).collect();
        Self {
            sizes: faces.iter().map(|f| f.len() as i32).collect(),
            corners: faces.concat(),
            mats: vec![4; faces.len()],
            smooth: vec![1; faces.len()],
            points,
            uvs,
        }
    }

    /// Map point = vertex number, so every face corner's map point is its vertex's.
    fn input(&self) -> Input<'_> {
        Input {
            points: &self.points,
            sizes: &self.sizes,
            corners: &self.corners,
            materials: &self.mats,
            smoothing: &self.smooth,
            uvs: Some((&self.uvs, &self.corners)),
        }
    }

    fn at(&self, p: [f32; 3]) -> u32 {
        let d = |q: &[f32; 3]| (0..3).map(|k| (q[k] - p[k]).powi(2)).sum::<f32>();
        (0..self.points.len()).min_by(|&a, &b| d(&self.points[a]).total_cmp(&d(&self.points[b]))).unwrap() as u32
    }

    fn holes(&self, p: &HoleParams, at: &[[f32; 3]]) -> Holes {
        let selected: Vec<u32> = at.iter().map(|&q| self.at(q)).collect();
        build(p, &self.input(), &selected)
    }

    fn apply(&self, h: &Holes) -> Vec<Vec<u32>> {
        let dead: HashSet<u32> = h.deleted.iter().copied().collect();
        let mut faces = Vec::new();
        let mut at = 0;
        for (f, &s) in self.sizes.iter().enumerate() {
            if !dead.contains(&(f as u32)) {
                faces.push(self.corners[at..at + s as usize].to_vec());
            }
            at += s as usize;
        }
        let mut at = 0;
        for &s in &h.sizes {
            faces.push(h.corners[at..at + s as usize].to_vec());
            at += s as usize;
        }
        faces
    }
}

/// w x h quads of `size` in XY around the origin, facing +Z.
fn plane(w: usize, h: usize, size: f32) -> Mesh {
    let (ox, oy) = (w as f32 * size / 2.0, h as f32 * size / 2.0);
    let points = (0..=h).flat_map(|y| (0..=w).map(move |x| [x as f32 * size - ox, y as f32 * size - oy, 0.0])).collect();
    let at = |x: usize, y: usize| (y * (w + 1) + x) as u32;
    let faces = (0..h).flat_map(|y| (0..w).map(move |x| vec![at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)])).collect();
    Mesh::new(points, faces)
}

/// A closed box: n x n quads on top (z = height) and bottom (z = 0), one row of quads round the sides.
fn slab(n: usize, size: f32, height: f32) -> Mesh {
    let half = n as f32 * size / 2.0;
    let mut points = Vec::new();
    for z in [0.0, height] {
        for y in 0..=n {
            for x in 0..=n {
                points.push([x as f32 * size - half, y as f32 * size - half, z]);
            }
        }
    }
    let at = |layer: usize, (x, y): (usize, usize)| (layer * (n + 1) * (n + 1) + y * (n + 1) + x) as u32;
    let mut faces = Vec::new();
    for y in 0..n {
        for x in 0..n {
            faces.push(vec![at(1, (x, y)), at(1, (x + 1, y)), at(1, (x + 1, y + 1)), at(1, (x, y + 1))]);
            faces.push(vec![at(0, (x, y)), at(0, (x, y + 1)), at(0, (x + 1, y + 1)), at(0, (x + 1, y))]);
        }
    }
    let mut round = Vec::new();
    round.extend((0..n).map(|x| (x, 0)));
    round.extend((0..n).map(|y| (n, y)));
    round.extend((0..n).map(|x| (n - x, n)));
    round.extend((0..n).map(|y| (0, n - y)));
    for k in 0..round.len() {
        let (p, q) = (round[k], round[(k + 1) % round.len()]);
        faces.push(vec![at(0, p), at(0, q), at(1, q), at(1, p)]);
    }
    Mesh::new(points, faces)
}

/// Every directed edge used once (manifold, wound consistently); returns how many edges are open.
fn open_edges(faces: &[Vec<u32>]) -> usize {
    let mut seen = HashSet::new();
    for f in faces {
        for k in 0..f.len() {
            let e = (f[k], f[(k + 1) % f.len()]);
            assert!(seen.insert(e), "edge {e:?} used twice the same way");
        }
    }
    seen.iter().filter(|&&(a, b)| !seen.contains(&(b, a))).count()
}

fn all_quads(h: &Holes) -> bool {
    !h.sizes.is_empty() && h.sizes.iter().all(|&s| s == 4)
}

fn params(mode: i32, radius: f32) -> HoleParams {
    HoleParams { mode, radius, ..HoleParams::default() }
}

#[test]
fn a_blind_hole_is_quads_and_closed_round_its_floor() {
    let m = plane(6, 6, 1.0);
    let h = m.holes(&params(BLIND, 0.6), &[[0.0, 0.0, 0.0]]);
    assert_eq!(h.made, 1, "{:?}", h.notes);
    assert!(all_quads(&h));
    assert_eq!(h.deleted.len(), 4);
    assert_eq!(open_edges(&m.apply(&h)), 24, "only the plane's own border stays open");
    let deepest = h.points.iter().map(|p| p[2]).fold(f32::MAX, f32::min);
    assert!((deepest + 1.0).abs() < 1e-4, "floor at the depth: {deepest}");
    assert!(h.parts.contains(&2) && h.parts.contains(&3));
}

#[test]
fn sides_are_absolute_round_up_to_even_and_use_the_fewest_quads() {
    let m = plane(6, 6, 1.0);
    for (asked, sides) in [(0, 8), (4, 4), (5, 6), (6, 6), (10, 10), (16, 16), (3, 4)] {
        let h = m.holes(&HoleParams { sides: asked, ..params(CUT, 0.6) }, &[[0.0, 0.0, 0.0]]);
        assert!(all_quads(&h), "{asked}");
        assert_eq!(open_edges(&m.apply(&h)), 24 + sides, "{asked}");
        assert_eq!(h.sizes.len(), (8 + sides) / 2, "{asked}: (patch edge + sides) / 2 quads");
        assert_eq!(h.points.len(), sides, "{asked}: only the hole's own points are new");
        assert_eq!(h.notes.iter().any(|n| n.contains("sides")), asked % 2 == 1 || asked == 3, "{asked}: {:?}", h.notes);
    }
    let h = m.holes(&HoleParams { sides: 12, ..params(BLIND, 0.6) }, &[[0.0, 0.0, 0.0]]);
    assert!(all_quads(&h));
    assert_eq!(open_edges(&m.apply(&h)), 24);
}

#[test]
fn fans_go_on_patch_corners_not_flat_edge_middles() {
    let m = plane(6, 6, 1.0);
    let h = m.holes(&HoleParams { sides: 4, ..params(CUT, 0.5) }, &[[0.0, 0.0, 0.0]]);
    let faces = m.apply(&h);
    let new = &faces[faces.len() - h.sizes.len()..];
    for f in new.iter().filter(|f| f.iter().filter(|&&v| (v as usize) < m.points.len()).count() == 3) {
        let p: Vec<[f32; 3]> = f.iter().filter(|&&v| (v as usize) < m.points.len()).map(|&v| m.points[v as usize]).collect();
        let (u, w) = ([p[0][0] - p[1][0], p[0][1] - p[1][1]], [p[2][0] - p[1][0], p[2][1] - p[1][1]]);
        assert!((u[0] * w[1] - u[1] * w[0]).abs() > 1e-3, "fan over a straight run: {f:?}");
    }
}

#[test]
fn selected_faces_get_one_hole_each_group_in_their_middle() {
    let m = plane(8, 8, 1.0);
    let face_at = |x: f32, y: f32| {
        let c = m.at([x, y, 0.0]);
        (0..m.sizes.len() as u32).find(|&f| m.corners[f as usize * 4] == c).unwrap()
    };
    let block = [face_at(-1.0, -1.0), face_at(0.0, -1.0), face_at(-1.0, 0.0), face_at(0.0, 0.0)];
    let mut selected = block.to_vec();
    selected.push(face_at(2.0, 2.0));
    let h = build(&HoleParams { use_faces: 1, ..params(CUT, 0.3) }, &m.input(), &selected);
    assert_eq!(h.made, 2, "{:?}", h.notes);
    assert_eq!(h.deleted.len(), 5, "the selection is the patch");
    assert!(all_quads(&h));
    assert_eq!(open_edges(&m.apply(&h)), 32 + 8 + 4);
    let lone: Vec<&[f32; 3]> = h.points.iter().filter(|p| p[0] > 1.5).collect();
    let mid = lone.iter().fold([0.0f32; 2], |a, p| [a[0] + p[0] / lone.len() as f32, a[1] + p[1] / lone.len() as f32]);
    assert!((mid[0] - 2.5).abs() < 1e-3 && (mid[1] - 2.5).abs() < 1e-3, "middle of the face: {mid:?}");
}

#[test]
fn ngon_corners_sit_at_the_radius_and_full_rounding_is_a_circle() {
    for corners in [3, 4, 6] {
        let c = ngon(0.0, corners, 2.0, 0.0);
        assert!((c.0 - 2.0).abs() < 1e-9 && c.1.abs() < 1e-9, "{corners}: {c:?}");
        let inner = 2.0 * (PI / corners as f64).cos();
        for k in 0..24 {
            let p = ngon(k as f64 / 24.0, corners, 2.0, 1.0);
            assert!((p.0.hypot(p.1) - inner).abs() < 1e-9, "{corners} {k}: {p:?}");
        }
    }
    let m = plane(6, 6, 1.0);
    for p in [HoleParams { shape: 1, corners: 3, sides: 6, ..params(CUT, 0.5) }, HoleParams { shape: 1, corners: 6, rounding: 0.5, stretch: 0.3, ..params(BLIND, 0.4) }] {
        let h = m.holes(&p, &[[0.0, 0.0, 0.0]]);
        assert_eq!(h.made, 1, "{:?}", h.notes);
        assert!(all_quads(&h));
    }
}

#[test]
fn a_through_hole_keeps_a_closed_part_closed() {
    let m = slab(4, 1.0, 1.0);
    for p in [
        params(THROUGH, 0.4),
        HoleParams { sides: 10, bevel: 0.08, support: 0.05, depth_segments: 3, taper: 0.8, ..params(THROUGH, 0.4) },
        HoleParams { shape: 1, rotation: 45.0, ..params(THROUGH, 0.3) },
    ] {
        let h = m.holes(&p, &[[0.0, 0.0, 1.0]]);
        assert_eq!(h.made, 1, "{:?}", h.notes);
        assert!(all_quads(&h));
        assert_eq!(open_edges(&m.apply(&h)), 0, "{p:?}");
        let low = h.points.iter().map(|p| p[2]).fold(f32::MAX, f32::min);
        assert!(low.abs() < 1e-4, "comes out of the bottom: {low}");
    }
}

#[test]
fn a_boss_stands_up_to_its_height_with_a_cap() {
    let m = plane(6, 6, 1.0);
    let h = m.holes(&HoleParams { depth: 0.5, ..params(BOSS, 0.6) }, &[[0.0, 0.0, 0.0]]);
    assert!(all_quads(&h));
    assert_eq!(open_edges(&m.apply(&h)), 24);
    let top = h.points.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
    assert!((top - 0.5).abs() < 1e-4, "{top}");
}

#[test]
fn rings_grow_until_the_hole_fits() {
    let m = plane(24, 24, 0.25);
    let h = m.holes(&HoleParams { border_loops: 1, ..params(BLIND, 0.6) }, &[[0.0, 0.0, 0.0]]);
    assert_eq!(h.deleted.len(), 64, "an 8 x 8 patch leaves room for radius 0.6 plus a border loop");
    assert!(all_quads(&h));
    assert_eq!(open_edges(&m.apply(&h)), 96);
    let fixed = m.holes(&HoleParams { rings: 1, border_loops: 1, ..params(BLIND, 0.6) }, &[[0.0, 0.0, 0.0]]);
    assert_eq!(fixed.deleted.len(), 4);
    assert!(fixed.notes.iter().any(|n| n.contains("smaller")), "{:?}", fixed.notes);
}

#[test]
fn a_second_hole_too_close_is_skipped_with_a_note() {
    let m = plane(6, 6, 1.0);
    let h = m.holes(&params(BLIND, 0.4), &[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    assert_eq!(h.made, 1);
    assert!(h.notes.iter().any(|n| n.contains("another hole")), "{:?}", h.notes);
    assert_eq!(open_edges(&m.apply(&h)), 24);
}

#[test]
fn an_odd_patch_edge_caps_with_one_triangle() {
    let q = plane(6, 6, 1.0);
    let centre = q.at([0.0, 0.0, 0.0]);
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for c in q.corners.chunks(4) {
        // The face whose second corner is the centre is split away from it: the patch edge gets 7 sides.
        if c[1] == centre {
            faces.extend([vec![c[0], c[1], c[2]], vec![c[0], c[2], c[3]]]);
        } else {
            faces.push(c.to_vec());
        }
    }
    let m = Mesh::new(q.points.clone(), faces);
    let h = m.holes(&params(BLIND, 0.3), &[[0.0, 0.0, 0.0]]);
    assert_eq!(h.made, 1, "{:?}", h.notes);
    assert_eq!(h.sizes.iter().filter(|&&s| s == 3).count(), 1);
    assert!(h.sizes.iter().all(|&s| s == 3 || s == 4));
    assert_eq!(open_edges(&m.apply(&h)), 24);
}

#[test]
fn surface_uvs_follow_the_patch_and_keep_its_edge() {
    let m = plane(6, 6, 1.0);
    let h = m.holes(&HoleParams { border_loops: 2, ..params(BLIND, 0.5) }, &[[0.0, 0.0, 0.0]]);
    let (base_v, base_uv) = (m.points.len() as u32, m.uvs.len() as u32);
    let mut at = 0;
    for (f, &s) in h.sizes.iter().enumerate() {
        for k in at..at + s as usize {
            let (v, uv) = (h.corners[k], h.uv_corners[k]);
            if h.parts[f] != 0 {
                assert!(uv >= base_uv, "the wall and cap have their own map points");
            } else if v < base_v {
                assert_eq!(uv, v, "the patch edge keeps its map points");
            } else {
                let (p, u) = (h.points[(v - base_v) as usize], h.uvs[(uv - base_uv) as usize]);
                assert!((u[0] - p[0] / 3.0).abs() < 1e-4 && (u[1] - p[1] / 3.0).abs() < 1e-4, "{p:?} {u:?}");
            }
        }
        at += s as usize;
    }
}

#[test]
fn a_vertex_on_an_open_edge_gets_no_hole() {
    let m = plane(6, 6, 1.0);
    let h = m.holes(&params(BLIND, 0.4), &[[-3.0, -3.0, 0.0]]);
    assert_eq!(h.made, 0);
    assert!(h.sizes.is_empty() && h.deleted.is_empty());
    assert_eq!(h.notes.len(), 1);
}
