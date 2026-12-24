mod support;

use app_swf_editor::app::SwfEditorApp;
use app_swf_editor::canvas::{MeshCache, scene_triangles};
use app_swf_editor::tools::ToolId;
use support::{SVG, artwork_scene};
use swf_native::svg_io::svg_to_shapes;
use swf_native::types::Rgba;

fn app() -> SwfEditorApp {
    let mut app = SwfEditorApp::default();
    let cam = &mut app.core.camera;
    (cam.viewport_width, cam.viewport_height, cam.zoom) = (550.0, 400.0, 1.0);
    app
}

fn click(app: &mut SwfEditorApp, tool: ToolId, x: f64, y: f64) -> bool {
    let down = app.tools.mouse_down(tool, &mut app.core, x, y, 0);
    app.tools.mouse_up(tool, &mut app.core);
    down
}

#[test]
fn draw_primitives_export_and_undo() {
    let mut app = app();
    for tool in [ToolId::Rect, ToolId::Ellipse, ToolId::Line] {
        app.tools.mouse_down(tool, &mut app.core, 50.0, 60.0, 0);
        app.tools.mouse_move(tool, &mut app.core, 150.0, 130.0);
        app.tools.mouse_up(tool, &mut app.core);
    }
    let symbols = &app.core.scene().library_symbols;
    assert_eq!(symbols.len(), 3);
    assert!(symbols.values().all(|s| !app_swf_editor::tess::tessellate(s).indices.is_empty()));
    let before = app.core.document.build(None).unwrap();
    app.core.undo();
    assert_eq!(app.core.scene().library_symbols.len(), 2);
    assert_eq!(app.core.undo_stack.redo_label(), "Draw Line");
    app.core.redo();
    assert_eq!(app.core.document.build(None).unwrap(), before);
}

#[test]
fn pen_path_and_cancel_without_committing() {
    let mut app = app();
    for (x, y) in [(50.0, 50.0), (100.0, 50.0), (80.0, 100.0), (50.0, 50.0)] {
        click(&mut app, ToolId::Pen, x, y);
    }
    assert_eq!(app.core.scene().library_symbols.len(), 1);
    app.tools.mouse_down(ToolId::Pen, &mut app.core, 200.0, 200.0, 0);
    app.tools.escape(ToolId::Pen);
    assert!(app.tools.pen.points.is_empty());
    assert_eq!(app.core.scene().library_symbols.len(), 1);
    app.core.document.build(None).unwrap();
}

#[test]
fn select_transformed_shape_drag_and_undo() {
    let mut app = app();
    app.core.document.scene = artwork_scene();
    let t = app.core.scene().layers[0].keyframes[0].display_list[0].transform;
    let (x, y) = t.apply(20.0, 15.0);
    // Viewport 550x400 at zoom 1 maps screen to canvas 1:1.
    assert!(app.tools.mouse_down(ToolId::Select, &mut app.core, x, y, 0));
    assert_eq!(app.core.scene().selection, vec![(0, 0)]);
    app.tools.mouse_move(ToolId::Select, &mut app.core, x + 25.0, y + 10.0);
    app.tools.mouse_up(ToolId::Select, &mut app.core);
    assert!((app.core.scene().layers[0].keyframes[0].display_list[0].transform.x - 100.0).abs() < 1e-9);
    app.core.undo();
    assert_eq!(app.core.scene().layers[0].keyframes[0].display_list[0].transform.x, 75.0);
}

#[test]
fn fill_eyedropper_library_placement_and_history() {
    let mut app = app();
    let shape = svg_to_shapes(SVG).unwrap().remove(0);
    assert!(app.core.place_library_asset(&shape, "rect"));
    assert_eq!(app.core.scene().library_symbols.len(), 1);
    assert_eq!(app.core.status_text, "Placed rect");
    app.core.fill_color = Rgba::new(255, 0, 0, 255);
    click(&mut app, ToolId::Fill, 10.0, 10.0);
    assert_eq!(app.core.scene().library_symbols[&1].fill_styles[0].color.unwrap().g, 0);
    app.core.fill_color = Rgba::new(1, 2, 3, 255);
    click(&mut app, ToolId::Eyedropper, 10.0, 10.0);
    assert_eq!(app.core.fill_color.g, 0);
    app.core.undo();
    assert_eq!(app.core.scene().library_symbols[&1].fill_styles[0].color.unwrap().g, 255);
    app.core.undo();
    assert!(app.core.scene().library_symbols.is_empty());
    app.core.redo();
    assert_eq!(app.core.scene().library_symbols.len(), 1);
}

#[test]
fn cancelled_gesture_restores_shape_and_undo() {
    let mut app = app();
    app.core.document.scene = artwork_scene();
    let before = app.core.document.state_key();
    app.core.begin_gesture();
    app.canvas.captured = Some(ToolId::Select);
    app.core.push_undo("Move");
    app.core.scene_mut().layers[0].keyframes[0].display_list[0].transform.x += 100.0;
    app.cancel_gesture();
    assert_eq!(app.core.document.state_key(), before);
    assert!(!app.core.undo_stack.can_undo());
}

#[test]
fn canvas_applies_placement_alpha_and_onion_ghosts() {
    let mut scene = artwork_scene();
    scene.layers[0].opacity = 0.5;
    let mut cache = MeshCache::default();
    let tris = scene_triangles(&scene, None, &mut cache);
    assert!(!tris.is_empty());
    assert!(tris.iter().all(|t| (t.color[3] - 0.5).abs() < 1e-6 && t.color[0] == 1.0));
    scene.layers[0].keyframes[0].duration = 3;
    scene.insert_keyframe(1, false).unwrap();
    scene.current_frame = 1;
    let with_onion = scene_triangles(&scene, Some(2), &mut cache);
    // Frames 0 and 2 are ghosts around frame 1.
    assert_eq!(with_onion.len(), tris.len() * 3);
    assert!((with_onion[0].color[3] - 0.5 * 0.18).abs() < 1e-6);
}
