//! Mesh utilities behind the Max tools: segment bone IDs, half-float precision, node scale checks.

use std::ffi::{CStr, c_char};
use std::io::Cursor;

use nif_core_native::io::{BasicReader, BasicWriter};
use nif_core_native::model::NifValue;

use crate::xform::Tm;

/// A sub-segment's Bone ID: Bethesda's CRC32 of the lowercased bone name (MaleBody's LLeg_Thigh parts).
pub fn bone_id(name: &str) -> u32 {
    materials_native::cdb::bethesda_crc32(name.to_ascii_lowercase().as_bytes())
}

pub fn as_half(value: f32) -> f32 {
    let mut bytes = Vec::new();
    let written = BasicWriter::new(&mut bytes).write_hfloat(&NifValue::Float(f64::from(value)));
    match written.ok().and_then(|_| BasicReader::new(Cursor::new(bytes)).read_hfloat().ok()) {
        Some(NifValue::Float(f)) => f as f32,
        _ => f32::NAN,
    }
}

/// NIF nodes keep one scale; `tm`'s row lengths are its X/Y/Z scale.
pub fn scale_warning(name: &str, tm: &Tm) -> Option<String> {
    let s = [0, 1, 2].map(|r| (tm[r][0].powi(2) + tm[r][1].powi(2) + tm[r][2].powi(2)).sqrt());
    let (lo, hi) = (s[0].min(s[1]).min(s[2]), s[0].max(s[1]).max(s[2]));
    (hi - lo > 1e-4 * hi.max(1.0)).then(|| {
        format!("{name}: non-uniform scale ({:.4}, {:.4}, {:.4}) is written as {:.4}; Reset XForm on it before export", s[0], s[1], s[2], s[0])
    })
}

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn degrees_between(u: P, v: P) -> f64 {
    let dot = |a: P, b: P| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (lu, lv) = (dot(u, u).sqrt(), dot(v, v).sqrt());
    if lu < 1e-12 || lv < 1e-12 { 0.0 } else { (dot(u, v) / (lu * lv)).clamp(-1.0, 1.0).acos().to_degrees() }
}

/// The edges to remove so that pairs of triangles become quads again, as vertex pairs (low first).
/// A model exported as triangles was quads before: two triangles in one plane are one quad. An edge is removed
/// only when exactly two triangles share it, it is not in `keep`, the triangles are at most `flat_angle` degrees
/// apart and the quad's corners are between 15 and 165 degrees. The flattest, squarest quads are made first and
/// each triangle is used once.
pub fn quad_diagonals(points: &[[f32; 3]], triangles: &[[u32; 3]], keep: &[[u32; 2]], flat_angle: f32) -> Vec<[u32; 2]> {
    let at = |v: u32| points[v as usize].map(f64::from);
    let normal = |t: u32| {
        let [a, b, c] = triangles[t as usize];
        cross(sub(at(b), at(a)), sub(at(c), at(a)))
    };
    let keep: std::collections::HashSet<(u32, u32)> = keep.iter().map(|e| (e[0].min(e[1]), e[0].max(e[1]))).collect();
    // (low vertex, high vertex, triangle, the triangle's third vertex), sorted so both sides of an edge are adjacent
    let mut sides = Vec::with_capacity(triangles.len() * 3);
    for (t, tri) in triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            sides.push((a.min(b), a.max(b), t as u32, tri[(k + 2) % 3]));
        }
    }
    sides.sort_unstable();
    let mut candidates = Vec::new();
    for edge in sides.chunk_by(|x, y| (x.0, x.1) == (y.0, y.1)) {
        let [(a, b, t0, c), (_, _, t1, d)] = *edge else { continue };
        if t0 == t1 || keep.contains(&(a, b)) {
            continue;
        }
        let bend = degrees_between(normal(t0), normal(t1));
        if bend > f64::from(flat_angle) {
            continue;
        }
        let (pa, pb, pc, pd) = (at(a), at(b), at(c), at(d));
        let corners = [
            degrees_between(sub(pc, pa), sub(pb, pa)) + degrees_between(sub(pb, pa), sub(pd, pa)),
            degrees_between(sub(pa, pc), sub(pb, pc)),
            degrees_between(sub(pc, pb), sub(pa, pb)) + degrees_between(sub(pa, pb), sub(pd, pb)),
            degrees_between(sub(pa, pd), sub(pb, pd)),
        ];
        if corners.iter().any(|c| !(15.0..=165.0).contains(c)) {
            continue;
        }
        let skew = corners.iter().map(|c| (c - 90.0).abs()).fold(0.0, f64::max);
        candidates.push((bend * 4.0 + skew, a, b, t0, t1));
    }
    candidates.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    let mut used = vec![false; triangles.len()];
    let mut diagonals = Vec::new();
    for (_, a, b, t0, t1) in candidates {
        if !used[t0 as usize] && !used[t1 as usize] {
            used[t0 as usize] = true;
            used[t1 as usize] = true;
            diagonals.push([a, b]);
        }
    }
    diagonals
}

