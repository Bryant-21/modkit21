use super::*;

/// A Cylinder laid out like Max's: `sides` around, `segs` up, u around (seam at u = 0/1), v = z / height,
/// optionally with caps whose UVs have no area (as Max's do).
fn cylinder(radius: f64, height: f64, sides: usize, segs: usize, caps: bool) -> Polys {
    let mut points = Vec::new();
    for j in 0..=segs {
        for k in 0..sides {
            let a = std::f64::consts::TAU * k as f64 / sides as f64;
            points.push([radius * a.cos(), radius * a.sin(), height * j as f64 / segs as f64]);
        }
    }
    let at = |k: usize, j: usize| (j * sides + k % sides) as u32;
    let uv = |k: usize, j: usize| [k as f64 / sides as f64, j as f64 / segs as f64];
    let (mut faces, mut uvs) = (Vec::new(), Vec::new());
    for j in 0..segs {
        for k in 0..sides {
            faces.push(vec![at(k, j), at(k + 1, j), at(k + 1, j + 1), at(k, j + 1)]);
            uvs.push(vec![uv(k, j), uv(k + 1, j), uv(k + 1, j + 1), uv(k, j + 1)]);
        }
    }
    if caps {
        faces.push((0..sides).rev().map(|k| at(k, 0)).collect());
        uvs.push((0..sides).rev().map(|k| [k as f64 / sides as f64, 0.0]).collect());
        faces.push((0..sides).map(|k| at(k, segs)).collect());
        uvs.push((0..sides).map(|k| [k as f64 / sides as f64, 1.0]).collect());
    }
    Polys { points, faces, uvs }
}

fn inputs(cage: Polys) -> Inputs {
    Inputs { cage, snap: None, pinch: None, width: None }
}

fn radial(p: [f32; 3]) -> f64 {
    ((p[0] as f64).powi(2) + (p[1] as f64).powi(2)).sqrt()
}

#[test]
fn cage_lookup_follows_the_cylinder() {
    let cage = Cage::new(cylinder(2.0, 10.0, 24, 4, true), 0).unwrap();
    for &(u, v) in &[(0.0, 0.0), (0.3, 0.5), (0.99, 1.0), (1.7, 0.25), (-0.4, 0.75)] {
        let s = cage.eval(u, v);
        let a = std::f64::consts::TAU * u;
        assert!((s.p[2] - 10.0 * v).abs() < 1e-6, "z at {u},{v}: {:?}", s.p);
        let r = (s.p[0].powi(2) + s.p[1].powi(2)).sqrt();
        assert!((r - 2.0).abs() < 0.03, "radius {r}");
        assert!((s.p[1].atan2(s.p[0]) - a.sin().atan2(a.cos())).abs() < 0.02 || (s.p[1].atan2(s.p[0]) - a.sin().atan2(a.cos())).abs() > 6.2);
        assert!(dot_n(s.n, [a.cos(), a.sin(), 0.0]) > 0.99);
    }
    assert!((cage.eval(0.2, 1.2).p[2] - 12.0).abs() < 1e-6);
    assert!((cage.lu - std::f64::consts::TAU * 2.0).abs() < 0.1, "girth {}", cage.lu);
    assert!((cage.lv - 10.0).abs() < 1e-6);
}

fn dot_n(a: [f64; 3], b: [f64; 3]) -> f64 {
    v3::dot(a, b)
}

#[test]
fn caps_without_uv_area_are_ignored() {
    let p = WrapParams::default();
    let with = build(&p, inputs(cylinder(1.5, 8.0, 8, 2, true))).unwrap();
    let without = build(&p, inputs(cylinder(1.5, 8.0, 8, 2, false))).unwrap();
    assert_eq!(with.points, without.points);
    assert_eq!(with.faces, without.faces);
}

#[test]
fn no_uvs_is_an_error() {
    let mut cage = cylinder(1.5, 8.0, 8, 2, false);
    cage.uvs = cage.faces.iter().map(|f| vec![[0.0, 0.0]; f.len()]).collect();
    assert!(build(&WrapParams::default(), inputs(cage)).is_err());
}

