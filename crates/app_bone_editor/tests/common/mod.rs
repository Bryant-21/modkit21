#![allow(dead_code)] // each test binary uses a different subset
use app_bone_editor::pose_session::PoseSession;
use nif_core::bone_edit::skeleton::SkeletonManager;

pub fn resource(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../resource")
        .join(name)
}

pub fn resource_missing(name: &str) -> bool {
    let missing = !resource(name).exists();
    if missing {
        eprintln!("skipped: resource/{name} is not present");
    }
    missing
}

/// The Fallout 4 skeleton in `resource/`, which the public snapshot omits: the golden comparisons use it and skip without it.
pub fn real_skeleton() -> Option<SkeletonManager> {
    let path = resource("skeleton.hkx");
    if !path.exists() {
        eprintln!("skipped: {} is not present", path.display());
        return None;
    }
    Some(SkeletonManager::from_hkx_bytes(&std::fs::read(path).unwrap()).unwrap())
}

/// Bone names hit the classifier's rules (hands and feet are IK tips, forearms and calves their poles); every
/// IK target the tests ask for lies within reach.
pub fn skeleton() -> SkeletonManager {
    let mut bones: Vec<(String, i32, [f64; 3])> = [
        ("Root", -1, [0.0, 0.0, 0.0]),
        ("COM", 0, [0.0, 0.0, 70.0]),
        ("Pelvis", 1, [0.0, 0.0, 0.0]),
        ("Spine1", 2, [0.0, 0.0, 10.0]),
        ("Spine2", 3, [0.0, 0.0, 10.0]),
        ("Chest", 4, [0.0, 0.0, 15.0]),
        ("Neck", 5, [0.0, 0.0, 12.0]),
        ("HEAD", 6, [0.0, 0.0, 8.0]),
        ("Camera", 7, [0.0, 0.0, 5.0]),
    ]
    .map(|(name, parent, offset)| (name.to_string(), parent, offset))
    .to_vec();
    for (side, mirror) in [("R", 1.0), ("L", -1.0)] {
        let first = bones.len() as i32;
        bones.extend([
            (format!("{side}Arm_Collarbone"), 5, [mirror * 5.0, 0.0, 5.0]),
            (format!("{side}Arm_UpperArm"), first, [mirror * 8.0, 0.0, 0.0]),
            (format!("{side}Arm_ForeArm1"), first + 1, [mirror * 10.0, 0.0, -12.0]),
            (format!("{side}Arm_Hand"), first + 2, [mirror * -10.0, 0.0, -10.0]),
            (format!("{side}Leg_Thigh"), 2, [mirror * 6.0, 0.0, -4.0]),
            (format!("{side}Leg_Calf"), first + 4, [0.0, -8.0, -18.0]),
            (format!("{side}Leg_Foot"), first + 5, [0.0, 8.0, -17.0]),
            (format!("{side}Leg_Toe0"), first + 6, [0.0, 6.0, -3.0]),
        ]);
    }
    let right_hand = bones.iter().position(|(name, ..)| name == "RArm_Hand").unwrap() as i32;
    bones.push(("Weapon".to_string(), right_hand, [0.0; 3]));
    SkeletonManager::new(
        bones.iter().map(|(name, ..)| name.clone()).collect(),
        bones.iter().map(|(_, parent, _)| *parent).collect(),
        bones.iter().map(|(.., offset)| *offset).collect(),
        vec![[0.0, 0.0, 0.0, 1.0]; bones.len()],
        vec![[1.0; 3]; bones.len()],
    )
}

pub fn session() -> PoseSession {
    PoseSession::new(skeleton())
}

pub fn real_session() -> Option<PoseSession> {
    real_skeleton().map(PoseSession::new)
}
