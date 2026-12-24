use std::path::PathBuf;

use app_behaivor::workspace::BehaviorWorkspace;
use toolkit_shell::workspace::Workspace;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/idle_behavior.xml");

fn workspace() -> (tempfile::TempDir, BehaviorWorkspace) {
    let dir = tempfile::tempdir().unwrap();
    let ws = BehaviorWorkspace::new();
    (dir, ws)
}

#[test]
fn drops_import_xml_and_hkx() {
    let (dir, mut ws) = workspace();
    assert!(!ws.handle_file_drop(&[dir.path().join("notes.txt")], [0.0, 0.0]));
    assert!(ws.handle_file_drop(&[dir.path().join("notes.txt"), PathBuf::from(FIXTURE)], [0.0, 0.0]));
    assert_eq!(ws.status, "Imported: 5 nodes, 4 connections");
    let hkx = dir.path().join("idle.hkx");
    ws.model.export_hkx(&hkx).unwrap();
    ws.new_graph();
    assert!(ws.open_file(&hkx).unwrap());
    assert!(ws.status.starts_with("Imported HKX: 5 nodes"));
    ws.handle_file_drop(&[dir.path().join("missing.xml")], [0.0, 0.0]);
    assert!(ws.status.starts_with("Import error:"));
}

#[test]
fn json_save_and_load_track_the_current_file() {
    let (dir, mut ws) = workspace();
    let path = dir.path().join("graph.json");
    ws.save_to(&path);
    assert_eq!((ws.status.as_str(), ws.current_file.as_deref()), ("Saved: graph.json", Some(path.as_path())));
    ws.new_graph();
    assert!(ws.current_file.is_none());
    ws.load_graph(&path);
    assert_eq!((ws.status.as_str(), ws.model.nodes.len()), ("graph.json", 3));
    ws.load_graph(&dir.path().join("missing.json"));
    assert!(ws.status.starts_with("Load error:"));
}

#[test]
fn presets_add_once_with_baseline_ids() {
    let (_dir, mut ws) = workspace();
    ws.add_weapon_toggle_vars();
    assert_eq!(ws.status, "Added 4 weapon toggle variables");
    assert_eq!(ws.model.global_state.variables[3]["variableID"], 3);
    assert_eq!(ws.model.global_state.variables[0]["variableQuadValues"], "(0.0 0.0 0.0 0.0)");
    ws.add_weapon_toggle_vars();
    assert_eq!(ws.status, "All already exist");
    ws.add_common_events();
    assert_eq!((ws.status.as_str(), ws.model.global_state.events.len()), ("Added 7 common events", 7));
    ws.add_standard_transitions();
    assert_eq!(ws.model.global_state.transitions[0]["transitionID"], 1, "preset transitions are numbered from 1");
}

#[test]
fn unsaved_graph_edits_are_dirty_until_saved_or_replaced() {
    let (dir, mut ws) = workspace();
    assert!(!ws.is_dirty(), "a fresh graph does not block quit");
    ws.model.create_node(25, "IdleClip", None).unwrap();
    assert!(ws.is_dirty());
    let state = ws.exit_state();
    assert_ne!(state, workspace().1.exit_state(), "an edit changes the guard snapshot");
    let path = dir.path().join("g.json");
    ws.save_to(&path);
    assert!(!ws.is_dirty());
    ws.model.create_node(25, "Other", None).unwrap();
    assert!(ws.is_dirty());
    ws.new_graph();
    assert!(!ws.is_dirty());
    ws.load_graph(&path);
    assert!(!ws.is_dirty());
}
