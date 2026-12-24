mod support;

use app_swf_editor::geometry::cubic_to_quadratic_records;
use app_swf_editor::movie::{Movie, MovieTag};
use app_swf_editor::scene::AffineTransform;
use app_swf_editor::stage::{CompiledStage, flatten, read_placement};
use support::{SVG, artwork_scene, build_scene, compiled};
use swf_native::parser::parse_swf;
use swf_native::shapes::ShapeRecord;
use swf_native::svg_io::svg_to_shapes;
use swf_native::types::{BitWriter, Matrix};

fn tag(code: u16, payload: &[u8]) -> MovieTag {
    MovieTag::new(code, payload).unwrap()
}

fn mat(tx: i64, ty: i64) -> Matrix {
    Matrix { translate_x: tx, translate_y: ty, ..Matrix::default() }
}

fn placement(depth: u16, character: Option<u16>, matrix: Option<Matrix>, name: Option<&str>, moved: bool, suffix: &[u8], code: u16) -> MovieTag {
    let flags = moved as i64 | if character.is_some() { 2 } else { 0 } | if matrix.is_some() { 4 } else { 0 } | if name.is_some() { 32 } else { 0 };
    let mut w = BitWriter::new();
    w.write_ui8(flags);
    if code == 70 || code == 94 {
        w.write_ui8(8);
    }
    w.write_ui16(depth as i64);
    if code == 70 || code == 94 {
        w.write_string("ClassBeforeMatrix");
    }
    if let Some(c) = character {
        w.write_ui16(c as i64);
    }
    if let Some(m) = matrix {
        m.write(&mut w);
    }
    if let Some(n) = name {
        w.write_string(n);
    }
    let mut payload = w.into_bytes();
    payload.extend_from_slice(suffix);
    tag(code, &payload)
}

fn timeline(tags: Vec<MovieTag>, frames: u16) -> Vec<u8> {
    let mut base = Movie::new(&build_scene(&artwork_scene())).unwrap();
    let n = base.header.len();
    base.header[n - 2..].copy_from_slice(&frames.to_le_bytes());
    let mut all = vec![base.tags[0].clone()];
    all.extend(tags);
    all.push(tag(0, b""));
    base.assemble(Some(&all)).unwrap()
}

#[test]
fn transform_retains_rotation_scale_shear_reflection() {
    let t = AffineTransform { x: 7.0, y: -3.0, scale_x: 2.0, scale_y: -4.0, rotation: 61.0, skew_x: 0.25, skew_y: 0.0 };
    let before = t.to_matrix();
    let after = AffineTransform::from_matrix(&before).to_matrix();
    for (a, b) in [
        (after.scale_x, before.scale_x),
        (after.scale_y, before.scale_y),
        (after.rotate_skew_0, before.rotate_skew_0),
        (after.rotate_skew_1, before.rotate_skew_1),
    ] {
        assert!((a - b).abs() < 1e-9);
    }
    let (x, y) = t.apply(11.0, 12.0);
    let (ix, iy) = t.inverse(x, y);
    assert!((ix - 11.0).abs() < 1e-9 && (iy - 12.0).abs() < 1e-9);
}

#[test]
fn partial_updates_inherit_matrix_and_insert_only_missing_matrix() {
    let data = timeline(
        vec![
            placement(7, Some(1), Some(mat(200, 0)), Some("Meter"), false, b"", 26),
            tag(1, b""),
            placement(7, None, None, Some("Renamed"), true, b"opaque", 26),
            tag(1, b""),
            tag(1, b""),
            placement(7, None, Some(mat(800, 0)), None, true, b"", 26),
            tag(1, b""),
        ],
        4,
    );
    let mut stage = CompiledStage::new(&data).unwrap();
    let node = stage.nodes(0, 2).unwrap().remove(0);
    assert_eq!(node.name, "Renamed");
    assert_eq!(node.matrix.translate_x, 200);
    let modified = stage.set_matrix(&node.address, &Matrix { translate_x: 600, ..node.matrix }).unwrap();
    let mut after = CompiledStage::new(&modified).unwrap();
    for (frame, tx) in [(1, 200), (2, 600), (3, 600), (4, 800)] {
        assert_eq!(after.nodes(0, frame).unwrap()[0].matrix.translate_x, tx);
    }
    let (before_tag, after_tag) = (&Movie::new(&data).unwrap().tags[3], &Movie::new(&modified).unwrap().tags[3]);
    let (p, q) = (read_placement(before_tag).unwrap(), read_placement(after_tag).unwrap());
    assert_eq!(before_tag.payload[p.matrix_span.1..], after_tag.payload[q.matrix_span.1..]);
    assert!(after_tag.payload.ends_with(b"opaque"));
}

