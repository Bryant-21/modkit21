//! `PrevisApp`: settings round trip, spec validation messages, and check then build on the
//! k3 previs fixture (skipped when `$MK_PARITY_DIR/k3/previs_build` is absent).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use app_previs::app::PrevisApp;
use serde_json::json;

const BASELINE_KEYS: [&str; 17] = [
    "source_kind", "mo2_profile_dir", "modbox_library", "modbox_profile_id", "plugin_path", "against",
    "include_base_conflicts", "restore_disabled", "unprecombined_enabled", "unprecombined_threshold", "output_dir",
    "patch_name", "scope", "into_plugin", "plugin_type", "pack", "small_model_cull",
];

fn wait(app: &mut PrevisApp) {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        app.poll();
        if !app.state.running {
            return;
        }
        assert!(Instant::now() < deadline, "worker did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn app() -> PrevisApp {
    PrevisApp::new(None, Path::new("DBDIR"))
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn app_settings_round_trip_baseline_keys() {
    let mut a = app();
    let mut keys: Vec<String> = a.collect_settings().keys().cloned().collect();
    keys.sort();
    let mut expected: Vec<&str> = BASELINE_KEYS.to_vec();
    expected.sort();
    assert_eq!(keys, expected);
    a.apply_settings(json!({"source_kind": "plugin", "plugin_path": "C:/Data/Mod.esp", "unprecombined_threshold": 9}).as_object().unwrap());
    let c = a.collect_settings();
    assert_eq!((c["source_kind"].clone(), c["plugin_path"].clone(), c["unprecombined_threshold"].clone()), (json!("plugin"), json!("C:/Data/Mod.esp"), json!(9)));
    assert_eq!((c["scope"].clone(), c["plugin_type"].clone(), c["pack"].clone()), (json!("broken"), json!("esp"), json!(true)));
    a.apply_settings(json!({"plugin_type": "esm", "unprecombined_threshold": 0, "against": ["a.esm"], "pack": false}).as_object().unwrap());
    let c = a.collect_settings();
    assert_eq!(c["plugin_type"], "esm");
    assert_eq!(c["unprecombined_threshold"], 5, "int(x or 5)");
    assert_eq!(c["against"], json!(["a.esm"]));
    assert_eq!(c["source_kind"], "plugin", "a missing source_kind keeps the current one");
    assert_eq!(c["pack"], false);
}

#[test]
fn app_spec_validation_messages() {
    let mut a = app();
    a.start_check();
    wait(&mut a);
    assert_eq!(a.state.error_message, "choose an MO2 profile folder");
    a.state.source_kind = "plugin".into();
    a.start_check();
    wait(&mut a);
    assert_eq!(a.state.error_message, "choose a plugin");
    a.state.plugin_path = "C:/nope/Mod.esp".into();
    a.start_check();
    wait(&mut a);
    assert_eq!(a.state.error_message, "set the Fallout 4 folder in Settings > Paths");
    assert!(a.state.progress_msg.is_empty());

    let dir = tempfile::tempdir().unwrap();
    a.state.source_kind = "mo2".into();
    a.state.mo2_profile_dir = dir.path().join("inst/profiles/Default").to_string_lossy().into_owned();
    a.start_check();
    wait(&mut a);
    assert!(a.state.error_message.starts_with("no game folder given and "), "{}", a.state.error_message);
    assert!(a.state.error_message.ends_with("ModOrganizer.ini has no gamePath"));
}

/// `game/Data` holding the k3 fixture, or `None` when the fixture is missing.
fn fixture_game(temp: &Path) -> Option<PathBuf> {
    let fixture = PathBuf::from(std::env::var_os("MK_PARITY_DIR").unwrap_or_default()).join("k3/previs_build/fixture");
    if !fixture.is_dir() {
        eprintln!("SKIP: {} not found", fixture.display());
        return None;
    }
    let game = temp.join("game");
    copy_tree(&fixture, &game.join("Data"));
    Some(game)
}

#[test]
fn app_check_then_build_on_fixture() {
    let temp = tempfile::tempdir().unwrap();
    let Some(game) = fixture_game(temp.path()) else { return };
    let mut a = app();
    a.game_root = Some(game.clone());
    a.state.source_kind = "plugin".into();
    a.state.plugin_path = game.join("Data/Fallout4.esm").to_string_lossy().into_owned();
    a.state.scope = "all".into();
    a.start_check();
    wait(&mut a);
    assert_eq!(a.state.error_message, "");
    assert_eq!((a.state.progress_msg.as_str(), a.state.progress_frac), ("done", 1.0));
    assert_eq!(a.state.load_order_label, "Fallout4.esm");
    assert_eq!(a.state.plugins, ["Fallout4.esm"]);
    let report = a.state.report.as_ref().expect("report");
    assert!(!report.cells.is_empty());
    let (precombine, seed) = a.rebuild_counts();
    assert!(seed >= 1 && precombine <= seed);

    a.start_build();
    assert_eq!(a.state.error_message, "choose an output folder for the patch");
    assert!(!a.state.running);
    let out = temp.path().join("out");
    a.state.output_dir = out.to_string_lossy().into_owned();
    a.start_build();
    assert_eq!(a.state.progress_msg, "building patch");
    wait(&mut a);
    assert_eq!(a.state.error_message, "");
    assert_eq!(a.state.progress_msg, "patch built");
    let result = a.state.build_result.as_ref().expect("build result");
    assert!(result.patch.ends_with("ModBox21 Previs Repair.esp"), "{}", result.patch);
    assert!(Path::new(&result.patch).is_file());
    // As in the golden: the fixture's meshes can't be precombined, so the cell keeps what it had.
    assert!(result.cells.is_empty());
    assert_eq!(result.unchanged, ["000800:Fallout4.esm"]);
    assert!(result.after.as_ref().is_some_and(|after| after.actions.is_empty()));
    assert!(temp.path().join("out-work").is_dir(), "work dir is <output>-work");
    a.cleanup();
}

#[test]
fn app_mo2_game_path_from_modorganizer_ini() {
    let temp = tempfile::tempdir().unwrap();
    let Some(game) = fixture_game(temp.path()) else { return };
    let instance = temp.path().join("inst");
    let profile = instance.join("profiles").join("Default");
    std::fs::create_dir_all(&profile).unwrap();
    let escaped = game.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(instance.join("ModOrganizer.ini"), format!("[General]\ngamePath=@ByteArray({escaped})\n")).unwrap();
    std::fs::write(profile.join("plugins.txt"), "*Fallout4.esm\n").unwrap();
    std::fs::write(profile.join("modlist.txt"), "").unwrap();
    let mut a = app();
    a.state.mo2_profile_dir = profile.to_string_lossy().into_owned();
    a.start_check();
    wait(&mut a);
    assert_eq!(a.state.error_message, "");
    assert_eq!(a.state.load_order_label, "MO2 inst / Default");
}
