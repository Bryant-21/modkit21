use std::path::PathBuf;

use app_materials::document::{FileType, MaterialDocument};
use app_materials::registry::MATERIAL_FIELDS;
use app_materials::widgets::is_visible;
use app_materials::workspace::MaterialWorkspace;
use serde_json::json;
use toolkit_shell::workspace::Workspace;

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn golden_dir() -> PathBuf {
    PathBuf::from(
        std::env::var("MK_PARITY_DIR").unwrap_or_default(),
    )
    .join("a1/3d/materials")
}

const FIXTURES: [&str; 5] = [
    "cedarshrub.bgsm",
    "cryo_gun_01.bgsm",
    "sample_v20.bgem",
    "sample_v22.bgsm",
    "smoketrail.bgem",
];

#[test]
fn open_export_and_save_match_baseline() {
    if parity_missing() { return; }
    let dir = golden_dir();
    let tmp = tempfile::tempdir().unwrap();
    for name in FIXTURES {
        let mut doc = MaterialDocument::default();
        doc.open_file(&dir.join("fixtures").join(name).to_string_lossy())
            .unwrap();
        let expected =
            std::fs::read_to_string(dir.join("golden").join(format!("{name}.json"))).unwrap();
        assert_eq!(
            doc.export_json_text(),
            expected.replace("\r\n", "\n"),
            "{name} JSON"
        );

        let out = tmp.path().join(name);
        doc.save_file(&out.to_string_lossy()).unwrap();
        assert_eq!(
            std::fs::read(&out).unwrap(),
            std::fs::read(dir.join("golden").join(name)).unwrap(),
            "{name} bytes"
        );
        assert!(!doc.dirty);
    }
}

#[test]
fn new_materials_match_baseline() {
    if parity_missing() { return; }
    let dir = golden_dir().join("golden");
    for (file_type, ext) in [(FileType::Bgsm, "bgsm"), (FileType::Bgem, "bgem")] {
        let mut doc = MaterialDocument::default();
        doc.new_material(file_type, Some(2));
        let expected = std::fs::read_to_string(dir.join(format!("new_{ext}.json"))).unwrap();
        assert_eq!(
            doc.export_json_text(),
            expected.replace("\r\n", "\n"),
            "{ext} JSON"
        );
        assert_eq!(
            doc.to_bytes().unwrap(),
            std::fs::read(dir.join(format!("new.{ext}"))).unwrap(),
            "{ext} bytes"
        );
    }
}

#[test]
fn undo_redo_and_json_import() {
    let mut doc = MaterialDocument::default();
    doc.set_field("alpha", json!(0.5), true);
    doc.set_field("alpha", json!(0.5), true);
    assert_eq!(doc.undo_stack.len(), 1);
    doc.undo();
    assert_eq!(doc.fields["alpha"], json!(1.0));
    doc.redo();
    assert_eq!(doc.fields["alpha"], json!(0.5));
    doc.set_field("version", json!(21), false);
    assert_eq!(doc.undo_stack.len(), 1);

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("m.json");
    std::fs::write(
        &path,
        r#"{"tile_u": false, "unknown_key": 1, "version": 20, "file_type": "bgem"}"#,
    )
    .unwrap();
    doc.import_json(&path).unwrap();
    assert_eq!(
        (doc.fields["tile_u"].clone(), doc.version, doc.file_type),
        (json!(false), 20, FileType::Bgem)
    );
    assert!(!doc.fields.contains_key("unknown_key"));
}

#[test]
fn visibility_follows_version_and_dependencies() {
    let doc = MaterialDocument::default();
    let field = |attr: &str| MATERIAL_FIELDS.iter().find(|f| f.attr == attr).unwrap();
    assert!(is_visible(field("EnvmapTexture"), 2, &doc.fields));
    assert!(!is_visible(field("EnvmapTexture"), 3, &doc.fields));
    assert!(
        !is_visible(field("EmittanceColor"), 2, &doc.fields),
        "depends on EmitEnabled"
    );
    let mut fields = doc.fields.clone();
    fields.insert("EmitEnabled".into(), json!(true));
    assert!(is_visible(field("EmittanceColor"), 2, &fields));
}

#[test]
fn workspace_settings_and_recent_files() {
    if parity_missing() { return; }
    let mut ws = MaterialWorkspace::default();
    assert_eq!(
        (ws.id(), ws.name(), ws.icon()),
        ("materials", "Materials", "MAT")
    );
    assert_eq!(ws.settings_defaults()["default_game"], "fo4");
    let recent: Vec<String> = (0..12).map(|i| format!("C:/m{i}.bgsm")).collect();
    let mut input = serde_json::Map::new();
    input.insert("recent_files".into(), json!(recent));
    ws.apply_settings(&input);
    assert_eq!(
        ws.collect_settings()["recent_files"]
            .as_array()
            .unwrap()
            .len(),
        10
    );

    let fixture = golden_dir().join("fixtures").join("smoketrail.bgem");
    assert!(ws.open_file(&fixture).unwrap());
    assert_eq!(ws.editor.doc.file_type, FileType::Bgem);
    let first = &ws.editor.doc.recent_files[0];
    assert!(
        first.ends_with("smoketrail.bgem") && !first.starts_with(r"\\?\"),
        "{first}"
    );
}

#[test]
fn edits_set_dirty_and_saving_clears_it() {
    let mut ws = MaterialWorkspace::default();
    let clean = ws.exit_state();
    ws.editor.doc.set_field("version", 3.into(), true);
    assert!(ws.editor.doc.dirty);
    assert_ne!(ws.exit_state(), clean);
    let dir = tempfile::tempdir().unwrap();
    ws.editor.doc.save_file(&dir.path().join("a.bgsm").to_string_lossy()).unwrap();
    assert!(!ws.editor.doc.dirty);
}
