use std::collections::BTreeSet;

use glam::Vec3;

pub const REGION_COLOR: [f32; 4] = [0.2, 0.5, 0.8, 0.35];
pub const PIN_COLOR: [f32; 4] = [0.9, 0.5, 0.1, 0.45];

/// Flattened triangle corners of the valid `indices`, in index order.
pub fn region_vertices(vertices: &[[f32; 3]], triangles: &[[u32; 3]], indices: &BTreeSet<usize>) -> Vec<[f32; 3]> {
    indices
        .iter()
        .filter_map(|&i| triangles.get(i))
        .flat_map(|t| t.map(|v| vertices[v as usize]))
        .collect()
}

pub fn pin_triangles(triangles: &[[u32; 3]], pins: &BTreeSet<usize>) -> BTreeSet<usize> {
    triangles
        .iter()
        .enumerate()
        .filter(|(_, t)| t.iter().any(|v| pins.contains(&(*v as usize))))
        .map(|(i, _)| i)
        .collect()
}

/// Pulls each corner a little toward the eye: a polygon offset, without z-fighting on the mesh.
pub fn lift_toward(points: &mut [[f32; 3]], eye: Vec3, amount: f32) {
    for p in points {
        let v = Vec3::from(*p);
        *p = (v + (eye - v).normalize_or_zero() * amount).to_array();
    }
}
