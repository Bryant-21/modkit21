//! Round profiles: cord and wire, rope, barbed wire and chain, and the knots of a net. Each rail's centre line is
//! lifted half a width off the cage (plus the lift of any cord under it) and a cross-section is swept along it.

use std::f64::consts::{PI, TAU};

use super::cage::Cage;
use super::sweep::{Footprint, Rail, frames, lifts, offset};
use super::v3::*;
use super::{WrapMesh, WrapParams};

struct Line {
    surface: Vec<V3>,
    n: Vec<V3>,
    t: Vec<V3>,
    b: Vec<V3>,
    lift: Vec<f64>,
    radius: Vec<f64>,
    s: Vec<f64>,
    uv: Vec<[f64; 2]>,
    hand: i32,
}

impl Line {
    fn centre(&self, i: usize) -> V3 {
        add(self.surface[i], scale(self.n[i], self.radius[i] + self.lift[i]))
    }

    fn at(&self, s: f64) -> (usize, f64) {
        let s = s.clamp(0.0, *self.s.last().unwrap_or(&0.0));
        let i = self.s.partition_point(|&x| x <= s).clamp(1, self.s.len().max(2) - 1) - 1;
        let seg = (self.s[i + 1] - self.s[i]).max(1e-12);
        (i, ((s - self.s[i]) / seg).clamp(0.0, 1.0))
    }

    fn mix(&self, field: &[V3], s: f64) -> V3 {
        let (i, f) = self.at(s);
        lerp(field[i], field[i + 1], f)
    }

    fn mix_f(&self, field: &[f64], s: f64) -> f64 {
        let (i, f) = self.at(s);
        field[i] + (field[i + 1] - field[i]) * f
    }
}

pub fn tubes(p: &WrapParams, cage: &Cage, rails: &[Rail], step: f64) -> WrapMesh {
    let width = (p.width as f64).max(1e-4);
    let sides = p.sides.clamp(3, 32) as usize;
    let fr: Vec<Vec<(V3, V3, V3)>> = rails.iter().map(|rail| frames(cage, rail)).collect();
    let feet: Vec<Footprint> = rails
        .iter()
        .enumerate()
        .map(|(k, rail)| Footprint {
            rail: k,
            uv: (0..rail.uv.len()).map(|i| [-0.5, 0.0, 0.5].iter().map(|&o| offset(cage, rail.uv[i], fr[k][i].2, o * rail.width[i])).collect()).collect(),
        })
        .collect();
    let lift = lifts(p, cage, rails, &feet, step, width);
    let lines: Vec<Line> = rails
        .iter()
        .enumerate()
        .filter(|(_, rail)| rail.uv.len() >= 2)
        .map(|(k, rail)| Line {
            surface: rail.uv.iter().map(|uv| cage.eval(uv[0], uv[1]).p).collect(),
            n: fr[k].iter().map(|f| f.0).collect(),
            t: fr[k].iter().map(|f| f.1).collect(),
            b: fr[k].iter().map(|f| f.2).collect(),
            lift: lift[k].iter().map(|row| row[1]).collect(),
            radius: rail.width.iter().map(|w| w * 0.5).collect(),
            s: rail.s.clone(),
            uv: rail.uv.clone(),
            hand: rail.hand,
        })
        .collect();
    let mut mesh = WrapMesh::default();
    for line in &lines {
        match p.profile {
            1 => {
                let centres: Vec<V3> = (0..line.s.len()).map(|i| line.centre(i)).collect();
                tube(&mut mesh, &centres, &line.n, &line.radius, sides, &line.s, PI * width, false);
            }
            2 => rope(&mut mesh, line, p.rope_strands.clamp(2, 8) as usize, p.twist as f64, sides, width),
            3 => {
                rope(&mut mesh, line, 2, p.twist as f64, sides, width);
                barbs(&mut mesh, line, p, width);
            }
            _ => chain(&mut mesh, line, p, width, sides),
        }
    }
    if p.pattern == 2 {
        knots(&mut mesh, cage, &lines, p, width, sides);
    }
    mesh
}

