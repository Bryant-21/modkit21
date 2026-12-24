//! How far each vertex of a posed part sits behind the surface of the other parts.

use std::collections::HashMap;

use glam::Vec3;

/// Search radius: a vertex deeper than this behind a surface is not seen (the nearest triangle is out of reach).
pub const REACH: f32 = 8.0;
/// How far the confirming rays travel.
const RAY_LENGTH: f32 = 40.0;
/// Rays that must leave through a back face for a vertex to count as inside (of [`RAY_DIRECTIONS`]).
const VOTES_INSIDE: usize = 9;
const RAY_DIRECTIONS: [Vec3; 14] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
    Vec3::new(1.0, 1.0, 1.0),
    Vec3::new(1.0, 1.0, -1.0),
    Vec3::new(1.0, -1.0, 1.0),
    Vec3::new(1.0, -1.0, -1.0),
    Vec3::new(-1.0, 1.0, 1.0),
    Vec3::new(-1.0, 1.0, -1.0),
    Vec3::new(-1.0, -1.0, 1.0),
    Vec3::new(-1.0, -1.0, -1.0),
];

pub struct Surface<'a> {
    pub points: &'a [Vec3],
    pub triangles: &'a [[u32; 3]],
}

#[derive(Clone, Debug, Default)]
pub struct VertexDepth {
    pub depth: Vec<f32>,
    /// Index of the surface each vertex is deepest in; meaningless where `depth` is 0.
    pub into: Vec<usize>,
}

struct Grid<'a> {
    surface: &'a Surface<'a>,
    cells: HashMap<[i32; 3], Vec<u32>>,
    /// +1 when the triangles wind so their normals point away from the mesh's middle, -1 when inward (Bethesda NIFs often do).
    facing: f32,
}

fn cell_of(p: Vec3) -> [i32; 3] {
    let c = (p / REACH).floor();
    [c.x as i32, c.y as i32, c.z as i32]
}

impl<'a> Grid<'a> {
    fn new(surface: &'a Surface<'a>) -> Grid<'a> {
        let mut cells: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
        let middle = surface.points.iter().copied().sum::<Vec3>() / surface.points.len().max(1) as f32;
        let mut outward = 0.0;
        for (t, tri) in surface.triangles.iter().enumerate() {
            let corners = tri.map(|i| surface.points[i as usize]);
            outward += (corners[1] - corners[0]).cross(corners[2] - corners[0]).dot((corners[0] + corners[1] + corners[2]) / 3.0 - middle);
            let (lo, hi) = (cell_of(corners[0].min(corners[1]).min(corners[2])), cell_of(corners[0].max(corners[1]).max(corners[2])));
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    for z in lo[2]..=hi[2] {
                        cells.entry([x, y, z]).or_default().push(t as u32);
                    }
                }
            }
        }
        Grid { surface, cells, facing: if outward < 0.0 { -1.0 } else { 1.0 } }
    }

    fn corners(&self, t: u32) -> [Vec3; 3] {
        self.surface.triangles[t as usize].map(|i| self.surface.points[i as usize])
    }

    /// Distance from `p` to the nearest triangle within [`REACH`] when `p` is behind it and most rays from `p`
    /// leave this surface through a back face; 0 otherwise.
    fn depth(&self, p: Vec3) -> f32 {
        let [cx, cy, cz] = cell_of(p);
        let (mut best, mut behind) = (REACH * REACH, false);
        for x in cx - 1..=cx + 1 {
            for y in cy - 1..=cy + 1 {
                for z in cz - 1..=cz + 1 {
                    for &t in self.cells.get(&[x, y, z]).into_iter().flatten() {
                        let [a, b, c] = self.corners(t);
                        let normal = (b - a).cross(c - a);
                        if normal.length_squared() <= 1e-12 {
                            continue;
                        }
                        let offset = p - closest_on_triangle(p, a, b, c);
                        let distance = offset.length_squared();
                        if distance < best {
                            best = distance;
                            // shortcut: the face normal gives the sign, which can be wrong when the nearest
                            // point is on an edge or vertex; the ray vote below catches most of those.
                            behind = offset.dot(normal) * self.facing < 0.0;
                        }
                    }
                }
            }
        }
        if behind && self.votes_inside(p) >= VOTES_INSIDE { best.sqrt() } else { 0.0 }
    }

    fn votes_inside(&self, p: Vec3) -> usize {
        RAY_DIRECTIONS.iter().filter(|d| self.first_hit_is_back_face(p, d.normalize())).count()
    }

    fn first_hit_is_back_face(&self, origin: Vec3, dir: Vec3) -> bool {
        let mut cell = cell_of(origin);
        let step = dir.to_array().map(|d| if d > 0.0 { 1 } else { -1 });
        let next_edge = |axis: usize| (cell[axis] + i32::from(step[axis] > 0)) as f32 * REACH;
        let mut t_max = [0, 1, 2].map(|k| if dir[k] == 0.0 { f32::INFINITY } else { (next_edge(k) - origin[k]) / dir[k] });
        let t_delta = [0, 1, 2].map(|k| if dir[k] == 0.0 { f32::INFINITY } else { REACH / dir[k].abs() });
        let (mut nearest, mut back) = (f32::INFINITY, false);
        loop {
            for &t in self.cells.get(&cell).into_iter().flatten() {
                let [a, b, c] = self.corners(t);
                if let Some(hit) = ray_triangle(origin, dir, a, b, c) {
                    if hit < nearest && hit <= RAY_LENGTH {
                        nearest = hit;
                        back = dir.dot((b - a).cross(c - a)) * self.facing > 0.0;
                    }
                }
            }
            let axis = if t_max[0] < t_max[1] && t_max[0] < t_max[2] { 0 } else if t_max[1] < t_max[2] { 1 } else { 2 };
            // A hit inside the cell just walked is the first one: later cells start farther along the ray.
            if nearest <= t_max[axis] || t_max[axis] > RAY_LENGTH {
                return nearest.is_finite() && back;
            }
            cell[axis] += step[axis];
            t_max[axis] += t_delta[axis];
        }
    }
}

