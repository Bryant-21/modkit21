//! Finds a skeleton's trunk and limbs from its bone names and hierarchy, for any FO4 actor: human
//! names (`LArm_UpperArm`), creature names (`LUpperArm`, `LLeg_Rear_Knee`, `Dogmeat_Front_LLeg1`,
//! `1LLeg1`, `Angler_BN_R_Thigh`), any number of legs, tails, no Pelvis.
//!
//! A limb is a side-named chain whose top has no limb bone of that side above it; the slots along it
//! come from the names, or from position when the bones are only numbered (`LArm1`, `LArm2`, `LArm3`).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimbKind {
    Arm,
    Leg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Unspecified,
    Front,
    Rear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digit {
    /// 0 = thumb ... 4 = pinky, when the name says.
    pub finger: Option<u8>,
    pub bones: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limb {
    pub side: Side,
    pub kind: LimbKind,
    pub placement: Placement,
    pub collar: Option<usize>,
    /// Upper arm or thigh.
    pub upper: usize,
    /// Forearm or calf segments, top to bottom.
    pub mid: Vec<usize>,
    /// Hand or foot.
    pub end: usize,
    /// Toes along the chain past `end`.
    pub tips: Vec<usize>,
    pub digits: Vec<Digit>,
    pub upper_twists: Vec<usize>,
    pub mid_twists: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SkeletonLimbs {
    pub root: Option<usize>,
    pub com: Option<usize>,
    pub pelvis: Option<usize>,
    /// Pelvis to chest, not including the chest.
    pub spine: Vec<usize>,
    pub chest: Option<usize>,
    /// Chest to head, not including the head.
    pub neck: Vec<usize>,
    pub head: Option<usize>,
    /// Each tail, base to tip.
    pub tails: Vec<Vec<usize>>,
    pub limbs: Vec<Limb>,
}

/// `LLeg_Thigh` -> `l leg thigh`, `1LLeg1` -> `1 l leg 1`, `LUpperarmTwist1` -> `l upperarm twist 1`.
fn tokens(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out = vec![String::new()];
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            out.push(String::new());
            continue;
        }
        if i > 0 && chars[i - 1].is_alphanumeric() {
            let previous = chars[i - 1];
            let word_start = c.is_uppercase()
                && (previous.is_lowercase() || previous.is_ascii_digit() || chars.get(i + 1).is_some_and(|n| n.is_lowercase()));
            if word_start || c.is_ascii_digit() != previous.is_ascii_digit() {
                out.push(String::new());
            }
        }
        out.last_mut().unwrap().extend(c.to_lowercase());
    }
    out.retain(|t| !t.is_empty());
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Other,
    Twist,
    Digit,
    Tip,
    Collar,
    Upper,
    Mid,
    End,
    /// A limb bone with no slot in its name.
    Numbered,
}

const LEG_WORDS: [&str; 9] = ["leg", "thigh", "calf", "knee", "shin", "foot", "legfoot", "ankle", "hip"];
const ARM_WORDS: [&str; 14] = [
    "arm", "collar", "collarbone", "clavicle", "clav", "shoulder", "shoulderblade", "upperarm", "forearm", "elbow", "biceps", "bicep",
    "hand", "palm",
];
const FINGERS: [(&str, u8); 7] = [("thumb", 0), ("thum", 0), ("index", 1), ("middle", 2), ("mid", 2), ("ring", 3), ("pinky", 4)];
/// Rigid dressing on a limb, not part of it (`RArm_ShoulderPlate`, `LArm_UpperArm_Armor`, `L_RibHelper`).
const NOT_A_SEGMENT: [&str; 5] = ["armor", "plate", "hinge", "helper", "skin"];

struct Bone {
    words: Vec<String>,
    number: Option<String>,
    side: Option<Side>,
}

impl Bone {
    fn new(name: &str) -> Bone {
        let all = tokens(name);
        let number = all.iter().rev().find(|t| t.chars().all(|c| c.is_ascii_digit())).cloned();
        let side_of = |t: &str| match t {
            "l" | "left" => Some(Side::Left),
            "r" | "right" => Some(Side::Right),
            _ => None,
        };
        // The letter right before "arm"/"leg" is the side; an earlier one can be Rear (`R LArm1`).
        let side = all
            .windows(2)
            .find_map(|w| matches!(w[1].as_str(), "arm" | "leg").then(|| side_of(&w[0])).flatten())
            .or_else(|| all.iter().find_map(|t| side_of(t)));
        Bone { words: all.into_iter().filter(|t| !t.chars().all(|c| c.is_ascii_digit())).collect(), number, side }
    }