/// A circle swept along `centres` (radius per point), its seam on the side `ups` point to. An open tube gets a
/// polygon cap at each end; a closed one joins its last ring to its first.
fn tube(mesh: &mut WrapMesh, centres: &[V3], ups: &[V3], radii: &[f64], sides: usize, along: &[f64], girth: f64, closed: bool) {
    let n = centres.len();
    if n < 2 {
        return;
    }
    let mut rows: Vec<Vec<u32>> = Vec::with_capacity(n);
    let mut axes: Vec<(V3, V3)> = Vec::with_capacity(n);
    for i in 0..n {
        let (prev, next) = if closed { (centres[(i + n - 1) % n], centres[(i + 1) % n]) } else { (centres[i.saturating_sub(1)], centres[(i + 1).min(n - 1)]) };
        let t = normalize(sub(next, prev));
        let x = normalize(sub(ups[i], scale(t, dot(ups[i], t))));
        let y = cross(t, x);
        rows.push(
            (0..=sides)
                .map(|j| {
                    let a = TAU * j as f64 / sides as f64;
                    let p = add(centres[i], scale(add(scale(x, a.cos()), scale(y, a.sin())), radii[i]));
                    mesh.push_point(p, [along[i] / girth.max(1e-9), j as f64 / sides as f64])
                })
                .collect(),
        );
        axes.push((x, y));
    }
    for i in 0..if closed { n } else { n - 1 } {
        let (a, b) = (&rows[i], &rows[(i + 1) % n]);
        for j in 0..sides {
            mesh.faces.push(vec![a[j], a[j + 1], b[j + 1], b[j]]);
            mesh.smoothing.push(1);
        }
    }
    if closed {
        return;
    }
    for (i, start) in [(0, true), (n - 1, false)] {
        let (x, y) = axes[i];
        let mut cap: Vec<u32> = (0..sides)
            .map(|j| {
                let a = TAU * j as f64 / sides as f64;
                let p = add(centres[i], scale(add(scale(x, a.cos()), scale(y, a.sin())), radii[i]));
                mesh.push_point(p, [0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin()])
            })
            .collect();
        if start {
            cap.reverse();
        }
        mesh.faces.push(cap);
        mesh.smoothing.push(2);
    }
}

fn rope(mesh: &mut WrapMesh, line: &Line, strands: usize, twist: f64, sides: usize, width: f64) {
    let k = (PI / strands as f64).sin();
    for strand in 0..strands {
        let (mut centres, mut ups, mut radii) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..line.s.len() {
            let rho = line.radius[i] * k / (1.0 + k);
            let a = TAU * (strand as f64 / strands as f64 + twist * line.s[i] / width);
            let dir = add(scale(line.n[i], a.cos()), scale(line.b[i], a.sin()));
            centres.push(add(line.centre(i), scale(dir, line.radius[i] - rho)));
            ups.push(dir);
            radii.push(rho * 1.08);
        }
        tube(mesh, &centres, &ups, &radii, sides, &line.s, PI * width * k / (1.0 + k) * 2.0, false);
    }
}

/// A barb every Barb Spacing: four points sticking out of the wire a quarter turn apart, the pattern turned an
/// eighth of a turn from the barb before. A point aimed into the cage stops short of the surface.
fn barbs(mesh: &mut WrapMesh, line: &Line, p: &WrapParams, width: f64) {
    let spacing = (p.barb_spacing as f64).max(0.1);
    let total = *line.s.last().unwrap_or(&0.0);
    let reach = width * 0.5 + (p.barb_size as f64).max(0.0);
    let mut s = spacing * 0.5;
    let mut m = 0;
    while s < total {
        let (i, f) = line.at(s);
        let centre = lerp(line.centre(i), line.centre(i + 1), f);
        let height = line.mix_f(&line.radius, s) + line.mix_f(&line.lift, s);
        let (n, b, t) = (line.mix(&line.n, s), line.mix(&line.b, s), line.mix(&line.t, s));
        for k in 0..4 {
            let a = PI * 0.5 * k as f64 + if m % 2 == 0 { PI * 0.25 } else { 0.0 };
            let dir = normalize(add(scale(n, a.cos()), scale(b, a.sin())));
            let down = -dot(dir, n);
            let len = if down > 1e-3 { reach.min((height - 0.1 * width).max(0.0) / down) } else { reach };
            if len > width * 0.3 {
                spike(mesh, centre, dir, t, len, width * 0.12);
            }
        }
        s += spacing;
        m += 1;
    }
}

