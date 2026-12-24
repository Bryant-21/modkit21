use app_world_viewer::app::WorldViewerApp;
use serde_json::{Value, json};

fn obj(v: Value) -> serde_json::Map<String, Value> {
    let Value::Object(m) = v else { panic!("object") };
    m
}

#[test]
fn resolves_game_paths_from_toolkit_settings() {
    let mut app = WorldViewerApp {
        game_paths: obj(json!({"fo4": {"game_root": "X:/Games/Fallout4", "data": "X:/Games/Fallout4/Data"}})),
        ..WorldViewerApp::default()
    };
    app.apply_settings(&obj(json!({"game": "fo4"})));
    assert_eq!(app.resolve_game_paths()["data"], "X:/Games/Fallout4/Data");
    let data = app.resolved_data_paths();
    assert_eq!(data[0], "X:/Games/Fallout4/Data");
    assert_eq!(data.len(), 2, "game_root/Data is a second spelling of the same folder: {data:?}");
}

#[test]
fn failed_load_keeps_previous_scene() {
    let mut app = WorldViewerApp::default();
    app.apply_settings(&obj(json!({"worldspace": "Commonwealth"})));
    assert!(app.load_scene());
    let instances = app.scene.as_ref().unwrap().instances.len();
    app.state.game = "starfield".into();
    assert!(!app.load_scene());
    assert_eq!(app.state.error_message, "Unsupported world renderer game: starfield");
    assert_eq!(app.scene.as_ref().unwrap().instances.len(), instances);
    assert!(app.session.is_some());
    assert_eq!(app.state.warnings.last().unwrap().code, "world_viewer_error");
}

#[test]
fn settings_round_trip_selection_and_render() {
    let mut app = WorldViewerApp::default();
    let input = obj(json!({
        "game": "skyrimse", "plugin_paths": ["a.esm"], "data_paths": ["D"], "archive_paths": ["A"],
        "worldspace": "Tamriel", "min_x": -3, "min_y": -2, "max_x": 4, "max_y": 5,
    }));
    app.apply_settings(&input);
    assert_eq!(app.collect_settings(), input);

    let mut app = WorldViewerApp::default();
    assert!(!app.load_scene());
    assert_eq!(app.state.error_message, "worldspace is required");
    app.state.worldspace = "Commonwealth".into();
    app.load_scene();
    let id = app.scene.as_ref().unwrap().instances[0].instance_id;
    app.select_instance(Some(id));
    assert_eq!(app.state.selected_report.as_ref().unwrap().data["instance_id"], id);
    app.select_instance(None);
    assert!(app.state.selected_report.is_none());

    let dir = tempfile::tempdir().unwrap();
    app.state.render_output_path = dir.path().join("view.png").to_string_lossy().into_owned();
    app.state.render_width = 64;
    app.state.render_height = 32;
    assert!(app.render_current_view().unwrap().ok);
    assert!(dir.path().join("view.png").is_file());
}
