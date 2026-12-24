//! Writes per-frame world transforms as an FO4 Havok animation, the way BGS's Havok Content Tools
//! chain does: tracks in skeleton order, Extract Motion into an hkaDefaultAnimatedReferenceFrame
//! (front/back, right/left and turning; up/down stays on the root bone; Z up, Y forward), spline
//! compression, annotations on the first track.

use std::fmt::Write as _;

use havok_native::animation::parsers::{BonePose, SkeletonRecord};
use havok_native::animation::pose::{quat_mul, quat_normalize, quat_rotate};
use havok_native::animation::spline::{
    RotationQuantization, SplineCompressionParams, SplineFrame, SplineTransform, compress_spline_with_params,
};
use havok_native::api::havok_xml_to_hkx;

use crate::xform::{self, Tm};

/// Splits the root bone's world motion into the reference frame (ground-plane travel + heading)
/// and what stays on the root bone, relative to the root's reference pose.
fn extract_motion(root_world: &Tm, root_reference: &Tm) -> (Tm, [f32; 4]) {
    let motion = xform::mul(&xform::inverse_rigid(root_reference), root_world);
    let heading = motion[0][1].atan2(motion[0][0]);
    let (sin, cos) = (heading * 0.5).sin_cos();
    let projected = xform::from_pose(&BonePose {
        t: [motion[3][0] as f32, motion[3][1] as f32, 0.0],
        q: [0.0, 0.0, sin as f32, cos as f32],
        s: [1.0; 3],
    });
    (projected, [motion[3][0] as f32, motion[3][1] as f32, 0.0, heading as f32])
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Inverse of the reader's additive blend (`t = ref.t + ref.q·dt`, `q = ref.q·dq`): the delta from
/// the reference pose that an ADDITIVE clip stores.
fn additive_delta(local: &BonePose, reference: &BonePose) -> BonePose {
    let inverse = [-reference.q[0], -reference.q[1], -reference.q[2], reference.q[3]];
    let offset = [0, 1, 2].map(|i| local.t[i] - reference.t[i]);
    BonePose { t: quat_rotate(&inverse, &offset), q: quat_normalize(&quat_mul(&inverse, &local.q)), s: [1.0; 3] }
}

/// `world` holds `frames * bone_count` transforms, frame-major in skeleton order, root motion
/// included. Events are (seconds, text). `additive` writes deltas from the reference pose with
/// blend hint ADDITIVE (for `*Add` clips layered on top of others in game).
pub fn export_clip(
    skeleton: &SkeletonRecord,
    world: &[Tm],
    frames: usize,
    fps: f32,
    events: &[(f32, String)],
    additive: bool,
) -> Result<Vec<u8>, String> {
    export_clip_tracks(skeleton, world, frames, fps, events, additive, skeleton.bone_count)
}

/// `export_clip` for a clip that drives only the first `tracks` bones (vanilla clips often leave
/// the last helper bone out); those bones keep their reference pose in game.
pub fn export_clip_tracks(
    skeleton: &SkeletonRecord,
    world: &[Tm],
    frames: usize,
    fps: f32,
    events: &[(f32, String)],
    additive: bool,
    tracks: usize,
) -> Result<Vec<u8>, String> {
    let bones = skeleton.bone_count;
    if tracks == 0 || tracks > bones {
        return Err(format!("{tracks} tracks on a {bones}-bone skeleton"));
    }
    if frames == 0 || world.len() != frames * bones {
        return Err(format!("expected {} transforms ({frames} frames x {bones} bones), got {}", frames * bones, world.len()));
    }
    let duration = (frames - 1) as f32 / fps;
    let root_reference = xform::from_pose(&skeleton.reference_pose[0]);

    let mut spline_frames = Vec::with_capacity(frames);
    let mut samples = Vec::with_capacity(frames);
    let mut previous: Vec<[f32; 4]> = vec![[0.0, 0.0, 0.0, 1.0]; bones];
    for frame in 0..frames {
        let pose = &world[frame * bones..(frame + 1) * bones];
        let (motion, mut sample) = extract_motion(&pose[0], &root_reference);
        if let Some(last) = samples.last().map(|s: &[f32; 4]| s[3]) {
            // Keep the heading continuous so the game's interpolation never spins through ±π.
            sample[3] -= std::f32::consts::TAU * ((sample[3] - last) / std::f32::consts::TAU).round();
        }
        samples.push(sample);
        let mut transforms = Vec::with_capacity(tracks);
        for bone in 0..tracks {
            let parent = skeleton.parent_indices[bone];
            let parent_world = if parent >= 0 { pose[parent as usize] } else { motion };
            // The full inverse: a parent hidden by scale must not leave its scale in the child.
            let mut local = xform::to_pose(&xform::mul(&pose[bone], &xform::inverse(&parent_world)));
            if additive {
                local = additive_delta(&local, &skeleton.reference_pose[bone]);
            }
            let mut q = local.q;
            if (0..4).map(|i| q[i] * previous[bone][i]).sum::<f32>() < 0.0 {
                q = q.map(|v| -v);
            }
            previous[bone] = q;
            transforms.push(SplineTransform { translation: local.t, rotation: q, scale: local.s });
        }
        spline_frames.push(SplineFrame { transforms });
    }
    // Vanilla packs every rotation THREECOMP48; the 12-bit THREECOMP40 default makes a 1st-person muzzle step
    // up to ~0.18 units between frames (visible shake), 48 keeps it under ~0.02.
    let params = SplineCompressionParams { rotation_type: RotationQuantization::ThreeComp48, ..Default::default() };
    let blob = compress_spline_with_params(&spline_frames, &[], duration, fps, &params).map_err(|e| e.to_string())?;

    let mut events: Vec<(f32, String)> = events.iter().map(|(t, text)| (t.clamp(0.0, duration), escape(text))).collect();
    events.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut x = String::with_capacity(blob.data.len() * 4 + 16 * 1024);
    x.push_str("<?xml version=\"1.0\" encoding=\"ASCII\" standalone=\"no\"?>\n<hkpackfile classversion=\"11\" contentsversion=\"hk_2014.1.0-r1\">\n<hksection name=\"__data__\">\n");
    x.push_str(concat!(
        "<hkobject name=\"#0001\" class=\"hkRootLevelContainer\" signature=\"0x2772c11e\">\n<hkparam name=\"namedVariants\" numelements=\"2\">\n",
        "<hkobject><hkparam name=\"name\">Merged Animation Container</hkparam><hkparam name=\"className\">hkaAnimationContainer</hkparam><hkparam name=\"variant\">#0002</hkparam></hkobject>\n",
        "<hkobject><hkparam name=\"name\">Resource Data</hkparam><hkparam name=\"className\">hkMemoryResourceContainer</hkparam><hkparam name=\"variant\">#0006</hkparam></hkobject>\n",
        "</hkparam>\n</hkobject>\n",
        "<hkobject name=\"#0002\" class=\"hkaAnimationContainer\" signature=\"0x26859f4c\">\n",
        "<hkparam name=\"skeletons\" numelements=\"0\"></hkparam>\n<hkparam name=\"animations\" numelements=\"1\">#0003</hkparam>\n",
        "<hkparam name=\"bindings\" numelements=\"1\">#0005</hkparam>\n<hkparam name=\"attachments\" numelements=\"0\"></hkparam>\n",
        "<hkparam name=\"skins\" numelements=\"0\"></hkparam>\n</hkobject>\n",
        "<hkobject name=\"#0003\" class=\"hkaSplineCompressedAnimation\" signature=\"0x8c3b5f7e\">\n",
        "<hkparam name=\"type\">HK_SPLINE_COMPRESSED_ANIMATION</hkparam>\n",
    ));
    let _ = writeln!(x, "<hkparam name=\"duration\">{duration:.6}</hkparam>");
    let _ = writeln!(x, "<hkparam name=\"numberOfTransformTracks\">{tracks}</hkparam>\n<hkparam name=\"numberOfFloatTracks\">0</hkparam>");
    x.push_str("<hkparam name=\"extractedMotion\">#0004</hkparam>\n");
    let _ = writeln!(x, "<hkparam name=\"annotationTracks\" numelements=\"{tracks}\">");
    for bone in 0..tracks {
        let track: &[(f32, String)] = if bone == 0 { &events } else { &[] };
        let _ = writeln!(x, "<hkobject><hkparam name=\"trackName\"></hkparam><hkparam name=\"annotations\" numelements=\"{}\">", track.len());
        for (time, text) in track {
            let _ = writeln!(x, "<hkobject><hkparam name=\"time\">{time:.6}</hkparam><hkparam name=\"text\">{text}</hkparam></hkobject>");
        }
        x.push_str("</hkparam></hkobject>\n");
    }
    x.push_str("</hkparam>\n");
    let _ = writeln!(x, "<hkparam name=\"numFrames\">{}</hkparam>", blob.num_frames);
    let _ = writeln!(x, "<hkparam name=\"numBlocks\">{}</hkparam>", blob.num_blocks);
    let _ = writeln!(x, "<hkparam name=\"maxFramesPerBlock\">{}</hkparam>", blob.max_frames_per_block);
    let _ = writeln!(x, "<hkparam name=\"maskAndQuantizationSize\">{}</hkparam>", blob.mask_and_quant_size);
    let _ = writeln!(x, "<hkparam name=\"blockDuration\">{:.6}</hkparam>", blob.block_duration);
    let _ = writeln!(x, "<hkparam name=\"blockInverseDuration\">{:.6}</hkparam>", blob.block_inverse_duration);
    let _ = writeln!(x, "<hkparam name=\"frameDuration\">{:.6}</hkparam>", blob.frame_duration);
    let join = |values: &[u32]| values.iter().map(u32::to_string).collect::<Vec<_>>().join(" ");
    let _ = writeln!(x, "<hkparam name=\"blockOffsets\" numelements=\"{}\">{}</hkparam>", blob.block_offsets.len(), join(&blob.block_offsets));
    let _ = writeln!(x, "<hkparam name=\"floatBlockOffsets\" numelements=\"{}\">{}</hkparam>", blob.float_block_offsets.len(), join(&blob.float_block_offsets));
    x.push_str("<hkparam name=\"transformOffsets\" numelements=\"0\"></hkparam>\n<hkparam name=\"floatOffsets\" numelements=\"0\"></hkparam>\n");
    let data: Vec<String> = blob.data.iter().map(u8::to_string).collect();
    let _ = writeln!(x, "<hkparam name=\"data\" numelements=\"{}\">{}</hkparam>", data.len(), data.join(" "));
    x.push_str("<hkparam name=\"endian\">0</hkparam>\n</hkobject>\n");

    x.push_str("<hkobject name=\"#0004\" class=\"hkaDefaultAnimatedReferenceFrame\" signature=\"0x60f8e0b8\">\n");
    x.push_str("<hkparam name=\"up\">(0.000000 0.000000 1.000000 0.000000)</hkparam>\n<hkparam name=\"forward\">(0.000000 1.000000 0.000000 0.000000)</hkparam>\n");
    let _ = writeln!(x, "<hkparam name=\"duration\">{duration:.6}</hkparam>");
    let _ = write!(x, "<hkparam name=\"referenceFrameSamples\" numelements=\"{}\">", samples.len());
    for [px, py, pz, heading] in &samples {
        let _ = writeln!(x, "({px:.6} {py:.6} {pz:.6} {heading:.6})");
    }
    x.push_str("</hkparam>\n</hkobject>\n");

    x.push_str("<hkobject name=\"#0005\" class=\"hkaAnimationBinding\" signature=\"0x0faf9150\">\n");
    let _ = writeln!(x, "<hkparam name=\"originalSkeletonName\">{}</hkparam>\n<hkparam name=\"animation\">#0003</hkparam>", escape(&skeleton.name));
    let indices: Vec<String> = (0..tracks).map(|i| i.to_string()).collect();
    let _ = writeln!(x, "<hkparam name=\"transformTrackToBoneIndices\" numelements=\"{tracks}\">{}</hkparam>", indices.join(" "));
    x.push_str(concat!(
        "<hkparam name=\"floatTrackToFloatSlotIndices\" numelements=\"0\"></hkparam>\n<hkparam name=\"partitionIndices\" numelements=\"0\"></hkparam>\n",
    ));
    let _ = writeln!(x, "<hkparam name=\"blendHint\">{}</hkparam>\n</hkobject>", if additive { "ADDITIVE" } else { "NORMAL" });
    x.push_str(concat!(
        "<hkobject name=\"#0006\" class=\"hkMemoryResourceContainer\" signature=\"0x1de13a73\">\n<hkparam name=\"name\"></hkparam>\n",
        "<hkparam name=\"resourceHandles\" numelements=\"0\"></hkparam>\n<hkparam name=\"children\" numelements=\"0\"></hkparam>\n</hkobject>\n",
        "</hksection>\n</hkpackfile>\n",
    ));
    havok_xml_to_hkx(&x).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::sample_clip;

    fn angle_degrees(a: &Tm, b: &Tm) -> f64 {
        let (qa, qb) = (xform::to_pose(a).q, xform::to_pose(b).q);
        let dot = (0..4).map(|i| f64::from(qa[i]) * f64::from(qb[i])).sum::<f64>().abs().min(1.0);
        2.0 * dot.acos().to_degrees()
    }

    #[test]
    fn heading_extraction_ignores_the_root_reference_pose() {
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let reference = xform::from_pose(&BonePose { t: [0.0; 3], q: [0.0, 0.0, h, h], s: [1.0; 3] });
        let (_, sample) = extract_motion(&reference, &reference);
        assert!(sample.iter().all(|v| v.abs() < 1e-6), "{sample:?}");
    }

    /// A gun part hidden by scale for a few frames (a stripper clip jumping from the rifle to the
    /// hand) comes back at that scale on those frames only, and its children keep their own.
    #[test]
    fn a_scale_dip_round_trips_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR")
            .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/fo4").to_string());
        let path = format!("{root}/Meshes/Actors/Character/_1stPerson/CharacterAssets/skeleton.hkx");
        if !std::path::Path::new(&path).exists() {
            return;
        }
        let skeleton = crate::load_skeleton(&path).unwrap().record;
        let bone = |name: &str| skeleton.bone_names.iter().position(|n| n == name).unwrap();
        let (magazine, round) = (bone("WeaponMagazine"), bone("WeaponMagazineChild1"));
        let rest = xform::world_matrices(&skeleton.reference_pose, &skeleton.parent_indices);
        let frames = 61;
        let hidden = |frame: usize| (12..=16).contains(&frame) || (40..=44).contains(&frame);
        let mut world = Vec::new();
        for frame in 0..frames {
            let mut pose = rest.clone();
            if hidden(frame) {
                let pivot = pose[magazine][3];
                for part in [magazine, round] {
                    for row in 0..3 {
                        pose[part][row] = pose[part][row].map(|v| v * 0.01);
                    }
                    pose[part][3] = [0, 1, 2].map(|c| pivot[c] + (pose[part][3][c] - pivot[c]) * 0.01);
                }
            }
            world.extend(pose);
        }
        let bytes = export_clip(&skeleton, &world, frames, 30.0, &[], false).unwrap();
        let again = sample_clip(&bytes, &skeleton).unwrap();
        let size = |tm: &Tm| (0..3).map(|c| tm[0][c] * tm[0][c]).sum::<f64>().sqrt();
        for frame in 0..frames {
            let pose = &again.world[frame * skeleton.bone_count..];
            let expected = if hidden(frame) { 0.01 } else { 1.0 };
            for part in [magazine, round] {
                assert!((size(&pose[part]) - expected).abs() < 0.002, "frame {frame} {}: {}", skeleton.bone_names[part], size(&pose[part]));
            }
        }
    }

    fn hkx_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                hkx_files(&path, out);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("hkx")) {
                out.push(path);
            }
        }
    }

    /// Vanilla clip -> sampled world transforms -> export -> sample again must give the same pose,
    /// for an even spread of every playable actor's clips (incl. weapon slave and additive clips).
    #[test]
    fn vanilla_clips_round_trip_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR")
            .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/fo4").to_string());
        let actors = ["Character", "Character/_1stperson", "SuperMutant", "PowerArmor", "PowerArmor/_1stperson"];
        let per_actor = 30;
        for actor in actors {
            let skeleton_path = format!("{root}/Meshes/Actors/{actor}/CharacterAssets/skeleton.hkx");
            if !std::path::Path::new(&skeleton_path).exists() {
                continue;
            }
            let skeleton = crate::load_skeleton(&skeleton_path).unwrap();
            let mut clips = Vec::new();
            hkx_files(std::path::Path::new(&format!("{root}/Meshes/Actors/{actor}/Animations")), &mut clips);
            clips.retain(|p| !actor.ends_with("Character") || !p.to_string_lossy().contains("_1stperson"));
            clips.sort();
            let mut chosen: Vec<_> = clips.iter().step_by((clips.len() / per_actor).max(1)).take(per_actor).cloned().collect();
            chosen.extend(clips.iter().filter(|p| p.to_string_lossy().to_lowercase().contains("weapon")).step_by(97).take(5).cloned());
            chosen.extend(clips.iter().filter(|p| p.to_string_lossy().to_lowercase().ends_with("add.hkx")).step_by(37).take(5).cloned());
            let (mut worst_position, mut worst_angle, mut additive, mut warned) = (0.0f64, 0.0f64, 0, 0);
            for path in &chosen {
                let original = sample_clip(&std::fs::read(path).unwrap(), &skeleton.record).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                additive += usize::from(original.additive);
                warned += usize::from(!original.warnings.is_empty());
                let bytes = export_clip(&skeleton.record, &original.world, original.frames, original.fps, &original.events, original.additive)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let again = sample_clip(&bytes, &skeleton.record).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert_eq!(again.additive, original.additive, "{}", path.display());
                assert_eq!(again.frames, original.frames, "{}", path.display());
                assert_eq!(again.events.len(), original.events.len(), "{}", path.display());
                let (mut clip_position, mut clip_angle, mut worst_bone) = (0.0f64, 0.0f64, 0);
                for (i, (a, b)) in original.world.iter().zip(&again.world).enumerate() {
                    let position = xform::translation_distance(a, b);
                    if position > clip_position {
                        clip_position = position;
                        worst_bone = i % skeleton.record.bone_count;
                    }
                    clip_angle = clip_angle.max(angle_degrees(a, b));
                }
                // Quantization compounds down long chains; THREECOMP40 rotations reached 0.21 units / 0.21 deg here.
                assert!(
                    clip_position < 0.15 && clip_angle < 0.15,
                    "{}: pos {clip_position} at {} ang {clip_angle}",
                    path.display(),
                    skeleton.record.bone_names[worst_bone]
                );
                if clip_position > 0.12 {
                    eprintln!("  {}: {clip_position:.3} at {}", path.display(), skeleton.record.bone_names[worst_bone]);
                }
                worst_position = worst_position.max(clip_position);
                worst_angle = worst_angle.max(clip_angle);
            }
            eprintln!(
                "{actor}: {} clips (of {}), additive {additive}, with warnings {warned}, worst {worst_position:.4} units {worst_angle:.4} deg",
                chosen.len(),
                clips.len()
            );
        }
    }
}
