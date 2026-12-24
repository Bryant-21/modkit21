//! Ports `test_app_logic.py` (data_dirs from settings, generate runs a thread and polls,
//! worldspace required) and runs a terrain-only fixture world through
//! `lodgen_native::run_with_world` into a temp dir.

use std::sync::Arc;
use std::time::{Duration, Instant};

use app_lodgen::app::LodgenApp;
use lodgen_native::input::{CellInput, WorldspaceInput};
use lodgen_native::progress::LodGenStats;
use serde_json::json;

fn app_with_paths() -> LodgenApp {
    let mut app = LodgenApp::new(None);
    app.game_paths.insert(
        "fo4".into(),
        json!({"root_dir": "C:/Games/FO4", "extracted_dir": "C:/extract", "additional_paths": ["E:/more", ""]}),
    );
    app
}

fn wait(app: &mut LodgenApp) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        app.poll();
        if !app.state.running {
            return;
        }
        assert!(Instant::now() < deadline, "generation did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn app_data_dirs_from_toolkit_settings() {
    let dirs = app_with_paths().data_dirs();
    let dirs: Vec<String> = dirs.iter().map(|d| d.to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(dirs, ["C:/extract", "C:/Games/FO4/Data", "E:/more"]);
    assert!(LodgenApp::new(None).data_dirs().is_empty());
}

#[test]
fn app_start_generate_runs_thread_and_polls() {
    let mut app = app_with_paths();
    app.state.worldspace = "DLC03FarHarbor".into();
    app.state.output_dir = "C:/out".into();
    app.runner = Arc::new(|world, _settings, paths, progress| {
        assert_eq!(world, "DLC03FarHarbor");
        assert_eq!(paths.data_dirs.len(), 3);
        progress.report("terrain", 0.5);
        Ok(LodGenStats { btr: 5, bto: 2, dds: 10, lod_written: true, ..LodGenStats::default() })
    });
    app.start_generate();
    assert!(app.state.running);
    wait(&mut app);
    assert_eq!(app.state.last_result.as_ref().map(|r| r.btr), Some(5));
    assert_eq!(app.state.progress_frac, 0.5);
    assert_eq!(app.state.log_lines, ["50% terrain", "done: btr=5 bto=2 dds=10 warnings=0"]);
}

#[test]
fn app_start_generate_requires_worldspace_and_output() {
    let mut app = app_with_paths();
    app.start_generate();
    assert!(!app.state.running);
    assert_eq!(app.state.error_message, "worldspace is required");
    app.state.worldspace = "W".into();
    app.start_generate();
    assert_eq!(app.state.error_message, "output directory is required");
}

#[test]
fn app_errors_land_in_the_log() {
    let mut app = app_with_paths();
    app.state.worldspace = "W".into();
    app.state.output_dir = "C:/out".into();
    app.runner = Arc::new(|_, _, _, _| Err(anyhow::anyhow!("no WRLD 'W'")));
    app.start_generate();
    wait(&mut app);
    assert_eq!(app.state.error_message, "no WRLD 'W'");
    assert_eq!(app.state.log_lines.last().map(String::as_str), Some("ERROR: no WRLD 'W'"));
}

#[test]
fn app_settings_round_trip() {
    let mut app = LodgenApp::new(None);
    assert_eq!(app.collect_settings(), *json!({"game": "fo4", "output_dir": "", "worldspace": ""}).as_object().unwrap());
    app.apply_settings(json!({"game": "fo4", "output_dir": "C:/out", "worldspace": "DLC03FarHarbor"}).as_object().unwrap());
    let c = app.collect_settings();
    assert_eq!((c["output_dir"].clone(), c["worldspace"].clone()), (json!("C:/out"), json!("DLC03FarHarbor")));
    app.apply_settings(json!({"worldspace": ""}).as_object().unwrap());
    assert_eq!(app.state.worldspace, "DLC03FarHarbor", "an empty worldspace setting is ignored");
}

#[test]
fn app_terrain_only_fixture_world_through_run_with_world() {
    let out = tempfile::tempdir().unwrap();
    let mut app = LodgenApp::new(None);
    app.state.worldspace = "FixtureWorld".into();
    app.state.output_dir = out.path().to_string_lossy().into_owned();
    app.state.settings["global"]["generate_objects"] = json!(false);
    app.runner = Arc::new(|world, settings, paths, progress| {
        let cells = (0..4)
            .flat_map(|y| (0..4).map(move |x| (x, y)))
            .map(|(x, y)| CellInput {
                x,
                y,
                heights: vec![0.0; 33 * 33],
                vertex_colors: vec![[255, 255, 255]; 33 * 33],
                layers: Vec::new(),
                hidden_quadrants: [false; 4],
                water_height: f32::MIN,
            })
            .collect();
        lodgen_native::run_with_world(&WorldspaceInput::from_cells(world, cells), settings, paths, progress)
    });
    app.start_generate();
    wait(&mut app);
    assert_eq!(app.state.error_message, "");
    let stats = app.state.last_result.as_ref().expect("stats");
    assert!(stats.btr > 0, "{stats:?}");
    assert!(app.state.log_lines.last().unwrap().starts_with("done: btr="));
}
