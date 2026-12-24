//! Samples a Havok animation onto a skeleton: one world transform per bone per frame, plus the
//! clip's root motion (extracted reference frame) and annotations.

use havok_native::animation::bridge::skyrim::reference_frame_motion;
use havok_native::animation::clip::{AnimationKeyframe, extract_clip};
use havok_native::animation::parsers::{BonePose, SkeletonRecord};
use havok_native::animation::pose::{quat_mul, quat_normalize, quat_rotate};
use havok_native::api::havok_hkx_to_xml;

use crate::xform::{self, Tm};

pub struct SampledClip {
    pub fps: f32,
    pub frames: usize,
    pub bones: usize,
    /// `frames * bones` world transforms, frame-major, bone order of the skeleton. Root motion
    /// is already applied.
    pub world: Vec<Tm>,
    /// World transform of the extracted reference frame per frame; identity when the clip has none.
    pub root_motion: Vec<Tm>,
    pub events: Vec<(f32, String)>,
    pub additive: bool,
    pub warnings: Vec<String>,
}

fn lerp3(a: [f32; 3], b: [f32; 3], f: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]
}

fn nlerp(a: [f32; 4], mut b: [f32; 4], f: f32) -> [f32; 4] {
    if a.iter().zip(&b).map(|(x, y)| x * y).sum::<f32>() < 0.0 {
        b = b.map(|v| -v);
    }
    quat_normalize(&[0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * f))
}

fn sample<T: Copy>(keys: &[AnimationKeyframe<T>], time: f32, mix: impl Fn(T, T, f32) -> T) -> Option<T> {
    let first = keys.first()?;
    if keys.len() == 1 || time <= first.time {
        return Some(first.value);
    }
    let next = keys.partition_point(|k| k.time <= time);
    if next >= keys.len() {
        return Some(keys[keys.len() - 1].value);
    }
    let (a, b) = (&keys[next - 1], &keys[next]);
    let span = b.time - a.time;
    Some(if span > 0.0 { mix(a.value, b.value, (time - a.time) / span) } else { a.value })
}

