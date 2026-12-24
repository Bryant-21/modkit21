//! Fix star fans: a support ring inside the sliver patches an exported mesh has around boolean-cut holes.
//!
//! A hole cut into a large face leaves an n-gon that export splits into triangles from the hole's rim to the
//! face's few far corners. Subdivision rounds a creased edge as far as the faces beside it reach, so along those
//! long triangles the rim's rounding runs right across the face. Inside each patch, every edge is split a short
//! way from each end that is on a crease (a kept or open edge), and the faces are cut along those points: a ring
//! of small faces along every crease. The rest of the patch keeps its long faces, which subdivision leaves flat
//! (every point it makes is an average of points in their plane). New vertices lie on old edges, so the surface
//! does not move, and the patch's outline is never split, so the faces around it do not change.

use std::collections::{HashMap, HashSet};

use crate::mesh_tools::quad_diagonals;

/// A face (after pairing) with a corner below this stays a sliver.
const SLIVER: f64 = 12.0;
/// A patch never crosses an edge bent this much.
const BEND: f64 = 40.0;
/// The ring's width, in lengths of the patch's median creased edge (around a hole, the rim's segments).
const RING: f64 = 0.5;
/// A split goes at most this far along its edge, so an edge's two splits never meet.
const REACH: f64 = 0.3;

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: P) -> P {
    let n = dot(a, a).sqrt();
    if n < 1e-15 { [0.0; 3] } else { [a[0] / n, a[1] / n, a[2] / n] }
}

fn degrees(u: P, v: P) -> f64 {
    let (lu, lv) = (dot(u, u).sqrt(), dot(v, v).sqrt());
    if lu < 1e-15 || lv < 1e-15 { 0.0 } else { (dot(u, v) / (lu * lv)).clamp(-1.0, 1.0).acos().to_degrees() }
}

fn smallest_corner(corners: &[P]) -> f64 {
    let n = corners.len();
    (0..n).map(|k| degrees(sub(corners[(k + n - 1) % n], corners[k]), sub(corners[(k + 1) % n], corners[k]))).fold(180.0, f64::min)
}

