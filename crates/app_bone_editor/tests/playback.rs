mod common;
use app_bone_editor::playback::PlaybackController;
use app_bone_editor::pose_session::WorldFrame;
use common::session;

fn fake_frames(n: usize, bones: &[&str]) -> Vec<WorldFrame> {
    (0..n)
        .map(|i| {
            bones
                .iter()
                .enumerate()
                .map(|(b, name)| {
                    (
                        name.to_string(),
                        ([0.0, 0.0, 0.0, 1.0], [i as f64, b as f64, 0.0]),
                    )
                })
                .collect()
        })
        .collect()
}

#[test]
fn one_shot_stops_at_end() {
    let mut pb = PlaybackController::default();
    pb.set_frames(fake_frames(30, &["Bip01", "HEAD"]), 30.0);
    pb.play(false);
    assert!(pb.is_active());
    for _ in 0..31 {
        pb.update(1.0 / 30.0);
    }
    assert!(!pb.is_active());
    assert!(pb.current_pose().is_none());
}

#[test]
fn loop_wraps() {
    let mut pb = PlaybackController::default();
    pb.set_frames(fake_frames(10, &["Bip01"]), 30.0);
    pb.play(true);
    for _ in 0..15 {
        pb.update(1.0 / 30.0);
    }
    assert!(pb.is_active());
    let x = pb.current_pose().unwrap()["Bip01"].1[0];
    assert!((0.0..10.0).contains(&x));
}

#[test]
fn stop_clears_state() {
    let mut s = session();
    let mut pb = PlaybackController::default();
    pb.set_frames(fake_frames(20, &["Bip01"]), 30.0);
    pb.play(true);
    pb.update(5.0 / 30.0);
    pb.sync(&mut s);
    assert!(pb.is_active() && s.playback_active && s.playback_pose.is_some());
    pb.stop();
    pb.sync(&mut s);
    assert!(!pb.is_active());
    assert!(pb.current_pose().is_none());
    assert!(!s.playback_active && s.playback_pose.is_none());
}

#[test]
fn mutations_suppressed_during_playback() {
    let mut s = session();
    s.playback_active = true;
    let before = s.pose.clone();
    s.set_local_rotation("RArm_Hand", [0.0, 0.0, 0.1, 0.995]);
    s.set_local_translation("RArm_Hand", [1.0, 0.0, 0.0]);
    s.undo();
    s.redo();
    assert_eq!(s.undo_len(), 0);
    assert!(s.pose.equals(&before, 1e-9));
}

#[test]
fn reset_methods_suppressed_during_playback() {
    let mut s = session();
    s.set_local_rotation("RArm_Hand", [0.0, 0.0, 0.1, 0.995]);
    s.set_local_translation("HEAD", [0.0, 0.0, 0.5]);
    let snapshot = s.pose.clone();
    s.playback_active = true;
    s.reset_bone("RArm_Hand");
    assert!(s.pose.equals(&snapshot, 1e-9));
    s.reset_all();
    assert!(s.pose.equals(&snapshot, 1e-9));
}

#[test]
fn get_world_pose_uses_playback_pose() {
    let mut s = session();
    let bind = s.get_world_pose();
    let root = s.skeleton.bone_names[0].clone();
    let mut playback = bind.clone();
    playback.get_mut(&root).unwrap().1[2] += 100.0;
    s.playback_pose = Some(playback);
    let world = s.get_world_pose();
    assert!((world[&root].1[2] - bind[&root].1[2] - 100.0).abs() < 1e-4);
}
