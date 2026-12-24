//! The ColorTextEdit buffers under a headless imgui context.

mod common;

use app_papyrus::editor_app::PapyrusEditorApp;
use app_papyrus::panel_tabs::{EditorTabs, duplicate_lines, format_buffer};
use dear_imgui_cte::CteUiExt;
use ui_kit::dear_app::imgui::MouseButton;

/// Identifier and known-identifier runs the colorizer found (comments and strings hold none).
fn identifiers(h: &mut common::Headless, app: &mut PapyrusEditorApp) -> Vec<String> {
    let buf = app.active_mut().unwrap();
    h.window_frame("Editor##papyrus", |ui| {
        ui.text_editor(&mut buf.editor, "##lang").size([800.0, 500.0]).build().unwrap();
    });
    let mut found = Vec::new();
    buf.editor.for_each_identifier(|w| found.push(w.to_string())).unwrap();
    found
}

#[test]
fn papyrus_language_comments_and_strings() {
    let mut h = common::headless();
    let mut app = h.app();
    let text = "Int count ; lineword\n\
                String s = \"strword \\\" escword\" + t\n\
                { docword\n  docmore /; still } after\n\
                ;/ blockword\n } blockmore /; tail\n\
                Bool b = TRUE\n\
                Debug.Trace(x) ; Debug is a ClassName, Trace a FunctionCall\n";
    let (_d, _paths) = common::open_files(&mut app, &[("L.psc", text)]);
    let found = identifiers(&mut h, &mut app);
    assert_eq!(found, ["count", "s", "t", "after", "tail", "b", "TRUE", "x"], "case-insensitive TRUE is the builtin const");
}

#[test]
fn crlf_round_trips_and_tabs_stay() {
    let h = common::headless();
    let mut app = h.app();
    let text = "ScriptName C\r\n\tInt x\r\n";
    let (_d, paths) = common::open_files(&mut app, &[("C.psc", text), ("U.psc", "ScriptName U\n")]);
    let buf = app.buffer(&paths[0]).unwrap();
    assert!(buf.crlf && !buf.editor.text().unwrap().contains('\r'));
    assert_eq!(buf.text(), text);
    common::insert(&mut app, &paths[0], 1, 6, "y");
    app.save_file(&paths[0]).unwrap();
    assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), "ScriptName C\r\n\tInt xy\r\n");
    assert!(!app.buffer(&paths[1]).unwrap().crlf, "LF files stay LF");
}

#[test]
fn read_only_base_scripts_ignore_typing() {
    let mut h = common::headless();
    let mut app = h.app();
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("Scripts/Source/Base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("Actor.psc"), "ScriptName Actor\n").unwrap();
    app.open_file(&base.join("Actor.psc")).unwrap();
    let mut tabs = EditorTabs::default();
    for _ in 0..2 {
        h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    }
    h.ctx.io_mut().add_mouse_pos_event([600.0, 300.0]);
    h.ctx.io_mut().add_mouse_button_event(MouseButton::Left, true);
    h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    h.ctx.io_mut().add_mouse_button_event(MouseButton::Left, false);
    h.ctx.io_mut().add_input_characters_utf8("X");
    for _ in 0..2 {
        h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    }
    let buf = app.active_mut().unwrap();
    assert!(buf.read_only());
    assert_eq!(buf.text(), "ScriptName Actor\n");
    assert!(!buf.is_dirty());
}

#[test]
fn dirty_follows_the_undo_index() {
    let h = common::headless();
    let mut app = h.app();
    let (_d, paths) = common::open_files(&mut app, &[("D.psc", "ScriptName D\n")]);
    common::insert(&mut app, &paths[0], 1, 0, "Int x\n");
    let buf = app.buffer_mut(&paths[0]).unwrap();
    assert!(buf.is_dirty());
    buf.editor.undo();
    assert!(!buf.is_dirty(), "undo back to the saved state is clean");
    buf.editor.redo();
    assert!(buf.is_dirty());
    app.save_file(&paths[0]).unwrap();
    let buf = app.buffer_mut(&paths[0]).unwrap();
    assert!(!buf.is_dirty());
    buf.editor.undo();
    assert!(buf.is_dirty(), "undo past the save is dirty again");
}

#[test]
fn format_and_duplicate_are_undoable_edits() {
    let h = common::headless();
    let mut app = h.app();
    let (_d, paths) = common::open_files(&mut app, &[("F.psc", "ScriptName F\nFunction A()\nInt x\nEndFunction\n")]);
    let buf = app.buffer_mut(&paths[0]).unwrap();
    assert!(format_buffer(&mut buf.editor));
    assert_eq!(buf.text(), "ScriptName F\nFunction A()\n    Int x\nEndFunction\n");
    buf.editor.undo();
    assert_eq!(buf.text(), "ScriptName F\nFunction A()\nInt x\nEndFunction\n");
    duplicate_lines(&mut buf.editor);
    assert_eq!(buf.text(), "ScriptName F\nScriptName F\nFunction A()\nInt x\nEndFunction\n");
}

#[test]
fn tabs_open_and_close_with_independent_undo() {
    let h = common::headless();
    let mut app = h.app();
    let (_d, paths) = common::open_files(&mut app, &[("A.psc", "ScriptName A\n"), ("B.psc", "ScriptName B\n")]);
    common::insert(&mut app, &paths[0], 1, 0, "Int a\n");
    assert!(app.buffer(&paths[0]).unwrap().editor.can_undo());
    assert!(!app.buffer(&paths[1]).unwrap().editor.can_undo(), "B has its own history");
    app.close_file(&paths[0]);
    common::insert(&mut app, &paths[1], 1, 0, "Int b\n");
    let b = app.buffer_mut(&paths[1]).unwrap();
    b.editor.undo();
    assert_eq!(b.text(), "ScriptName B\n");
    app.open_file(&paths[0]).unwrap();
    let a = app.buffer(&paths[0]).unwrap();
    assert_eq!(a.text(), "ScriptName A\n", "reopening reads the file, not the closed buffer");
    assert!(!a.editor.can_undo());
}
