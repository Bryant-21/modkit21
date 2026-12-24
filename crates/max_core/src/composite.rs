//! One clip's body under another clip's arm and gun, both on the same skeleton: the body clip
//! drives everything below COM, and the base clip keeps its root motion, timing, events and the
//! right arm's world orientation, so the gun still points where the base clip aimed it.

use havok_native::animation::parsers::SkeletonRecord;

use crate::clip::{SampledClip, sample_clip};
use crate::export::export_clip;
use crate::xform::{self, Tm};

pub struct Composited {
    pub hkx: Vec<u8>,
    pub frames: usize,
    pub events: usize,
}

fn bone(skeleton: &SkeletonRecord, name: &str) -> Result<usize, String> {
    skeleton.bone_names.iter().position(|n| n.eq_ignore_ascii_case(name)).ok_or_else(|| format!("skeleton has no bone {name}"))
}

fn subtree(skeleton: &SkeletonRecord, root: usize) -> Vec<bool> {
    let mut inside = vec![false; skeleton.bone_count];
    inside[root] = true;
    for b in 0..skeleton.bone_count {
        let parent = skeleton.parent_indices[b];
        if parent >= 0 && inside[parent as usize] {
            inside[b] = true;
        }
    }
    inside
}

fn hold_arm(pose: &mut [Tm], base: &[Tm], arm: usize, mask: &[bool], outward: [f64; 3], also: impl Fn(usize) -> bool) {
    let delta = [0, 1, 2].map(|c| pose[arm][3][c] - base[arm][3][c] + outward[c]);
    for b in 0..pose.len() {
        if mask[b] || also(b) {
            pose[b] = base[b];
            for c in 0..3 {
                pose[b][3][c] += delta[c];
            }
        }
    }
}

/// A hunched chest juts into an arm held at the base clip's aim angle; this slides the arm clear of it.
const HELD_ARM_CLEARANCE: f64 = 4.0;

fn travel(clip: &SampledClip, count: usize) -> f64 {
    xform::translation_distance(&clip.world[0], &clip.world[(clip.frames - 1) * count])
}

/// The base clip with its root travel scaled to one cycle of the body clip, so planted feet don't slide.
fn base_at_body_stride(base: &SampledClip, body: &SampledClip, count: usize) -> Vec<Tm> {
    let mut world = base.world.clone();
    let base_travel = travel(base, count);
    if base_travel < 1.0 {
        return world;
    }
    let extra = travel(body, count) / base_travel - 1.0;
    let start = base.world[0][3];
    for frame in 0..base.frames {
        let root = base.world[frame * count][3];
        for tm in &mut world[frame * count..(frame + 1) * count] {
            for c in 0..3 {
                tm[3][c] += extra * (root[c] - start[c]);
            }
        }
    }
    world
}