fn newell(corners: &[P]) -> P {
    let mut n = [0.0; 3];
    for (k, a) in corners.iter().enumerate() {
        let b = corners[(k + 1) % corners.len()];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

#[derive(Debug, Default)]
pub struct StarFix {
    pub removed: Vec<u32>,
    pub points: Vec<[f32; 3]>,
    pub polygons: Vec<Vec<u32>>,
    pub source: Vec<u32>,
    pub patches: u32,
    sizes: Vec<i32>,
    corners: Vec<u32>,
}

/// Gives the sliver patches of a mesh a support ring. `faces` are polygons (vertex indices into `points`), `keep`
/// are creased edges (hard edges, seams), which a patch never crosses; open edges count as creased too. Slivers
/// are judged after the pairing Tris to quads would do at `flat_angle`, so a long thin quad split in two is not one.
pub fn fix_star_fans(points: &[[f32; 3]], faces: &[Vec<u32>], keep: &[[u32; 2]], flat_angle: f32) -> StarFix {
    let at = |v: u32| points[v as usize].map(f64::from);
    let keep: HashSet<(u32, u32)> = keep.iter().map(|e| key(e[0], e[1])).collect();
    let mut faces_of: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (f, face) in faces.iter().enumerate() {
        for k in 0..face.len() {
            faces_of.entry(key(face[k], face[(k + 1) % face.len()])).or_default().push(f);
        }
    }
    let corners = |face: &[u32]| face.iter().map(|&v| at(v)).collect::<Vec<_>>();
    let normals: Vec<P> = faces.iter().map(|f| unit(newell(&corners(f)))).collect();

    let triangle_faces: Vec<usize> = (0..faces.len()).filter(|&f| faces[f].len() == 3).collect();
    let triangles: Vec<[u32; 3]> = triangle_faces.iter().map(|&f| [faces[f][0], faces[f][1], faces[f][2]]).collect();
    let mut shape: Vec<Vec<u32>> = faces.to_vec();
    for [a, b] in quad_diagonals(points, &triangles, &keep.iter().map(|&(a, b)| [a, b]).collect::<Vec<_>>(), flat_angle) {
        let pair = &faces_of[&(a, b)];
        let (f, g) = (pair[0], pair[1]);
        let tri = &faces[f];
        let k = (0..3).find(|&k| key(tri[k], tri[(k + 1) % 3]) == (a, b)).unwrap();
        let d = *faces[g].iter().find(|&&v| v != a && v != b).unwrap();
        let quad = vec![tri[k], d, tri[(k + 1) % 3], tri[(k + 2) % 3]];
        shape[f] = quad.clone();
        shape[g] = quad;
    }
    let sliver: Vec<bool> = shape.iter().map(|s| smallest_corner(&corners(s)) < SLIVER).collect();
    // A face whose every vertex is on a sliver joins the patch: in a star, the big triangles between the
    // corners still join the rim to two far corners.
    let mut touched = vec![false; points.len()];
    for f in (0..faces.len()).filter(|&f| sliver[f]) {
        for &v in &faces[f] {
            touched[v as usize] = true;
        }
    }
    let joins: Vec<bool> = (0..faces.len()).map(|f| sliver[f] || faces[f].iter().all(|&v| touched[v as usize])).collect();

    let is_crease = |e: &(u32, u32)| faces_of[e].len() != 2 || keep.contains(e);
    let length = |a: u32, b: u32| dot(sub(at(a), at(b)), sub(at(a), at(b))).sqrt();
    let mut on_crease = vec![false; points.len()];
    for e in faces_of.keys().filter(|e| is_crease(e)) {
        on_crease[e.0 as usize] = true;
        on_crease[e.1 as usize] = true;
    }

    let mut fix = StarFix::default();
    let mut seen = vec![false; faces.len()];
    for start in 0..faces.len() {
        if !sliver[start] || seen[start] {
            continue;
        }
        let mut patch = vec![start];
        seen[start] = true;
        let mut i = 0;
        while i < patch.len() {
            let f = patch[i];
            i += 1;
            for k in 0..faces[f].len() {
                let e = key(faces[f][k], faces[f][(k + 1) % faces[f].len()]);
                let across = &faces_of[&e];
                if keep.contains(&e) || across.len() != 2 {
                    continue;
                }
                let g = if across[0] == f { across[1] } else { across[0] };
                if joins[g] && !seen[g] && degrees(normals[f], normals[g]) < BEND {
                    seen[g] = true;
                    patch.push(g);
                }
            }
        }

        let inside: HashSet<usize> = patch.iter().copied().collect();
        // one width for the whole patch, so the ring runs evenly past corners with tiny bevels
        let mut creases: Vec<f64> = patch
            .iter()
            .flat_map(|&f| (0..faces[f].len()).map(move |k| (faces[f][k], faces[f][(k + 1) % faces[f].len()])))
            .filter(|&(a, b)| is_crease(&key(a, b)))
            .map(|(a, b)| length(a, b))
            .collect();
        if creases.is_empty() {
            continue;
        }
        creases.sort_by(f64::total_cmp);
        let width = RING * creases[creases.len() / 2];
        // (vertex on a crease, the edge's other end) -> the split point near that vertex; both faces of the edge use it
        let mut splits: HashMap<(u32, u32), u32> = HashMap::new();
        let mut changed = false;
        for &f in &patch {
            let face = &faces[f];
            let n = face.len();
            let mut walk: Vec<(u32, bool)> = Vec::new();
            for k in 0..n {
                let (u, v) = (face[k], face[(k + 1) % n]);
                walk.push((u, false));
                let e = key(u, v);
                if keep.contains(&e) || !faces_of[&e].iter().all(|g| inside.contains(g)) || faces_of[&e].len() != 2 {
                    continue; // the outline and the creases are never split
                }
                for (from, to) in [(u, v), (v, u)] {
                    if on_crease[from as usize] {
                        let t = (width / length(u, v)).min(REACH);
                        let id = *splits.entry((from, to)).or_insert_with(|| {
                            let (a, b) = (at(from), at(to));
                            fix.points.push([0, 1, 2].map(|c| (a[c] + t * (b[c] - a[c])) as f32));
                            (points.len() + fix.points.len() - 1) as u32
                        });
                        walk.push((id, true));
                    }
                }
            }
            if !walk.iter().any(|w| w.1) {
                continue;
            }
            // A corner on a crease beside one of its split points is cut off with it: the ring piece there.
            let m = walk.len();
            let cut: Vec<bool> =
                (0..m).map(|i| !walk[i].1 && on_crease[walk[i].0 as usize] && (walk[(i + m - 1) % m].1 || walk[(i + 1) % m].1)).collect();
            let kept: Vec<usize> = (0..m).filter(|&i| !cut[i]).collect();
            fix.removed.push(f as u32);
            changed = true;
            if kept.len() < 3 {
                fix.polygons.push(walk.iter().map(|w| w.0).collect());
                fix.source.push(f as u32);
                continue;
            }
            fix.polygons.push(kept.iter().map(|&i| walk[i].0).collect());
            fix.source.push(f as u32);
            for (j, &i) in kept.iter().enumerate() {
                let next = kept[(j + 1) % kept.len()];
                if (next + m - i) % m > 1 {
                    let piece: Vec<u32> = (0..=(next + m - i) % m).map(|s| walk[(i + s) % m].0).collect();
                    fix.polygons.push(piece);
                    fix.source.push(f as u32);
                }
            }
        }
        fix.patches += u32::from(changed);
    }
    fix.sizes = fix.polygons.iter().map(|p| p.len() as i32).collect();
    fix.corners = fix.polygons.iter().flatten().copied().collect();
    fix
}

/// # Safety
/// `points` holds `point_count` xyz triples; `face_sizes` `face_count` sizes whose sum is the length of
/// `face_verts`; `keep` `keep_count` vertex pairs. Free the result with `mc_star_fix_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_star_fix(
    points: *const [f32; 3],
    point_count: i32,
    face_sizes: *const i32,
    face_count: i32,
    face_verts: *const u32,
    keep: *const [u32; 2],
    keep_count: i32,
    flat_angle: f32,
) -> *mut StarFix {
    let slice = |n: i32| n.max(0) as usize;
    let points = if point_count > 0 { unsafe { std::slice::from_raw_parts(points, slice(point_count)) } } else { &[] };
    let sizes = if face_count > 0 { unsafe { std::slice::from_raw_parts(face_sizes, slice(face_count)) } } else { &[] };
    let total: usize = sizes.iter().map(|&s| slice(s)).sum();
    let verts = if total > 0 { unsafe { std::slice::from_raw_parts(face_verts, total) } } else { &[] };
    let keep = if keep_count > 0 { unsafe { std::slice::from_raw_parts(keep, slice(keep_count)) } } else { &[] };
    let mut faces = Vec::with_capacity(sizes.len());
    let mut at = 0;
    for &s in sizes {
        faces.push(verts[at..at + slice(s)].to_vec());
        at += slice(s);
    }
    Box::into_raw(Box::new(fix_star_fans(points, &faces, keep, flat_angle)))
}

/// # Safety
/// `fix` must come from `mc_star_fix`; the pointers stay valid until `mc_star_fix_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_star_fix_result(
    fix: *const StarFix,
    removed_count: *mut i32,
    removed: *mut *const u32,
    point_count: *mut i32,
    points: *mut *const f32,
    polygon_count: *mut i32,
    polygon_sizes: *mut *const i32,
    polygon_verts: *mut *const u32,
    source: *mut *const u32,
    patches: *mut i32,
) {
    let fix = unsafe { &*fix };
    unsafe {
        *removed_count = fix.removed.len() as i32;
        *removed = fix.removed.as_ptr();
        *point_count = fix.points.len() as i32;
        *points = fix.points.as_ptr().cast();
        *polygon_count = fix.polygons.len() as i32;
        *polygon_sizes = fix.sizes.as_ptr();
        *polygon_verts = fix.corners.as_ptr();
        *source = fix.source.as_ptr();
        *patches = fix.patches as i32;
    }
}

