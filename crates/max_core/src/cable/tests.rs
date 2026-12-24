use super::*;
use std::collections::HashMap;

const DOWN: V3 = [0.0, 0.0, -1.0];

fn knot(p: V3) -> Knot {
    Knot { inv: p, p, outv: p }
}

/// A knot whose cable leaves along `dir` (both handles on that line, like a click on a surface).
fn aimed(p: V3, dir: V3) -> Knot {
    Knot { inv: add(p, scale(dir, 2.0)), p, outv: add(p, scale(dir, 2.0)) }
}

fn span(a: Knot, b: Knot) -> Spline {
    Spline { knots: vec![a, b], closed: false }
}

fn params(stiffness: f32, slack: f32) -> CableParams {
    CableParams { stiffness, slack, ..Default::default() }
}

fn polyline_length(p: &[V3]) -> f64 {
    p.windows(2).map(|w| length(sub(w[1], w[0]))).sum()
}

fn lowest(p: &[V3]) -> f64 {
    p.iter().map(|q| q[2]).fold(f64::MAX, f64::min)
}

fn assert_closed(mesh: &CableMesh) {
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for f in &mesh.faces {
        for c in 0..f.len() {
            *edges.entry((f[c], f[(c + 1) % f.len()])).or_default() += 1;
        }
    }
    for (&(a, b), &n) in &edges {
        assert_eq!(n, 1, "edge {a}-{b} used {n} times the same way");
        assert!(edges.contains_key(&(b, a)), "edge {a}-{b} is open");
    }
}

fn assert_valid(mesh: &CableMesh) {
    assert!(!mesh.faces.is_empty());
    assert_eq!(mesh.faces.len(), mesh.uv_faces.len());
    assert_eq!(mesh.faces.len(), mesh.smoothing.len());
    for (f, u) in mesh.faces.iter().zip(&mesh.uv_faces) {
        assert!(f.len() >= 3 && f.len() == u.len());
        assert!(f.iter().all(|&i| (i as usize) < mesh.points.len()));
        assert!(u.iter().all(|&i| (i as usize) < mesh.uvs.len()));
    }
    assert!(mesh.points.iter().flatten().all(|c| c.is_finite()));
}

#[test]
fn a_soft_cable_hangs_in_a_catenary() {
    // 10 apart, 12 long: 2a sinh(5/a) = 12 gives a = 4.7212..., sag = a (cosh(5/a) - 1).
    let path = centreline(&params(0.0, 1.2), &span(knot([0.0; 3]), knot([10.0, 0.0, 0.0])), DOWN);
    let (mut lo, mut hi) = (1.0f64, 100.0f64);
    for _ in 0..100 {
        let a = 0.5 * (lo + hi);
        if 2.0 * a * (5.0 / a).sinh() > 12.0 { lo = a } else { hi = a }
    }
    let a = 0.5 * (lo + hi);
    let sag = a * ((5.0 / a).cosh() - 1.0);
    assert!((-lowest(&path.pts) - sag).abs() < 0.02 * sag, "sag {} vs catenary {sag}", -lowest(&path.pts));
    assert!((polyline_length(&path.pts) - 12.0).abs() < 0.01);
}

#[test]
fn a_stiff_cable_leaves_along_its_knot_directions_and_a_soft_one_does_not() {
    let spline = span(aimed([0.0; 3], [1.0, 0.0, 0.0]), aimed([10.0, 0.0, 0.0], [-1.0, 0.0, 0.0]));
    let start_slope = |stiffness: f32| {
        let pts = centreline(&params(stiffness, 1.1), &spline, DOWN).pts;
        let d = normalize(sub(pts[1], pts[0]));
        d[2].abs().asin().to_degrees()
    };
    let (soft, stiff) = (start_slope(0.0), start_slope(0.6));
    assert!(stiff < 3.0, "a stiff cable leaves {stiff} degrees off its direction");
    assert!(soft > 20.0, "a soft cable should drop straight away, left at {soft} degrees");
}

#[test]
fn without_droop_the_cable_follows_the_spline() {
    let a = Knot { inv: [0.0; 3], p: [0.0; 3], outv: [3.0, 0.0, 3.0] };
    let b = Knot { inv: [7.0, 0.0, 3.0], p: [10.0, 0.0, 0.0], outv: [10.0, 0.0, 0.0] };
    let p = CableParams { droop: 0, ..Default::default() };
    let path = centreline(&p, &span(a, b), DOWN);
    let mid = path.pts[path.pts.len() / 2];
    assert!((mid[0] - 5.0).abs() < 1e-6 && (mid[2] - 2.25).abs() < 1e-6, "mid {mid:?}");
}

