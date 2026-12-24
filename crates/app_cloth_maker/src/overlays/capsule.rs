use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::Vec3;

use crate::scene::{CapsuleData, SphereData};

pub const FILL_COLOR: [f32; 4] = [0.3, 0.5, 0.8, 0.25];
pub const WIRE_COLOR: [f32; 4] = [0.4, 0.6, 0.9, 0.8];
const LON_SEGS: usize = 16;
const LAT_SEGS: usize = 8;

/// Triangle vertices and wire line-pair vertices.
pub type ShapeMesh = (Vec<[f32; 3]>, Vec<[f32; 3]>);

fn lon(i: usize) -> f32 {
    TAU * i as f32 / LON_SEGS as f32
}

pub fn capsule_mesh(start: [f32; 3], end: [f32; 3], radius: f32) -> ShapeMesh {
    let (start, end) = (Vec3::from(start), Vec3::from(end));
    let axis = end - start;
    let length = axis.length();
    if length < 1e-6 {
        return sphere_mesh(start.to_array(), radius);
    }
    let axis_n = axis / length;
    let mut up = Vec3::Z;
    if axis_n.dot(up).abs() > 0.99 {
        up = Vec3::X;
    }
    let right = axis_n.cross(up).normalize();
    let up = right.cross(axis_n);
    let cylinder = |a: f32, t: f32| start + axis * t + right * a.cos() * radius + up * a.sin() * radius;
    let cap = |a: f32, v: f32, at_end: bool| {
        let ring = (right * a.cos() * v.cos() + up * a.sin() * v.cos()) * radius;
        if at_end {
            end + ring + axis_n * v.sin() * radius
        } else {
            start + ring - axis_n * v.sin() * radius
        }
    };
    let (mut tris, mut wires) = (Vec::new(), Vec::new());
    for i in 0..LON_SEGS {
        let (a0, a1) = (lon(i), lon(i + 1));
        let (p00, p10, p01, p11) = (cylinder(a0, 0.0), cylinder(a1, 0.0), cylinder(a0, 1.0), cylinder(a1, 1.0));
        tris.extend([p00, p10, p01, p10, p11, p01]);
        wires.extend([p00, p10, p00, p01]);
    }
    let half = LAT_SEGS / 2;
    for at_end in [false, true] {
        for j in 0..half {
            let v0 = FRAC_PI_2 * j as f32 / half as f32;
            let v1 = FRAC_PI_2 * (j + 1) as f32 / half as f32;
            for i in 0..LON_SEGS {
                let (a0, a1) = (lon(i), lon(i + 1));
                let (p00, p10, p01, p11) =
                    (cap(a0, v0, at_end), cap(a1, v0, at_end), cap(a0, v1, at_end), cap(a1, v1, at_end));
                tris.extend([p00, p10, p01, p10, p11, p01]);
                if j == 0 {
                    wires.extend([p00, p10]);
                }
                if i % 4 == 0 {
                    wires.extend([p00, p01]);
                }
            }
        }
    }
    (to_arrays(tris), to_arrays(wires))
}

pub fn sphere_mesh(center: [f32; 3], radius: f32) -> ShapeMesh {
    let center = Vec3::from(center);
    let point = |a: f32, v: f32| center + radius * Vec3::new(v.sin() * a.cos(), v.sin() * a.sin(), v.cos());
    let (mut tris, mut wires) = (Vec::new(), Vec::new());
    for j in 0..LAT_SEGS {
        let v0 = PI * j as f32 / LAT_SEGS as f32;
        let v1 = PI * (j + 1) as f32 / LAT_SEGS as f32;
        for i in 0..LON_SEGS {
            let (a0, a1) = (lon(i), lon(i + 1));
            let (p00, p10, p01, p11) = (point(a0, v0), point(a1, v0), point(a0, v1), point(a1, v1));
            tris.extend([p00, p10, p01, p10, p11, p01]);
            if j == 0 {
                wires.extend([p00, p10]);
            }
            if i % 4 == 0 {
                wires.extend([p00, p01]);
            }
        }
    }
    (to_arrays(tris), to_arrays(wires))
}

fn to_arrays(points: Vec<Vec3>) -> Vec<[f32; 3]> {
    points.into_iter().map(|p| p.to_array()).collect()
}

pub fn collider_meshes(capsules: &[CapsuleData], spheres: &[SphereData]) -> ShapeMesh {
    let meshes = capsules
        .iter()
        .map(|c| capsule_mesh(c.start, c.end, c.radius))
        .chain(spheres.iter().map(|s| sphere_mesh(s.center, s.radius)));
    let (mut tris, mut wires) = (Vec::new(), Vec::new());
    for (t, w) in meshes {
        tris.extend(t);
        wires.extend(w);
    }
    (tris, wires)
}
