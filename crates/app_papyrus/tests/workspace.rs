mod common;

use std::path::PathBuf;

use app_papyrus::editor_app::normalize;
use app_papyrus::workspace::{HELP_LABEL, PapyrusWorkspace, decompiled_pex_path};
use serde_json::json;
use toolkit_shell::dock::DockSlot;
use toolkit_shell::workspace::{Workspace, text_editor_factory};

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn parity_pex() -> PathBuf {
    let root = std::env::var("MK_PARITY_DIR").unwrap_or_default();
    PathBuf::from(root).join("a1/papyrus/pex/AOAliasBailOutScript.pex")
}

#[test]
fn workspace_open_psc_directly() {
    let dir = tempfile::tempdir().unwrap();
    let psc = dir.path().join("TestScript.psc");
    std::fs::write(&psc, "Scriptname TestScript\n").unwrap();
    let h = common::headless();
    let mut ws = PapyrusWorkspace::new(dir.path().to_path_buf());
    ws.attach_text_editors(text_editor_factory(&h.ctx));
    assert!(ws.open_file(&psc).unwrap());
    assert_eq!(ws.app.active_path, Some(normalize(&psc)));
    assert!(!ws.app.active().unwrap().read_only());
    assert!(!ws.open_file(&dir.path().join("x.txt")).unwrap());
}

#[test]
fn workspace_open_pex_decompiles_read_only() {
    if parity_missing() { return; }
    let dir = tempfile::tempdir().unwrap();
    let pex = dir.path().join("AOAliasBailOutScript.pex");
    std::fs::copy(parity_pex(), &pex).unwrap();
    let h = common::headless();
    let mut ws = PapyrusWorkspace::new(dir.path().to_path_buf());
    ws.attach_text_editors(text_editor_factory(&h.ctx));
    assert!(ws.handle_file_drop(&[dir.path().join("a.txt"), pex.clone()], [0.0, 0.0]));
    let out = decompiled_pex_path(&normalize(&pex));
    assert!(out.file_name().unwrap().to_string_lossy().starts_with("AOAliasBailOutScript."));
    assert!(out.to_string_lossy().ends_with(".decompiled.psc"));
    assert_eq!(ws.app.active_path, Some(normalize(&out)));
    let buf = ws.app.active().unwrap();
    assert!(buf.read_only());
    assert!(buf.text().to_lowercase().starts_with("scriptname aoaliasbailoutscript"));
    assert_eq!(decompiled_pex_path(&pex), decompiled_pex_path(&pex), "stable name");
    let _ = std::fs::remove_file(out);
}

#[test]
fn workspace_docks_settings_and_guide() {
    let dir = tempfile::tempdir().unwrap();
    let psc = dir.path().join("A.psc");
    std::fs::write(&psc, "Scriptname A\n").unwrap();
    let h = common::headless();
    let mut ws = PapyrusWorkspace::new(dir.path().to_path_buf());
    ws.attach_text_editors(text_editor_factory(&h.ctx));
    let docks = ws.dock_windows();
    let help = docks.iter().find(|d| d.label == HELP_LABEL).unwrap();
    assert_eq!((help.slot, help.visible_by_default), (DockSlot::Right, false));
    assert_eq!(ws.user_guide().unwrap().title, "Papyrus Editor User Guide");
    let defaults = ws.settings_defaults();
    let mut keys: Vec<&String> = defaults.keys().collect();
    keys.sort();
    assert_eq!(keys, ["active_file", "extra_line_spacing", "font_scale", "open_files", "tree_state"]);

    let p = psc.display().to_string();
    let settings = json!({"open_files": [p, "/missing/B.psc"], "active_file": p, "font_scale": 1.5, "extra_line_spacing": 4.0, "tree_state": {"x": true}});
    ws.apply_settings(settings.as_object().unwrap());
    let settings = mk_core::settings::ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
    ws.setup(&settings);
    let out = ws.collect_settings();
    assert_eq!(out["open_files"], json!([normalize(&psc).display().to_string()]));
    assert_eq!(out["active_file"], json!(normalize(&psc).display().to_string()));
    assert_eq!((out["font_scale"].as_f64(), out["extra_line_spacing"].as_f64()), (Some(1.5), Some(4.0)));
    assert_eq!(out["tree_state"], json!({"x": true}));
    ws.cleanup();
}

#[test]
fn workspace_collect_settings_before_setup_keeps_pending_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = PapyrusWorkspace::new(dir.path().to_path_buf());
    let settings = json!({"open_files": ["/a/A.psc"], "active_file": "/a/A.psc", "tree_state": {"x": true}});
    ws.apply_settings(settings.as_object().unwrap());
    let out = ws.collect_settings();
    assert_eq!(out["open_files"], json!(["/a/A.psc"]));
    assert_eq!(out["active_file"], json!("/a/A.psc"));
    assert_eq!(out["tree_state"], json!({"x": true}));
}
