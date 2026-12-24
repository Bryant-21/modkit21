mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use app_papyrus::editor_app::{is_base_game_path, normalize};

#[test]
fn editor_app_close_removes_buffer_and_watcher() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("A.psc"), dir.path().join("B.psc"));
    std::fs::write(&a, "ScriptName A\n").unwrap();
    std::fs::write(&b, "ScriptName B\n").unwrap();
    let h = common::headless();
    let mut app = h.app();
    app.open_file(&a).unwrap();
    app.open_file(&b).unwrap();
    assert_eq!(app.watched_dirs().len(), 1, "one watcher per parent dir");
    app.close_file(&b);
    assert_eq!(app.active_path.as_deref(), Some(normalize(&a).as_path()));
    assert_eq!(app.watched_dirs().len(), 1);
    app.close_file(&a);
    assert!(app.open_files.is_empty() && app.active_path.is_none());
    assert!(app.watched_dirs().is_empty());
}

#[test]
fn editor_app_base_game_read_only() {
    assert!(is_base_game_path(Path::new("C:\\Games\\Fallout 4\\Data\\Scripts\\Source\\Base\\Actor.psc")));
    assert!(!is_base_game_path(Path::new("C:/Data/Scripts/Source/User/Foo.psc")));
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("Scripts/Source/Base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("Actor.psc"), "ScriptName Actor\n").unwrap();
    let h = common::headless();
    let mut app = h.app();
    app.open_file(&base.join("Actor.psc")).unwrap();
    assert!(app.active().unwrap().read_only());
}

#[test]
fn editor_app_save_and_external_change() {
    let dir = tempfile::tempdir().unwrap();
    let psc = dir.path().join("W.psc");
    std::fs::write(&psc, "ScriptName W\n").unwrap();
    let h = common::headless();
    let mut app = h.app();
    app.open_file(&psc).unwrap();
    common::insert(&mut app, &psc, 0, 12, "X");
    assert!(app.active().unwrap().is_dirty());
    app.save_file(&psc).unwrap();
    assert_eq!(std::fs::read_to_string(&psc).unwrap(), "ScriptName WX\n");
    assert!(!app.active().unwrap().is_dirty());

    // Our own save must not raise the reload prompt.
    std::thread::sleep(Duration::from_millis(300));
    app.update();
    assert!(!app.active().unwrap().external_changed);

    // Coarse mtime filesystems need a visible gap.
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(&psc, "ScriptName Changed\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.active().unwrap().external_changed {
        assert!(Instant::now() < deadline, "watcher never reported the change");
        std::thread::sleep(Duration::from_millis(20));
        app.update();
    }
    app.reload(&psc).unwrap();
    let buf = app.active().unwrap();
    assert_eq!(buf.text(), "ScriptName Changed\n");
    assert!(!buf.external_changed && !buf.is_dirty());
}

#[test]
fn exit_guard_triggers_only_for_dirty_writable_buffers() {
    use app_papyrus::editor_app::ExitAction;
    use toolkit_shell::workspace::ExitVote;
    let dir = tempfile::tempdir().unwrap();
    let psc = dir.path().join("G.psc");
    std::fs::write(&psc, "ScriptName G
").unwrap();
    let h = common::headless();
    let mut app = h.app();
    app.open_file(&psc).unwrap();
    let clean_hash = app.exit_state_hash();
    assert_eq!(app.exit_step(None).0, ExitVote::Ready, "clean buffer does not block quit");

    common::insert(&mut app, &psc, 0, 12, "X");
    assert_eq!(app.dirty_paths(), vec![normalize(&psc)]);
    assert_ne!(app.exit_state_hash(), clean_hash);
    assert_eq!(app.exit_step(None).0, ExitVote::Waiting);
    assert_eq!(app.exit_step(Some(ExitAction::Cancel)).0, ExitVote::Cancel);
    assert_eq!(std::fs::read_to_string(&psc).unwrap(), "ScriptName G
");

    assert_eq!(app.exit_step(Some(ExitAction::SaveAll)).0, ExitVote::Ready);
    assert_eq!(std::fs::read_to_string(&psc).unwrap(), "ScriptName GX
");
    assert!(app.dirty_paths().is_empty());

    common::insert(&mut app, &psc, 0, 12, "Y");
    assert_eq!(app.exit_step(Some(ExitAction::DiscardAll)).0, ExitVote::Ready);
    assert_eq!(std::fs::read_to_string(&psc).unwrap(), "ScriptName GX
");
}
