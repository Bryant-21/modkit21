//! `data trace` over a temp project root.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn modkit(args: &[String], cwd: &Path, env: &[(&str, &Path)]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_modkit"));
    command.args(args).current_dir(cwd).env_remove("MODKIT_DB_DIR").env_remove("FO4_DIR");
    for (key, value) in env {
        command.env(key, value);
    }
    let out = command.output().expect("run modkit");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A minimal stand-in for the project root (`MOD_ROOT` needs a `Cargo.toml` and a `crates/`).
fn fixture_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("Cargo.toml"), "").unwrap();
    std::fs::create_dir_all(root.path().join("crates")).unwrap();
    root
}

#[test]
fn data_trace_reads_provenance_from_the_mod_dir() {
    let root = fixture_root();
    let mod_dir = root.path().join("mods").join("B21_Fixture");
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(
        mod_dir.join("asset_provenance.jsonl"),
        concat!(
            r#"{"asset_path":"Meshes/Weapons/Gun.nif","added_by_record_eid":"Gun","added_by_record_fk":"001:B21.esp"}"#,
            "\n",
            r#"{"asset_path":"Textures/Gun_d.dds","added_by_record_eid":"Gun","added_by_record_fk":"001:B21.esp"}"#,
            "\n",
            r#"{"asset_path":"Meshes/Armor.nif","added_by_record_fk":"002:B21.esp"}"#,
            "\n",
        ),
    )
    .unwrap();
    let cwd = root.path().to_path_buf();
    let env = [("MOD_ROOT", root.path())];

    let (code, stdout, stderr) = modkit(&strings_of(&["data", "trace", "B21_Fixture", "--asset", "meshes"]), &cwd, &env);
    assert_eq!(code, 0, "{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["mode"], "assets");
    assert_eq!(report["matches"].as_array().unwrap().len(), 2, "{stdout}");

    let (code, stdout, stderr) = modkit(&strings_of(&["data", "trace", "B21_Fixture"]), &cwd, &env);
    assert_eq!(code, 0, "{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["mode"], "summary");
    let summary = report["matches"].as_array().unwrap();
    assert_eq!(summary[0]["editor_id"], "Gun");
    assert_eq!(summary[0]["asset_count"], 2);
    assert_eq!(summary[1]["editor_id"], "(unknown)");

    let (code, _, stderr) = modkit(&strings_of(&["data", "trace", "B21_Fixture", "--asset", "a", "--record", "b"]), &cwd, &env);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("mutually exclusive"), "{stderr}");

    let (code, _, stderr) = modkit(&strings_of(&["data", "trace", "../B21_Fixture"]), &cwd, &env);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("Mod name must stay inside mods/"), "{stderr}");
}

fn strings_of(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}
