//! 4x3 transforms in 3ds Max's row-vector layout: rows 0..3 are the scaled X/Y/Z axes, row 3 the
//! translation, and `p' = p * M`. Havok and Max are both Z-up in game units, so no axis swap.

use havok_native::animation::parsers::BonePose;

pub type Tm = [[f64; 3]; 4];

pub const IDENTITY: Tm = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]];

fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let [x, y, z, w] = q;
    let u = [x, y, z];
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let t = cross(u, v).map(|c| 2.0 * c);
    let ut = cross(u, t);
    [v[0] + w * t[0] + ut[0], v[1] + w * t[1] + ut[1], v[2] + w * t[2] + ut[2]]
}

pub fn from_pose(pose: &BonePose) -> Tm {
    let q = pose.q.map(f64::from);
    let mut tm = IDENTITY;
    for axis in 0..3 {
        let mut basis = [0.0; 3];
        basis[axis] = 1.0;
        tm[axis] = rotate(q, basis).map(|c| c * f64::from(pose.s[axis]));
    }
    tm[3] = pose.t.map(f64::from);
    tm
}

/// Inverse of `from_pose`: row lengths are the scale, the normalized rows the rotation.
pub fn to_pose(tm: &Tm) -> BonePose {
    let det = tm[0][0] * (tm[1][1] * tm[2][2] - tm[1][2] * tm[2][1]) - tm[0][1] * (tm[1][0] * tm[2][2] - tm[1][2] * tm[2][0]) + tm[0][2] * (tm[1][0] * tm[2][1] - tm[1][1] * tm[2][0]);
    // A mirrored matrix (NIF scale keys can go negative) is a rotation with a negative scale.
    let sign = if det < 0.0 { -1.0 } else { 1.0 };
    let s = [0, 1, 2].map(|r| sign * (0..3).map(|c| tm[r][c] * tm[r][c]).sum::<f64>().sqrt().max(1e-12));
    let m = [0, 1, 2].map(|r| [0, 1, 2].map(|c| tm[r][c] / s[r]));
    // Rows are the rotated basis vectors, so m is the transpose of the column-vector rotation matrix.
    let trace = m[0][0] + m[1][1] + m[2][2];
    let q = if trace > 0.0 {
        let k = 2.0 * (1.0 + trace).sqrt();
        [(m[1][2] - m[2][1]) / k, (m[2][0] - m[0][2]) / k, (m[0][1] - m[1][0]) / k, k / 4.0]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let k = 2.0 * (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        [k / 4.0, (m[1][0] + m[0][1]) / k, (m[2][0] + m[0][2]) / k, (m[1][2] - m[2][1]) / k]
    } else if m[1][1] > m[2][2] {
        let k = 2.0 * (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        [(m[1][0] + m[0][1]) / k, k / 4.0, (m[2][1] + m[1][2]) / k, (m[2][0] - m[0][2]) / k]
    } else {
        let k = 2.0 * (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        [(m[2][0] + m[0][2]) / k, (m[2][1] + m[1][2]) / k, k / 4.0, (m[0][1] - m[1][0]) / k]
    };
    let len = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    BonePose { t: tm[3].map(|v| v as f32), q: q.map(|v| (v / len) as f32), s: s.map(|v| v as f32) }
}

/// `a` then `b`: the child's local `a` placed in its parent's world `b`.
pub fn mul(a: &Tm, b: &Tm) -> Tm {
    let mut out = [[0.0; 3]; 4];
    for row in 0..4 {
        for col in 0..3 {
            out[row][col] = (0..3).map(|k| a[row][k] * b[k][col]).sum::<f64>() + if row == 3 { b[3][col] } else { 0.0 };
        }
    }
    out
}

pub fn inverse_rigid(m: &Tm) -> Tm {
    let mut out = IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = m[c][r];
        }
    }
    for c in 0..3 {
        out[3][c] = -(0..3).map(|k| m[3][k] * out[k][c]).sum::<f64>();
    }
    out
}

pub fn inverse(m: &Tm) -> Tm {
    let a = |r: usize, c: usize| m[r][c];
    let cof = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        a(r1, c1) * a(r2, c2) - a(r1, c2) * a(r2, c1)
    };
    let det = (0..3).map(|c| a(0, c) * cof(0, c)).sum::<f64>();
    let mut out = IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = cof(c, r) / det;
        }
    }
    for c in 0..3 {
        out[3][c] = -(0..3).map(|k| m[3][k] * out[k][c]).sum::<f64>();
    }
    out
}

pub fn local(child_world: &Tm, parent_world: &Tm) -> Tm {
    mul(child_world, &inverse_rigid(parent_world))
}

pub fn world_matrices(poses: &[BonePose], parents: &[i32]) -> Vec<Tm> {
    let mut world: Vec<Tm> = Vec::with_capacity(poses.len());
    for (i, pose) in poses.iter().enumerate() {
        let tm = from_pose(pose);
        let parent = parents.get(i).copied().unwrap_or(-1);
        world.push(if parent >= 0 && (parent as usize) < i { mul(&tm, &world[parent as usize]) } else { tm });
    }
    world
}

pub fn translation_distance(a: &Tm, b: &Tm) -> f64 {
    (0..3).map(|c| (a[3][c] - b[3][c]).powi(2)).sum::<f64>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(t: [f32; 3], q: [f32; 4]) -> BonePose {
        BonePose { t, q, s: [1.0; 3] }
    }

    #[test]
    fn inverse_undoes_scaled_transform() {
        let mut tm = from_pose(&pose([4.0, -1.0, 2.5], [0.3, -0.5, 0.7, 0.4].map(|v| v / 0.99f32.sqrt())));
        for row in tm.iter_mut().take(3) {
            *row = row.map(|v| v * 1.7);
        }
        let back = mul(&tm, &inverse(&tm));
        for r in 0..4 {
            for c in 0..3 {
                assert!((back[r][c] - IDENTITY[r][c]).abs() < 1e-9, "{back:?}");
            }
        }
    }

    #[test]
    fn to_pose_inverts_from_pose() {
        let rotations = [[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.3, -0.5, 0.7, 0.4]];
        for q in rotations {
            let len = q.iter().map(|v: &f32| v * v).sum::<f32>().sqrt();
            let q = q.map(|v| v / len);
            let back = to_pose(&from_pose(&BonePose { t: [1.0, -2.0, 3.0], q, s: [1.0; 3] }));
            let dot: f32 = (0..4).map(|i| back.q[i] * q[i]).sum();
            assert!(dot.abs() > 0.99999, "{q:?} -> {:?}", back.q);
            assert_eq!(back.t, [1.0, -2.0, 3.0]);
        }
    }

    #[test]
    fn child_world_and_local_round_trip() {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let poses = [pose([1.0, 2.0, 3.0], [0.0, 0.0, h, h]), pose([10.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0])];
        let world = world_matrices(&poses, &[-1, 0]);
        assert!((world[1][3][0] - 1.0).abs() < 1e-5 && (world[1][3][1] - 12.0).abs() < 1e-5, "{:?}", world[1]);
        let back = local(&world[1], &world[0]);
        assert!((back[3][0] - 10.0).abs() < 1e-5 && back[3][1].abs() < 1e-5);
    }
}
