//! "Gen Human SubSegments": the FO4 Part Selection modifier's automatic limb split, binary-only in
//! MaxPlugin.dle, reconstructed from what vanilla body and armour NIFs hold. A limb segment splits
//! into body-part sub-segments by each triangle's dominant skin bone; the two sub-segments that can
//! be dismembered carry cut offsets, even steps along their limb bone. The offsets are vanilla's
//! exact steps; the triangle split matches vanilla only approximately (see the test).

/// (name after the limb prefix, sub-segment user index).
const ARM_GROUPS: &[(&str, u32)] = &[
    ("Collarbone", 1),
    ("ShoulderFat", 1),
    ("UpperTwist1", 1),
    ("UpperTwist2", 2),
    ("UpperFat", 2),
    ("UpperArm", 3),
    ("ForeArm1", 3),
    ("ForeArm2", 4),
    ("ForeArm3", 4),
    ("Hand", 4),
];
const LEG_GROUPS: &[(&str, u32)] = &[
    ("Thigh", 1),
    ("Thigh_Low", 2),
    ("Thigh_Fat", 3),
    ("Calf", 4),
    ("Calf_Low", 4),
    ("Foot", 5),
    ("Toe1", 5),
];

fn group(bone: &str) -> Option<(&'static str, u32)> {
    let name = bone.strip_suffix("_skin").unwrap_or(bone).strip_suffix("_Skin").unwrap_or(bone.strip_suffix("_skin").unwrap_or(bone));
    let (limb, table) = match name.get(..5).unwrap_or("") {
        "LArm_" => ("LArm", ARM_GROUPS),
        "RArm_" => ("RArm", ARM_GROUPS),
        "LLeg_" => ("LLeg", LEG_GROUPS),
        "RLeg_" => ("RLeg", LEG_GROUPS),
        _ => return None,
    };
    let rest = &name[5..];
    let finger = limb.ends_with("Arm") && rest.starts_with("Finger");
    table.iter().find(|(n, _)| n.eq_ignore_ascii_case(rest) || (finger && *n == "Hand")).map(|(_, u)| (limb, *u))
}

/// Vanilla cut offsets are even steps in game units along a sub-segment's limb bone, the same for
/// every human body (MaleBody, FemaleBody and armour share them): (bone, step, first and last step).
fn cuts(limb: &str, user: u32) -> Vec<f64> {
    let (step, first, last): (f64, u32, u32) = match (limb, user) {
        ("LArm" | "RArm", 2) => (1.901_375, 4, 7),
        ("LArm" | "RArm", 4) => (1.867_750, 3, 7),
        ("LLeg" | "RLeg", 2) => (3.239_289, 4, 7),
        ("LLeg" | "RLeg", 4) => (3.566_183, 2, 6),
        _ => return Vec::new(),
    };
    (first..=last).map(|k| f64::from(k) * step).collect()
}

fn bone_of(limb: &str, user: u32) -> String {
    let bone = match (limb.ends_with("Arm"), user) {
        (true, 1..=3) => "UpperArm",
        (true, _) => "ForeArm1",
        (false, 1 | 2) => "Thigh",
        (false, 3 | 4) => "Calf",
        (false, _) => "Foot",
    };
    format!("{limb}_{bone}")
}

pub struct SubSegment {
    pub user: u32,
    pub bone: String,
    pub cuts: Vec<f64>,
}