    fn has(&self, word: &str) -> bool {
        self.words.iter().any(|w| w == word)
    }

    fn any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.has(w))
    }

    fn finger(&self) -> Option<u8> {
        FINGERS.iter().find(|(word, _)| self.has(word)).map(|(_, finger)| *finger).or_else(|| {
            // `Finger23` = second finger, third joint.
            self.has("finger").then(|| self.number.as_deref()?.chars().next()?.to_digit(10)?.checked_sub(1)).flatten().map(|d| d as u8)
        })
    }

    fn is_digit(&self) -> bool {
        // `MidLeg` is a leg, not a middle finger.
        self.has("finger") || !self.any(&["leg", "arm"]) && FINGERS.iter().any(|(word, _)| self.has(word))
    }

    fn role(&self) -> Role {
        if self.has("twist") {
            return Role::Twist;
        }
        if self.is_digit() {
            return Role::Digit;
        }
        if self.any(&NOT_A_SEGMENT) || !(self.any(&LEG_WORDS) || self.any(&ARM_WORDS) || self.has("wrist") || self.has("toe")) {
            return Role::Other;
        }
        if self.has("toe") || self.has("tip") {
            Role::Tip
        } else if self.any(&["hand", "palm", "wrist", "foot", "legfoot", "ankle"]) {
            Role::End
        } else if self.any(&["collar", "collarbone", "clavicle", "clav", "hip", "shoulderblade"]) {
            Role::Collar
        } else if self.any(&["upperarm", "upper", "shoulder", "biceps", "bicep", "thigh"]) {
            Role::Upper
        } else if self.any(&["forearm", "fore", "elbow", "calf", "knee", "shin"]) {
            Role::Mid
        } else {
            Role::Numbered
        }
    }

    fn is_segment(&self) -> bool {
        !matches!(self.role(), Role::Other | Role::Twist | Role::Digit)
    }

    fn is_trunk(&self, words: &[&str]) -> bool {
        self.side.is_none() && self.any(words)
    }
}

struct Tree<'a> {
    parents: &'a [i32],
    children: Vec<Vec<usize>>,
    bones: Vec<Bone>,
}

impl Tree<'_> {
    fn parent(&self, bone: usize) -> Option<usize> {
        usize::try_from(*self.parents.get(bone)?).ok().filter(|p| *p < self.parents.len())
    }

    fn ancestors(&self, bone: usize) -> impl Iterator<Item = usize> + '_ {
        let mut current = bone;
        let mut left = self.parents.len();
        std::iter::from_fn(move || {
            left = left.checked_sub(1)?;
            current = self.parent(current)?;
            Some(current)
        })
    }

    fn is_ancestor(&self, ancestor: usize, bone: usize) -> bool {
        self.ancestors(bone).any(|a| a == ancestor)
    }

    fn same_side_segment(&self, bone: usize, side: Side) -> bool {
        self.bones[bone].side == Some(side) && self.bones[bone].is_segment()
    }

    /// Whether the branch reaches a hand or foot, then its segment count. Power armor hangs the hand
    /// off ForeArm1 beside a longer ForeArm2-3 branch.
    fn branch_weight(&self, bone: usize, side: Side) -> (bool, usize) {
        let segments: Vec<usize> =
            (bone..self.parents.len()).filter(|&b| (b == bone || self.is_ancestor(bone, b)) && self.same_side_segment(b, side)).collect();
        (segments.iter().any(|&b| self.bones[b].role() == Role::End), segments.len())
    }

    /// The next segments below `bone`, looking through twists and unnamed helpers between them.
    fn next_segments(&self, bone: usize, side: Side) -> Vec<usize> {
        let mut found = Vec::new();
        let mut open = self.children[bone].clone();
        while !open.is_empty() {
            let mut deeper = Vec::new();
            for child in open {
                if self.same_side_segment(child, side) {
                    found.push(child);
                } else if !self.bones[child].is_digit() {
                    deeper.extend(&self.children[child]);
                }
            }
            if !found.is_empty() {
                break;
            }
            open = deeper;
        }
        found
    }

    fn chain_from(&self, top: usize, side: Side) -> Vec<usize> {
        let mut chain = vec![top];
        let mut current = top;
        while let Some(next) = self
            .next_segments(current, side)
            .into_iter()
            .rev()
            .max_by_key(|&b| self.branch_weight(b, side))
        {
            chain.push(next);
            current = next;
        }
        chain
    }

    fn limb(&self, top: usize, side: Side) -> Option<Limb> {
        let chain = self.chain_from(top, side);
        let named_upper = chain.iter().any(|&b| self.bones[b].role() == Role::Upper);
        let (mut collar, mut upper, mut mid, mut end, mut tips) = (None, None, Vec::new(), None, Vec::new());
        let mut last_mid_numbered = false;
        for &bone in &chain {
            match self.bones[bone].role() {
                Role::Collar if upper.is_none() => collar = collar.or(Some(bone)),
                Role::Upper if upper.is_none() => upper = Some(bone),
                Role::Mid if end.is_none() => {
                    mid.push(bone);
                    last_mid_numbered = false;
                }
                Role::End if end.is_none() => end = Some(bone),
                Role::End | Role::Tip => tips.push(bone),
                Role::Numbered if upper.is_none() && !named_upper => upper = Some(bone),
                Role::Numbered if upper.is_some() && end.is_none() => {
                    mid.push(bone);
                    last_mid_numbered = true;
                }
                _ => {}
            }
        }
        if end.is_none() && last_mid_numbered {
            end = mid.pop();
        }
        let (upper, end) = (upper?, end?);

        let words_of_chain = |words: &[&str]| chain.iter().any(|&b| self.bones[b].any(words));
        let kind = if words_of_chain(&LEG_WORDS) { LimbKind::Leg } else { LimbKind::Arm };
        let placement = if words_of_chain(&["front"]) {
            Placement::Front
        } else if words_of_chain(&["rear", "back"]) {
            Placement::Rear
        } else {
            Placement::Unspecified
        };

        let mut digits: Vec<Digit> = Vec::new();
        for bone in end + 1..self.parents.len() {
            if !self.bones[bone].is_digit() || !self.is_ancestor(end, bone) {
                continue;
            }
            match digits.iter_mut().find(|d| d.bones.last().copied() == self.parent(bone)) {
                Some(digit) => digit.bones.push(bone),
                None => digits.push(Digit { finger: self.bones[bone].finger(), bones: vec![bone] }),
            }
        }

        let (mut upper_twists, mut mid_twists) = (Vec::new(), Vec::new());
        for bone in upper + 1..self.parents.len() {
            if self.bones[bone].role() != Role::Twist || self.bones[bone].side != Some(side) {
                continue;
            }
            match self.ancestors(bone).find(|a| *a == upper || mid.contains(a)) {
                Some(a) if a == upper => upper_twists.push(bone),
                Some(_) => mid_twists.push(bone),
                None => {}
            }
        }

        Some(Limb { side, kind, placement, collar, upper, mid, end, tips, digits, upper_twists, mid_twists })
    }
}