fn spike(mesh: &mut WrapMesh, base: V3, dir: V3, side: V3, len: f64, radius: f64) {
    let x = normalize(sub(side, scale(dir, dot(side, dir))));
    let y = cross(dir, x);
    let taper = (radius * 4.0).min(len * 0.5);
    let ring = |mesh: &mut WrapMesh, at: f64| -> [u32; 4] {
        [0, 1, 2, 3].map(|j| {
            let a = PI * 0.5 * j as f64 + PI * 0.25;
            let p = add(add(base, scale(dir, at)), scale(add(scale(x, a.cos()), scale(y, a.sin())), radius));
            mesh.push_point(p, [j as f64 * 0.25, at / len])
        })
    };
    let r0 = ring(mesh, 0.0);
    let r1 = ring(mesh, len - taper);
    let tip = mesh.push_point(add(base, scale(dir, len)), [0.5, 1.0]);
    mesh.faces.push(vec![r0[3], r0[2], r0[1], r0[0]]);
    mesh.smoothing.push(4);
    for j in 0..4 {
        let k = (j + 1) % 4;
        mesh.faces.push(vec![r0[j], r0[k], r1[k], r1[j]]);
        mesh.faces.push(vec![tip, r1[j], r1[k]]);
        mesh.smoothing.extend([4, 4]);
    }
}

/// Links along the line, every other one standing up, each a straight link laid on the chord between its ends
/// (lifted where the cage bulges above that chord).
fn chain(mesh: &mut WrapMesh, line: &Line, p: &WrapParams, width: f64, sides: usize) {
    let wire = width * 0.22;
    let len = (p.link_length as f64).max(width);
    let pitch = (len - 2.0 * wire).max(wire);
    let radius = (width - wire) * 0.5;
    let straight = (len - width) * 0.5;
    let total = *line.s.last().unwrap_or(&0.0);
    // The link's centre line: two half circles joined by straights, as (x along, y across, outward x, outward y).
    let mut loop_pts: Vec<[f64; 4]> = Vec::new();
    const ARC: usize = 8;
    for half in [0.0, PI] {
        let cx = if half == 0.0 { straight } else { -straight };
        for k in 0..=ARC {
            let a = -PI * 0.5 + half + PI * k as f64 / ARC as f64;
            loop_pts.push([cx + radius * a.cos(), radius * a.sin(), a.cos(), a.sin()]);
        }
        if straight > 1e-6 {
            let y = if half == 0.0 { radius } else { -radius };
            loop_pts.push([0.0, y, 0.0, y.signum()]);
        }
    }
    let mut along = vec![0.0];
    for k in 1..loop_pts.len() {
        along.push(along[k - 1] + (loop_pts[k][0] - loop_pts[k - 1][0]).hypot(loop_pts[k][1] - loop_pts[k - 1][1]));
    }
    let mut s = pitch * 0.5;
    let mut k = 0;
    while s <= total - pitch * 0.5 + 1e-9 {
        let c = line.mix(&line.surface, s);
        let n = line.mix(&line.n, s);
        let (e1, e2) = (line.mix(&line.surface, s - len * 0.5), line.mix(&line.surface, s + len * 0.5));
        let mut x = sub(e2, e1);
        x = normalize(sub(x, scale(n, dot(x, n))));
        let across = normalize(cross(n, x));
        let dip = dot(sub(c, lerp(e1, e2, 0.5)), n).max(0.0);
        let (y, height) = if k % 2 == 0 { (across, wire * 0.5) } else { (n, radius + wire * 0.5) };
        let centre = add(c, scale(n, height + dip + line.mix_f(&line.lift, s)));
        let pts: Vec<V3> = loop_pts.iter().map(|q| add(centre, add(scale(x, q[0]), scale(y, q[1])))).collect();
        let ups: Vec<V3> = loop_pts.iter().map(|q| add(scale(x, q[2]), scale(y, q[3]))).collect();
        tube(mesh, &pts, &ups, &vec![wire * 0.5; pts.len()], sides, &along, PI * wire, true);
        s += pitch;
        k += 1;
    }
}