/// For one limb segment: the sub-segments to add (user 1..) and, per triangle, its index in that
/// list (-1 = keep the triangle in the segment). `dominant` names each triangle's strongest skin bone.
pub fn human_sub_segments(dominant: &[String]) -> (Vec<SubSegment>, Vec<i32>) {
    let groups: Vec<Option<(&'static str, u32)>> = dominant.iter().map(|b| group(b)).collect();
    let mut limbs: std::collections::BTreeMap<&str, usize> = Default::default();
    for g in groups.iter().flatten() {
        *limbs.entry(g.0).or_default() += 1;
    }
    let Some(limb) = limbs.into_iter().max_by_key(|(_, n)| *n).map(|(l, _)| l) else { return (Vec::new(), vec![-1; dominant.len()]) };
    let users: Vec<u32> = if limb.ends_with("Arm") { vec![1, 2, 3, 4] } else { vec![1, 2, 3, 4, 5] };
    let list: Vec<SubSegment> = users.iter().map(|&u| SubSegment { user: u, bone: bone_of(limb, u), cuts: cuts(limb, u) }).collect();
    let assignment = groups.iter().map(|g| g.filter(|(l, _)| *l == limb).map_or(-1, |(_, u)| users.iter().position(|x| *x == u).unwrap_or(0) as i32)).collect();
    (list, assignment)
}

/// `bones` = newline-separated skin bone names, `tri_bone[t]` = that index of the triangle's dominant
/// bone (-1 = none). Writes `out[t]`; returns the sub-segments as `user,bone,cut…` lines (bone = the
/// limb bone name, hashed by the caller). Free with `mc_string_free`.
///
/// # Safety
/// `bones` NUL-terminated; `tri_bone` and `out` hold `tris` entries.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_human_sub_segments(bones: *const std::ffi::c_char, tri_bone: *const i32, tris: i32, out: *mut i32) -> *mut std::ffi::c_char {
    let names: Vec<String> = unsafe { std::ffi::CStr::from_ptr(bones) }.to_string_lossy().split('\n').map(str::to_string).collect();
    let n = tris.max(0) as usize;
    let (tri_bone, out) = unsafe { (std::slice::from_raw_parts(tri_bone, n), std::slice::from_raw_parts_mut(out, n)) };
    let dominant: Vec<String> = tri_bone.iter().map(|&b| usize::try_from(b).ok().and_then(|b| names.get(b)).cloned().unwrap_or_default()).collect();
    let (list, assignment) = human_sub_segments(&dominant);
    out.copy_from_slice(&assignment);
    let lines: Vec<String> = list.iter().map(|s| {
        let mut parts = vec![s.user.to_string(), crate::mesh_tools::bone_id(&s.bone).to_string()];
        parts.extend(s.cuts.iter().map(|c| format!("{c}")));
        parts.join(",")
    }).collect();
    std::ffi::CString::new(lines.join("\n")).unwrap_or_default().into_raw()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::{SEGMENT_PARTS, read_scene};

    #[test]
    fn groups_and_cuts() {
        assert_eq!(group("RArm_UpperFat_skin"), Some(("RArm", 2)));
        assert_eq!(group("LLeg_Foot"), Some(("LLeg", 5)));
        assert_eq!(group("LArm_Finger13"), Some(("LArm", 4)));
        assert_eq!(group("Chest_skin"), None);
        let (list, assignment) = human_sub_segments(&["LArm_Hand".into(), "Chest".into(), "LArm_UpperTwist2_skin".into()]);
        assert_eq!(list.iter().map(|s| s.user).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(assignment, [3, -1, 1]);
    }

    /// Vanilla comparison, per limb segment of the body meshes: how many triangles land in the same
    /// sub-segment user index, and whether the cut steps are the vanilla ones.
    #[test]
    fn matches_vanilla_body_segments_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let base = std::path::Path::new(&root).join("Meshes/Actors/Character/CharacterAssets");
        let (mut total, mut same, mut bones_total, mut bones_same) = (0usize, 0usize, 0usize, 0usize);
        for body in ["MaleBody.nif", "FemaleBody.nif"] {
            let scene = read_scene(&std::fs::read(base.join(body)).unwrap(), &root).unwrap();
            let node = scene.nodes.iter().find(|n| n.props.iter().any(|(k, _)| k == SEGMENT_PARTS) && n.mesh.is_some()).unwrap();
            let mesh = node.mesh.as_ref().unwrap();
            let skin = mesh.skin.as_ref().unwrap();
            let parts: Vec<&str> = node.props.iter().find(|(k, _)| k == SEGMENT_PARTS).unwrap().1.split(';').collect();
            let mut limb_segments: Vec<Vec<usize>> = Vec::new();
            for (i, p) in parts.iter().enumerate() {
                if !p.starts_with('>') {
                    limb_segments.push(Vec::new());
                }
                limb_segments.last_mut().unwrap().push(i);
            }
            for segment in limb_segments.iter().filter(|s| s.len() > 1) {
                let tris: Vec<usize> = (0..mesh.triangles.len()).filter(|&t| segment[1..].contains(&(mesh.triangle_parts[t] as usize))).collect();
                let dominant: Vec<String> = tris.iter().map(|&t| {
                    let mut weight = std::collections::BTreeMap::<u32, f32>::new();
                    for &v in &mesh.triangles[t] {
                        for k in 0..4 {
                            *weight.entry(skin.indices[v as usize][k]).or_default() += skin.weights[v as usize][k];
                        }
                    }
                    let bone = weight.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|(b, _)| *b as usize).unwrap_or(0);
                    scene.nodes[skin.bones[bone]].name.clone()
                }).collect();
                let (list, assignment) = human_sub_segments(&dominant);
                assert!(!list.is_empty(), "{body}");
                for (&t, a) in tris.iter().zip(&assignment) {
                    let want: u32 = parts[mesh.triangle_parts[t] as usize].trim_start_matches('>').split(',').next().unwrap().parse().unwrap();
                    total += 1;
                    same += usize::from(*a >= 0 && list[*a as usize].user == want);
                }
                // Vanilla's offsets are k x step on these limb bones (some steps dropped per mesh).
                for (s, &p) in list.iter().zip(&segment[1..]) {
                    let vanilla_bone: u32 = parts[p].split(',').nth(1).unwrap().parse().unwrap();
                    bones_total += 1;
                    bones_same += usize::from(vanilla_bone == crate::mesh_tools::bone_id(&s.bone));
                    for cut in parts[p].split(',').skip(2) {
                        let cut: f64 = cut.parse().unwrap();
                        if s.cuts.len() > 1 {
                            let k = cut / (s.cuts[1] - s.cuts[0]);
                            assert!((k - k.round()).abs() < 0.02, "{body} user {} cut {cut} is not a whole step of {:?}", s.user, s.cuts);
                        }
                    }
                }
            }
        }
        let pct = same as f64 * 100.0 / total as f64;
        eprintln!("gen human sub-segments: {same}/{total} triangles in vanilla's sub-segment ({pct:.1}%)");
        assert!(pct > 75.0, "{pct}");
        // The two misses are FemaleBody's knee sub-segments, which name Thigh where MaleBody names Calf.
        assert_eq!((bones_same, bones_total), (34, 36));
    }
}