/// # Safety
/// `fix` must come from `mc_star_fix` (or be null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_star_fix_free(fix: *mut StarFix) {
    if !fix.is_null() {
        drop(unsafe { Box::from_raw(fix) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4 x 4 plate with a hole of radius 0.5, split the way export splits it: every triangle runs from the
    /// rim to a corner. `lift` bends the plate (z from x and y).
    fn star_plate(lift: impl Fn(f32, f32) -> f32) -> (Vec<[f32; 3]>, Vec<Vec<u32>>) {
        let mut points = vec![];
        for (x, y) in [(2.0f32, 2.0f32), (-2.0, 2.0), (-2.0, -2.0), (2.0, -2.0)] {
            points.push([x, y, lift(x, y)]);
        }
        for i in 0..16 {
            let a = std::f32::consts::TAU * i as f32 / 16.0;
            let (x, y) = (0.5 * a.cos(), 0.5 * a.sin());
            points.push([x, y, lift(x, y)]);
        }
        let rim = |i: usize| 4 + (i % 16) as u32;
        // counter-clockwise seen from +z: rim edges 0-3 fan to corner 0 (45 degrees), 4-7 to corner 1, ...,
        // and the rim vertex at 90 * (c + 1) degrees closes each side
        let mut faces: Vec<Vec<u32>> = (0..16).map(|i| vec![rim(i + 1), rim(i), (i / 4) as u32]).collect();
        faces.extend((0..4u32).map(|c| vec![c, (c + 1) % 4, rim(4 * (c as usize + 1))]));
        (points, faces)
    }

    fn segment_distance(p: P, a: P, b: P) -> f64 {
        let d = sub(b, a);
        let t = (dot(sub(p, a), d) / dot(d, d)).clamp(0.0, 1.0);
        let q = sub(p, [a[0] + t * d[0], a[1] + t * d[1], a[2] + t * d[2]]);
        dot(q, q).sqrt()
    }

    /// The new faces close up with each other and with the outline the old ones had, face +z, and every new
    /// vertex lies on an old edge; returns the furthest any face touching the hole reaches from its centre.
    fn check_ring(points: &[[f32; 3]], faces: &[Vec<u32>], fix: &StarFix) -> f64 {
        let all: Vec<P> = points.iter().chain(fix.points.iter()).map(|p| p.map(f64::from)).collect();
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for polygon in &fix.polygons {
            for k in 0..polygon.len() {
                *edges.entry((polygon[k], polygon[(k + 1) % polygon.len()])).or_default() += 1;
            }
        }
        let removed: HashSet<u32> = fix.removed.iter().copied().collect();
        let mut outline = HashSet::new();
        for (_, face) in faces.iter().enumerate().filter(|(f, _)| removed.contains(&(*f as u32))) {
            for k in 0..face.len() {
                outline.insert((face[k], face[(k + 1) % face.len()]));
            }
        }
        for (&(a, b), &n) in &edges {
            assert_eq!(n, 1, "edge {a}-{b} used {n} times");
            assert!(edges.contains_key(&(b, a)) || outline.contains(&(a, b)), "open edge {a}-{b}");
        }
        for polygon in &fix.polygons {
            assert!(newell(&polygon.iter().map(|&v| all[v as usize]).collect::<Vec<_>>())[2] > 0.0, "{polygon:?} flipped");
        }
        let old_edges: Vec<(P, P)> = faces
            .iter()
            .flat_map(|f| (0..f.len()).map(move |k| (f[k], f[(k + 1) % f.len()])))
            .map(|(a, b)| (all[a as usize], all[b as usize]))
            .collect();
        for p in &all[points.len()..] {
            assert!(old_edges.iter().any(|&(a, b)| segment_distance(*p, a, b) < 1e-5), "{p:?} is not on an old edge");
        }
        fix.polygons
            .iter()
            .filter(|polygon| polygon.iter().any(|&v| (4..20).contains(&v)))
            .flat_map(|polygon| polygon.iter().map(|&v| all[v as usize][0].hypot(all[v as usize][1])))
            .fold(0.0, f64::max)
    }

    #[test]
    fn flat_star_around_a_hole_gets_a_ring_along_its_rim() {
        let (points, faces) = star_plate(|_, _| 0.0);
        let fix = fix_star_fans(&points, &faces, &[], 12.0);
        assert_eq!(fix.patches, 1);
        assert_eq!(fix.removed.len(), faces.len());
        assert!(fix.points.iter().all(|p| p[2] == 0.0));
        // before, the faces at the rim reached the corners (2.8 from the centre)
        let reach = check_ring(&points, &faces, &fix);
        assert!(reach < 0.7, "faces at the rim reach {reach:.2}");
    }

    #[test]
    fn a_creased_rim_is_never_split() {
        // the hole's rim as hard edges with a wall beyond them, as on a real part
        let (mut points, mut faces) = star_plate(|_, _| 0.0);
        let rim = |i: usize| 4 + (i % 16) as u32;
        for i in 0..16 {
            let p = points[rim(i) as usize];
            points.push([p[0], p[1], -0.2]);
        }
        let low = |i: usize| 20 + (i % 16) as u32;
        faces.extend((0..16).map(|i| vec![rim(i), rim(i + 1), low(i + 1), low(i)]));
        let keep: Vec<[u32; 2]> = (0..16).map(|i| [rim(i), rim(i + 1)]).collect();
        let fix = fix_star_fans(&points, &faces, &keep, 12.0);
        assert_eq!(fix.patches, 1);
        assert!(fix.removed.iter().all(|&f| f < 20), "a wall face changed");
        let reach = check_ring(&points, &faces, &fix);
        assert!(reach < 0.7, "faces at the rim reach {reach:.2}");
    }

    #[test]
    fn a_clean_grid_is_left_alone() {
        let points: Vec<[f32; 3]> = (0..9).map(|i| [(i % 3) as f32, (i / 3) as f32, 0.0]).collect();
        let faces: Vec<Vec<u32>> =
            [0u32, 1, 3, 4].iter().flat_map(|&a| [vec![a, a + 1, a + 4], vec![a, a + 4, a + 3]]).collect();
        let fix = fix_star_fans(&points, &faces, &[], 12.0);
        assert_eq!((fix.patches, fix.polygons.len()), (0, 0));
    }
}
