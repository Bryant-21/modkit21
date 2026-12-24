mod common;
use std::path::PathBuf;

use app_bone_editor::app::BoneEditorApp;
use app_bone_editor::pose_session::PoseSession;
use app_bone_editor::viewport_interact::ViewportInteract;
use common::{resource, session};
use dear_imguizmo::Operation;
use glam::{Mat4, Vec3};
use nif_core::bone_edit::bone_classifier::BoneCategory;

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn parity() -> PathBuf {
    PathBuf::from(
        std::env::var("MK_PARITY_DIR").unwrap_or_default(),
    )
    .join("a1/3d")
}

fn first_of(s: &PoseSession, cat: BoneCategory) -> String {
    s.skeleton
        .bone_names
        .iter()
        .find(|n| s.category(n) == cat)
        .unwrap()
        .clone()
}

#[test]
fn selection_picks_gizmo_operation() {
    let s = session();
    let mut vi = ViewportInteract::default();
    vi.select_bone(Some(first_of(&s, BoneCategory::LimbSegment)), &s);
    assert!(vi.gizmo.manipulate_active);
    assert_eq!(vi.gizmo.operation, Operation::ROTATE);
    vi.set_translate_if_allowed(&s);
    assert_eq!(
        vi.gizmo.operation,
        Operation::ROTATE,
        "limbs never translate"
    );
    vi.select_bone(Some("RArm_Hand".into()), &s);
    assert_eq!(vi.gizmo.operation, Operation::TRANSLATE);
    vi.select_bone(Some("pole:RArm_ForeArm1".into()), &s);
    assert_eq!(vi.gizmo.operation, Operation::TRANSLATE);
    vi.select_bone(None, &s);
    assert!(!vi.gizmo.manipulate_active);
}

#[test]
fn rotate_gizmo_result_lands_on_new_world_rotation() {
    let mut s = session();
    let mut vi = ViewportInteract::default();
    vi.select_bone(Some("RArm_UpperArm".into()), &s);
    assert_eq!(vi.gizmo.operation, Operation::ROTATE);
    let old = vi.selected_bone_matrix(&mut s).unwrap();
    let new = Mat4::from_translation(old.w_axis.truncate())
        * Mat4::from_rotation_z(0.3)
        * Mat4::from_mat3(glam::Mat3::from_mat4(old));
    vi.apply_gizmo_result(&mut s, &old, &new);
    let after = vi.selected_bone_matrix(&mut s).unwrap();
    assert!(after.abs_diff_eq(new, 1e-4), "{after} vs {new}");
}

#[test]
fn mount_translate_moves_by_world_delta() {
    let mut s = session();
    let mount = first_of(&s, BoneCategory::Mount);
    let mut vi = ViewportInteract::default();
    vi.select_bone(Some(mount.clone()), &s);
    let old = vi.selected_bone_matrix(&mut s).unwrap();
    let new = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)) * old;
    vi.apply_gizmo_result(&mut s, &old, &new);
    let moved = s.get_world_pose()[&mount].1;
    for i in 0..3 {
        assert!(
            (moved[i] as f32 - new.w_axis[i]).abs() < 1e-3,
            "{mount}: {moved:?}"
        );
    }
}

#[test]
fn ik_tip_translate_reaches_target() {
    let mut s = session();
    let mut vi = ViewportInteract::default();
    vi.select_bone(Some("RArm_Hand".into()), &s);
    let old = vi.selected_bone_matrix(&mut s).unwrap();
    let new = Mat4::from_translation(Vec3::new(0.0, 0.0, 2.0)) * old;
    vi.apply_gizmo_result(&mut s, &old, &new);
    let tip = s.get_world_pose()["RArm_Hand"].1;
    let d: f32 = (0..3)
        .map(|i| (tip[i] as f32 - new.w_axis[i]).powi(2))
        .sum::<f32>()
        .sqrt();
    assert!(d < 1e-2, "tip {tip:?} target {}", new.w_axis);
}

#[test]
fn reference_pose_sets_baseline_and_playback() {
    if parity_missing() || common::resource_missing("skeleton.hkx") { return; }
    let mut app = BoneEditorApp {
        resource_dir: resource(""),
        ..Default::default()
    };
    app.load_skeleton(&resource("skeleton.hkx"), None).unwrap();
    assert!(
        app.skeleton_nif_path.is_some(),
        "resource/skeleton.nif sits next to the HKX"
    );
    let bind = app.session.as_ref().unwrap().get_world_pose();
    app.load_reference_pose(&parity().join("skeleton/fixtures/44pistol_wpnidlesighted.hkx"))
        .unwrap();
    assert_eq!(app.playback.frames.len(), 176);
    let posed = app.session.as_ref().unwrap().get_world_pose();
    assert_ne!(bind["RArm_Hand"].1, posed["RArm_Hand"].1);
    app.playback.play(false);
    app.playback.sync(app.session.as_mut().unwrap());
    assert!(app.session.as_ref().unwrap().playback_active);
}