#[test]
fn matrix_patch_keeps_class_names_actions_and_unknown_suffix() {
    for code in [4u16, 26, 70, 94] {
        let item = if code == 4 {
            let mut w = BitWriter::new();
            w.write_ui16(1);
            w.write_ui16(3);
            Matrix::default().write(&mut w);
            let mut payload = w.into_bytes();
            payload.extend_from_slice(b"opaque rgb transform");
            tag(4, &payload)
        } else {
            placement(3, Some(1), Some(Matrix::default()), Some("Named"), false, b"\xffopaque actions", code)
        };
        let data = timeline(vec![item.clone(), tag(1, b"")], 1);
        let mut stage = CompiledStage::new(&data).unwrap();
        let node = stage.nodes(0, 1).unwrap().remove(0);
        let after = Movie::new(&stage.set_matrix(&node.address, &mat(-203, 408)).unwrap()).unwrap();
        let (p, q) = (read_placement(&item).unwrap(), read_placement(&after.tags[1]).unwrap());
        assert_eq!(item.payload[..p.matrix_span.0], after.tags[1].payload[..q.matrix_span.0], "code {code}");
        assert_eq!(item.payload[p.matrix_span.1..], after.tags[1].payload[q.matrix_span.1..], "code {code}");
        assert_eq!(q.matrix.unwrap().translate_x, -203);
    }
}

#[test]
fn nested_sprite_patch_retains_abc_and_all_siblings() {
    let raw = Movie::new(&compiled()).unwrap();
    let nested = [
        placement(2, Some(1), Some(Matrix::default()), Some("Child"), false, b"", 26),
        tag(222, b"nested opaque"),
        tag(1, b""),
        tag(0, b""),
    ];
    let mut sprite_payload = [40u16.to_le_bytes(), 1u16.to_le_bytes()].concat();
    for t in &nested {
        sprite_payload.extend_from_slice(&t.encoded);
    }
    let mut tags: Vec<MovieTag> = raw.tags.iter().filter(|t| t.code > 1).cloned().collect();
    tags.push(tag(39, &sprite_payload));
    tags.push(placement(5, Some(40), Some(Matrix { scale_x: 2.0, translate_x: 1000, ..Matrix::default() }), None, false, b"", 26));
    tags.push(tag(1, b""));
    tags.push(tag(0, b""));
    let data = raw.assemble(Some(&tags)).unwrap();
    let mut stage = CompiledStage::new(&data).unwrap();
    let nodes = stage.nodes(0, 1).unwrap();
    let child = *flatten(&nodes).last().unwrap();
    assert_eq!(child.owner, 40);
    assert_eq!(child.key, vec![5, 2]);
    let changed = stage.set_matrix(&child.address, &mat(180, 80)).unwrap();
    let (before, after) = (Movie::new(&data).unwrap(), Movie::new(&changed).unwrap());
    let sprite_index = child.address[0];
    for (i, (a, b)) in before.tags.iter().zip(&after.tags).enumerate() {
        if i != sprite_index {
            assert_eq!(a.encoded, b.encoded);
        }
    }
    assert_eq!(before.header, after.header);
    let tail = [nested[1].encoded.clone(), nested[2].encoded.clone(), nested[3].encoded.clone()].concat();
    assert!(before.tags[sprite_index].payload.ends_with(&tail));
}