/// Distance along the ray to the triangle, two-sided.
fn ray_triangle(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let h = dir.cross(ac);
    let det = ab.dot(h);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(h) / det;
    let q = s.cross(ab);
    let v = dir.dot(q) / det;
    let t = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1e-4).then_some(t)
}

fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denominator = 1.0 / (va + vb + vc);
    a + ab * (vb * denominator) + ac * (vc * denominator)
}

fn bit(index: usize) -> u128 {
    1u128.checked_shl(index as u32).unwrap_or(0)
}

/// Per vertex of the first `bodies` surfaces, the set of other body surfaces it is already behind in
/// `surfaces` (the rest pose): overlap by design, never counted as clipping.
pub fn rest_mask(surfaces: &[Surface], bodies: usize) -> Vec<Vec<u128>> {
    let grids: Vec<Grid> = surfaces[..bodies].iter().map(|s| Grid::new(s)).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..bodies)
            .map(|a| {
                let grids = &grids;
                scope.spawn(move || {
                    surfaces[a].points.iter().map(|&p| (0..bodies).filter(|&b| b != a && grids[b].depth(p) > 0.0).fold(0u128, |m, b| m | bit(b))).collect()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("rest mask thread")).collect()
    })
}

/// Per surface, per vertex: the deepest it sits behind any other surface, skipping the (vertex, surface)
/// pairs in `mask[surface][vertex]`; surfaces past the end of `mask` are unmasked. Surfaces from `bodies` on are
/// the weapon's parts, which overlap each other by design (bolt inside receiver) and are not tested against each other.
pub fn penetration(surfaces: &[Surface], bodies: usize, mask: &[Vec<u128>]) -> Vec<VertexDepth> {
    let grids: Vec<Grid> = surfaces.iter().map(|s| Grid::new(s)).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..surfaces.len())
            .map(|a| {
                let grids = &grids;
                scope.spawn(move || {
                    let mut out = VertexDepth { depth: vec![0.0; surfaces[a].points.len()], into: vec![0; surfaces[a].points.len()] };
                    for (v, &p) in surfaces[a].points.iter().enumerate() {
                        let skip = mask.get(a).map_or(0, |m| m[v]);
                        for (b, grid) in grids.iter().enumerate().filter(|(b, _)| *b != a && skip & bit(*b) == 0 && (a < bodies || *b < bodies)) {
                            let depth = grid.depth(p);
                            if depth > out.depth[v] {
                                out.depth[v] = depth;
                                out.into[v] = b;
                            }
                        }
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("penetration thread")).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(lo: Vec3, hi: Vec3) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let points: Vec<Vec3> = (0..8).map(|i| Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z })).collect();
        let quads = [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]];
        let center = (lo + hi) * 0.5;
        let triangles = quads
            .iter()
            .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
            .map(|t: [u32; 3]| {
                let [a, b, c] = t.map(|i| points[i as usize]);
                if (b - a).cross(c - a).dot((a + b + c) / 3.0 - center) < 0.0 { [t[0], t[2], t[1]] } else { t }
            })
            .collect();
        (points, triangles)
    }

    #[test]
    fn overlapping_boxes_report_the_overlap_depth() {
        let (pa, ta) = boxed(Vec3::new(9.0, 2.0, 2.0), Vec3::new(19.0, 8.0, 8.0));
        let (pb, tb) = boxed(Vec3::ZERO, Vec3::splat(10.0));
        let surfaces = [Surface { points: &pa, triangles: &ta }, Surface { points: &pb, triangles: &tb }];
        let out = penetration(&surfaces, 2, &[]);
        assert_eq!(out[0].depth.iter().filter(|d| (**d - 1.0).abs() < 1e-4).count(), 4);
        assert_eq!(out[0].depth.iter().filter(|d| **d > 0.0).count(), 4);
        assert!(out[1].depth.iter().all(|d| *d == 0.0));
    }

    #[test]
    fn inward_winding_gives_the_same_depth() {
        let (pa, ta) = boxed(Vec3::new(9.0, 2.0, 2.0), Vec3::new(19.0, 8.0, 8.0));
        let (pb, tb) = boxed(Vec3::ZERO, Vec3::splat(10.0));
        let flipped: Vec<[u32; 3]> = tb.iter().map(|t| [t[0], t[2], t[1]]).collect();
        let surfaces = [Surface { points: &pa, triangles: &ta }, Surface { points: &pb, triangles: &flipped }];
        assert_eq!(penetration(&surfaces, 2, &[])[0].depth.iter().filter(|d| (**d - 1.0).abs() < 1e-4).count(), 4);
    }

    #[test]
    fn an_open_decal_floating_over_a_face_marks_nothing_behind_it() {
        let (box_points, box_triangles) = boxed(Vec3::ZERO, Vec3::splat(10.0));
        let decal = [Vec3::new(12.0, 0.0, 0.0), Vec3::new(12.0, 10.0, 0.0), Vec3::new(12.0, 10.0, 10.0), Vec3::new(12.0, 0.0, 10.0)];
        let decal_triangles = [[0, 1, 2], [0, 2, 3]];
        let surfaces = [Surface { points: &box_points, triangles: &box_triangles }, Surface { points: &decal, triangles: &decal_triangles }];
        assert!(penetration(&surfaces, 2, &[])[0].depth.iter().all(|d| *d == 0.0));
    }

    #[test]
    fn a_body_inside_a_body_at_rest_is_masked_but_a_weapon_is_not() {
        let (outer, to) = boxed(Vec3::ZERO, Vec3::splat(10.0));
        let (inner, ti) = boxed(Vec3::splat(1.0), Vec3::splat(9.0));
        let surfaces = [Surface { points: &outer, triangles: &to }, Surface { points: &inner, triangles: &ti }];
        let both_bodies = penetration(&surfaces, 2, &rest_mask(&surfaces, 2));
        assert!(both_bodies[1].depth.iter().all(|d| *d == 0.0));
        let weapon_inside = penetration(&surfaces, 1, &rest_mask(&surfaces, 1));
        assert!(weapon_inside[1].depth.iter().all(|d| (d - 1.0).abs() < 1e-4));
    }
}
