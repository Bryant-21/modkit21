mod support;

use app_swf_editor::ops::{BoolOp, boolean_op, outline_stroke};
use app_swf_editor::scene::{AffineTransform, EditorDisplayEntry, SwfScene};
use app_swf_editor::tess::tessellate;
use support::{artwork_scene, build_scene};
use swf_native::shapes::ShapeRecord;
use swf_native::types::{AnyLineStyle, LineStyle, Rgba};

fn two_rects() -> SwfScene {
    let mut scene = artwork_scene();
    let list = &mut scene.layers[0].keyframes[0].display_list;
    list[0].transform = AffineTransform::at(10.0, 10.0);
    list.push(EditorDisplayEntry::new(1, AffineTransform::at(30.0, 10.0)));
    scene.selection = vec![(0, 0), (0, 1)];
    scene
}

#[test]
fn boolean_operations_respect_placements() {
    // Rects (10,10)-(50,40) and (30,10)-(70,40); expected areas are exact geometry.
    for (op, area) in [(BoolOp::Union, 1800.0), (BoolOp::Subtract, 600.0), (BoolOp::Intersect, 600.0), (BoolOp::Exclude, 1200.0)] {
        let scene = two_rects();
        let before = scene.to_project().unwrap();
        let out = boolean_op(&scene, op).expect("operation applies");
        assert_ne!(out.to_project().unwrap(), before);
        let list = &out.layers[0].keyframes[0].display_list;
        assert_eq!(list.len(), 1, "{op:?}");
        assert_eq!(out.selection, vec![(0, 0)]);
        let got = tessellate(&out.library_symbols[&list[0].shape_id]).area();
        assert!((got - area).abs() < 2.0, "{op:?}: {got}");
        build_scene(&out);
        assert_eq!(op.undo_label(), format!("Path {}", format!("{op:?}")));
    }
}

#[test]
fn outline_stroke_builds_filled_geometry() {
    let mut scene = artwork_scene();
    let shape = scene.library_symbols.get_mut(&1).unwrap();
    shape.line_styles = vec![AnyLineStyle::Basic(LineStyle { width: 60, color: Rgba::new(0, 0, 0, 255) })];
    for r in &mut shape.records {
        if let ShapeRecord::Style(sc) = r {
            sc.line = Some(1);
            break;
        }
    }
    let stroked_area = tessellate(&scene.library_symbols[&1]).area();
    scene.selection = vec![(0, 0)];
    let out = outline_stroke(&scene).unwrap();
    let id = out.layers[0].keyframes[0].display_list[0].shape_id;
    let outlined = &out.library_symbols[&id];
    assert!(outlined.line_styles.is_empty());
    assert_eq!(outlined.fill_styles.len(), 2);
    let area = tessellate(outlined).area();
    assert!((area - stroked_area).abs() / stroked_area < 0.05, "{area} vs {stroked_area}");
    build_scene(&out);
    scene.library_symbols.get_mut(&1).unwrap().line_styles.clear();
    assert!(outline_stroke(&scene).unwrap_err().contains("stroke"));
}
