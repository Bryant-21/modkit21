use std::collections::HashMap;

use crate::project::Steering;

/// The triangles of each connected piece, the vertices welded at a hundredth (as the cutter welds them).
pub fn pieces(positions: &[[f64; 3]], triangles: &[[usize; 3]]) -> Vec<Vec<usize>> {
    let mut weld: HashMap<[i64; 3], usize> = HashMap::new();
    let canon: Vec<usize> = positions
        .iter()
        .map(|p| {
            let next = weld.len();
            *weld.entry(p.map(|c| (c * 100.0).round() as i64)).or_insert(next)
        })
        .collect();
    let mut parent: Vec<usize> = (0..weld.len()).collect();
    fn find(parent: &mut [usize], mut a: usize) -> usize {
        while parent[a] != a {
            parent[a] = parent[parent[a]];
            a = parent[a];
        }
        a
    }
    for t in triangles {
        let root = find(&mut parent, canon[t[0]]);
        for &other in &t[1..] {
            let other = find(&mut parent, canon[other]);
            parent[other] = root;
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for (index, t) in triangles.iter().enumerate() {
        groups.entry(find(&mut parent, canon[t[0]])).or_default().push(index);
    }
    let mut out: Vec<Vec<usize>> = groups.into_values().collect();
    out.sort_by_key(|group| group[0]);
    out
}

pub fn bounds(points: impl IntoIterator<Item = [f64; 3]>) -> Option<([f64; 3], [f64; 3])> {
    points.into_iter().fold(None, |acc, p| {
        let (lo, hi) = acc.unwrap_or((p, p));
        Some(([0, 1, 2].map(|k| lo[k].min(p[k])), [0, 1, 2].map(|k| hi[k].max(p[k]))))
    })
}

/// A tyre's cylinder about +X: its middle, radius and width.
pub fn fit_wheel(points: &[[f64; 3]]) -> Option<([f64; 3], f64, f64)> {
    let (lo, hi) = bounds(points.iter().copied())?;
    let centre = [0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0);
    Some((centre, (hi[1] - lo[1]).max(hi[2] - lo[2]) / 2.0, hi[0] - lo[0]))
}

/// The eigenvectors of a symmetric 3x3 matrix (Jacobi), smallest eigenvalue first.
fn eigen(mut a: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..50 {
        let (p, q) = [(0, 1), (0, 2), (1, 2)].into_iter().max_by(|x, y| a[x.0][x.1].abs().total_cmp(&a[y.0][y.1].abs())).unwrap();
        if a[p][q].abs() < 1e-12 {
            break;
        }
        let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
        let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
        let t = if theta == 0.0 { 1.0 } else { t };
        let (c, s) = (1.0 / (t * t + 1.0).sqrt(), t / (t * t + 1.0).sqrt());
        for k in 0..3 {
            let (akp, akq) = (a[k][p], a[k][q]);
            a[k][p] = c * akp - s * akq;
            a[k][q] = s * akp + c * akq;
        }
        for k in 0..3 {
            let (apk, aqk) = (a[p][k], a[q][k]);
            a[p][k] = c * apk - s * aqk;
            a[q][k] = s * apk + c * aqk;
        }
        for row in &mut v {
            let (vp, vq) = (row[p], row[q]);
            row[p] = c * vp - s * vq;
            row[q] = s * vp + c * vq;
        }
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    order.map(|i| [v[0][i], v[1][i], v[2][i]])
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: [f64; 3]) -> [f64; 3] {
    let l = dot(a, a).sqrt().max(1e-12);
    a.map(|c| c / l)
}

fn mean_and_spread(points: &[[f64; 3]]) -> ([f64; 3], [[f64; 3]; 3]) {
    let n = points.len() as f64;
    let mean = [0, 1, 2].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let mut cov = [[0.0; 3]; 3];
    for p in points {
        let d = sub(*p, mean);
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }
    (mean, cov)
}

/// A spinning part's shaft: its pieces' axis of least spread (the blades' disc is thin along it), on its main
/// direction's positive side (screw and propeller point ahead, main rotor up, tail rotor right).
pub fn fit_screw(points: &[[f64; 3]]) -> Option<[f64; 3]> {
    if points.len() < 3 {
        return None;
    }
    let axis = eigen(mean_and_spread(points).1)[0];
    let main = (0..3).max_by(|&i, &j| axis[i].abs().total_cmp(&axis[j].abs())).expect("three");
    Some(if axis[main] < 0.0 { axis.map(|c| -c) } else { axis })
}

/// A control surface's hinge: its longest direction through its front edge, pointing to +X when it lies flat
/// or up when it stands (a rudder), so a left and right pair get mirrored axes.
pub fn fit_hinge(points: &[[f64; 3]]) -> Option<([f64; 3], [f64; 3])> {
    if points.len() < 3 {
        return None;
    }
    let (mean, cov) = mean_and_spread(points);
    let [normal, _, span] = eigen(cov);
    let ahead = unit(cross(normal, span));
    let ahead = if ahead[1] < 0.0 { ahead.map(|c| -c) } else { ahead };
    let front = points.iter().map(|p| dot(sub(*p, mean), ahead)).fold(f64::MIN, f64::max);
    let pivot = [0, 1, 2].map(|k| mean[k] + front * ahead[k]);
    let main = if span[0].abs() >= span[2].abs() { 0 } else { 2 };
    Some((if span[main] < 0.0 { span.map(|c| -c) } else { span }, pivot))
}

/// A tank turret's pivot is the middle of its bottom (the ring), not of the whole turret, whose bustle reaches back past it.
pub fn fit_turret_ring(points: &[[f64; 3]]) -> Option<[f64; 3]> {
    let (lo, hi) = bounds(points.iter().copied())?;
    let band = lo[2] + (hi[2] - lo[2]) * 0.1;
    let (rlo, rhi) = bounds(points.iter().copied().filter(|p| p[2] <= band))?;
    Some([(rlo[0] + rhi[0]) / 2.0, (rlo[1] + rhi[1]) / 2.0, lo[2]])
}

/// A gun's trunnion and muzzle: the rear and front ends of its longest direction through its middle. Only the
/// trunnion's place matters, since the node pitches about X.
pub fn fit_gun(points: &[[f64; 3]]) -> Option<([f64; 3], [f64; 3])> {
    if points.len() < 3 {
        return None;
    }
    let (mean, cov) = mean_and_spread(points);
    let bore = eigen(cov)[2];
    let bore = if bore[1] < 0.0 { bore.map(|c| -c) } else { bore };
    let along: Vec<f64> = points.iter().map(|p| dot(sub(*p, mean), bore)).collect();
    let at = |t: f64| [0, 1, 2].map(|k| mean[k] + t * bore[k]);
    Some((at(along.iter().copied().fold(f64::MAX, f64::min)), at(along.iter().copied().fold(f64::MIN, f64::max))))
}

/// The rim's plane, its radius and the tube's, and the hands at ten and two, from the wheel's vertices and
/// its node (the hub); the axis points ahead along the column.
pub fn fit_steering(points: &[[f64; 3]], hub: [f64; 3]) -> Option<Steering> {
    if points.len() < 3 {
        return None;
    }
    let mut cov = [[0.0; 3]; 3];
    for p in points {
        let d = sub(*p, hub);
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }
    let mut axis = eigen(cov)[0];
    if axis[1] < 0.0 {
        axis = axis.map(|c| -c);
    }
    let radial: Vec<f64> = points
        .iter()
        .map(|p| {
            let d = sub(*p, hub);
            let along = dot(d, axis);
            (dot(d, d) - along * along).max(0.0).sqrt()
        })
        .collect();
    let outer = radial.iter().copied().fold(0.0, f64::max);
    let rim: Vec<f64> = radial.into_iter().filter(|&r| r > 0.7 * outer).collect();
    let inner = rim.iter().copied().fold(outer, f64::min);
    let (radius, tube) = ((outer + inner) / 2.0, ((outer - inner) / 2.0).clamp(0.6, 3.0));
    let across = unit(sub([1.0, 0.0, 0.0], axis.map(|c| c * axis[0])));
    let up = unit(cross(across, axis));
    let up = if up[2] < 0.0 { up.map(|c| -c) } else { up };
    let (cos, sin) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let hand = |side: f64| [0, 1, 2].map(|k| radius * (side * cos * across[k] + sin * up[k]));
    Some(Steering { axis, left_hand: hand(-1.0), right_hand: hand(1.0), grip_radius: tube })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_tilted_back_fits_its_axis_radius_and_tube() {
        let (s, c) = 40f64.to_radians().sin_cos();
        let axis = [0.0, c, -s];
        let across = [1.0, 0.0, 0.0];
        let up = cross(across, axis);
        let mut points = Vec::new();
        for k in 0..72 {
            let a = (k as f64 * 5.0).to_radians();
            for r in [13.0, 15.0] {
                points.push([0, 1, 2].map(|i| 50.0 * (i as f64) + r * (a.cos() * across[i] + a.sin() * up[i])));
            }
        }
        let fit = fit_steering(&points, [0.0, 50.0, 100.0]).unwrap();
        assert!(fit.axis.iter().zip(axis).all(|(a, b)| (a - b).abs() < 1e-6), "{:?}", fit.axis);
        assert!((fit.grip_radius - 1.0).abs() < 1e-6);
        let hand = fit.right_hand;
        assert!((dot(hand, hand).sqrt() - 14.0).abs() < 1e-6 && hand[0] > 0.0 && hand[2] > 0.0, "{hand:?}");
        assert!(dot(hand, axis).abs() < 1e-6);
    }

    #[test]
    fn a_screws_shaft_is_its_thin_axis_pointing_ahead() {
        let (s, c) = 5f64.to_radians().sin_cos();
        let shaft = [0.0, c, s];
        let across = [1.0, 0.0, 0.0];
        let up = cross(shaft, across);
        let mut points = Vec::new();
        for blade in 0..3 {
            let a = (blade as f64 * 120.0).to_radians();
            let out = [0, 1, 2].map(|k| a.cos() * across[k] + a.sin() * up[k]);
            let side = cross(shaft, out);
            for r in [4.0, 10.0, 16.0, 22.0] {
                for w in [-5.0, 5.0] {
                    let pitch = (w * 20f64.to_radians().sin(), w * 20f64.to_radians().cos());
                    points.push([0, 1, 2].map(|k| [3.0, -500.0, 40.0][k] + r * out[k] + pitch.1 * side[k] + pitch.0 * shaft[k]));
                }
            }
        }
        let axis = fit_screw(&points).unwrap();
        assert!(axis.iter().zip(shaft).all(|(a, b)| (a - b).abs() < 1e-6), "{axis:?}");
        let flipped: Vec<[f64; 3]> = points.iter().map(|p| [p[0], -p[1], p[2]]).collect();
        assert!(fit_screw(&flipped).unwrap()[1] > 0.0, "still points ahead");
    }

    /// A slab of `span` x `chord` (and 2 thick) whose front edge runs from `root` along `along`, the rest behind it.
    fn surface(root: [f64; 3], along: [f64; 3], back: [f64; 3], span: f64, chord: f64) -> Vec<[f64; 3]> {
        let normal = unit(cross(along, back));
        let mut points = Vec::new();
        for i in 0..=10 {
            for j in 0..=4 {
                for t in [-1.0, 1.0] {
                    let (a, b) = (span * i as f64 / 10.0, chord * j as f64 / 4.0);
                    points.push([0, 1, 2].map(|k| root[k] + a * along[k] + b * back[k] + t * normal[k]));
                }
            }
        }
        points
    }

    fn on_line(point: [f64; 3], root: [f64; 3], along: [f64; 3]) -> bool {
        let d = sub(point, root);
        let t = dot(d, along);
        dot(d, d) - t * t < 1e-6
    }

    #[test]
    fn a_swept_tilted_aileron_hinges_on_its_front_edge_and_its_mirror_gets_the_mirrored_axis() {
        let (ss, sc) = 15f64.to_radians().sin_cos();
        let (ds, dc) = 6f64.to_radians().sin_cos();
        let along = unit([-sc * dc, -ss * dc, ds]);
        let back = unit(cross(cross(along, [0.0, -1.0, 0.0]), along));
        let root = [-200.0, -20.0, 120.0];
        let left = surface(root, along, back, 180.0, 30.0);
        let (axis, pivot) = fit_hinge(&left).unwrap();
        let expected = along.map(|c| -c);
        assert!(axis.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6), "{axis:?} vs {expected:?}");
        assert!(on_line(pivot, root, along), "pivot {pivot:?} is off the hinge line");

        let right: Vec<[f64; 3]> = left.iter().map(|p| [-p[0], p[1], p[2]]).collect();
        let (mirror, pivot) = fit_hinge(&right).unwrap();
        assert!(mirror.iter().zip([axis[0], -axis[1], -axis[2]]).all(|(a, b)| (a - b).abs() < 1e-6), "{mirror:?}");
        assert!(on_line(pivot, [-root[0], root[1], root[2]], [-along[0], along[1], along[2]]));

        let rudder = surface([0.0, -400.0, 150.0], unit([0.0, -0.4, 0.9]), unit([0.0, -0.9, -0.4]), 120.0, 40.0);
        let (axis, pivot) = fit_hinge(&rudder).unwrap();
        assert!(axis[2] > 0.9 && axis[0].abs() < 1e-6, "{axis:?}");
        assert!(on_line(pivot, [0.0, -400.0, 150.0], unit([0.0, -0.4, 0.9])));
    }

    #[test]
    fn a_turret_turns_about_its_ring_and_a_raised_gun_pitches_about_its_trunnion() {
        // A round ring of radius 90 round (10, 20) at z 100, a roof over it, and a bustle reaching back to y -200 above it.
        let mut turret: Vec<[f64; 3]> = (0..36)
            .flat_map(|k| {
                let a = (k as f64 * 10.0).to_radians();
                [100.0, 140.0].map(|z| [10.0 + 90.0 * a.cos(), 20.0 + 90.0 * a.sin(), z])
            })
            .collect();
        turret.extend([[-50.0, -200.0, 120.0], [70.0, -200.0, 120.0], [-50.0, -200.0, 160.0], [70.0, -200.0, 160.0]]);
        let ring = fit_turret_ring(&turret).unwrap();
        assert!(ring.iter().zip([10.0, 20.0, 100.0]).all(|(a, b)| (a - b).abs() < 1e-6), "{ring:?}");

        let (s, c) = 8f64.to_radians().sin_cos();
        let gun: Vec<[f64; 3]> = (0..=30)
            .flat_map(|k| {
                let t = k as f64 * 10.0;
                [[-5.0, 0.0], [5.0, 0.0], [0.0, -5.0], [0.0, 5.0]].map(|[dx, dn]| [10.0 + dx, 110.0 + t * c - dn * s, 150.0 + t * s + dn * c])
            })
            .collect();
        let (trunnion, muzzle) = fit_gun(&gun).unwrap();
        assert!(trunnion.iter().zip([10.0, 110.0, 150.0]).all(|(a, b)| (a - b).abs() < 1e-6), "{trunnion:?}");
        assert!(muzzle.iter().zip([10.0, 110.0 + 300.0 * c, 150.0 + 300.0 * s]).all(|(a, b)| (a - b).abs() < 1e-6), "{muzzle:?}");
        let backwards: Vec<[f64; 3]> = gun.iter().rev().copied().collect();
        assert_eq!(fit_gun(&backwards).unwrap().0.map(|v| (v * 1e6).round()), trunnion.map(|v| (v * 1e6).round()), "the muzzle stays ahead");
    }

    #[test]
    fn two_cubes_are_two_pieces() {
        let quad = |x: f64| ([[x, 0.0, 0.0], [x, 1.0, 0.0], [x, 1.0, 1.0], [x, 0.0, 1.0]], [[0, 1, 2], [0, 2, 3]]);
        let (a, ta) = quad(0.0);
        let (b, tb) = quad(5.0);
        let positions: Vec<[f64; 3]> = a.into_iter().chain(b).collect();
        let triangles: Vec<[usize; 3]> = ta.into_iter().chain(tb.map(|t| t.map(|i| i + 4))).collect();
        assert_eq!(pieces(&positions, &triangles), [vec![0, 1], vec![2, 3]]);
    }
}
