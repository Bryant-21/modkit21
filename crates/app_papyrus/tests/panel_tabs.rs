mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use app_papyrus::editor_app::{PapyrusEditorApp, normalize};
use app_papyrus::lsp_service::LspService;
use app_papyrus::panel_tabs::{EditorTabs, filter_suggestions, hover_word_start};
use toolkit_shell::workspace::text_editor_factory;

#[test]
fn panel_tabs_hover_word_start() {
    let line = "    m.Ping(1.0) ; caf\u{e9}_x";
    assert_eq!(hover_word_start(line, 4), Some(4));
    assert_eq!(hover_word_start(line, 9), Some(6), "inside Ping");
    assert_eq!(hover_word_start(line, 5), None, "the dot");
    assert_eq!(hover_word_start(line, 11), None, "number");
    assert_eq!(hover_word_start(line, 22), Some(18), "columns are chars, not bytes");
    assert_eq!(hover_word_start(line, 99), None);
}

#[test]
fn panel_tabs_close_queue_prompts_for_dirty() {
    let h = common::headless();
    let mut app = h.app();
    let (_d, paths) = common::open_files(&mut app, &[("A.psc", "ScriptName A\n"), ("B.psc", "ScriptName B\n"), ("C.psc", "ScriptName C\n")]);
    common::insert(&mut app, &paths[1], 0, 0, ";");
    let mut tabs = EditorTabs::default();
    tabs.queue_close(&app, &paths);
    tabs.process_close_queue(&mut app);
    assert_eq!(tabs.pending_confirm(), Some(paths[1].as_path()));
    assert_eq!(app.open_files.len(), 2, "A closed, B waits");
    tabs.answer_confirm(&mut app, None);
    tabs.process_close_queue(&mut app);
    assert_eq!(app.open_files.len(), 2, "cancel drops the rest of the queue");

    tabs.queue_close(&app, &paths[1..]);
    tabs.process_close_queue(&mut app);
    tabs.answer_confirm(&mut app, Some(false));
    tabs.process_close_queue(&mut app);
    assert!(app.open_files.is_empty());
}

#[test]
fn panel_tabs_typing_marks_dirty_and_debounces_parse() {
    let mut h = common::headless();
    let mut app = h.app();
    let (d, paths) = common::open_files(&mut app, &[("A.psc", "ScriptName A\n")]);
    let ro_dir = d.path().join("Scripts/Source/Base");
    std::fs::create_dir_all(&ro_dir).unwrap();
    std::fs::write(ro_dir.join("Actor.psc"), "ScriptName Actor\n").unwrap();
    app.open_file(&ro_dir.join("Actor.psc")).unwrap();
    app.active_mut().unwrap().external_changed = true;
    let mut tabs = EditorTabs::default();
    h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    app.active_path = Some(paths[0].clone());
    h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    h.ctx.io_mut().add_mouse_pos_event([600.0, 300.0]);
    h.ctx.io_mut().add_mouse_button_event(ui_kit::dear_app::imgui::MouseButton::Left, true);
    h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    h.ctx.io_mut().add_mouse_button_event(ui_kit::dear_app::imgui::MouseButton::Left, false);
    h.ctx.io_mut().add_input_characters_utf8("X");
    // imgui trickles the queued char to the frame after the button release.
    for _ in 0..2 {
        h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
    }
    let buf = app.buffer(&paths[0]).unwrap();
    assert!(buf.is_dirty(), "typing marks the tab dirty");
    let text = buf.text();
    assert!(text.contains('X'), "{text:?}");
    tabs.submit_debounced_parses(&app, Instant::now() + Duration::from_secs(1));
    assert_eq!(app.lsp.pending_parse_text(&paths[0]), Some(text));
}