#[test]
fn every_profile_and_pattern_builds_a_closed_mesh() {
    let spline = span(aimed([0.0; 3], [1.0, 0.0, 0.0]), aimed([8.0, 0.0, -1.0], [-1.0, 0.0, 0.0]));
    for profile in 0..=5 {
        for high in [false, true] {
            let p = CableParams { profile, ..Default::default() };
            let mesh = build(&p, &[span(spline.knots[0], spline.knots[1])], DOWN, high);
            assert_valid(&mesh);
            if profile != PROFILE_CHAIN || !high {
                assert_closed(&mesh);
            }
        }
    }
    for pattern in 1..=15 {
        for profile in [PROFILE_ROUND, PROFILE_FLAT, PROFILE_DUCT] {
            let p = CableParams { profile, pattern, joint_spacing: 2.0, ..Default::default() };
            let mesh = build(&p, &[span(spline.knots[0], spline.knots[1])], DOWN, true);
            assert_valid(&mesh);
            assert_closed(&mesh);
        }
    }
}

#[test]
fn the_high_poly_sits_around_the_low_poly() {
    let p = CableParams { slack: 1.0, pattern: 7, ..Default::default() };
    let spline = span(knot([0.0; 3]), knot([10.0, 0.0, 0.0]));
    let mesh = build(&p, &[spline], DOWN, true);
    let radii: Vec<f64> = mesh.points.iter().filter(|q| q[0] > 0.5 && q[0] < 9.5).map(|q| (q[1] as f64).hypot(q[2] as f64)).collect();
    let (lo, hi) = radii.iter().fold((f64::MAX, 0.0f64), |(l, h), &r| (l.min(r), h.max(r)));
    assert!(lo > 0.5 - 0.06 && hi < 0.5 + 0.06 && hi - lo > 0.03, "pattern radii {lo}..{hi} around 0.5");
}

#[test]
fn chain_links_alternate_and_interlock() {
    let p = CableParams { profile: PROFILE_CHAIN, slack: 1.0, link_length: 1.6, ..Default::default() };
    let mesh = build(&p, &[span(knot([0.0; 3]), knot([20.0, 0.0, 0.0]))], DOWN, true);
    let per_link = 16 * 12;
    assert_eq!(mesh.faces.len() % per_link, 0);
    let links = mesh.faces.len() / per_link;
    // pitch = 1.6 - 0.44 = 1.16: 17 links on 20 units.
    assert_eq!(links, 17);
    let spread = |i: usize, axis: usize| {
        let pts = &mesh.points[i * 16 * 12..(i + 1) * 16 * 12];
        let (lo, hi) = pts.iter().fold((f32::MAX, f32::MIN), |(l, h), q| (l.min(q[axis]), h.max(q[axis])));
        hi - lo
    };
    assert!(spread(0, 2) > 0.9 && spread(0, 1) < 0.3, "first link stands up");
    assert!(spread(1, 1) > 0.9 && spread(1, 2) < 0.3, "second link lies flat");
}

#[test]
fn a_duct_keeps_its_size_through_a_sharp_corner() {
    // 2 wide, 1 high, along x then turning to +y at (10, 0, 0): mitred, the outer corner is at (11, -1).
    let p = CableParams { profile: PROFILE_DUCT, width: 2.0, thickness: 1.0, droop: 0, ..Default::default() };
    let spline = Spline { knots: vec![knot([0.0; 3]), knot([10.0, 0.0, 0.0]), knot([10.0, 10.0, 0.0])], closed: false };
    for high in [false, true] {
        let mesh = build(&p, std::slice::from_ref(&spline), DOWN, high);
        assert_valid(&mesh);
        assert_closed(&mesh);
        let lo = mesh.points.iter().fold([f32::MAX; 3], |l, q| [l[0].min(q[0]), l[1].min(q[1]), l[2].min(q[2])]);
        let hi = mesh.points.iter().fold([f32::MIN; 3], |h, q| [h[0].max(q[0]), h[1].max(q[1]), h[2].max(q[2])]);
        let want = ([0.0, -1.0, -0.5], [11.0, 10.0, 0.5]);
        assert!((0..3).all(|a| (lo[a] - want.0[a]).abs() < 1e-3 && (hi[a] - want.1[a]).abs() < 1e-3), "high {high}: {lo:?}..{hi:?}");
        if !high {
            assert_eq!(mesh.faces.len(), 2 * 4 + 2, "a box per leg, capped");
        }
    }
}
