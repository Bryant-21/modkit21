use std::path::PathBuf;

use mesh_workspace::texture_dirs::{asset_context, build_texture_dirs};
use mesh_workspace::{NifRegistry, NifSession, SceneSettings, UndoStack};
use mk_core::game_profiles::get_profile;
use mk_core::settings::ToolkitSettings;
use nif_core::model::NifFile;
use renderer::SceneNode;
use serde_json::json;

#[test]
fn undo_stack_caps_and_tracks_labels() {
    let mut stack = UndoStack::new(2);
    for i in 0..3 {
        stack.push(format!("op{i}"), i);
    }
    assert_eq!(stack.undo_label(), "op2");
    assert_eq!(stack.undo().map(|e| e.1), Some(2));
    assert_eq!(stack.undo().map(|e| e.1), Some(1));
    assert!(stack.undo().is_none(), "op0 fell off the 2-entry stack");
    assert_eq!((stack.redo_label(), stack.can_redo()), ("op1", true));
    assert_eq!(stack.redo().map(|e| e.1), Some(1));
    stack.push("op3", 3);
    assert!(!stack.can_redo());
}

#[test]
fn scene_settings_round_trip_and_defaults() {
    let defaults = SceneSettings::default().to_dict();
    assert_eq!(
        serde_json::Value::Object(defaults),
        json!({"bg_color": [0.18, 0.18, 0.2], "grid_visible": true, "lighting_preset": "studio",
               "light_type": "standard", "nav_style": "3dsmax"})
    );
    let custom = SceneSettings {
        bg_color: vec![0.1, 0.2, 0.3],
        grid_visible: false,
        nav_style: "blender".into(),
        ..Default::default()
    };
    assert_eq!(SceneSettings::from_dict(&custom.to_dict()), custom);
    let partial = json!({"grid_visible": false}).as_object().unwrap().clone();
    assert_eq!(SceneSettings::from_dict(&partial).lighting_preset, "studio");
}

fn session(id: &str, parent: Option<&str>, game: &str) -> NifSession {
    let mut s = NifSession::new(
        id,
        NifFile::default(),
        format!("{id}.nif"),
        SceneNode::new(id, None, id),
    );
    s.parent_nif_id = parent.map(str::to_owned);
    s.game_profile = get_profile(game);
    s
}

#[test]
fn registry_orders_main_first_and_flags_cross_game() {
    let mut reg = NifRegistry::default();
    reg.add_session(session("child_0", Some("main"), "fo4"));
    reg.add_session(session("main", None, "fo4"));
    assert_eq!(reg.next_child_id(), "child_1");
    reg.add_session(session("child_1", Some("main"), "skyrimse"));
    let ids: Vec<&str> = reg
        .all_sessions()
        .iter()
        .map(|s| s.nif_id.as_str())
        .collect();
    assert_eq!(ids, ["main", "child_0", "child_1"]);
    assert!(
        !reg.get_session("child_0").unwrap().cross_game_mismatch,
        "parent added after the child"
    );
    assert!(reg.get_session("child_1").unwrap().cross_game_mismatch);
    assert_eq!(reg.get_children("main").len(), 2);

    reg.active_id = "child_1".into();
    reg.remove_session("child_1");
    assert_eq!(
        (reg.active_id.as_str(), reg.has_multiple_nifs()),
        ("main", true)
    );
    reg.clear();
    assert!(reg.is_empty() && reg.active_session().is_none());
}

#[test]
fn texture_dirs_follow_baseline_order() {
    let tmp = tempfile::tempdir().unwrap();
    let mk = |rel: &str| {
        let p = tmp.path().join(rel);
        std::fs::create_dir_all(&p).unwrap();
        p
    };
    let extra = mk("extra");
    mk("extra/Data");
    std::fs::write(extra.join("b.ba2"), b"").unwrap();
    std::fs::write(extra.join("A.ba2"), b"").unwrap();
    let root = mk("game");
    std::fs::write(mk("game/Data").join("Fallout4 - Textures1.ba2"), b"").unwrap();
    let extracted = mk("extracted");
    let data = mk("mymod/Data");
    mk("mymod/Data/Meshes/x");
    let nif = data.join("Meshes/x/a.nif");
    let mods = mk("mods");
    std::fs::write(mk("mods/B_Mod").join(".game"), "fo4\n").unwrap();
    mk("mods/B_Mod/data");
    std::fs::write(mk("mods/A_Mod").join(".game"), "skyrimse").unwrap();
    mk("mods/A_Mod/data");

    let mut settings =
        ToolkitSettings::from_path(tmp.path().join("s.json"), tmp.path().join("e.json"));
    settings.paths.insert(
        "fo4".into(),
        json!({"additional_paths": [extra], "root_dir": root, "extracted_dir": extracted}),
    );
    let dirs = build_texture_dirs(Some(&settings), "fo4", Some(&nif), Some(&mods));
    let expected: Vec<PathBuf> = vec![
        extra.clone(),
        extra.join("Data"),
        data.join("Meshes/x"),
        data.clone(),
        extracted,
        mods.join("B_Mod/data"),
    ];
    assert_eq!(dirs.texture_dirs, expected);
    assert_eq!(dirs.base_archive_dirs, [root.clone(), root.join("Data")]);

    let ctx = asset_context(Some(&settings), "fo4", None, None);
    let names: Vec<String> = ctx
        .archives
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["A.ba2", "b.ba2", "Fallout4 - Textures1.ba2"]);
    assert_eq!(
        build_texture_dirs(None, "fo4", None, Some(&mods)),
        Default::default()
    );
}
