mod support;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use app_swf_editor::app::SwfEditorApp;
use app_swf_editor::document::{Mode, SwfEditingDocument};
use app_swf_editor::panels::{document, layers, library, properties, stage, timeline};
use app_swf_editor::stage::{CompiledStage, flatten};
use support::{artwork_scene, build_scene, compiled};
use ui_kit::dear_app::imgui::{Context, Ui};

static ONE_CONTEXT_AT_A_TIME: Mutex<()> = Mutex::new(());

fn headless(app: &mut SwfEditorApp, frames: usize) {
    let _serial = ONE_CONTEXT_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut context = Context::create();
    context.set_ini_filename(None::<PathBuf>).unwrap();
    context.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    context.io_mut().set_display_size([1600.0, 1000.0]);
    context.io_mut().set_delta_time(1.0 / 60.0);
    let draws: [(&str, fn(&Ui, &mut SwfEditorApp)); 7] = [
        ("Library", library::draw),
        ("Layers", layers::draw),
        ("Properties", properties::draw),
        ("Timeline", timeline::draw),
        ("Document", document::draw),
        ("Stage", stage::draw_viewport),
        ("Canvas", |ui, app| app.canvas.draw(ui, &mut app.core, &mut app.tools, app.active_tool)),
    ];
    for _ in 0..frames {
        let ui = context.frame();
        for (title, draw) in draws {
            ui.window(title).build(|| draw(ui, app));
        }
        let _ = context.render_legacy();
    }
}

fn artwork_app() -> SwfEditorApp {
    let mut app = SwfEditorApp::default();
    app.core.document.scene = artwork_scene();
    app
}

fn binary_app(movie: Vec<u8>) -> SwfEditorApp {
    let mut app = SwfEditorApp::default();
    let mut doc = SwfEditingDocument::default();
    doc.mode = Mode::Binary;
    doc.movie = Some(movie);
    app.replace_document(doc);
    app
}

