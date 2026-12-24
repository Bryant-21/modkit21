//! The BGS "Beth Animation Bender" (`bethAnimAnimationBender.mcr`): bends a clip's path, e.g. a
//! straight walk into a turning one. The pivot's straight path from the start to the end frame
//! (one point per frame, rotation slerped) becomes a chain whose links each turn by an equal share
//! of the total bend; every bent node is then carried rigidly from its straight path point to the
//! bent one. Frames after the end keep the last offset, so the rest of the clip follows the turn.
//! Unlike the BGS tool, the start frame is not bent: the turn grows from zero to the full amount.

use havok_native::animation::bridge::skyrim::slerp;
use havok_native::animation::parsers::BonePose;

use crate::xform::{self, Tm};

fn axis_angle(axis: usize, degrees: f64) -> Tm {
    let half = degrees.to_radians() / 2.0;
    let mut q = [0.0f32, 0.0, 0.0, half.cos() as f32];
    q[axis] = half.sin() as f32;
    xform::from_pose(&BonePose { t: [0.0; 3], q, s: [1.0; 3] })
}

/// Per frame `0..frames` (start to end), the world offset `d` that bends a node: `node' = node * d`.
/// `bend` is the total X/Y/Z rotation in degrees (Euler XYZ, positive = counter-clockwise).
pub fn bend_offsets(start: &Tm, end: &Tm, frames: usize, bend: [f64; 3]) -> Vec<Tm> {
    let steps = frames.saturating_sub(1).max(1) as f64;
    let step = [0, 1, 2].iter().fold(xform::IDENTITY, |m, &axis| xform::mul(&m, &axis_angle(axis, bend[axis] / steps)));
    let (a, b) = (xform::to_pose(start), xform::to_pose(end));
    let straight: Vec<Tm> = (0..frames)
        .map(|k| {
            let f = k as f64 / steps;
            let t = [0, 1, 2].map(|i| (f64::from(a.t[i]) + (f64::from(b.t[i]) - f64::from(a.t[i])) * f) as f32);
            xform::from_pose(&BonePose { t, q: slerp(a.q, b.q, f as f32), s: [1.0; 3] })
        })
        .collect();
    let mut bent = straight.clone();
    for k in 1..frames {
        let link = xform::local(&straight[k], &straight[k - 1]);
        bent[k] = xform::mul(&xform::mul(&step, &link), &bent[k - 1]);
    }
    straight.iter().zip(&bent).map(|(s, b)| xform::mul(&xform::inverse_rigid(s), b)).collect()
}

/// Offsets for `frames` frames, then `node_tms` (`nodes * total` world TMs, frame-major, the
/// frames from the start frame to the end of the animation range) bent in place.
///
/// # Safety
/// `start`/`end` hold 12 floats, `node_tms` `nodes * total * 12`; `frames <= total`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_bend_animation(start: *const f32, end: *const f32, frames: i32, total: i32, x: f64, y: f64, z: f64, nodes: i32, node_tms: *mut f32) {
    let tm = |p: *const f32| {
        let f = unsafe { std::slice::from_raw_parts(p, 12) };
        [0, 1, 2, 3].map(|r| [0, 1, 2].map(|c| f64::from(f[r * 3 + c])))
    };
    let (frames, total, nodes) = (frames.max(1) as usize, total.max(0) as usize, nodes.max(0) as usize);
    let offsets = bend_offsets(&tm(start), &tm(end), frames, [x, y, z]);
    let all = unsafe { std::slice::from_raw_parts_mut(node_tms, nodes * total * 12) };
    for (i, chunk) in all.chunks_exact_mut(12).enumerate() {
        let offset = &offsets[(i / nodes.max(1)).min(frames - 1)];
        let bent = xform::mul(&tm(chunk.as_ptr()), offset);
        for (k, v) in bent.iter().flatten().enumerate() {
            chunk[k] = *v as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, y: f64) -> Tm {
        let mut tm = xform::IDENTITY;
        tm[3] = [x, y, 0.0];
        tm
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(&b).all(|(p, q)| (p - q).abs() < 1e-3)
    }

    #[test]
    fn a_straight_walk_bends_into_an_arc() {
        let offsets = bend_offsets(&at(0.0, 0.0), &at(0.0, 100.0), 11, [0.0, 0.0, 90.0]);
        assert_eq!(offsets.len(), 11);
        assert!(close(xform::mul(&at(0.0, 0.0), &offsets[0])[3], [0.0, 0.0, 0.0]), "the start frame is not bent");
        let end = xform::mul(&at(0.0, 100.0), &offsets[10]);
        assert!(close(end[1], [-1.0, 0.0, 0.0]), "facing turned 90 degrees counter-clockwise: {:?}", end[1]);
        assert!(end[3][0] < -40.0 && end[3][1] > 40.0 && end[3][1] < 100.0, "the path curves left: {:?}", end[3]);
        let foot = xform::mul(&at(10.0, 100.0), &offsets[10]);
        assert!(close(foot[3], [end[3][0], end[3][1] + 10.0, 0.0]), "{:?} vs {:?}", foot[3], end[3]);
        assert!(bend_offsets(&at(0.0, 0.0), &at(0.0, 100.0), 11, [0.0; 3]).iter().all(|o| close(o[3], [0.0; 3]) && close(o[0], [1.0, 0.0, 0.0])));
    }

    #[test]
    fn ffi_bends_frames_after_the_end_by_the_last_offset() {
        let flat = |tm: &Tm| tm.iter().flatten().map(|v| *v as f32).collect::<Vec<_>>();
        let (start, end) = (flat(&at(0.0, 0.0)), flat(&at(0.0, 100.0)));
        let mut tms: Vec<f32> = (0..4).flat_map(|_| flat(&at(0.0, 100.0))).collect();
        unsafe { mc_bend_animation(start.as_ptr(), end.as_ptr(), 3, 4, 0.0, 0.0, 90.0, 1, tms.as_mut_ptr()) };
        assert_eq!(tms[36..48], tms[24..36], "after the end: same offset as the end frame");
        assert!((tms[3] - 0.0).abs() < 1e-4 && tms[1].abs() < 1e-4, "frame 0 untouched");
        assert!((tms[24 + 1] - 1.0).abs() < 1e-3, "end frame faces -X: x axis row = (0,1,0)");
    }
}
