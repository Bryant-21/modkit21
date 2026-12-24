//! Retargets an FO4 .hkx between actors: samples it on the source skeleton, retargets the world
//! poses (`havok_native::animation::retarget`), and writes them on the target skeleton the way an
//! export from Max does (root motion re-extracted, annotations and additive blend kept).

use havok_native::animation::parsers::{BonePose, SkeletonRecord};
use havok_native::animation::pose::QsTransform;
use havok_native::animation::retarget::{BoneMap, Retargeter};

use crate::bone_map;
use crate::xform::{self, Tm};

pub const ACTORS: [(&str, &str); 3] =
    [("human", "Meshes/Actors/Character"), ("supermutant", "Meshes/Actors/SuperMutant"), ("powerarmor", "Meshes/Actors/PowerArmor")];

/// An actor's Data-relative folder: a name above, or any folder under `Meshes/Actors`
/// (`FeralGhoul`, `DLC03/Angler`, `Character/_1stperson`).
pub fn actor_dir(actor: &str) -> Result<String, String> {
    if actor.is_empty() || actor.contains("..") {
        return Err(format!("not an actor: {actor:?}"));
    }
    Ok(ACTORS.iter().find(|(name, _)| *name == actor).map_or_else(|| format!("Meshes/Actors/{actor}"), |(_, dir)| dir.to_string()))
}

fn actor_skeleton(actor: &str) -> Result<String, String> {
    Ok(format!("{}/CharacterAssets/skeleton.hkx", actor_dir(actor)?))
}

pub fn load_record(data_dir: &str, skeleton: &str) -> Result<SkeletonRecord, String> {
    let bytes = if std::path::Path::new(skeleton).is_file() {
        std::fs::read(skeleton).map_err(|e| format!("{skeleton}: {e}"))?
    } else {
        crate::read_game_file(data_dir, skeleton)?
    };
    Ok(crate::skeleton_from_bytes(&bytes, skeleton)?.record)
}

pub struct ClipRetargeter {
    pub source: SkeletonRecord,
    pub target: SkeletonRecord,
    core: Retargeter,
    /// From `calibrate`; additive clips keep `core` (a layer of changes has no stance to measure from).
    calibrated: Option<Retargeter>,
    map: BoneMap,
    map_warning: Option<String>,
}

pub struct Retargeted {
    pub hkx: Vec<u8>,
    pub frames: usize,
    pub events: usize,
    pub additive: bool,
    pub warnings: Vec<String>,
}

impl ClipRetargeter {
    pub fn load(data_dir: &str, from: &str, to: &str) -> Result<ClipRetargeter, String> {
        ClipRetargeter::load_with_map(data_dir, from, to, None)
    }

    pub fn load_with_map(data_dir: &str, from: &str, to: &str, map_yaml: Option<&str>) -> Result<ClipRetargeter, String> {
        let (source, target) = (load_record(data_dir, &actor_skeleton(from)?)?, load_record(data_dir, &actor_skeleton(to)?)?);
        let map = match map_yaml {
            Some(text) => BoneMap::from_yaml(text)?,
            None => bone_map::builtin_map(from, to).unwrap_or_else(|| bone_map::suggest_map(from, &source, to, &target)),
        };
        ClipRetargeter::new(source, target, map)
    }

    /// Bones either skeleton lacks are dropped from `map`; a target with no weapon bones is not an error.
    pub fn new(source: SkeletonRecord, target: SkeletonRecord, map: BoneMap) -> Result<ClipRetargeter, String> {
        let (map, map_warning) = bone_map::fit_map(map, &source, &target);
        if map.bones.is_empty() {
            return Err(format!("no bone of {} maps to {}", map.actors[0], map.actors[1]));
        }
        let core = Retargeter::new(&source, &target, &map)?;
        Ok(ClipRetargeter { source, target, core, calibrated: None, map, map_warning })
    }