fn wait_jobs(app: &mut SwfEditorApp) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while app.jobs.busy() {
        assert!(Instant::now() < deadline, "job timed out");
        app.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn layer_duplicate_and_reorder_are_undoable() {
    let mut app = artwork_app();
    let core = &mut app.core;
    core.scene_mut().add_layer(Some("Top".into()));
    let names = |core: &app_swf_editor::core::Core| core.scene().layers.iter().map(|l| l.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(core), ["Top", "Layer 1"]);
    core.duplicate_layer(1);
    assert_eq!(names(core), ["Top", "Layer 1 copy", "Layer 1"]);
    core.move_layer(1, true);
    assert_eq!(names(core), ["Top", "Layer 1", "Layer 1 copy"]);
    assert_eq!(core.scene().active_layer_index, 2);
    core.move_layer(2, true);
    assert_eq!(names(core), ["Top", "Layer 1", "Layer 1 copy"], "top layer cannot move up");
    core.undo();
    assert_eq!(names(core), ["Top", "Layer 1 copy", "Layer 1"]);
    core.undo();
    assert_eq!(names(core), ["Top", "Layer 1"]);
}

#[test]
fn hold_frames_shift_later_keyframes_and_fill_sets_bucket_colour() {
    let mut app = artwork_app();
    let core = &mut app.core;
    core.scene_mut().insert_keyframe(3, false).unwrap();
    core.scene_mut().current_frame = 0;
    core.set_keyframe_duration(5);
    let frames: Vec<(usize, usize)> = core.scene().layers[0].keyframes.iter().map(|k| (k.frame, k.duration)).collect();
    // The gap before frame 3 is kept: later keyframes move by the duration change (1 -> 5).
    assert_eq!(frames, [(0, 5), (7, 1)]);
    core.undo();
    let frames: Vec<(usize, usize)> = core.scene().layers[0].keyframes.iter().map(|k| (k.frame, k.duration)).collect();
    assert_eq!(frames, [(0, 1), (3, 1)]);

    let id = *core.scene().library_symbols.keys().next().unwrap();
    core.set_fill(id, [0.0, 0.0, 0.0, 0.25]);
    let fill = core.scene().library_symbols[&id].fill_styles[0].color.unwrap();
    assert_eq!((fill.r, fill.g, fill.b, fill.a), (0, 0, 0, 64));
    assert_eq!(core.fill_color, fill);
    core.undo();
    assert_eq!(core.scene().library_symbols[&id].fill_styles[0].color.unwrap().a, 255);
}

#[test]
fn create_remove_and_undo_as3_class_source() {
    let mut app = SwfEditorApp::default();
    app.replace_document(SwfEditingDocument::menu());
    let mut panel = document::DocumentPanel::default();
    panel.new_source(&mut app.core).unwrap();
    assert!(app.core.document.manifest_buffer.contains("B21_NewClass.as"));
    let built = app.core.document.build(None).unwrap();
    assert!(swf_native::abc_class_names(&built).unwrap().contains(&"B21_NewClass".to_string()));
    assert!(panel.new_source(&mut app.core).unwrap_err().contains("already attached"));
    panel.remove_source(&mut app.core).unwrap();
    assert!(!app.core.document.sources.contains_key("B21_NewClass.as"));
    assert!(!app.core.document.manifest_buffer.contains("B21_NewClass.as"));
    app.core.undo();
    assert!(app.core.document.sources.contains_key("B21_NewClass.as"));
    app.core.undo();
    assert!(!app.core.document.sources.contains_key("B21_NewClass.as"));
    panel.new_source_name = "1bad.as".into();
    assert!(panel.new_source(&mut app.core).unwrap_err().contains("class filename"));
}

#[test]
fn class_bindings_must_be_a_json_array() {
    let mut app = SwfEditorApp::default();
    assert!(document::DocumentPanel::apply_bindings(&mut app.core, "{}").unwrap_err().contains("JSON array"));
    document::DocumentPanel::apply_bindings(&mut app.core, r#"[{"character":0,"class":"MyMenu"}]"#).unwrap();
    assert_eq!(app.core.document.manifest["exports"][0]["class"], "MyMenu");
}

#[test]
fn structure_and_inspection_of_a_binary_movie() {
    let mut app = binary_app(compiled());
    let (p, core) = (&mut app.panels.document, &mut app.core);
    p.refresh_structure(core);
    assert_eq!(p.classes, ["B21_Fixture"]);
    assert_eq!(p.class_name, "B21_Fixture");
    assert_eq!(p.tags.last().unwrap().code, 0);
    assert!(p.tags.iter().any(|t| t.code == 222));
    let (sig, _, w, h, _, _) = p.movie_info.clone().unwrap();
    assert_eq!((sig.as_str(), w, h), ("CWS", 128, 64));
    p.run_inspection(core, "outline").unwrap();
    assert!(p.inspection.contains("\n  ") && p.inspection.contains("value"), "{}", p.inspection);
    assert_eq!(document::tag_name(82), "DoABC");
}

#[test]
fn patch_and_rename_run_as_undoable_binary_edits() {
    let mut app = binary_app(compiled());
    let before = app.core.document.movie.clone();
    app.panels.document.refresh_structure(&mut app.core);
    app.panels.document.prefix = "B21X_".into();
    document::rename_classes(&mut app);
    wait_jobs(&mut app);
    let renamed = app.core.document.movie.clone().unwrap();
    assert!(swf_native::abc_class_names(&renamed).unwrap().iter().all(|c| c.starts_with("B21X_")), "{}", app.core.status_text);
    app.core.undo();
    assert_eq!(app.core.document.movie, before);
    app.panels.document.method = String::new();
    assert!(document::patch_method(&mut app).unwrap_err().contains("specific method"));
}

#[test]
fn stage_drag_moves_through_the_parent_matrix_and_undoes() {
    let mut app = binary_app(build_scene(&artwork_scene()));
    let view = &mut app.panels.stage;
    view.sync(&app.core, None).expect("binary documents have a stage key");
    let node = flatten(&view.nodes).into_iter().next().expect("one placement").clone();
    let original = node.matrix.clone();
    view.move_by(&mut app.core, &node, 10.0, -2.5).unwrap();
    let mut moved = CompiledStage::new(app.core.document.movie.as_deref().unwrap()).unwrap();
    let after = moved.nodes(0, 1).unwrap()[0].matrix.clone();
    assert_eq!((after.translate_x, after.translate_y), (original.translate_x + 200, original.translate_y - 50));
    assert!(app.core.compiled.is_none());
    app.core.undo();
    let mut back = CompiledStage::new(app.core.document.movie.as_deref().unwrap()).unwrap();
    assert_eq!(back.nodes(0, 1).unwrap()[0].matrix, original);
}

#[test]
fn headless_frames_draw_every_panel_in_each_mode() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("fo4_swf_shapes.db");
    let conn = rusqlite::Connection::open(&base).unwrap();
    conn.execute_batch(app_swf_editor::library::catalog::SHAPES_DDL).unwrap();
    drop(conn);
    let mut app = artwork_app();
    app.library = Some(library::LibraryPanel::new(dir.path()));
    app.core.scene_mut().selection = vec![(0, 0)];
    headless(&mut app, 3);
    app.core.scene_mut().selection.clear();
    headless(&mut app, 2);
    app.replace_document(SwfEditingDocument::menu());
    headless(&mut app, 2);
    let mut app = binary_app(compiled());
    headless(&mut app, 3);
    assert_eq!(app.panels.document.classes, ["B21_Fixture"], "document_changed reset refreshes the structure");
}
