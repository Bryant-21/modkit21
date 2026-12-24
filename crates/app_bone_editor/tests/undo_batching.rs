mod common;
use app_bone_editor::viewport_interact::DragEdge;
use common::session;

#[test]
fn drag_batches_many_rotations_into_one_undo_entry() {
    let mut s = session();
    let quats = [
        [0.0, 0.0, 0.05, 0.9987],
        [0.0, 0.0, 0.10, 0.9950],
        [0.0, 0.0, 0.15, 0.9887],
        [0.0, 0.0, 0.20, 0.9798],
        [0.0, 0.0, 0.25, 0.9682],
    ];
    s.begin_drag();
    for q in quats {
        s.set_local_rotation("RArm_Hand", q);
    }
    s.end_drag();
    assert_eq!(s.undo_len(), 1);
    assert_eq!(s.pose.rotations["RArm_Hand"], quats[4]);
    s.undo();
    assert!(s.pose.is_empty());
}

#[test]
fn noop_drag_does_not_grow_undo_stack() {
    let mut s = session();
    s.begin_drag();
    s.end_drag();
    assert_eq!(s.undo_len(), 0);
    assert!(s.pose.is_empty());
}

#[test]
fn drag_edge_fires_begin_drag_before_new_matrix() {
    let mut s = session();
    let mut edge = DragEdge::default();
    edge.update(true, &mut s);
    edge.update(true, &mut s);
    assert!(s.in_drag());
    for z in [0.05, 0.10, 0.15, 0.20, 0.25] {
        s.set_local_rotation("RArm_Hand", [0.0, 0.0, z, 0.99]);
        edge.update(true, &mut s);
    }
    edge.update(false, &mut s);
    assert!(!s.in_drag());
    assert_eq!(s.undo_len(), 1);
    s.undo();
    assert!(s.pose.is_empty());
}

#[test]
fn separate_drags_each_push_their_own_entry() {
    let mut s = session();
    s.begin_drag();
    s.set_local_rotation("RArm_Hand", [0.0, 0.0, 0.1, 0.995]);
    s.end_drag();
    s.begin_drag();
    s.set_local_rotation("LArm_Hand", [0.0, 0.0, 0.1, 0.995]);
    s.end_drag();
    assert_eq!(s.undo_len(), 2);
    s.undo();
    assert!(!s.pose.rotations.contains_key("LArm_Hand"));
    assert!(s.pose.rotations.contains_key("RArm_Hand"));
    s.undo();
    assert!(s.pose.is_empty());
}
