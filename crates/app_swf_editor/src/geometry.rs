//! Cubic → quadratic conversion with a measured pixel error and exact twip joins.

use swf_native::shapes::ShapeRecord;

use crate::scene::py_round;

type P = (f64, f64);

fn mid(a: P, b: P) -> P {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// Points are in pixels; returns `Curved` records in twips relative to `p0`.
pub fn cubic_to_quadratic_records(p0: P, p1: P, p2: P, p3: P, tolerance: f64) -> Vec<ShapeRecord> {
    fn approximate(a: P, b: P, c: P, d: P, depth: u32, tolerance: f64, out: &mut Vec<(P, P)>) {
        let control = ((3.0 * (b.0 + c.0) - a.0 - d.0) / 4.0, (3.0 * (b.1 + c.1) - a.1 - d.1) / 4.0);
        let mut error: f64 = 0.0;
        for t in [0.25f64, 0.75] {
            let mt = 1.0 - t;
            let cubic = |i: fn(P) -> f64| {
                mt.powi(3) * i(a) + 3.0 * mt * mt * t * i(b) + 3.0 * mt * t * t * i(c) + t.powi(3) * i(d)
            };
            let quad = |i: fn(P) -> f64| mt * mt * i(a) + 2.0 * mt * t * i(control) + t * t * i(d);
            let (dx, dy) = (cubic(|p| p.0) - quad(|p| p.0), cubic(|p| p.1) - quad(|p| p.1));
            error = error.max((dx * dx + dy * dy).sqrt());
        }
        if error <= tolerance || depth >= 16 {
            out.push((control, d));
            return;
        }
        let (ab, bc, cd) = (mid(a, b), mid(b, c), mid(c, d));
        let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
        let m = mid(abc, bcd);
        approximate(a, ab, abc, m, depth + 1, tolerance, out);
        approximate(m, bcd, cd, d, depth + 1, tolerance, out);
    }
    let mut segments = Vec::new();
    approximate(p0, p1, p2, p3, 0, tolerance, &mut segments);
    let twips = |p: P| (py_round(p.0 * 20.0) as i64, py_round(p.1 * 20.0) as i64);
    let mut previous = twips(p0);
    segments
        .into_iter()
        .map(|(control, end)| {
            let (c, e) = (twips(control), twips(end));
            let rec = ShapeRecord::Curved { cx: c.0 - previous.0, cy: c.1 - previous.1, ax: e.0 - c.0, ay: e.1 - c.1 };
            previous = e;
            rec
        })
        .collect()
}
