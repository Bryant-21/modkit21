//! Bone maps between any two skeletons, in the schema of the built-in translation maps: suggested
//! from limb structure and names, saved per skeleton pair, fitted to the skeletons before a run.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use havok_native::animation::parsers::SkeletonRecord;
use havok_native::animation::retarget::{BoneMap, Grip, fo4_bone_map};

use crate::skeleton_limbs::{Limb, LimbKind, Placement, Side, SkeletonLimbs, detect_limbs};
use crate::xform;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapOrigin {
    Suggested = 0,
    BuiltIn = 1,
    Saved = 2,
}

/// The actor a built-in map knows this skeleton as (a Data-relative or absolute path, or actor name).
pub fn builtin_actor(skeleton: &str) -> Option<&'static str> {
    let key = skeleton.replace('\\', "/").to_lowercase();
    [("human", "character"), ("supermutant", "supermutant"), ("powerarmor", "powerarmor")]
        .into_iter()
        .find(|(actor, folder)| key == *actor || key == *folder || key.ends_with(&format!("actors/{folder}/characterassets/skeleton.hkx")))
        .map(|(actor, _)| actor)
}

pub fn builtin_map(from: &str, to: &str) -> Option<BoneMap> {
    fo4_bone_map(builtin_actor(from)?, builtin_actor(to)?).ok()
}