fn composite_world(skeleton: &SkeletonRecord, base: &SampledClip, body: &SampledClip, left_arm: Option<&SampledClip>, warp: bool, two_handed: bool, loose_gun_arm: bool) -> Result<Vec<Tm>, String> {
    let count = skeleton.bone_count;
    let base_world = if warp { base_at_body_stride(base, body, count) } else { base.world.clone() };
    let root = 0;
    let body_bones = subtree(skeleton, bone(skeleton, "COM")?);
    let right = bone(skeleton, "RArm_UpperArm")?;
    let right_mask = subtree(skeleton, right);
    let chest = bone(skeleton, "Chest")?;
    let hand = bone(skeleton, "RArm_Hand")?;
    let hand_mask = subtree(skeleton, hand);
    let (left_collar, right_collar) = (bone(skeleton, "LArm_Collarbone")?, bone(skeleton, "RArm_Collarbone")?);
    let left_shoulder = subtree(skeleton, bone(skeleton, "LArm_Collarbone")?);
    let right_shoulder = subtree(skeleton, bone(skeleton, "RArm_Collarbone")?);
    let weapon_only: Vec<bool> = (0..count).map(|b| !body_bones[b] && skeleton.bone_names[b].to_ascii_lowercase().starts_with("weapon")).collect();

    let mut world = Vec::with_capacity(base.frames * count);
    for frame in 0..base.frames {
        let picked = match (warp, base.frames) {
            (true, 1) => 0,
            (true, n) => (frame * (body.frames - 1) + (n - 1) / 2) / (n - 1),
            (false, _) => frame % body.frames,
        };
        let from = &base_world[frame * count..(frame + 1) * count];
        let shape = &body.world[picked * count..(picked + 1) * count];
        let carry = xform::mul(&xform::inverse_rigid(&shape[root]), &from[root]);
        let mut pose = from.to_vec();
        for b in 0..count {
            if body_bones[b] {
                pose[b] = xform::mul(&shape[b], &carry);
            }
        }
        if two_handed {
            // Both hands work on the gun, so they must keep their spacing from each other and the torso.
            let ride = xform::mul(&xform::inverse_rigid(&from[chest]), &pose[chest]);
            for b in 0..count {
                if left_shoulder[b] || right_shoulder[b] || weapon_only[b] {
                    pose[b] = xform::mul(&from[b], &ride);
                }
            }
        } else if loose_gun_arm {
            // The body clip swings the arm; the fingers and gun stay gripped as in the base clip.
            let ride = xform::mul(&xform::inverse_rigid(&from[hand]), &pose[hand]);
            for b in 0..count {
                if (hand_mask[b] && b != hand) || weapon_only[b] {
                    pose[b] = xform::mul(&from[b], &ride);
                }
            }
        } else {
            let across = [0, 1, 2].map(|c| pose[right_collar][3][c] - pose[left_collar][3][c]);
            let width = across.iter().map(|v| v * v).sum::<f64>().sqrt();
            let outward = across.map(|v| v / width * HELD_ARM_CLEARANCE);
            hold_arm(&mut pose, from, right, &right_mask, outward, |b| weapon_only[b]);
        }
        if let Some(arm) = left_arm {
            let held = &arm.world[(frame % arm.frames) * count..(frame % arm.frames + 1) * count];
            let ride = xform::mul(&xform::inverse_rigid(&held[chest]), &pose[chest]);
            for b in (0..count).filter(|&b| left_shoulder[b]) {
                pose[b] = xform::mul(&held[b], &ride);
            }
        }
        world.extend(pose);
    }
    Ok(world)
}

