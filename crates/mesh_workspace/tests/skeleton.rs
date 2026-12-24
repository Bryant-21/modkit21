use std::path::PathBuf;

use glam::{DVec3, Vec3};
use mesh_workspace::skeleton::nif_bones::{bones_from_pose, load_skeleton_bones};
use mesh_workspace::skeleton::{CameraMode, ScopeCamera, load_sighted_pose};
use serde_json::Value;

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn golden_dir() -> PathBuf {
    PathBuf::from(
        std::env::var("MK_PARITY_DIR").unwrap_or_default(),
    )
    .join("a1/3d/skeleton")
}

fn resource_missing(name: &str) -> bool {
    let missing = !resource(name).exists();
    if missing {
        eprintln!("skipped {}: resource/{name} is not present", module_path!());
    }
    missing
}

fn resource(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../resource")
        .join(name)
}

fn vec(v: &Value) -> DVec3 {
    DVec3::new(
        v[0].as_f64().unwrap(),
        v[1].as_f64().unwrap(),
        v[2].as_f64().unwrap(),
    )
}

#[test]
fn sighted_pose_world_transforms_match_baseline() {
    if parity_missing() || resource_missing("skeleton.xml") { return; }
    for case in [
        "44pistol_wpnidlesighted",
        "gaussrifle_wpnidlesighted",
        "minigun_wpnidlesighted",
    ] {
        let dir = golden_dir();
        let golden: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join(format!("{case}.json"))).unwrap(),
        )
        .unwrap();
        let pose = load_sighted_pose(
            &dir.join("fixtures").join(format!("{case}.hkx")),
            &resource("skeleton.xml"),
        )
        .unwrap();
        let positions = golden["positions"].as_object().unwrap();
        assert_eq!(positions.len(), pose.bones.len(), "{case}");
        for (name, expected) in positions {
            let (pos, rot) = pose.get(name).unwrap();
            assert!(
                (pos - vec(expected)).abs().max_element() < 1e-3,
                "{case} {name}: {pos} vs {expected}"
            );
            let rows = &golden["rotations"][name];
            for r in 0..3 {
                assert!(
                    (rot.row(r) - vec(&rows[r])).abs().max_element() < 1e-4,
                    "{case} {name} row {r}"
                );
            }
        }
        let bones = bones_from_pose(&pose);
        assert!((bones.camera_pos - vec(&golden["positions"]["Camera"])).length() < 1e-3);
    }
}

#[test]
fn sighted_pose_tolerates_empty_rotation_arrays() {
    if parity_missing() || resource_missing("skeleton.xml") { return; }
    // This file's staticRotations text is empty: it reads as no entries rather than an error.
    let path = golden_dir().join("fixtures/huntingrifle_wpnidlesighted.hkx");
    let pose = load_sighted_pose(&path, &resource("skeleton.xml")).unwrap();
    assert!(pose.position("Camera").is_some());
}

#[test]
fn skeleton_nif_bones_match_baseline() {
    if parity_missing() || resource_missing("skeleton.nif") { return; }
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(golden_dir().join("skeleton_nif.json")).unwrap(),
    )
    .unwrap();
    let bones = load_skeleton_bones(&resource("skeleton.nif")).unwrap();
    assert!(
        (bones.camera_pos - vec(&golden["camera_pos"])).length() < 1e-4,
        "{}",
        bones.camera_pos
    );
    assert!(
        (bones.weapon_pos - vec(&golden["weapon_pos"])).length() < 1e-4,
        "{}",
        bones.weapon_pos
    );
    assert_eq!(bones.aim_direction, vec(&golden["aim_direction"]));
}

#[test]
fn scope_view_looks_down_the_aim_axis() {
    let mut cam = ScopeCamera {
        mode: CameraMode::ScopeView,
        offset: Vec3::new(1.0, 0.0, 0.0),
        ..Default::default()
    };
    cam.fov_mult = 2.0;
    let render = cam.render_camera();
    let eye = cam.camera_bone_pos + cam.offset;
    assert!((render.eye_position() - eye).length() < 1e-4);
    let expected = glam::camera::rh::view::look_at_mat4(eye, eye + Vec3::Y, Vec3::Z);
    assert!(render.view_matrix().abs_diff_eq(expected, 1e-4));
    assert_eq!(render.fov, 37.5);
    cam.mode = CameraMode::Orbit;
    assert_eq!(cam.render_camera().eye_position(), cam.orbit.eye_position());
}

#[test]
fn malformed_skeleton_xml_and_poses_are_errors_not_panics() {
    use mesh_workspace::skeleton::pose::{SkeletonXml, compute_world_transforms, parse_skeleton_xml};
    let xml = |pose: &str| {
        format!(
            r#"<hkobject class="hkaSkeleton"><hkparam name="parentIndices">-1</hkparam>
            <hkparam name="bones"><hkobject><hkparam name="name">root</hkparam></hkobject></hkparam>
            <hkparam name="referencePose">{pose}</hkparam></hkobject>"#
        )
    };
    assert!(parse_skeleton_xml(&xml("(0 0)(0 0 0 1)(1 1 1)")).is_err());
    assert!(parse_skeleton_xml(&xml("(0 0 0)(0 0 1)(1 1 1)")).is_err());
    let skeleton = SkeletonXml {
        bone_names: vec!["a".into(), "b".into()],
        parent_indices: vec![-1, 0],
        ref_translations: vec![[0.0; 3]],
        ref_rotations: vec![[0.0, 0.0, 0.0, 1.0]],
    };
    assert!(compute_world_transforms(&skeleton, &(vec![None; 2], vec![None; 2])).is_err());
}