/// # Safety
/// `points` holds `point_count` xyz triples, `triangles` `triangle_count` vertex triples (each below
/// `point_count`), `keep` `keep_count` vertex pairs, and `diagonals` has room for `triangle_count / 2` pairs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_quad_diagonals(
    points: *const [f32; 3],
    point_count: i32,
    triangles: *const [u32; 3],
    triangle_count: i32,
    keep: *const [u32; 2],
    keep_count: i32,
    flat_angle: f32,
    diagonals: *mut [u32; 2],
) -> i32 {
    if point_count <= 0 || triangle_count <= 0 {
        return 0;
    }
    let (points, triangles) =
        unsafe { (std::slice::from_raw_parts(points, point_count as usize), std::slice::from_raw_parts(triangles, triangle_count as usize)) };
    let keep = if keep_count > 0 { unsafe { std::slice::from_raw_parts(keep, keep_count as usize) } } else { &[] };
    let found = quad_diagonals(points, triangles, keep, flat_angle);
    unsafe { std::slice::from_raw_parts_mut(diagonals, found.len()) }.copy_from_slice(&found);
    found.len() as i32
}

/// # Safety
/// `name` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_bone_id(name: *const c_char) -> u32 {
    bone_id(&unsafe { CStr::from_ptr(name) }.to_string_lossy())
}

/// # Safety
/// `values` and `errors` must hold `count` floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_half_errors(values: *const f32, count: i32, errors: *mut f32) {
    let n = count.max(0) as usize;
    let (values, errors) = unsafe { (std::slice::from_raw_parts(values, n), std::slice::from_raw_parts_mut(errors, n)) };
    for (v, e) in values.iter().zip(errors) {
        *e = (as_half(*v) - v).abs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_ids_match_vanilla_male_body() {
        let ids = ["LLeg_Thigh", "LLeg_Calf", "RLeg_Thigh", "RLeg_Calf", "LArm_UpperArm", "LArm_ForeArm1", "RArm_UpperArm", "RArm_ForeArm1", "Chest", "Neck", "SPINE1", "SPINE2", "Pelvis"]
            .map(|n| (n, bone_id(n)));
        let found = |id: u32| ids.iter().find(|(_, b)| *b == id).map(|(n, _)| *n);
        assert!(found(3001185871).is_some(), "{ids:?}");
        assert!(found(4228111397).is_some(), "{ids:?}");
    }

    #[test]
    fn half_errors_grow_with_magnitude() {
        assert_eq!(as_half(0.5), 0.5);
        assert!((as_half(1000.3) - 1000.3).abs() > 0.05);
        assert!((as_half(10.001) - 10.001).abs() < 0.01);
        let values = [1.0f32, 2049.0, 0.1];
        let mut errors = [0.0f32; 3];
        unsafe { mc_half_errors(values.as_ptr(), 3, errors.as_mut_ptr()) };
        assert_eq!(errors[0], 0.0);
        assert_eq!(errors[1], 1.0);
        assert!(errors[2] > 0.0 && errors[2] < 1e-4);
    }

    #[test]
    fn triangulated_box_pairs_into_its_six_sides() {
        let points: Vec<[f32; 3]> = (0..8).map(|i| [(i & 1) as f32 * 2.0, (i >> 1 & 1) as f32 * 3.0, (i >> 2) as f32]).collect();
        let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let triangles: Vec<[u32; 3]> = sides.iter().flat_map(|s| [[s[0], s[1], s[2]], [s[0], s[2], s[3]]]).collect();
        let mut found = quad_diagonals(&points, &triangles, &[], 12.0);
        found.sort_unstable();
        let mut expected: Vec<[u32; 2]> = sides.iter().map(|s| [s[0].min(s[2]), s[0].max(s[2])]).collect();
        expected.sort_unstable();
        assert_eq!(found, expected);

        assert_eq!(quad_diagonals(&points, &triangles, &[[3, 0]], 12.0).len(), 5, "a kept edge stays");
        let mut loose = quad_diagonals(&points, &triangles, &[], 100.0);
        loose.sort_unstable();
        assert_eq!(loose, expected);

        let mut out = [[0u32; 2]; 6];
        let n = unsafe { mc_quad_diagonals(points.as_ptr(), 8, triangles.as_ptr(), 12, std::ptr::null(), 0, 12.0, out.as_mut_ptr()) };
        assert_eq!(n, 6);
    }

    #[test]
    fn a_strip_of_triangles_pairs_square_not_skewed() {
        let points: Vec<[f32; 3]> = (0..8).map(|i| [(i % 4) as f32, (i / 4) as f32, 0.0]).collect();
        let triangles: Vec<[u32; 3]> = (0..3u32).flat_map(|x| [[x, x + 1, x + 5], [x, x + 5, x + 4]]).collect();
        let mut found = quad_diagonals(&points, &triangles, &[], 12.0);
        found.sort_unstable();
        assert_eq!(found, [[0, 5], [1, 6], [2, 7]]);
    }
}
