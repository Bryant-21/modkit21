use std::collections::HashMap;

use glam::{DVec3, Mat4, Vec2, Vec4};

/// Even-odd rule; a polygon of fewer than three points holds nothing.
pub fn inside_polygon(p: Vec2, polygon: &[Vec2]) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn rectangle(a: Vec2, b: Vec2) -> Vec<Vec2> {
    vec![a, Vec2::new(b.x, a.y), b, Vec2::new(a.x, b.y)]
}

/// Where `point` lands in a viewport of `size` pixels (top-left origin), or none behind the camera.
pub fn project(view_proj: Mat4, size: [f32; 2], point: DVec3) -> Option<Vec2> {
    let p = point.as_vec3();
    let clip = view_proj * Vec4::new(p.x, p.y, p.z, 1.0);
    if clip.w <= 1e-6 {
        return None;
    }
    Some(Vec2::new((clip.x / clip.w + 1.0) / 2.0 * size[0], (1.0 - clip.y / clip.w) / 2.0 * size[1]))
}

pub fn lasso(points: &[DVec3], view_proj: Mat4, size: [f32; 2], polygon: &[Vec2]) -> Vec<usize> {
    points.iter().enumerate().filter(|(_, p)| project(view_proj, size, **p).is_some_and(|s| inside_polygon(s, polygon))).map(|(i, _)| i).collect()
}

/// The cutter matches picks to triangle middles at two decimals.
pub fn key(p: [f64; 3]) -> [i64; 3] {
    p.map(|c| (c * 100.0).round() as i64)
}

/// Finds the triangle middle nearest a point, within `reach`, by a grid of `reach`-sized cells.
pub struct Middles {
    middles: Vec<[f64; 3]>,
    exact: HashMap<[i64; 3], usize>,
    cells: HashMap<[i64; 3], Vec<usize>>,
    reach: f64,
}

impl Middles {
    pub fn new(middles: Vec<[f64; 3]>, reach: f64) -> Self {
        let mut cells: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
        let exact = middles.iter().enumerate().map(|(i, m)| (key(*m), i)).collect();
        for (i, m) in middles.iter().enumerate() {
            cells.entry(m.map(|c| (c / reach).floor() as i64)).or_default().push(i);
        }
        Self { middles, exact, cells, reach }
    }

    pub fn holds(&self, p: [f64; 3]) -> bool {
        self.exact.contains_key(&key(p))
    }

    pub fn nearest(&self, p: [f64; 3]) -> Option<[f64; 3]> {
        if let Some(&i) = self.exact.get(&key(p)) {
            return Some(self.middles[i]);
        }
        let cell = p.map(|c| (c / self.reach).floor() as i64);
        let d2 = |m: &[f64; 3]| (0..3).map(|k| (m[k] - p[k]).powi(2)).sum::<f64>();
        let mut best: Option<(f64, [f64; 3])> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for &i in self.cells.get(&[cell[0] + dx, cell[1] + dy, cell[2] + dz]).into_iter().flatten() {
                        let d = d2(&self.middles[i]);
                        if d <= self.reach * self.reach && best.is_none_or(|(b, _)| d < b) {
                            best = Some((d, self.middles[i]));
                        }
                    }
                }
            }
        }
        best.map(|(_, m)| m)
    }
}

/// Mirrors X, snaps each point to the nearest triangle middle (ones with none are left out), and returns
/// those not already in `points`.
pub fn mirror_x(points: &[[f64; 3]], middles: &Middles) -> Vec<[f64; 3]> {
    let held: std::collections::HashSet<[i64; 3]> = points.iter().map(|p| key(*p)).collect();
    let mut out: Vec<[f64; 3]> = Vec::new();
    let mut added = std::collections::HashSet::new();
    for p in points {
        if let Some(m) = middles.nearest([-p[0], p[1], p[2]])
            && !held.contains(&key(m))
            && added.insert(key(m))
        {
            out.push(m);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lasso_takes_the_middles_that_project_inside() {
        let view_proj = Mat4::from_scale(glam::Vec3::splat(0.1));
        let points = [DVec3::new(0.0, 0.0, 0.0), DVec3::new(5.0, 5.0, 0.0), DVec3::new(-8.0, -8.0, 0.0)];
        // Pixels: a 200x200 view, so world (0,0) is (100,100) and (5,5) is (150,50).
        let square = rectangle(Vec2::new(90.0, 40.0), Vec2::new(160.0, 110.0));
        assert_eq!(lasso(&points, view_proj, [200.0, 200.0], &square), vec![0, 1]);
        let triangle = [Vec2::new(0.0, 200.0), Vec2::new(40.0, 200.0), Vec2::new(0.0, 160.0)];
        assert_eq!(lasso(&points, view_proj, [200.0, 200.0], &triangle), vec![2]);
    }

    #[test]
    fn mirror_snaps_to_the_other_sides_triangles() {
        let middles = Middles::new(vec![[10.0, 5.0, 1.0], [-10.004, 5.0, 1.0], [3.0, 0.0, 0.0]], 0.5);
        assert_eq!(mirror_x(&[[10.0, 5.0, 1.0], [3.0, 0.0, 0.0]], &middles), vec![[-10.004, 5.0, 1.0]]);
        assert!(middles.holds([3.001, 0.0, 0.0]));
        assert_eq!(middles.nearest([9.8, 5.1, 1.0]), Some([10.0, 5.0, 1.0]));
        assert_eq!(middles.nearest([0.0, 0.0, 0.0]), None);
    }
}
