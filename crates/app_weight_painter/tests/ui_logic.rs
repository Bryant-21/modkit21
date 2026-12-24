use app_weight_painter::app::{BrushType, DisplayMode, WeightPainterApp};
use app_weight_painter::panels::select_brush;
use app_weight_painter::viewport::{WeightViewport, build_target_mesh, handle_hotkeys, handle_undo_keys};
use app_weight_painter::workspace::WeightPainterWorkspace;
use nif_core::skinning::SkinData;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::Key;

fn skin() -> SkinData {
    let vertices = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
    ];
    SkinData {
        normals: vec![[0.0, 0.0, 1.0]; 6],
        uvs: vec![[0.0; 2]; 6],
        bone_names: vec!["Root".into(), "Arm".into()],
        bone_parents: vec![-1, 0],
        weights: vec![vec![1.0], vec![0.5, 0.5], vec![1.0], vec![1.0], vec![1.0], vec![1.0]],
        bone_indices: vec![vec![0], vec![0, 1], vec![0], vec![1], vec![1], vec![1]],
        // Out of order on purpose: the GPU mesh sorts triangles into runs.
        segment_ids: vec![1, 0],
        max_bones_per_vertex: 2,
        vertices,
        triangles: vec![[0, 1, 2], [3, 4, 5]],
        ..SkinData::default()
    }
}

fn app() -> WeightPainterApp {
    WeightPainterApp {
        skin_data: Some(skin()),
        ..Default::default()
    }
}

fn press(keys: &'static [Key]) -> impl Fn(Key) -> bool {
    move |k| keys.contains(&k)
}

#[test]
fn bracket_keys_scale_the_radius_within_limits() {
    let mut app = app();
    app.brush_radius = 10.0;
    handle_hotkeys(&mut app, false, press(&[Key::RightBracket]));
    assert!((app.brush_radius - 11.0).abs() < 1e-9);
    app.brush_radius = 49.0;
    handle_hotkeys(&mut app, false, press(&[Key::RightBracket]));
    assert_eq!(app.brush_radius, 50.0);
    app.brush_radius = 0.105;
    handle_hotkeys(&mut app, false, press(&[Key::LeftBracket]));
    assert_eq!(app.brush_radius, 0.1);
}

#[test]
fn number_and_letter_keys_switch_brush_and_modes() {
    let mut app = app();
    handle_hotkeys(&mut app, false, press(&[Key::Key7]));
    assert_eq!(app.brush_type, BrushType::Segment);
    assert_eq!(app.display_mode, DisplayMode::Segments);
    handle_hotkeys(&mut app, false, press(&[Key::P]));
    assert_eq!(app.display_mode, DisplayMode::Weights);
    handle_hotkeys(&mut app, false, press(&[Key::W]));
    assert_eq!(app.display_mode, DisplayMode::Shaded);
    handle_hotkeys(&mut app, false, press(&[Key::A]));
    assert_eq!(app.display_mode, DisplayMode::AllWeights);
    // No vertex colours: V does nothing.
    handle_hotkeys(&mut app, false, press(&[Key::V]));
    assert_eq!(app.display_mode, DisplayMode::AllWeights);
    let (wire, mirror) = (app.show_wireframe, app.mirror_x);
    handle_hotkeys(&mut app, false, press(&[Key::F, Key::X]));
    assert_eq!((app.show_wireframe, app.mirror_x), (!wire, !mirror));
    // Ctrl suppresses the single-key shortcuts.
    handle_hotkeys(&mut app, true, press(&[Key::Key1, Key::F]));
    assert_eq!(app.brush_type, BrushType::Segment);
    assert_eq!(app.show_wireframe, !wire);
}

#[test]
fn undo_keys_step_once_per_press() {
    let mut app = app();
    app.push_undo("Brush: paint");
    app.skin_data.as_mut().unwrap().weights[0] = vec![0.25];
    handle_undo_keys(&mut app, true, false, press(&[Key::Z]));
    assert_eq!(app.skin_data.as_ref().unwrap().weights[0], vec![1.0]);
    assert!(app.undo.can_redo());
    handle_undo_keys(&mut app, true, true, press(&[Key::Z]));
    assert_eq!(app.skin_data.as_ref().unwrap().weights[0], vec![0.25]);
    handle_undo_keys(&mut app, false, false, press(&[Key::Z]));
    assert_eq!(app.skin_data.as_ref().unwrap().weights[0], vec![0.25]);
}