fn slug(skeleton: &str) -> String {
    let key = skeleton.replace('\\', "/").to_lowercase();
    let short = key.rsplit_once("actors/").map_or(key.as_str(), |(_, rest)| rest).replace("/characterassets/skeleton.hkx", "");
    short.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// `%LOCALAPPDATA%\ModBox21\RetargetMaps\<from>__to__<to>.yaml`.
pub fn saved_map_path(from: &str, to: &str) -> PathBuf {
    let root = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    root.join("ModBox21").join("RetargetMaps").join(format!("{}__to__{}.yaml", slug(from), slug(to)))
}

pub fn save_map(from: &str, to: &str, yaml: &str) -> Result<(), String> {
    BoneMap::from_yaml(yaml)?;
    let path = saved_map_path(from, to);
    let parent = path.parent().ok_or("no folder for the bone map")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    std::fs::write(&path, yaml).map_err(|e| format!("{}: {e}", path.display()))
}

/// A saved map, then a built-in one, then a suggestion from the two skeletons.
pub fn resolve_map(from: &str, to: &str, source: &SkeletonRecord, target: &SkeletonRecord) -> Result<(BoneMap, MapOrigin), String> {
    if let Ok(text) = std::fs::read_to_string(saved_map_path(from, to)) {
        return Ok((BoneMap::from_yaml(&text)?, MapOrigin::Saved));
    }
    Ok(match builtin_map(from, to) {
        Some(map) => (map, MapOrigin::BuiltIn),
        None => (suggest_map(from, source, to, target), MapOrigin::Suggested),
    })
}

fn is_prop_bone(name: &str) -> bool {
    name.starts_with("Weapon") || name.starts_with("AnimObject")
}

/// Drops what the skeletons cannot honour (bones they lack, chains left without a mapped bone), and
/// reports the source's weapon and prop tracks that end up with no target as one warning.
pub fn fit_map(mut map: BoneMap, source: &SkeletonRecord, target: &SkeletonRecord) -> (BoneMap, Option<String>) {
    map.bones.retain(|[s, t]| source.bone_names.contains(s) && target.bone_names.contains(t));
    let mapped: HashSet<String> = map.bones.iter().map(|[s, _]| s.clone()).collect();
    map.legs.retain(|chain| chain.iter().all(|b| mapped.contains(b)));
    map.attachments.retain(|b| mapped.contains(b));
    if map.grip.as_ref().is_some_and(|g| !g.chain.iter().chain([&g.weapon]).all(|b| mapped.contains(b))) {
        map.grip = None;
    }
    if let Some(g) = map.grip.as_mut()
        && g.weapon_hand.as_ref().is_some_and(|c| !c.iter().all(|b| mapped.contains(b)))
    {
        g.weapon_hand = None;
    }
    let dropped: Vec<&str> = source.bone_names.iter().filter(|b| is_prop_bone(b) && !mapped.contains(*b)).map(String::as_str).collect();
    let warning = (!dropped.is_empty()).then(|| {
        let shown = dropped.iter().take(6).copied().collect::<Vec<_>>().join(", ");
        format!(
            "{} weapon/prop track(s) dropped, the target has no matching bone: {shown}{}",
            dropped.len(),
            if dropped.len() > 6 { ", ..." } else { "" }
        )
    });
    (map, warning)
}

pub fn pairs_text(map: &BoneMap) -> String {
    map.bones.iter().map(|[s, t]| format!("{s}\t{t}\n")).collect()
}

/// `map` with its bone pairs replaced by `source\ttarget` lines. Chains stay as they are: the ones
/// a pair no longer supports are dropped when the map runs, so unmapping a bone is reversible.
pub fn with_pairs(mut map: BoneMap, pairs: &str) -> Result<BoneMap, String> {
    let mut targets = HashSet::new();
    map.bones.clear();
    for line in pairs.lines().filter(|l| !l.is_empty()) {
        let (source, target) = line.split_once('\t').ok_or_else(|| format!("not a bone pair: {line}"))?;
        if !targets.insert(target) {
            return Err(format!("two source bones drive {target}; a target bone can only follow one"));
        }
        map.bones.push([source.to_string(), target.to_string()]);
    }
    Ok(map)
}

struct Pairing {
    target_of: HashMap<usize, usize>,
    taken: HashSet<usize>,
}

impl Pairing {
    fn pair(&mut self, source: Option<usize>, target: Option<usize>) {
        if let (Some(s), Some(t)) = (source, target)
            && !self.target_of.contains_key(&s)
            && self.taken.insert(t)
        {
            self.target_of.insert(s, t);
        }
    }

    fn zip(&mut self, sources: &[usize], targets: &[usize]) {
        for (s, t) in sources.iter().zip(targets) {
            self.pair(Some(*s), Some(*t));
        }
    }

    fn zip_from_end(&mut self, sources: &[usize], targets: &[usize]) {
        for (s, t) in sources.iter().rev().zip(targets.iter().rev()) {
            self.pair(Some(*s), Some(*t));
        }
    }

    fn limb(&mut self, source: &Limb, target: &Limb) {
        self.pair(source.collar, target.collar);
        self.pair(Some(source.upper), Some(target.upper));
        self.zip(&source.mid, &target.mid);
        self.pair(Some(source.end), Some(target.end));
        self.zip(&source.tips, &target.tips);
        self.zip(&source.upper_twists, &target.upper_twists);
        self.zip(&source.mid_twists, &target.mid_twists);
        let (mut unnamed_sources, mut unnamed_targets) = (Vec::new(), Vec::new());
        for digit in &source.digits {
            match digit.finger.and_then(|f| target.digits.iter().find(|d| d.finger == Some(f))) {
                Some(other) => self.zip(&digit.bones, &other.bones),
                None => unnamed_sources.push(digit),
            }
        }
        for digit in &target.digits {
            if !source.digits.iter().any(|d| d.finger.is_some() && d.finger == digit.finger) {
                unnamed_targets.push(digit);
            }
        }
        for (s, t) in unnamed_sources.iter().zip(&unnamed_targets) {
            self.zip(&s.bones, &t.bones);
        }
    }
}

/// Front limbs (arms first, then front legs) or hind legs (rear-named first) on one side.
fn limbs_of<'a>(limbs: &'a SkeletonLimbs, side: Side, fore: bool) -> Vec<&'a Limb> {
    let rank = |l: &Limb| match (l.kind, l.placement) {
        (LimbKind::Arm, _) => Some((true, 0)),
        (LimbKind::Leg, Placement::Front) => Some((true, 1)),
        (LimbKind::Leg, Placement::Rear) => Some((false, 0)),
        (LimbKind::Leg, Placement::Unspecified) => Some((false, 1)),
    };
    let mut found: Vec<&Limb> = limbs.limbs.iter().filter(|l| l.side == side && rank(l).is_some_and(|r| r.0 == fore)).collect();
    found.sort_by_key(|l| rank(l).map(|r| r.1));
    found
}