pub fn composite(skeleton: &SkeletonRecord, base_hkx: &[u8], body_hkx: &[u8], left_arm_hkx: Option<&[u8]>, warp: bool, two_handed: bool, loose_gun_arm: bool) -> Result<Composited, String> {
    let base = sample_clip(base_hkx, skeleton)?;
    let body = sample_clip(body_hkx, skeleton)?;
    let left_arm = left_arm_hkx.map(|hkx| sample_clip(hkx, skeleton)).transpose()?;
    if base.additive || body.additive || left_arm.as_ref().is_some_and(|c| c.additive) {
        return Err("additive clips cannot be composited".into());
    }
    let world = composite_world(skeleton, &base, &body, left_arm.as_ref(), warp, two_handed, loose_gun_arm)?;
    let hkx = export_clip(skeleton, &world, base.frames, base.fps, &base.events, false)?;
    Ok(Composited { hkx, frames: base.frames, events: base.events.len() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retarget::load_record;

    fn rotation_gap(a: &Tm, b: &Tm) -> f64 {
        (0..3).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| (a[r][c] - b[r][c]).abs()).fold(0.0, f64::max)
    }

    #[test]
    fn body_comes_from_one_clip_and_the_gun_arm_from_the_other_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/fo4").to_string());
        let dir = format!("{root}/Meshes/Actors/Character");
        if !std::path::Path::new(&format!("{dir}/CharacterAssets/skeleton.hkx")).is_file() {
            return;
        }
        let skeleton = load_record(&root, &format!("{dir}/CharacterAssets/skeleton.hkx")).unwrap();
        let base_bytes = std::fs::read(format!("{dir}/Animations/weapon/pistol/wpnidleready.hkx")).unwrap();
        let body_bytes = std::fs::read(format!("{dir}/Animations/h2h/walkforward.hkx")).unwrap();
        let (base, body) = (sample_clip(&base_bytes, &skeleton).unwrap(), sample_clip(&body_bytes, &skeleton).unwrap());
        let world = composite_world(&skeleton, &base, &body, None, false, false, false).unwrap();
        let n = skeleton.bone_count;
        let id = |name: &str| bone(&skeleton, name).unwrap();
        let (hand, gun, chest, upper, foot) = (id("RArm_Hand"), id("Weapon"), id("Chest"), id("RArm_UpperArm"), id("LLeg_Foot"));
        for frame in (0..base.frames).step_by(base.frames / 8 + 1) {
            let (out, from) = (&world[frame * n..(frame + 1) * n], &base.world[frame * n..(frame + 1) * n]);
            let shape = &body.world[(frame % body.frames) * n..(frame % body.frames + 1) * n];
            let carry = xform::mul(&xform::inverse_rigid(&shape[0]), &from[0]);
            assert!(rotation_gap(&out[hand], &from[hand]) < 1e-9, "hand keeps the base orientation");
            assert!(rotation_gap(&out[gun], &from[gun]) < 1e-9, "gun keeps the base orientation");
            for bone in [chest, foot] {
                let want = xform::mul(&shape[bone], &carry);
                assert!(rotation_gap(&out[bone], &want) < 1e-9 && xform::translation_distance(&out[bone], &want) < 1e-9);
            }
            let reach = |pose: &[Tm]| xform::translation_distance(&pose[hand], &pose[upper]);
            assert!((reach(out) - reach(from)).abs() < 1e-9, "the arm is moved rigidly");
            let shoulder = xform::mul(&shape[upper], &carry);
            assert!((xform::translation_distance(&out[upper], &shoulder) - HELD_ARM_CLEARANCE).abs() < 1e-6, "the held arm is slid clear of the chest");
            assert_eq!(out[0], from[0], "root motion stays the base clip's");
        }
        let held = composite_world(&skeleton, &base, &body, None, false, true, false).unwrap();
        let left_hand = id("LArm_Hand");
        for frame in (0..base.frames).step_by(base.frames / 8 + 1) {
            let (out, from) = (&held[frame * n..(frame + 1) * n], &base.world[frame * n..(frame + 1) * n]);
            let grip = |pose: &[Tm]| xform::translation_distance(&pose[left_hand], &pose[gun]);
            let torso = |pose: &[Tm]| xform::translation_distance(&pose[hand], &pose[chest]);
            // Riding the chest multiplies through f32-sourced rotations, so this is not exact like the slide above.
            assert!((grip(out) - grip(from)).abs() < 1e-3, "the left hand keeps its distance from the gun");
            assert!((torso(out) - torso(from)).abs() < 1e-3, "the arms keep their distance from the chest");
        }
        let walking = sample_clip(&std::fs::read(format!("{dir}/Animations/weapon/pistol/wpnwalkforwardready.hkx")).unwrap(), &skeleton).unwrap();
        let warped = composite_world(&skeleton, &walking, &body, None, true, false, false).unwrap();
        let last = (walking.frames - 1) * n;
        assert!((xform::translation_distance(&warped[0], &warped[last]) - travel(&body, n)).abs() < 1e-3, "a warped clip travels as far as the legs step");
        let loose = composite_world(&skeleton, &walking, &body, None, true, false, true).unwrap();
        for frame in (0..walking.frames).step_by(walking.frames / 8 + 1) {
            let (out, from) = (&loose[frame * n..(frame + 1) * n], &walking.world[frame * n..(frame + 1) * n]);
            let grip = |pose: &[Tm]| xform::translation_distance(&pose[gun], &pose[hand]);
            assert!((grip(out) - grip(from)).abs() < 1e-3, "a loose arm still holds the gun");
        }
        let hanging = composite_world(&skeleton, &walking, &body, Some(&base), true, false, false).unwrap();
        for frame in (0..walking.frames).step_by(walking.frames / 8 + 1) {
            let out = &hanging[frame * n..(frame + 1) * n];
            let source = &base.world[(frame % base.frames) * n..(frame % base.frames + 1) * n];
            let shoulder_reach = |pose: &[Tm]| xform::translation_distance(&pose[id("LArm_Hand")], &pose[chest]);
            assert!((shoulder_reach(out) - shoulder_reach(source)).abs() < 1e-3, "the left arm keeps the given clip's pose against the chest");
        }
        let result = composite(&skeleton, &base_bytes, &body_bytes, None, false, false, false).unwrap();
        let again = sample_clip(&result.hkx, &skeleton).unwrap();
        assert_eq!((again.frames, again.events.len()), (base.frames, base.events.len()));
        assert!(again.world.iter().flatten().flatten().all(|v| v.is_finite()));
    }
}
