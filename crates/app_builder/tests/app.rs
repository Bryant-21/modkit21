use std::fs;
use std::path::Path;

use app_builder::app::{ModBuilderApp, ModEntry};
use app_builder::mod_info::{ModKind, creation_only_masters};
use log::Level;

fn write_plugin_yaml(mod_dir: &Path, masters: &[&str]) {
    fs::create_dir_all(mod_dir.join("yaml")).unwrap();
    let mut lines = vec!["format_version: 1".to_string(), format!("plugin: {}.esp", mod_dir.file_name().unwrap().to_string_lossy())];
    lines.extend(["game: fo4".into(), "header:".into(), "  masters:".into()]);
    lines.extend(masters.iter().map(|m| format!("  - {m}")));
    fs::write(mod_dir.join("yaml/plugin.yaml"), lines.join("\n") + "\n").unwrap();
}

fn app_with(root: &Path, name: &str) -> ModBuilderApp {
    fs::create_dir_all(root.join("mods").join(name)).unwrap();
    let mut app = ModBuilderApp::blank(root.to_path_buf(), None);
    app.mods = vec![ModEntry { name: name.into(), kind: ModKind::Mod, deployed: false }];
    app
}

#[test]
fn creation_only_masters_flags_dlc_and_creation_club() {
    let tmp = tempfile::tempdir().unwrap();
    let mod_dir = tmp.path().join("B21_Test");
    write_plugin_yaml(&mod_dir, &["Fallout4.esm", "DLCCoast.esm", "ccBGSFO4046-TesCan.esl", "SomeOtherMod.esp"]);
    assert_eq!(creation_only_masters(&mod_dir, "fo4"), ["DLCCoast.esm", "ccBGSFO4046-TesCan.esl"]);
    write_plugin_yaml(&mod_dir, &["Skyrim.esm", "Update.esm"]);
    assert!(creation_only_masters(&mod_dir, "skyrimse").is_empty());
}

#[test]
fn verified_creation_suppresses_master_warning() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app_with(tmp.path(), "B21_Test");
    write_plugin_yaml(&tmp.path().join("mods/B21_Test"), &["Fallout4.esm", "DLCNukaWorld.esm"]);
    app.release_active = true;
    app.warn_creation_only_masters();
    assert!(app.release_log.iter().any(|(level, m)| *level == Level::Warn && m.contains("DLCNukaWorld.esm")));
    app.release_log.clear();
    app.ms.verified_creation = true;
    app.warn_creation_only_masters();
    assert!(app.release_log.is_empty());
}

#[test]
fn settings_unreadable_file_falls_back_to_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = app_with(tmp.path(), "B21_A");
    fs::write(tmp.path().join("mods/B21_A/.builder.json"), "not json").unwrap();
    app.ms.skip_pack = true;
    app.ms.release_anim_data = true;
    app.load_mod_settings();
    assert!(!app.ms.skip_pack && !app.ms.release_anim_data);
}