fn knots(mesh: &mut WrapMesh, cage: &Cage, lines: &[Line], p: &WrapParams, width: f64, sides: usize) {
    let (lu, lv) = (cage.lu.max(1e-9), cage.lv.max(1e-9));
    // The cords' own UVs: continuous along each cord, where the cage's jump a whole turn at its seam.
    let flat: Vec<Vec<[f64; 2]>> = lines.iter().map(|l| l.uv.iter().map(|uv| [uv[0] * lu, uv[1] * lv]).collect()).collect();
    let size = width * 0.5 * (p.knot_size as f64).max(1.0);
    for (a, la) in lines.iter().enumerate().filter(|(_, l)| l.hand > 0) {
        for (b, lb) in lines.iter().enumerate().filter(|(_, l)| l.hand < 0) {
            for i in 0..la.s.len() - 1 {
                let (p0, p1) = (flat[a][i], flat[a][i + 1]);
                for j in 0..lb.s.len() - 1 {
                    let shift = (((p0[0] + p1[0]) - (flat[b][j][0] + flat[b][j + 1][0])) * 0.5 / lu).round() * lu;
                    let (q0, q1) = ([flat[b][j][0] + shift, flat[b][j][1]], [flat[b][j + 1][0] + shift, flat[b][j + 1][1]]);
                    let (d1, d2) = ([p1[0] - p0[0], p1[1] - p0[1]], [q1[0] - q0[0], q1[1] - q0[1]]);
                    let den = d1[0] * d2[1] - d1[1] * d2[0];
                    if den.abs() < 1e-12 {
                        continue;
                    }
                    let w = [q0[0] - p0[0], q0[1] - p0[1]];
                    let (t, u) = ((w[0] * d2[1] - w[1] * d2[0]) / den, (w[0] * d1[1] - w[1] * d1[0]) / den);
                    if !(0.0..1.0).contains(&t) || !(0.0..1.0).contains(&u) {
                        continue;
                    }
                    let centre = lerp(lerp(la.centre(i), la.centre(i + 1), t), lerp(lb.centre(j), lb.centre(j + 1), u), 0.5);
                    let up = normalize(lerp(la.n[i], la.n[i + 1], t));
                    let side = normalize(lerp(la.t[i], la.t[i + 1], t));
                    sphere(mesh, centre, up, side, size, sides);
                }
            }
        }
    }
}

fn sphere(mesh: &mut WrapMesh, centre: V3, up: V3, side: V3, radius: f64, sides: usize) {
    let x = normalize(sub(side, scale(up, dot(side, up))));
    let y = cross(up, x);
    let rows = (sides / 2).max(2);
    let point = |phi: f64, theta: f64| {
        add(centre, scale(add(add(scale(x, phi.sin() * theta.cos()), scale(y, phi.sin() * theta.sin())), scale(up, 0.75 * phi.cos())), radius))
    };
    let north = mesh.push_point(point(0.0, 0.0), [0.5, 0.0]);
    let rings: Vec<Vec<u32>> = (1..rows)
        .map(|i| {
            let phi = PI * i as f64 / rows as f64;
            (0..sides).map(|j| mesh.push_point(point(phi, TAU * j as f64 / sides as f64), [j as f64 / sides as f64, i as f64 / rows as f64])).collect()
        })
        .collect();
    let south = mesh.push_point(point(PI, 0.0), [0.5, 1.0]);
    for j in 0..sides {
        let k = (j + 1) % sides;
        mesh.faces.push(vec![north, rings[0][j], rings[0][k]]);
        mesh.smoothing.push(1);
        for r in 0..rings.len() - 1 {
            mesh.faces.push(vec![rings[r][j], rings[r + 1][j], rings[r + 1][k], rings[r][k]]);
            mesh.smoothing.push(1);
        }
        let last = rings.len() - 1;
        mesh.faces.push(vec![south, rings[last][k], rings[last][j]]);
        mesh.smoothing.push(1);
    }
}