    /// Measures changes from the first frame of `source_pose` (a source clip) and lands them on the
    /// first frame of `target_pose` (a target clip): a matching pair, such as each actor's idle with
    /// the same weapon. The target then keeps its own stance and grip.
    pub fn calibrate(&mut self, source_pose: &[u8], target_pose: &[u8]) -> Result<(), String> {
        let first_frame = |hkx: &[u8], skeleton: &SkeletonRecord, which: &str| -> Result<Vec<QsTransform>, String> {
            let clip = crate::clip::sample_clip(hkx, skeleton).map_err(|e| format!("{which} pose: {e}"))?;
            if clip.additive {
                return Err(format!("{which} pose: an additive clip is not a pose"));
            }
            let world = &clip.world[..clip.bones];
            Ok((0..clip.bones)
                .map(|b| {
                    let local = match usize::try_from(skeleton.parent_indices[b]) {
                        Ok(p) => xform::local(&world[b], &world[p]),
                        Err(_) => world[b],
                    };
                    let p = xform::to_pose(&local);
                    QsTransform { translation: p.t, rotation: p.q, scale: [1.0; 3] }
                })
                .collect())
        };
        let (s, t) = (first_frame(source_pose, &self.source, "source")?, first_frame(target_pose, &self.target, "target")?);
        self.calibrated = Some(Retargeter::calibrated(&self.source, &self.target, &self.map, &s, &t)?);
        Ok(())
    }

    /// After `calibrate`: the weapon held `forward` units further out in front of the target's chest
    /// and `right` units to its right away from the pose (`Retargeter::with_clearance`), for bulky armor.
    pub fn clear_weapon(&mut self, right: f32, forward: f32) -> Result<(), String> {
        let calibrated = self.calibrated.take().ok_or("a weapon clearance needs a pose pair")?;
        self.calibrated = Some(calibrated.with_clearance(right, forward));
        Ok(())
    }

    /// After `calibrate`: each arm's elbow swung `degrees` further out away from the pose
    /// (`Retargeter::with_elbow_out`), for bulky armor.
    pub fn swing_elbows_out(&mut self, degrees: f32) -> Result<(), String> {
        let calibrated = self.calibrated.take().ok_or("an elbow swing needs a pose pair")?;
        self.calibrated = Some(calibrated.with_elbow_out(degrees));
        Ok(())
    }