fn normalized(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn rest_height(skeleton: &SkeletonRecord, world: &[xform::Tm], bone: usize) -> f64 {
    debug_assert!(bone < skeleton.bone_count);
    world[bone][3][2]
}

/// A map from `source` to `target`, built from their limbs and bone names. Bones without a
/// counterpart stay out of it.
pub fn suggest_map(from: &str, source: &SkeletonRecord, to: &str, target: &SkeletonRecord) -> BoneMap {
    let (a, b) = (detect_limbs(&source.bone_names, &source.parent_indices), detect_limbs(&target.bone_names, &target.parent_indices));
    let mut pairing = Pairing { target_of: HashMap::new(), taken: HashSet::new() };
    pairing.pair(a.root, b.root);
    pairing.pair(a.com, b.com);
    pairing.pair(a.pelvis, b.pelvis);
    pairing.pair(a.chest, b.chest);
    pairing.pair(a.head, b.head);
    pairing.zip_from_end(&a.spine, &b.spine);
    pairing.zip_from_end(&a.neck, &b.neck);
    for (s, t) in a.tails.iter().zip(&b.tails) {
        pairing.zip(s, t);
    }

    let mut limb_pairs: Vec<(&Limb, &Limb, bool)> = Vec::new();
    for side in [Side::Left, Side::Right] {
        for fore in [true, false] {
            for (s, t) in limbs_of(&a, side, fore).into_iter().zip(limbs_of(&b, side, fore)) {
                pairing.limb(s, t);
                limb_pairs.push((s, t, fore));
            }
        }
    }

    // Same-named bones whose parents correspond: Jaw under Head, Weapon under the hand. A Weapon
    // bone hung on a brahmin's head is a different thing from the one in a human's hand.
    let target_index: HashMap<String, usize> =
        target.bone_names.iter().enumerate().rev().map(|(i, n)| (normalized(n), i)).collect();
    for s in 0..source.bone_count {
        let Some(&t) = target_index.get(&normalized(&source.bone_names[s])) else { continue };
        let parents_match = match usize::try_from(source.parent_indices[s]) {
            Ok(parent) => pairing.target_of.get(&parent).is_some_and(|p| i64::from(target.parent_indices[t]) == *p as i64),
            Err(_) => target.parent_indices[t] < 0,
        };
        if parents_match {
            pairing.pair(Some(s), Some(t));
        }
    }

    let name = |skeleton: &SkeletonRecord, bone: usize| skeleton.bone_names[bone].clone();
    let world_a = xform::world_matrices(&source.reference_pose, &source.parent_indices);
    let world_b = xform::world_matrices(&target.reference_pose, &target.parent_indices);
    let mapped = |bone: usize| pairing.target_of.contains_key(&bone);

    let mut legs = Vec::new();
    for (s, t, fore) in &limb_pairs {
        // Two-bone IK needs a three-joint chain on both sides, above the ground at rest.
        if !fore
            && s.mid.len() == 1
            && t.mid.len() == 1
            && target.parent_indices[t.mid[0]] == t.upper as i32
            && target.parent_indices[t.end] == t.mid[0] as i32
            && rest_height(source, &world_a, s.upper) > 1.0
            && rest_height(target, &world_b, t.upper) > 1.0
        {
            legs.push([name(source, s.upper), name(source, s.mid[0]), name(source, s.end)]);
        }
    }

    let weapon = source.bone_names.iter().position(|n| n == "Weapon").filter(|w| mapped(*w));
    let arm = |side: Side| {
        limb_pairs
            .iter()
            .find(|(s, t, fore)| *fore && s.side == side && !s.mid.is_empty() && !t.mid.is_empty())
            .map(|(s, _, _)| [name(source, s.upper), name(source, s.mid[0]), name(source, s.end)])
    };
    let grip = arm(Side::Left).zip(weapon).map(|(chain, w)| Grip { chain, weapon: name(source, w), weapon_hand: arm(Side::Right) });

    let hand_of = |limbs: &SkeletonLimbs, bone: i32| limbs.limbs.iter().any(|l| l.end as i32 == bone);
    let attachments = (0..source.bone_count)
        .filter(|&s| {
            is_prop_bone(&source.bone_names[s])
                && hand_of(&a, source.parent_indices[s])
                && pairing.target_of.get(&s).is_some_and(|&t| hand_of(&b, target.parent_indices[t]))
        })
        .map(|s| name(source, s))
        .collect();

    let mut sources: Vec<usize> = pairing.target_of.keys().copied().collect();
    sources.sort_unstable();
    let bones = sources.iter().map(|&s| [name(source, s), name(target, pairing.target_of[&s])]).collect();
    BoneMap { actors: [from.to_string(), to.to_string()], legs, grip, attachments, bones }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(actor: &str) -> Option<SkeletonRecord> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        crate::load_skeleton(&format!("{root}/Meshes/Actors/{actor}/CharacterAssets/skeleton.hkx")).ok().map(|s| s.record)
    }

    #[test]
    fn map_round_trips_as_yaml_with_edits() {
        let map = BoneMap {
            actors: ["a".into(), "b".into()],
            legs: vec![["T".into(), "C".into(), "F".into()]],
            grip: None,
            attachments: vec![],
            bones: vec![["Root [Root]".into(), "Root".into()], ["T".into(), "U".into()]],
        };
        let again = BoneMap::from_yaml(&map.to_yaml().unwrap()).unwrap();
        assert_eq!(again.bones, map.bones);
        assert_eq!(again.legs, map.legs);
        assert!(pairs_text(&again).starts_with("Root [Root]\tRoot\n"));
        assert!(with_pairs(again.clone(), "A\tX\nB\tX\n").unwrap_err().contains("drive X"));
        assert_eq!(with_pairs(again, "A\tX\n").unwrap().bones, vec![["A".to_string(), "X".to_string()]]);
    }

    #[test]
    fn human_to_feral_ghoul_pairs_every_limb_bone_when_extracted() {
        let (Some(human), Some(ghoul)) = (record("Character"), record("FeralGhoul")) else { return };
        let map = suggest_map("human", &human, "feralghoul", &ghoul);
        let of: HashMap<&str, &str> = map.bones.iter().map(|[s, t]| (s.as_str(), t.as_str())).collect();
        for (hs, gs) in [("L", "L"), ("R", "R")] {
            for (h, g) in [
                ("Leg_Thigh", "Thigh"),
                ("Leg_Calf", "Calf"),
                ("Leg_Foot", "Foot"),
                ("Leg_Toe1", "Toe1"),
                ("Arm_Collarbone", "Collarbone"),
                ("Arm_UpperArm", "UpperArm"),
                ("Arm_UpperTwist1", "ArmUpperTwist1"),
                ("Arm_UpperTwist2", "ArmUpperTwist2"),
                ("Arm_ForeArm1", "ForeArm1"),
                ("Arm_ForeArm2", "ForeArm2"),
                ("Arm_Hand", "Hand"),
                ("Arm_Finger11", "Thumb"),
                ("Arm_Finger12", "Thumb1"),
                ("Arm_Finger13", "Thumb2"),
                ("Arm_Finger21", "Index"),
                ("Arm_Finger33", "Middle2"),
                ("Arm_Finger42", "Ring1"),
                ("Arm_Finger51", "Pinky"),
            ] {
                assert_eq!(of.get(format!("{hs}{h}").as_str()).copied(), Some(format!("{gs}{g}").as_str()), "{hs}{h}");
            }
        }
        for (h, g) in [("Root", "Root"), ("COM", "COM"), ("Pelvis", "Pelvis"), ("Spine1", "Spine1"), ("Spine2", "Spine2"), ("Chest", "Chest"), ("Neck", "Neck"), ("Head", "Head")] {
            assert_eq!(of.get(h).copied(), Some(g), "{h}");
        }
        assert!(!of.contains_key("Weapon"));
        assert_eq!(map.legs, vec![["LLeg_Thigh", "LLeg_Calf", "LLeg_Foot"].map(String::from), ["RLeg_Thigh", "RLeg_Calf", "RLeg_Foot"].map(String::from)]);
        assert!(map.grip.is_none());

        let (fitted, warning) = fit_map(map.clone(), &human, &ghoul);
        assert_eq!(fitted.bones.len(), map.bones.len());
        let warning = warning.unwrap();
        assert!(warning.contains("Weapon"), "{warning}");
        assert_eq!(warning.matches('\n').count(), 0);

        let unmapped_source: Vec<&String> = human.bone_names.iter().filter(|b| !of.contains_key(b.as_str())).collect();
        let targets: HashSet<&str> = of.values().copied().collect();
        let unmapped_target: Vec<&String> = ghoul.bone_names.iter().filter(|b| !targets.contains(b.as_str())).collect();
        eprintln!("human->ghoul mapped {} source unmapped {unmapped_source:?} target unmapped {unmapped_target:?}", map.bones.len());
    }

    #[test]
    fn fit_map_drops_missing_props_and_broken_chains() {
        let skeleton = |names: &[&str]| SkeletonRecord {
            name: "s".into(),
            bone_count: names.len(),
            bone_names: names.iter().map(|s| s.to_string()).collect(),
            parent_indices: (0..names.len() as i32).map(|i| i - 1).collect(),
            reference_pose: Vec::new(),
            lock_translation: vec![false; names.len()],
            float_count: 0,
            float_slots: Vec::new(),
            reference_floats: Vec::new(),
            partition_names: Vec::new(),
        };
        let (source, target) = (skeleton(&["Root", "A", "B", "C", "Weapon"]), skeleton(&["Root", "A", "B"]));
        let map = BoneMap {
            actors: ["s".into(), "t".into()],
            legs: vec![["A".into(), "B".into(), "C".into()]],
            grip: Some(Grip { chain: ["A".into(), "B".into(), "C".into()], weapon: "Weapon".into(), weapon_hand: None }),
            attachments: vec!["Weapon".into()],
            bones: vec![
                ["Root".into(), "Root".into()],
                ["A".into(), "A".into()],
                ["B".into(), "B".into()],
                ["C".into(), "C".into()],
                ["Weapon".into(), "Weapon".into()],
            ],
        };
        let (fitted, warning) = fit_map(map, &source, &target);
        assert_eq!(fitted.bones.len(), 3);
        assert!(fitted.legs.is_empty() && fitted.grip.is_none() && fitted.attachments.is_empty());
        assert!(warning.unwrap().starts_with("1 weapon/prop"));
    }
}