#[test]
fn matrix_invalid_values_fail_before_change() {
    let data = timeline(vec![placement(1, Some(1), Some(Matrix::default()), None, false, b"", 26), tag(1, b"")], 1);
    let mut stage = CompiledStage::new(&data).unwrap();
    let address = stage.nodes(0, 1).unwrap()[0].address.clone();
    for m in [
        Matrix { scale_x: f64::NAN, ..Matrix::default() },
        Matrix { scale_x: f64::INFINITY, ..Matrix::default() },
        mat(1 << 31, 0),
    ] {
        assert!(stage.set_matrix(&address, &m).is_err());
    }
}

#[test]
fn raw_tag_replacement_retains_other_tags_and_rejects_truncation() {
    let original = Movie::new(&compiled()).unwrap();
    let index = original.tags.iter().position(|t| t.code == 222).unwrap();
    let result = Movie::new(&original.replace_tag(index, b"replaced").unwrap()).unwrap();
    assert_eq!(result.tags[index].payload, b"replaced");
    for (i, (a, b)) in original.tags.iter().zip(&result.tags).enumerate() {
        if i != index {
            assert_eq!(a.encoded, b.encoded);
        }
    }
    assert!(original.replace_tag(original.tags.len() - 1, b"bad").unwrap_err().contains("End"));
    assert!(Movie::new(&original.original[..original.original.len() - 4]).is_err());
}

#[test]
fn shape_replacement_preserves_unrelated_menu_data() {
    let data = Movie::new(&build_scene(&artwork_scene())).unwrap();
    let mut tags = data.tags[..data.tags.len() - 1].to_vec();
    tags.push(tag(222, b"opaque"));
    tags.push(data.tags.last().unwrap().clone());
    let data = Movie::new(&data.assemble(Some(&tags)).unwrap()).unwrap();
    let replacement = svg_to_shapes(&SVG.replace("width=\"40\"", "width=\"80\"")).unwrap().remove(0);
    let shape_codes = [2, 22, 32, 83];
    let keep = |m: &Movie| m.tags.iter().filter(|t| !shape_codes.contains(&t.code)).map(|t| t.encoded.clone()).collect::<Vec<_>>();
    let replaced = Movie::new(&data.replace_shape(1, &replacement).unwrap()).unwrap();
    assert_eq!(keep(&data), keep(&replaced));
    assert_eq!(parse_swf(&replaced.original).unwrap().shapes[&1].bounds[2], 1600);
}

#[test]
fn container_rejects_invalid_length_unsupported_signature_and_empty_body() {
    let mut data = compiled();
    data[4..8].copy_from_slice(&9u32.to_le_bytes());
    assert!(Movie::new(&data).unwrap_err().contains("length"));
    let mut zws = b"ZWS".to_vec();
    zws.extend([0u8; 30]);
    assert!(Movie::new(&zws).unwrap_err().contains("ZWS"));
    let empty_body = [b'C', b'W', b'S', 10, 8, 0, 0, 0, 0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01];
    assert!(Movie::new(&empty_body).is_err());
}

#[test]
fn stage_remove_hold_alpha_and_missing_geometry() {
    let mut scene = artwork_scene();
    scene.layers[0].opacity = 0.5;
    scene.layers[0].keyframes[0].duration = 3;
    scene.insert_keyframe(2, true).unwrap();
    let parsed = parse_swf(&build_scene(&scene)).unwrap();
    assert!(parsed.main_timeline.display_list_at(0)[&1].color_transform.is_some());
    assert!(parsed.main_timeline.display_list_at(2).is_empty());
    scene.library_symbols.clear();
    assert!(scene.to_authoring_project(17).unwrap_err().contains("Missing vector"));
}

#[test]
fn cubic_conversion_joins_exactly_and_stays_within_tolerance() {
    let records = cubic_to_quadratic_records((0.0, 0.0), (0.0, 50.0), (100.0, 50.0), (100.0, 0.0), 0.25);
    assert!(records.len() > 1);
    let (mut x, mut y) = (0i64, 0i64);
    for r in &records {
        let ShapeRecord::Curved { cx, cy, ax, ay } = r else { panic!("curve expected") };
        x += cx + ax;
        y += cy + ay;
    }
    assert_eq!((x, y), (2000, 0));
}
