use std::collections::HashSet;

use app_weight_painter::app::WeightPainterApp;
use nif_core::skinning::partitions::{
    rebuild_fo4_segments_from_body_parts, sync_fo4_segments_from_ids,
};
use nif_core::skinning::{SegmentInfo, SkinData, SubSegmentInfo, normalize_weights};

fn skin_data(segment_ids: Option<Vec<i32>>, segments: Vec<SegmentInfo>) -> SkinData {
    let vertices = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
    ];
    let n = vertices.len();
    SkinData {
        normals: vec![[0.0; 3]; n],
        uvs: vec![[0.0; 2]; n],
        bone_names: vec!["Root".into()],
        weights: vec![vec![1.0]; n],
        bone_indices: vec![vec![0]; n],
        segment_ids: segment_ids.unwrap_or_else(|| vec![-1; 2]),
        segments,
        vertices,
        triangles: vec![[0, 1, 2], [3, 4, 5]],
        ..SkinData::default()
    }
}

fn segment(start: i64, user: i64) -> SegmentInfo {
    SegmentInfo {
        start_index: start,
        num_primitives: 1,
        user_index: user,
        sub_segments: vec![SubSegmentInfo::new(start, 1, user)],
    }
}

#[test]
fn sync_fo4_segments_from_ids_preserves_segment_metadata() {
    let mut skin = skin_data(Some(vec![1, 0]), vec![segment(0, 30), segment(1, 34)]);
    let synced = sync_fo4_segments_from_ids(&mut skin).unwrap();
    assert_eq!(synced.iter().map(|s| s.user_index).collect::<Vec<_>>(), [34, 30]);
    assert_eq!(
        synced.iter().map(|s| s.sub_segments[0].user_index).collect::<Vec<_>>(),
        [34, 30]
    );
    assert_eq!(synced.iter().map(|s| s.start_index).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(skin.segment_ids, [0, 1]);
}

#[test]
fn rebuild_fo4_segments_from_body_parts_returns_segment_indices() {
    let skin = skin_data(None, Vec::new());
    let (segments, ids) = rebuild_fo4_segments_from_body_parts(&skin, &[34, 30]).unwrap();
    assert_eq!(segments.iter().map(|s| s.user_index).collect::<Vec<_>>(), [34, 30]);
    assert_eq!(
        segments.iter().map(|s| s.sub_segments[0].user_index).collect::<Vec<_>>(),
        [34, 30]
    );
    assert_eq!(ids, [0, 1]);
}

#[test]
fn normalize_weights_preserves_locked_bone_values() {
    let (w, bi, _) = normalize_weights(&[vec![0.60, 0.80]], &[vec![1, 2]], 2, &HashSet::from([1]));
    let locked = bi[0].iter().position(|&b| b == 1).unwrap();
    let unlocked = bi[0].iter().position(|&b| b == 2).unwrap();
    assert!((w[0][locked] - 0.60).abs() < 1e-6);
    assert!((w[0][unlocked] - 0.40).abs() < 1e-6);
}

#[test]
fn weight_painter_undo_restores_mask_values() {
    let mut app = WeightPainterApp {
        skin_data: Some(skin_data(None, Vec::new())),
        mask: Some(vec![0.0; 6]),
        ..Default::default()
    };
    app.push_undo("mask");
    app.mask.as_mut().unwrap().fill(1.0);
    app.undo();
    assert!(app.mask.as_ref().unwrap().iter().all(|&m| m == 0.0));
}
