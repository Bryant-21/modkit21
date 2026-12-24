mod common;
use common::session;

const Q: [f64; 4] = [0.0, 0.0, 0.1, 0.995];

#[test]
fn undo_restores_previous_and_redo_re_applies() {
    let mut s = session();
    s.set_local_rotation("RArm_Hand", Q);
    assert!(s.can_undo());
    s.undo();
    assert!(s.pose.is_empty());
    assert!(s.can_redo());
    s.redo();
    assert_eq!(s.pose.rotations["RArm_Hand"], Q);
}

#[test]
fn reset_bone() {
    let mut s = session();
    s.set_local_rotation("RArm_Hand", Q);
    s.set_local_translation("RArm_Hand", [1.0, 0.0, 0.0]);
    s.reset_bone("RArm_Hand");
    assert!(s.pose.is_empty());
}

#[test]
fn drag_ik_tip_writes_root_and_mid_rotations() {
    let mut s = session();
    let chain = s.chains["RArm_Hand"].clone();
    let tip = s.get_world_pose()[&chain.tip].1;
    s.drag_ik_tip("RArm_Hand", [tip[0], tip[1], tip[2] + 0.5]);
    assert!(s.pose.rotations.contains_key(&chain.root));
    assert!(s.pose.rotations.contains_key(&chain.mid));
}
