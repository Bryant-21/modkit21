mod support;

use std::path::PathBuf;
use std::sync::Mutex;

use app_swf_editor::document::{Mode, SwfEditingDocument};
use app_swf_editor::workspace::SwfEditorWorkspace;
use support::{SOURCE, artwork_scene, compiled};
use toolkit_shell::workspace::{ExitVote, Workspace};
use ui_kit::dear_app::imgui::{Context, Ui};

static ONE_CONTEXT_AT_A_TIME: Mutex<()> = Mutex::new(());

fn frame(each: impl FnOnce(&Ui)) {
    let _serial = ONE_CONTEXT_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut context = Context::create();
    context.set_ini_filename(None::<PathBuf>).unwrap();
    context.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    context.io_mut().set_display_size([1600.0, 1000.0]);
    context.io_mut().set_delta_time(1.0 / 60.0);
    let ui = context.frame();
    each(ui);
    let _ = context.render_legacy();
}

fn workspace() -> (tempfile::TempDir, SwfEditorWorkspace) {
    let dir = tempfile::tempdir().unwrap();
    let ws = SwfEditorWorkspace::new(dir.path());
    (dir, ws)
}

#[test]
fn drop_opens_swf_and_project_with_unsaved_guard() {
    let (dir, mut ws) = workspace();
    let swf = dir.path().join("drop.swf");
    std::fs::write(&swf, compiled()).unwrap();
    let project = dir.path().join("drop.swfproj");
    SwfEditingDocument::menu().save(&project).unwrap();
    assert!(!ws.handle_file_drop(&[dir.path().join("notes.txt")], [0.0, 0.0]));
    assert!(ws.handle_file_drop(&[dir.path().join("notes.txt"), swf.clone()], [0.0, 0.0]));
    assert_eq!(ws.app.core.document.mode, Mode::Binary);
    ws.app.core.document.sources.insert("Fixture.as".into(), SOURCE.into());
    assert!(ws.handle_file_drop(std::slice::from_ref(&project), [0.0, 0.0]));
    assert!(ws.app.core.document.mode == Mode::Binary && ws.app.pending().is_some());
    ws.app.resolve_pending("cancel");
    assert_eq!(ws.app.core.document.sources["Fixture.as"], SOURCE);
    assert!(ws.open_file(&project).unwrap());
    ws.app.resolve_pending("discard");
    assert_eq!(ws.app.core.document.mode, Mode::Source);
    assert_eq!(ws.app.core.document.path.as_deref(), Some(project.as_path()));
    assert!(!ws.open_file(&dir.path().join("unrelated.nif")).unwrap());
}

#[test]
fn exit_votes_follow_the_unsaved_dialog() {
    let (_dir, mut ws) = workspace();
    frame(|ui| assert_eq!(ws.confirm_exit(ui), ExitVote::Ready));
    let clean = ws.exit_state();
    ws.app.core.push_undo("Draw");
    ws.app.core.document.scene = artwork_scene();
    assert_ne!(ws.exit_state(), clean);
    frame(|ui| assert_eq!(ws.confirm_exit(ui), ExitVote::Waiting));
    ws.app.resolve_pending("cancel");
    frame(|ui| assert_eq!(ws.confirm_exit(ui), ExitVote::Cancel));
    ws.reset_exit_confirmation();
    frame(|ui| assert_eq!(ws.confirm_exit(ui), ExitVote::Waiting));
    ws.app.resolve_pending("discard");
    frame(|ui| assert_eq!(ws.confirm_exit(ui), ExitVote::Ready));
    assert!(ws.app.core.document.dirty(), "quit-time discard approves the edits without dropping them");
}

#[test]
fn as3_and_manifest_buffers_use_attached_color_text_editors() {
    let (_dir, mut ws) = workspace();
    let _serial = ONE_CONTEXT_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut context = Context::create();
    context.set_ini_filename(None::<PathBuf>).unwrap();
    assert!(ws.required_addons().contains(toolkit_shell::addons::Addons::TEXT_EDITOR));
    ws.attach_text_editors(toolkit_shell::workspace::text_editor_factory(&context));
    assert!(ws.app.panels.editors.is_some());
    ws.app.replace_document(SwfEditingDocument::menu());
    let before = (ws.app.core.document.sources.clone(), ws.app.core.document.manifest_buffer.clone());
    context.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    context.io_mut().set_display_size([1600.0, 1000.0]);
    context.io_mut().set_delta_time(1.0 / 60.0);
    for _ in 0..3 {
        let ui = context.frame();
        ui.window("Document##swf").build(|| ws.draw_window(ui, "Document##swf").unwrap());
        let _ = context.render_legacy();
    }
    assert_eq!((ws.app.core.document.sources.clone(), ws.app.core.document.manifest_buffer.clone()), before);
    assert!(!ws.app.core.document.dirty(), "showing a buffer is not an edit");
    ws.cleanup();
}