    pub fn retarget(&self, hkx: &[u8]) -> Result<Retargeted, String> {
        let clip = crate::clip::sample_clip(hkx, &self.source)?;
        let frames: Vec<Vec<QsTransform>> = clip
            .world
            .chunks(clip.bones)
            .map(|frame| {
                frame
                    .iter()
                    .map(|tm| {
                        let p = xform::to_pose(tm);
                        QsTransform { translation: p.t, rotation: p.q, scale: p.s }
                    })
                    .collect()
            })
            .collect();
        let core = if clip.additive { &self.core } else { self.calibrated.as_ref().unwrap_or(&self.core) };
        let world: Vec<Tm> = core
            .retarget(&frames, !clip.additive)
            .iter()
            .flatten()
            .map(|q| xform::from_pose(&BonePose { t: q.translation, q: q.rotation, s: q.scale }))
            .collect();
        let hkx = crate::export::export_clip(&self.target, &world, clip.frames, clip.fps, &clip.events, clip.additive)?;
        let warnings = self.map_warning.iter().cloned().chain(clip.warnings).collect();
        Ok(Retargeted { hkx, frames: clip.frames, events: clip.events.len(), additive: clip.additive, warnings })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::sample_clip;

    fn extracted() -> Option<String> {
        let root = std::env::var("FO4_EXTRACTED_DIR")
            .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/fo4").to_string());
        std::path::Path::new(&root).join("Meshes/Actors/Character/CharacterAssets/skeleton.hkx").is_file().then_some(root)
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

    /// An even slice of the human set (plus weapon and additive clips) retargets to every other actor
    /// with no failures; the result has the target's track count, finite poses and the source timings.
    #[test]
    fn human_clips_retarget_to_every_actor_when_extracted() {
        let Some(root) = extracted() else { return };
        let mut clips = Vec::new();
        hkx_files(&std::path::Path::new(&root).join("Meshes/Actors/Character/Animations"), &mut clips);
        clips.sort();
        let mut chosen: Vec<_> = clips.iter().step_by(clips.len() / 40).cloned().collect();
        chosen.extend(clips.iter().filter(|p| p.to_string_lossy().to_lowercase().contains("weapon")).step_by(301).take(5).cloned());
        chosen.extend(clips.iter().filter(|p| p.to_string_lossy().to_lowercase().ends_with("add.hkx")).step_by(37).take(5).cloned());
        for to in ["supermutant", "powerarmor"] {
            let retargeter = ClipRetargeter::load(&root, "human", to).unwrap();
            let mut failures = Vec::new();
            for path in &chosen {
                let result = retargeter.retarget(&std::fs::read(path).unwrap()).and_then(|r| {
                    let xml = havok_native::api::havok_hkx_to_xml(&r.hkx).map_err(|e| e.to_string())?;
                    let tracks = havok_native::animation::parse_animation_metadata_from_tagxml(&xml).map_err(|e| e.to_string())?.transform_track_count;
                    let again = sample_clip(&r.hkx, &retargeter.target)?;
                    if tracks != retargeter.target.bone_count {
                        return Err(format!("{tracks} tracks, skeleton has {}", retargeter.target.bone_count));
                    }
                    if again.events.len() != r.events || again.frames != r.frames || again.additive != r.additive {
                        return Err(format!("events {}/{} frames {}/{}", again.events.len(), r.events, again.frames, r.frames));
                    }
                    if !again.world.iter().flatten().flatten().all(|v| v.is_finite()) {
                        return Err("non-finite transform".into());
                    }
                    Ok(())
                });
                if let Err(e) = result {
                    failures.push(format!("{}: {e}", path.display()));
                }
            }
            assert!(failures.is_empty(), "human -> {to}:\n{}", failures.join("\n"));
            eprintln!("human -> {to}: {} clips ok", chosen.len());
        }
    }

    /// On a walk cycle, wherever the human foot is planted the retargeted foot is planted too: its
    /// height above its rest height is the source's, scaled by leg length.
    #[test]
    fn walk_cycle_keeps_foot_contacts_when_extracted() {
        let Some(root) = extracted() else { return };
        let clip = format!("{root}/Meshes/Actors/Character/Animations/h2h/walkforward.hkx");
        let source_bytes = std::fs::read(&clip).unwrap();
        for to in ["supermutant", "powerarmor"] {
            let retargeter = ClipRetargeter::load(&root, "human", to).unwrap();
            let source = sample_clip(&source_bytes, &retargeter.source).unwrap();
            let target = sample_clip(&retargeter.retarget(&source_bytes).unwrap().hkx, &retargeter.target).unwrap();
            let scale = retargeter.core.leg_scale() as f64;
            let rest_height = |skeleton: &SkeletonRecord, name: &str| {
                let world = xform::world_matrices(&skeleton.reference_pose, &skeleton.parent_indices);
                world[skeleton.bone_names.iter().position(|n| n == name).unwrap()][3][2]
            };
            let (mut contacts, mut worst) = (0, 0.0f64);
            for foot in ["LLeg_Foot", "RLeg_Foot"] {
                let (s, t) = (
                    retargeter.source.bone_names.iter().position(|n| n == foot).unwrap(),
                    retargeter.target.bone_names.iter().position(|n| n == foot).unwrap(),
                );
                let (s_rest, t_rest) = (rest_height(&retargeter.source, foot), rest_height(&retargeter.target, foot));
                for frame in 0..source.frames {
                    let lift = source.world[frame * source.bones + s][3][2] - s_rest;
                    if lift < 1.0 {
                        contacts += 1;
                        let held = target.world[frame * target.bones + t][3][2] - t_rest;
                        worst = worst.max((held - lift * scale).abs());
                    }
                }
            }
            eprintln!("human -> {to}: {contacts} contact frames, worst foot height error {worst:.3}");
            assert!(contacts > 10, "{to}: no planted frames found in {clip}");
            assert!(worst < 1.0, "{to}: planted foot off by {worst:.3} units");
        }
    }

    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf29ce484222325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3))
    }

    /// Hashes of the retargeted .hkx on the three built-in pairs; a pose pair leaves them alone.
    const BUILTIN_OUTPUT: [(&str, &str, &str, u64); 22] = [
        ("human", "supermutant", "1hm/attack180behind.hkx", 0x715b563eda36002c),
        ("human", "supermutant", "mt/depressed/female/stand_to_walk_l180.hkx", 0x1eb437381fd9f2ce),
        ("human", "supermutant", "weapon/gripheavy/injured/right/wpnwalkrightready.hkx", 0x94845c1abd1cf3c4),
        ("human", "powerarmor", "1hm/attack180behind.hkx", 0x54e82dab1f7f4aa5),
        ("human", "powerarmor", "mt/depressed/female/stand_to_walk_l180.hkx", 0xdf541235794d5746),
        ("human", "powerarmor", "weapon/gripheavy/injured/right/wpnwalkrightready.hkx", 0xc5ec0099951b7bdb),
        ("supermutant", "human", "2hm/attackbackwarda.hkx", 0x0bdafa29cba8f3aa),
        ("supermutant", "human", "huntingrifle/riflecoverstandingrightexittrans.hkx", 0x58ef628c312d03bd),
        ("supermutant", "human", "minigun/staggerbacklarge.hkx", 0xb14beb575d862cea),
        ("supermutant", "human", "suicider/walkforward.hkx", 0xfebff8cc50c3743d),
        ("supermutant", "powerarmor", "2hm/attackbackwarda.hkx", 0x3825d7098bbea1a4),
        ("supermutant", "powerarmor", "huntingrifle/riflecoverstandingrightexittrans.hkx", 0x65a68fe6a9fa4d72),
        ("supermutant", "powerarmor", "minigun/staggerbacklarge.hkx", 0xb31e4564152787c1),
        ("supermutant", "powerarmor", "suicider/walkforward.hkx", 0xaf047a4e6db9d60e),
        ("powerarmor", "human", "1hm/attack180behind.hkx", 0xfe60eb151d9fe8a0),
        ("powerarmor", "human", "grips/pistol/wpnminethrow.hkx", 0x5e6afb4a5fc1daca),
        ("powerarmor", "human", "grips/shouldermounted/stand_to_walk_r90.hkx", 0x10f988af7f3cd876),
        ("powerarmor", "human", "weapons/syringer/wpnreload.hkx", 0x6ef139b8c0e79d56),
        ("powerarmor", "supermutant", "1hm/attack180behind.hkx", 0x9bdcd073cbbb3034),
        ("powerarmor", "supermutant", "grips/pistol/wpnminethrow.hkx", 0x7f767ba11de8e27a),
        ("powerarmor", "supermutant", "grips/shouldermounted/stand_to_walk_r90.hkx", 0x47df072e076ba3f7),
        ("powerarmor", "supermutant", "weapons/syringer/wpnreload.hkx", 0x583d7f28b008c30d),
    ];

    #[test]
    fn builtin_pairs_are_unchanged_when_extracted() {
        let Some(root) = extracted() else { return };
        let dir = |actor: &str| std::path::Path::new(&root).join(actor_dir(actor).unwrap()).join("Animations");
        let mut seen = 0;
        for from in ["human", "supermutant", "powerarmor"] {
            let mut clips = Vec::new();
            hkx_files(&dir(from), &mut clips);
            clips.sort();
            for to in ["human", "supermutant", "powerarmor"].into_iter().filter(|a| *a != from) {
                let retargeter = ClipRetargeter::load(&root, from, to).unwrap();
                for path in clips.iter().step_by(clips.len() / 3) {
                    let name = path.strip_prefix(dir(from)).unwrap().to_string_lossy().replace('\\', "/");
                    let out = retargeter.retarget(&std::fs::read(path).unwrap()).unwrap();
                    assert!(out.warnings.iter().all(|w| !w.contains("dropped")), "{:?}", out.warnings);
                    let hash = fnv(&out.hkx);
                    if let Some(expected) = BUILTIN_OUTPUT.iter().find(|e| e.0 == from && e.1 == to && e.2 == name) {
                        assert_eq!(hash, expected.3, "{from}->{to} {name}");
                        seen += 1;
                    }
                }
            }
        }
        assert_eq!(seen, BUILTIN_OUTPUT.len());
    }

    #[test]
    fn every_actor_pair_suggests_a_runnable_map_when_extracted() {
        let Some(root) = extracted() else { return };
        let skeletons = crate::retarget_abi::actor_skeletons(&root);
        let records: Vec<SkeletonRecord> = skeletons.iter().map(|s| load_record(&root, s).unwrap()).collect();
        let human = skeletons.iter().position(|s| s.ends_with("actors/character/characterassets/skeleton.hkx")).unwrap();
        let walk = std::fs::read(format!("{root}/Meshes/Actors/Character/Animations/h2h/walkforward.hkx")).unwrap();
        let (mut pairs, mut failed) = (0, Vec::new());
        for (a, source) in records.iter().enumerate() {
            for (b, target) in records.iter().enumerate() {
                let map = bone_map::suggest_map(&skeletons[a], source, &skeletons[b], target);
                pairs += 1;
                if let Err(e) = ClipRetargeter::new(source.clone(), target.clone(), map)
                    && !e.starts_with("no bone of")
                {
                    failed.push(format!("{} -> {}: {e}", skeletons[a], skeletons[b]));
                }
            }
        }
        let short = |s: &str| s.trim_start_matches("meshes/actors/").trim_end_matches("/characterassets/skeleton.hkx").to_string();
        for (b, target) in records.iter().enumerate() {
            let map = bone_map::suggest_map("human", &records[human], &skeletons[b], target);
            let limbs = crate::skeleton_limbs::detect_limbs(&target.bone_names, &target.parent_indices);
            let run = ClipRetargeter::new(records[human].clone(), target.clone(), map.clone()).and_then(|r| {
                let out = r.retarget(&walk)?;
                let again = sample_clip(&out.hkx, &r.target)?;
                if !again.world.iter().flatten().flatten().all(|v| v.is_finite()) {
                    return Err("non-finite pose".to_string());
                }
                Ok(())
            });
            eprintln!(
                "survey {:<34} bones {:>3} mapped {:>3} limbs {:>2} legs {} grip {} run {:?}",
                short(&skeletons[b]),
                target.bone_count,
                map.bones.len(),
                limbs.limbs.len(),
                map.legs.len(),
                map.grip.is_some(),
                run
            );
            if let Err(e) = run {
                failed.push(format!("human walk -> {}: {e}", skeletons[b]));
            }
        }
        eprintln!("survey: {pairs} pairs");
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// Mean angle (degrees) between two clips' bones, relative to Root, at four evenly spaced frames.
    fn pose_gap(a: &[u8], b: &[u8], skeleton: &SkeletonRecord, bones: &[&str]) -> f32 {
        use havok_native::animation::pose::{quat_conjugate, quat_mul, quat_normalize};
        let (a, b) = (sample_clip(a, skeleton).unwrap(), sample_clip(b, skeleton).unwrap());
        let (mut sum, mut n) = (0.0, 0.0);
        for k in 0..4 {
            let (fa, fb) = ((a.frames - 1) * k / 4, (b.frames - 1) * k / 4);
            for name in bones {
                let bone = skeleton.bone_names.iter().position(|n| n == name).unwrap();
                let of = |c: &crate::clip::SampledClip, f: usize| {
                    quat_mul(&quat_conjugate(&xform::to_pose(&c.world[f * c.bones]).q), &xform::to_pose(&c.world[f * c.bones + bone]).q)
                };
                let gap = quat_mul(&quat_conjugate(&of(&a, fa)), &of(&b, fb));
                sum += 2.0 * quat_normalize(&gap)[3].abs().min(1.0).acos().to_degrees();
                n += 1.0;
            }
        }
        sum / n
    }

    /// With each actor's rifle idle as the pose pair, the human idle comes out as the target's idle
    /// (stance, weapon and both hands), and the vanilla human reloads land on the target's stance:
    /// trunk and legs far nearer the actor's own vanilla reload than when measured from rest.
    #[test]
    fn rifle_idle_pair_keeps_the_target_stance_when_extracted() {
        let Some(root) = extracted() else { return };
        let read = |p: &str| std::fs::read(format!("{root}/Meshes/Actors/{p}")).unwrap();
        let human_idle = read("Character/Animations/Weapon/GripRifleStraight/wpnidleready.hkx");
        let trunk = ["COM", "Pelvis", "Spine1", "Spine2", "Chest", "Neck", "Head"];
        let legs = ["LLeg_Thigh", "LLeg_Calf", "LLeg_Foot", "RLeg_Thigh", "RLeg_Calf", "RLeg_Foot"];
        let held = ["Weapon", "LArm_Hand", "RArm_Hand", "LArm_UpperArm", "RArm_UpperArm"];
        let cases = [
            ("supermutant", "SuperMutant/Animations/HuntingRifle/", "Character/Animations/Weapon/HuntingRifle/wpnreload.hkx", "SuperMutant/Animations/HuntingRifle/wpnreload.hkx"),
            ("powerarmor", "PowerArmor/Animations/Grips/RifleStraight/", "Character/Animations/Weapon/CombatShotgun/wpnreload.hkx", "PowerArmor/Animations/Weapons/CombatShotgun/wpnreload.hkx"),
        ];
        for (to, idle_dir, reload, vanilla) in cases {
            let target_idle = read(&format!("{idle_dir}wpnidleready.hkx"));
            let mut retargeter = ClipRetargeter::load(&root, "human", to).unwrap();
            let from_rest = retargeter.retarget(&read(reload)).unwrap().hkx;
            retargeter.calibrate(&human_idle, &target_idle).unwrap();
            let skeleton = &retargeter.target;
            let idle = retargeter.retarget(&human_idle).unwrap().hkx;
            let idle_gap = [&trunk[..], &legs, &held].map(|bones| pose_gap(&idle, &target_idle[..], skeleton, bones));
            let calibrated = retargeter.retarget(&read(reload)).unwrap().hkx;
            let vanilla = read(vanilla);
            let gap = |clip: &[u8], bones: &[&str]| pose_gap(clip, &vanilla, skeleton, bones);
            let (trunk_gap, legs_gap) = ((gap(&from_rest, &trunk), gap(&calibrated, &trunk)), (gap(&from_rest, &legs), gap(&calibrated, &legs)));
            eprintln!("human -> {to}: idle gap {idle_gap:.1?}; reload trunk {trunk_gap:.1?} legs {legs_gap:.1?} (rest, calibrated)");
            assert!(idle_gap.iter().all(|g| *g < 2.0), "{to}: the idle pair does not map onto itself: {idle_gap:?}");
            assert!(trunk_gap.1 < 0.6 * trunk_gap.0 && legs_gap.1 < 0.3 * legs_gap.0, "{to}: trunk {trunk_gap:?} legs {legs_gap:?}");
        }
    }
}