#[test]
fn tape_lies_on_the_cage_and_stacks_where_turns_overlap() {
    let r = 1.5;
    // 6 turns over 8 units = 1.33 pitch; width 2 overlaps each turn on the one before.
    let p = WrapParams { turns: 6.0, width: 2.0, thickness: 0.1, overlap_smooth: 0, cage_smoothing: 0, ..WrapParams::default() };
    let mesh = build(&p, inputs(cylinder(r, 8.0, 48, 4, false))).unwrap();
    assert!(!mesh.faces.is_empty());
    assert!(mesh.points.iter().flatten().all(|c| c.is_finite()));
    assert!(mesh.faces.iter().flatten().all(|&c| (c as usize) < mesh.points.len()));
    let radii: Vec<f64> = mesh.points.iter().map(|&p| radial(p)).collect();
    let lo = radii.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = radii.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(lo > r - 0.02, "below the cage: {lo}");
    // Two layers at most under a point (width / pitch = 1.5), plus the tape's own thickness.
    assert!(hi > r + 0.15 && hi < r + 0.35, "stack height {hi}");
    let z: Vec<f64> = mesh.points.iter().map(|p| p[2] as f64).collect();
    assert!(z.iter().all(|&z| (-0.05..=8.05).contains(&z)), "tape runs off the cage ends");
}

#[test]
fn snap_presses_the_cage_onto_the_surface() {
    let target = cylinder(1.0, 8.0, 64, 1, false);
    let snap = triangle_bvh(target.points.clone(), &target.faces);
    let p = WrapParams { turns: 2.0, width: 1.0, thickness: 0.1, cage_smoothing: 0, ..WrapParams::default() };
    let mesh = build(&p, Inputs { cage: cylinder(1.6, 8.0, 32, 2, false), snap, pinch: None, width: None }).unwrap();
    let lo = mesh.points.iter().map(|&p| radial(p)).fold(f64::INFINITY, f64::min);
    let hi = mesh.points.iter().map(|&p| radial(p)).fold(f64::NEG_INFINITY, f64::max);
    assert!(lo > 0.97 && hi < 1.15, "not snapped: {lo}..{hi}");
}

#[test]
fn every_pattern_and_profile_builds_a_clean_mesh_on_the_cage() {
    let r = 1.5;
    for pattern in 0..3 {
        for profile in 0..5 {
            let p = WrapParams { pattern, profile, turns: 1.5, width: 0.4, cage_smoothing: 1, strands: 4, rings: 3, ..WrapParams::default() };
            let mesh = build(&p, inputs(cylinder(r, 8.0, 16, 2, true))).unwrap();
            let what = format!("pattern {pattern} profile {profile}");
            assert!(mesh.faces.len() > 20, "{what}: {} faces", mesh.faces.len());
            assert_eq!(mesh.faces.len(), mesh.smoothing.len(), "{what}");
            assert_eq!(mesh.points.len(), mesh.uvs.len(), "{what}");
            assert!(mesh.points.iter().flatten().chain(mesh.uvs.iter().flatten()).all(|c| c.is_finite()), "{what}: not finite");
            assert!(mesh.faces.iter().all(|f| f.len() >= 3 && f.iter().all(|&c| (c as usize) < mesh.points.len())), "{what}: bad face");
            let radii: Vec<f64> = mesh.points.iter().map(|&p| radial(p)).collect();
            let lo = radii.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = radii.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            assert!(lo > r - 0.25 && hi < r + 1.5, "{what}: radius {lo}..{hi}");
        }
    }
}

#[test]
fn width_and_pinch_colliders_reach_only_nearby_tape() {
    let base = WrapParams { turns: 3.0, width: 1.0, cage_smoothing: 0, solid: 0, ..WrapParams::default() };
    let far = cylinder(0.2, 1.0, 8, 1, false);
    let far_pts: Vec<[f64; 3]> = far.points.iter().map(|p| [p[0] + 50.0, p[1], p[2]]).collect();
    let plain = build(&base, inputs(cylinder(1.5, 8.0, 32, 2, false))).unwrap();
    let with_far = build(
        &base,
        Inputs { cage: cylinder(1.5, 8.0, 32, 2, false), snap: None, pinch: triangle_bvh(far_pts.clone(), &far.faces), width: triangle_bvh(far_pts, &far.faces) },
    )
    .unwrap();
    assert_eq!(plain.points, with_far.points);
    let near_pts: Vec<[f64; 3]> = far.points.iter().map(|p| [p[0] + 1.5, p[1], p[2] + 3.5]).collect();
    let widened = build(&WrapParams { width_add: 1.0, width_influence: 2.0, ..base }, Inputs {
        cage: cylinder(1.5, 8.0, 32, 2, false),
        snap: None,
        pinch: None,
        width: triangle_bvh(near_pts, &far.faces),
    })
    .unwrap();
    assert_ne!(plain.points, widened.points);
}