#[test]
fn select_brush_resets_gradient_and_enters_segment_view() {
    let mut app = app();
    app.brush_type = BrushType::Gradient;
    app.gradient_pending = true;
    app.gradient_start = Some([1.0, 2.0, 3.0]);
    select_brush(&mut app, BrushType::Segment);
    assert!(!app.gradient_pending && app.gradient_start.is_none());
    assert_eq!(app.display_mode, DisplayMode::Segments);
}

#[test]
fn settings_round_trip() {
    let mut ws = WeightPainterWorkspace::default();
    let defaults = ws.settings_defaults();
    assert_eq!(defaults["brush_radius"], 5.0);
    let mut saved = defaults.clone();
    saved.insert("brush_radius".into(), 12.5.into());
    saved.insert("auto_normalize".into(), false.into());
    ws.apply_settings(&saved);
    assert_eq!(ws.app.brush_radius, 12.5);
    assert!(!ws.app.auto_normalize);
    let collected = ws.collect_settings();
    assert_eq!(collected["brush_radius"], 12.5);
    assert_eq!(collected["auto_normalize"], false);
    assert_eq!(ws.window_padding(app_weight_painter::workspace::VIEWPORT), Some([0.0, 0.0]));
    assert_eq!(ws.window_padding(app_weight_painter::workspace::BONES), None);
}

#[test]
fn gpu_mesh_sorts_triangles_into_segment_submeshes() {
    static GPU: std::sync::OnceLock<Option<renderer::Gpu>> = std::sync::OnceLock::new();
    let Some(gpu) = GPU.get_or_init(|| renderer::Gpu::headless().ok()).clone() else {
        return;
    };
    let mesh = build_target_mesh(&gpu, &skin()).unwrap();
    let runs: Vec<_> = mesh
        .segment_submeshes
        .iter()
        .map(|s| (s.segment_id, s.start_index, s.tri_count))
        .collect();
    assert_eq!(runs, [(0, 0, 1), (1, 3, 1)]);

    let mut app = app();
    app.dirty.mesh = true;
    app.dirty.weights = true;
    let mut viewport = WeightViewport::default();
    viewport.sync(&gpu, &mut app);
    assert!(!app.dirty.mesh && !app.dirty.weights);
}

#[test]
fn export_rescue_rebuilds_vertex_indexed_state() {
    let Some(parity) = std::env::var_os("MK_PARITY_DIR") else {
        eprintln!("skipped export_rescue_rebuilds_vertex_indexed_state: MK_PARITY_DIR is not set");
        return;
    };
    let fixture = std::path::PathBuf::from(parity).join("a1/3d/aligner/fixtures/10mmpistol.nif");
    let dir = tempfile::tempdir().unwrap();
    let mut app = WeightPainterApp::default();
    app.import_mesh(&fixture);
    let full = app.skin_data.as_ref().expect("fixture imports").num_vertices();
    // Unpromoted template + stale (shorter) skin data forces the rescue path.
    app.nif_file = Some(nif_core::model::NifFile::load(&fixture).unwrap());
    app.skin_data.as_mut().unwrap().vertices.truncate(3);
    app.mask = Some(vec![0.0; 3]);
    app.export_nif(&dir.path().join("out.nif"));
    assert_eq!(app.skin_data.as_ref().unwrap().num_vertices(), full);
    assert_eq!(app.mask.as_ref().unwrap().len(), full);
    assert_eq!(app.adjacency.as_ref().unwrap().len(), full);
    assert!(app.dirty.mesh);
}

#[test]
fn quit_guard_state_follows_unexported_edits() {
    let mut ws = WeightPainterWorkspace::default();
    let clean = ws.exit_state();
    ws.app.skin_data = Some(skin());
    assert_eq!(ws.exit_state(), clean, "a freshly loaded mesh is clean");
    ws.app.modified = true;
    assert_ne!(ws.exit_state(), clean, "an edit changes the guard snapshot");
}