fn pose_tm(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> Tm {
    xform::from_pose(&BonePose { t, q, s })
}

pub fn sample_clip(hkx: &[u8], skeleton: &SkeletonRecord) -> Result<SampledClip, String> {
    let xml = havok_hkx_to_xml(hkx).map_err(|e| e.to_string())?;
    let clip = extract_clip(&xml, Some(skeleton)).map_err(|e| e.to_string())?;
    let mut warnings = clip.warnings.clone();
    let bones = skeleton.bone_count;

    let mut channel_of: Vec<Option<usize>> = vec![None; bones];
    for (index, channel) in clip.channels.iter().enumerate() {
        match skeleton.bone_names.iter().position(|n| *n == channel.bone_name) {
            Some(bone) => channel_of[bone] = Some(index),
            None => warnings.push(format!("track {} has no bone in skeleton {}", channel.bone_name, skeleton.name)),
        }
    }
    if let Some(original) = &clip.original_skeleton_name
        && original != &skeleton.name
    {
        warnings.push(format!("clip was authored for skeleton {original}, not {}", skeleton.name));
    }

    let motion = if clip.extracted_motion_ref.is_empty() {
        None
    } else {
        Some(reference_frame_motion(&xml, &clip.extracted_motion_ref)?)
    };

    let fps = if clip.native_fps > 0.0 { clip.native_fps } else { 30.0 };
    let frames = (clip.duration * fps).round() as usize + 1;
    let mut world = Vec::with_capacity(frames * bones);
    let mut root_motion = Vec::with_capacity(frames);
    for frame in 0..frames {
        let time = (frame as f32 / fps).min(clip.duration);
        let poses: Vec<BonePose> = (0..bones)
            .map(|bone| {
                let reference = &skeleton.reference_pose[bone];
                let Some(channel) = channel_of[bone].map(|c| &clip.channels[c]) else {
                    return reference.clone();
                };
                let t = sample(&channel.translations, time, lerp3);
                let q = sample(&channel.rotations, time, nlerp);
                let s = sample(&channel.scales, time, lerp3);
                if clip.is_additive {
                    let dt = t.unwrap_or([0.0; 3]);
                    let rotated = quat_rotate(&reference.q, &dt);
                    BonePose {
                        t: [0, 1, 2].map(|i| reference.t[i] + rotated[i]),
                        q: quat_normalize(&quat_mul(&reference.q, &q.unwrap_or([0.0, 0.0, 0.0, 1.0]))),
                        s: reference.s,
                    }
                } else {
                    BonePose { t: t.unwrap_or(reference.t), q: q.unwrap_or(reference.q), s: s.unwrap_or(reference.s) }
                }
            })
            .collect();
        let reference_frame = motion.as_ref().map_or(xform::IDENTITY, |m| {
            pose_tm(
                sample(&m.translations, time, lerp3).unwrap_or([0.0; 3]),
                sample(&m.rotations, time, nlerp).unwrap_or([0.0, 0.0, 0.0, 1.0]),
                [1.0; 3],
            )
        });
        for tm in xform::world_matrices(&poses, &skeleton.parent_indices) {
            world.push(xform::mul(&tm, &reference_frame));
        }
        root_motion.push(reference_frame);
    }

    Ok(SampledClip {
        fps,
        frames,
        bones,
        world,
        root_motion,
        events: clip.events.iter().map(|e| (e.time, e.text.clone())).collect(),
        additive: clip.is_additive,
        warnings,
    })
}

/// One arm's wrist over a clip, in degrees from the skeleton's reference pose (a straight wrist), measured in the
/// forearm's frame: `bend` is how far the hand tips off the forearm's line, `roll` how far it turns about that line
/// (the forearm's twist bones share the roll, so a large roll shows less than a large bend).
pub struct WristAngles {
    pub side: char,
    pub bend: Vec<f64>,
    pub roll: Vec<f64>,
}

/// The wrists of the arms the skeleton has (`RArm_ForeArm1` → `RArm_Hand`, and the left).
pub fn wrist_angles(clip: &SampledClip, skeleton: &SkeletonRecord) -> Vec<WristAngles> {
    let index = |name: &str| skeleton.bone_names.iter().position(|n| n.eq_ignore_ascii_case(name));
    let rest = xform::world_matrices(&skeleton.reference_pose, &skeleton.parent_indices);
    let (dot, cross) = (|a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2], |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]);
    let unit = |a: [f64; 3]| {
        let n = dot(a, a).sqrt().max(1e-12);
        a.map(|x| x / n)
    };
    // Rows are a frame's axes: a vector given in that frame is v·M in its parent, M·v back.
    let to_parent = |v: [f64; 3], m: &Tm| [0, 1, 2].map(|c| v[0] * m[0][c] + v[1] * m[1][c] + v[2] * m[2][c]);
    let to_local = |v: [f64; 3], m: &Tm| [0, 1, 2].map(|r| dot(v, m[r]));
    ['R', 'L']
        .into_iter()
        .filter_map(|side| {
            let (fore, hand) = (index(&format!("{side}Arm_ForeArm1"))?, index(&format!("{side}Arm_Hand"))?);
            let was = xform::local(&rest[hand], &rest[fore]);
            let axis = unit(was[3]);
            let across = unit(cross(axis, if axis[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
            let (axis_in_hand, across_in_hand) = (to_local(axis, &was), to_local(across, &was));
            let (mut bend, mut roll) = (Vec::with_capacity(clip.frames), Vec::with_capacity(clip.frames));
            for f in 0..clip.frames {
                let now = xform::local(&clip.world[f * clip.bones + hand], &clip.world[f * clip.bones + fore]);
                let tipped = unit(to_parent(axis_in_hand, &now));
                let angle = dot(axis, tipped).clamp(-1.0, 1.0).acos();
                bend.push(angle.to_degrees());
                // Undo the tip (about tipped × axis) before reading the turn about the forearm's line.
                let pivot = unit(cross(tipped, axis));
                let turned = to_parent(across_in_hand, &now);
                let (c, s) = (angle.cos(), angle.sin());
                let k = cross(pivot, turned);
                let kd = dot(pivot, turned);
                let back = [0, 1, 2].map(|i| turned[i] * c + k[i] * s + pivot[i] * kd * (1.0 - c));
                roll.push(dot(cross(across, back), axis).atan2(dot(across, back)).to_degrees());
            }
            Some(WristAngles { side, bend, roll })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrist_angles_read_a_bend_and_a_roll_from_the_reference_pose() {
        let names = ["Root", "RArm_ForeArm1", "RArm_Hand"].map(String::from).to_vec();
        let pose = |t: [f32; 3]| BonePose { t, q: [0.0, 0.0, 0.0, 1.0], s: [1.0; 3] };
        let skeleton = SkeletonRecord {
            name: "t".into(),
            bone_count: 3,
            bone_names: names,
            parent_indices: vec![-1, 0, 1],
            reference_pose: vec![pose([0.0; 3]), pose([0.0, 0.0, 100.0]), pose([20.0, 0.0, 0.0])],
            lock_translation: vec![false; 3],
            float_count: 0,
            float_slots: Vec::new(),
            reference_floats: Vec::new(),
            partition_names: Vec::new(),
        };
        let rest = xform::world_matrices(&skeleton.reference_pose, &skeleton.parent_indices);
        let about = |axis: usize, degrees: f64| {
            let (c, s) = (degrees.to_radians().cos(), degrees.to_radians().sin());
            let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
            let mut m = xform::IDENTITY;
            m[i][i] = c;
            m[i][j] = s;
            m[j][i] = -s;
            m[j][j] = c;
            m
        };
        let mut posed = rest.clone();
        let mut hand = xform::mul(&xform::mul(&about(0, 30.0), &about(2, 80.0)), &rest[1]);
        hand[3] = rest[2][3];
        posed[2] = hand;
        let clip = SampledClip { fps: 30.0, frames: 2, bones: 3, world: [rest.clone(), posed].concat(), root_motion: vec![xform::IDENTITY; 2], events: Vec::new(), additive: false, warnings: Vec::new() };
        let wrists = wrist_angles(&clip, &skeleton);
        assert_eq!(wrists.len(), 1);
        assert!(wrists[0].bend[0].abs() < 1e-6 && wrists[0].roll[0].abs() < 1e-6);
        assert!((wrists[0].bend[1] - 80.0).abs() < 1e-6, "bend {}", wrists[0].bend[1]);
        assert!((wrists[0].roll[1].abs() - 30.0).abs() < 1e-6, "roll {}", wrists[0].roll[1]);
    }

    #[test]
    fn samples_vanilla_clips_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR")
            .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/fo4").to_string());
        let skeleton_path = format!("{root}/Meshes/Actors/Character/CharacterAssets/skeleton.hkx");
        let anim_dir = format!("{root}/Meshes/Actors/Character/Animations");
        if !std::path::Path::new(&skeleton_path).exists() {
            return;
        }
        let skeleton = crate::load_skeleton(&skeleton_path).unwrap();
        let clips: Vec<_> = walk(std::path::Path::new(&anim_dir)).into_iter().take(40).collect();
        assert!(!clips.is_empty());
        for path in clips {
            let bytes = std::fs::read(&path).unwrap();
            let sampled = sample_clip(&bytes, &skeleton.record).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(sampled.world.len(), sampled.frames * sampled.bones, "{}", path.display());
            assert!(sampled.world.iter().flatten().flatten().all(|v| v.is_finite()), "{}", path.display());
        }
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("hkx")) {
                out.push(path);
            }
        }
        out.sort();
        out
    }
}