#[test]
fn panel_tabs_resting_mouse_requests_hover_for_the_word() {
    let mut h = common::headless();
    let mut app = h.app();
    app.lsp.start();
    let (_d, paths) = common::open_files(&mut app, &[("A.psc", "Scriptname A\nFunction Bump()\nEndFunction\n")]);
    let mut tabs = EditorTabs::default();
    tabs.hover_delay = Duration::ZERO;
    let mut bump = None;
    // CTE lays the text out on its second frame.
    for _ in 0..3 {
        h.window_frame("Editor##papyrus", |ui| {
            tabs.draw(ui, &mut app);
            bump = app.buffer(&paths[0]).unwrap().editor.document_to_screen(ui, dear_imgui_cte::Position::new(1, 10)).unwrap();
        });
    }
    let [x, y] = bump.expect("editor rendered");
    h.ctx.io_mut().add_mouse_pos_event([x + 2.0, y + 2.0]);
    let key = (paths[0].clone(), 1, 9);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !tabs.hover_cache.contains_key(&key) {
        assert!(Instant::now() < deadline, "no hover for Bump; cache {:?}", tabs.hover_cache);
        h.window_frame("Editor##papyrus", |ui| tabs.draw(ui, &mut app));
        std::thread::sleep(Duration::from_millis(5));
    }
    let markdown = tabs.hover_cache[&key].clone().unwrap();
    assert!(markdown.contains("Function Bump()"), "{markdown}");
}

#[test]
fn panel_tabs_completion_and_definition_with_base_sources() {
    use app_papyrus::lsp_service::LspRequest;
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("Scripts/Source/Base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("Quest.psc"), "ScriptName Quest Native Hidden\n").unwrap();
    std::fs::write(base.join("Debug.psc"), "ScriptName Debug Native Hidden\nFunction Trace(string asText, int aiSeverity = 0) native global\n").unwrap();
    let psc = dir.path().join("X.psc");
    let text = "ScriptName X extends Quest\nEvent OnInit()\n    Debug.Tra\nEndEvent\n";
    std::fs::write(&psc, text).unwrap();
    let h = common::headless();
    let mut svc = LspService::with_root("fo4", PathBuf::from("/nonexistent"), vec![dir.path().join("Scripts/Source")]);
    svc.start();
    let mut app = PapyrusEditorApp::new(svc);
    app.editor_factory = Some(text_editor_factory(&h.ctx));
    app.open_file(&psc).unwrap();
    let path = normalize(&psc);
    app.lsp.submit(LspRequest::Complete { path: path.clone(), text: text.into(), line: 2, col: 13 });
    let deadline = Instant::now() + Duration::from_secs(30);
    let result = loop {
        assert!(Instant::now() < deadline, "no completions");
        if let Some(r) = app.lsp.poll_completions() {
            break r;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(filter_suggestions(&result.items, "Tra").iter().any(|i| i.label == "Trace"), "{:?}", result.items);

    app.lsp.submit(LspRequest::Definition { path, text: text.into(), line: 2, col: 5 });
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.open_files.len() < 2 {
        assert!(Instant::now() < deadline, "definition never opened Debug.psc");
        std::thread::sleep(Duration::from_millis(20));
        app.update();
    }
    assert!(app.active_path.as_ref().unwrap().to_string_lossy().to_lowercase().ends_with("debug.psc"));
    app.lsp.stop();
}

#[test]
fn panel_tabs_failed_save_keeps_tab_open() {
    let h = common::headless();
    let mut app = h.app();
    let (_d, paths) = common::open_files(&mut app, &[("A.psc", "ScriptName A\n")]);
    common::insert(&mut app, &paths[0], 0, 0, ";");
    let mut perms = std::fs::metadata(&paths[0]).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&paths[0], perms).unwrap();
    let mut tabs = EditorTabs::default();
    tabs.queue_close(&app, &paths);
    tabs.process_close_queue(&mut app);
    tabs.answer_confirm(&mut app, Some(true));
    assert_eq!(app.open_files.len(), 1, "failed save must not close the tab");
    assert_eq!(tabs.pending_confirm(), Some(paths[0].as_path()));
    let mut perms = std::fs::metadata(&paths[0]).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&paths[0], perms).unwrap();
}
