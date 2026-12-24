//! Recorded goldens (`a1/3d/bone_editor/bone_editor.json`): IK solve, pole defaults, clip sampling.
mod common;
use std::path::PathBuf;

use app_bone_editor::playback::load_playback_frames;
use common::{real_session, real_skeleton};
use serde_json::Value;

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

fn golden() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(parity().join("bone_editor/bone_editor.json")).unwrap(),
    )
    .unwrap()
}

fn assert_close(actual: &[f64], expected: &Value, tol: f64, what: &str) {
    let expected: Vec<f64> = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(actual.len(), expected.len(), "{what}");
    for (a, e) in actual.iter().zip(&expected) {
        assert!((a - e).abs() < tol, "{what}: {actual:?} vs {expected:?}");
    }
}

#[test]
fn ik_and_poles_match_baseline() {
    if parity_missing() { return; }
    let g = golden();
    let Some(mut s) = real_session() else { return };
    for (tip, names) in g["chains"].as_object().unwrap() {
        let c = &s.chains[tip];
        assert_eq!(
            [&c.root, &c.mid, &c.tip]
                .map(|n| Value::from(n.as_str()))
                .to_vec(),
            *names.as_array().unwrap()
        );
    }
    assert_eq!(s.chains.len(), g["chains"].as_object().unwrap().len());
    let poles = s.get_pole_targets();
    let expected_poles = g["poles"].as_object().unwrap();
    assert_eq!(
        poles.keys().collect::<Vec<_>>(),
        expected_poles.keys().collect::<Vec<_>>()
    );
    for (mid, p) in &poles {
        assert_close(p, &expected_poles[mid], 1e-9, mid);
    }

    let tip = s.get_world_pose()[&s.chains["RArm_Hand"].tip].1;
    s.drag_ik_tip("RArm_Hand", [tip[0] + 2.0, tip[1] - 3.0, tip[2] + 4.0]);
    let l_mid = s.chains["LArm_Hand"].mid.clone();
    let p = poles[&l_mid];
    s.drag_ik_pole(&l_mid, [p[0], p[1] + 5.0, p[2]]);

    let rotations = g["ik_rotations"].as_object().unwrap();
    assert_eq!(
        s.pose.rotations.keys().collect::<Vec<_>>(),
        rotations.keys().collect::<Vec<_>>()
    );
    for (bone, q) in &s.pose.rotations {
        assert_close(q, &rotations[bone], 1e-9, bone);
    }
    let world = s.get_world_pose();
    for (bone, v) in g["ik_world"].as_object().unwrap() {
        assert_close(&world[bone].0, &v[0], 1e-9, bone);
        assert_close(&world[bone].1, &v[1], 1e-7, bone);
    }
}

#[test]
fn clip_sampling_matches_baseline() {
    if parity_missing() || common::resource_missing("skeleton.hkx") { return; }
    let g = &golden()["clip"];
    let (frames, fps) = load_playback_frames(
        &parity().join("skeleton/fixtures/44pistol_wpnidlesighted.hkx"),
        &real_skeleton().unwrap(),
    )
    .unwrap()
    .unwrap();
    assert!((fps - g["fps"].as_f64().unwrap()).abs() < 1e-9);
    assert_eq!(frames.len() as u64, g["num_frames"].as_u64().unwrap());
    for (idx, expected) in g["frames"].as_object().unwrap() {
        let frame = &frames[idx.parse::<usize>().unwrap()];
        let expected = expected.as_object().unwrap();
        assert_eq!(
            frame.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>()
        );
        for (bone, (q, p)) in frame {
            assert_close(q, &expected[bone][0], 1e-6, bone);
            assert_close(p, &expected[bone][1], 1e-4, bone);
        }
    }
}