pub fn detect_limbs(names: &[String], parents: &[i32]) -> SkeletonLimbs {
    let bones: Vec<Bone> = names.iter().map(|n| Bone::new(n)).collect();
    let mut children = vec![Vec::new(); names.len()];
    for (bone, parent) in parents.iter().enumerate() {
        if let Some(list) = usize::try_from(*parent).ok().and_then(|p| children.get_mut(p)) {
            list.push(bone);
        }
    }
    let tree = Tree { parents, children, bones };
    let first = |words: &[&str]| (0..names.len()).find(|&b| tree.bones[b].is_trunk(words));
    let is_chest = |b: usize| {
        let bone = &tree.bones[b];
        bone.is_trunk(&["chest", "rib", "ribcage"]) || bone.is_trunk(&["spine"]) && bone.any(&["control", "hub"])
    };

    let chest = (0..names.len()).find(|&b| is_chest(b));
    let head = first(&["head"]);
    let spine = (0..names.len())
        .filter(|&b| tree.bones[b].is_trunk(&["spine"]) && !is_chest(b) && chest.is_none_or(|c| tree.is_ancestor(b, c)))
        .collect();
    let neck = (0..names.len())
        .filter(|&b| tree.bones[b].is_trunk(&["neck", "nick"]) && head.is_none_or(|h| tree.is_ancestor(b, h)))
        .collect();

    let mut tails: Vec<Vec<usize>> = Vec::new();
    for bone in (0..names.len()).filter(|&b| tree.bones[b].is_trunk(&["tail"])) {
        match tails.iter_mut().find(|t| t.last().copied() == tree.parent(bone)) {
            Some(tail) => tail.push(bone),
            None => tails.push(vec![bone]),
        }
    }

    let tops = (0..names.len()).filter_map(|b| {
        let side = tree.bones[b].side?;
        (tree.bones[b].is_segment() && !tree.ancestors(b).any(|a| tree.same_side_segment(a, side))).then_some((b, side))
    });
    let limbs = tops.filter_map(|(top, side)| tree.limb(top, side)).collect();

    SkeletonLimbs {
        root: parents.iter().position(|p| *p < 0),
        com: first(&["com"]),
        // shortcut: Pelivis is vanilla's own spelling on the radroach; Hub/Body stand in when there is no pelvis.
        pelvis: first(&["pelvis", "pelivis", "hips"]).or_else(|| first(&["hub", "body", "torso", "hip"]).filter(|&b| !is_chest(b))),
        spine,
        chest,
        neck,
        head,
        tails,
        limbs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_every_naming_style() {
        for (name, expected) in [
            ("LLeg_Thigh", "l leg thigh"),
            ("LThigh", "l thigh"),
            ("1LLeg1", "1 l leg 1"),
            ("LUpperarmTwist1", "l upperarm twist 1"),
            ("LArm_Finger11", "l arm finger 11"),
            ("Dogmeat_Rear_LLeg1", "dogmeat rear l leg 1"),
            ("COM_CTRL", "com ctrl"),
            ("Root", "root"),
        ] {
            assert_eq!(tokens(name).join(" "), expected);
        }
    }

    #[test]
    fn side_and_digit_words_in_creature_names() {
        assert_eq!(Bone::new("R LArm1").side, Some(Side::Left));
        assert_eq!(Bone::new("LLeg_R_Clav").side, Some(Side::Left));
        assert_eq!(Bone::new("L BLeg1").side, Some(Side::Left));
        assert!(!Bone::new("Prawn_BN_L_MidLeg1").is_digit());
        assert!(Bone::new("LMiddle1").is_digit());
        assert_eq!(Bone::new("CCRKT_BN_R_Clav_F").role(), Role::Collar);
    }

    fn skeleton(bones: &[(&str, i32)]) -> (Vec<String>, Vec<i32>) {
        (bones.iter().map(|b| b.0.to_string()).collect(), bones.iter().map(|b| b.1).collect())
    }

    #[test]
    fn numbered_limbs_take_their_slots_from_position() {
        let (names, parents) = skeleton(&[
            ("Root", -1),
            ("Pelvis", 0),
            ("LArm1", 1),
            ("LArm2", 2),
            ("LArm3", 3),
            ("Tail1", 1),
            ("Tail2", 5),
        ]);
        let found = detect_limbs(&names, &parents);
        assert_eq!(found.limbs.len(), 1);
        let arm = &found.limbs[0];
        assert_eq!((arm.side, arm.kind, arm.upper, arm.mid.clone(), arm.end), (Side::Left, LimbKind::Arm, 2, vec![3], 4));
        assert_eq!(found.tails, vec![vec![5, 6]]);
    }

    fn load(actor: &str) -> Option<crate::McSkeleton> {
        let root = std::env::var("FO4_EXTRACTED_DIR").ok()?;
        crate::load_skeleton(&format!("{root}/Meshes/Actors/{actor}/CharacterAssets/skeleton.hkx")).ok()
    }

    #[test]
    fn creature_layouts_when_extracted() {
        let Some(human) = load("Character") else { return };
        let limbs = detect_limbs(&human.record.bone_names, &human.record.parent_indices);
        assert_eq!(limbs.limbs.len(), 4, "{limbs:?}");
        assert_eq!(limbs.spine.len(), 2);
        let arm = limbs.limbs.iter().find(|l| l.kind == LimbKind::Arm && l.side == Side::Left).unwrap();
        assert_eq!((arm.mid.len(), arm.digits.len(), arm.upper_twists.len()), (3, 5, 2));
        assert_eq!(arm.digits[0].finger, Some(0));

        // (actor, limbs in all, legs, pelvis)
        for (actor, total, legs, pelvis) in [
            ("FeralGhoul", 4, 2, true),
            ("Deathclaw", 4, 2, true),
            ("Dogmeat", 4, 4, true),
            ("Brahmin", 4, 2, true),
            ("Radroach", 6, 4, true),
            ("Radscorpion", 10, 8, true),
        ] {
            let Some(s) = load(actor) else { continue };
            let found = detect_limbs(&s.record.bone_names, &s.record.parent_indices);
            let summary: Vec<String> = found
                .limbs
                .iter()
                .map(|l| format!("{:?}{:?}{:?}:{}", l.side, l.kind, l.placement, s.record.bone_names[l.upper]))
                .collect();
            assert_eq!(found.limbs.len(), total, "{actor}: {summary:?}");
            assert_eq!(found.limbs.iter().filter(|l| l.kind == LimbKind::Leg).count(), legs, "{actor}: {summary:?}");
            assert_eq!(found.pelvis.is_some(), pelvis, "{actor}");
            assert_eq!(found.head.is_some(), actor != "Brahmin", "{actor}");
        }
    }
}
