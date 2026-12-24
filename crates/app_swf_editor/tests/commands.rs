mod support;

use std::path::{Path, PathBuf};

use app_swf_editor::app::SwfEditorApp;
use app_swf_editor::commands::{PendingAction, ruffle_args};
use app_swf_editor::document::Mode;
use support::{SVG, artwork_scene, compiled};

#[test]
fn undo_redo_geometry_and_unsaved_open_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = SwfEditorApp::default();
    let initial = app.core.scene().to_project().unwrap();
    app.core.push_undo("Draw");
    app.core.document.scene = artwork_scene();
    assert!(app.core.document.dirty());
    let drawn = app.core.scene().to_project().unwrap();
    app.core.undo();
    assert_eq!(app.core.scene().to_project().unwrap(), initial);
    assert!(!app.core.document.dirty());
    app.core.redo();
    assert_eq!(app.core.scene().to_project().unwrap(), drawn);
    let path = dir.path().join("replacement.swf");
    std::fs::write(&path, compiled()).unwrap();
    app.open_document(&path);
    assert_eq!(app.core.document.mode, Mode::Visual);
    assert_eq!(app.pending(), Some(&PendingAction::Open(path.clone())));
    app.new_document(true);
    assert_eq!(app.pending(), Some(&PendingAction::Open(path.clone())));
    app.resolve_pending("cancel");
    assert_eq!(app.core.scene().to_project().unwrap(), drawn);
    app.open_document(&path);
    app.resolve_pending("discard");
    assert_eq!(app.core.document.mode, Mode::Binary);
    app.open_document(&dir.path().join("missing.swf"));
    assert_eq!(app.core.document.mode, Mode::Binary);
    assert!(app.core.status_text.starts_with("Error"));
}

#[test]
fn save_choice_failure_cancel_and_successful_transition() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = SwfEditorApp::default();
    app.core.document.scene = artwork_scene();
    app.new_document(true);
    app.save_dialog = Box::new(|| None);
    assert!(!app.resolve_pending("save"));
    assert!(app.pending().is_some());
    let target: PathBuf = dir.path().join("saved.swfproj");
    let t = target.clone();
    app.save_dialog = Box::new(move || Some(t.clone()));
    assert!(app.resolve_pending("save"));
    assert_eq!(app.core.document.mode, Mode::Source);
    assert!(target.is_file());
}

#[test]
fn svg_and_raster_import_are_undoable() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = SwfEditorApp::default();
    let svg = dir.path().join("fixture.svg");
    std::fs::write(&svg, SVG).unwrap();
    app.import_art(&svg, 128).unwrap();
    app.core.undo();
    assert!(app.core.scene().library_symbols.is_empty());
    let mut image = image::RgbaImage::new(80, 80);
    for y in 20..60 {
        for x in 20..60 {
            image.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
        }
    }
    let raster = dir.path().join("fixture.png");
    image.save(&raster).unwrap();
    app.import_art(&raster, 128).unwrap();
    assert!(!app.core.scene().library_symbols.is_empty());
    app.core.document.build(None).unwrap();
}

#[test]
fn ruffle_runs_sandboxed_from_the_preview_directory() {
    let args = ruffle_args(Path::new("D"));
    for flag in ["--filesystem-access-mode", "--tcp-connections", "--open-url-mode"] {
        let i = args.iter().position(|a| a == flag).unwrap();
        assert_eq!(args[i + 1], "deny");
    }
    assert!(args.last().unwrap().ends_with("preview.swf"));
    let mut app = SwfEditorApp::default();
    app.preview_player = String::new();
    assert!(app.launch_preview(b"x").unwrap_err().contains("Ruffle"));
}

#[test]
fn export_svg_reports_a_stale_selection_instead_of_panicking() {
    let mut app = SwfEditorApp::default();
    app.core.document.scene = artwork_scene();
    app.core.scene_mut().selection = vec![(0, 0)];
    assert!(app.selected_shape_svg().unwrap().contains("<svg"));
    app.core.scene_mut().insert_keyframe(0, true).unwrap();
    app.core.scene_mut().selection = vec![(0, 0)];
    assert!(app.selected_shape_svg().is_err());
}
