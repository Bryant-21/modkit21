//! `esp explain` expands NIF string fields and `--archive` listings; `nif collision-report` on a collision-free NIF.

use std::process::Command;

fn modkit(dir: &std::path::Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit")).current_dir(dir).args(args).output().expect("run modkit");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn explain_follows_nif_string_fields_and_lists_archives() {
    let Some(parity) = std::env::var_os("MK_PARITY_DIR") else { return };
    let fixtures = std::path::Path::new(&parity).join("cli/g2/fixtures");
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("meshes/x")).unwrap();
    std::fs::copy(fixtures.join("skeleton.nif"), dir.path().join("meshes/x/a.nif")).unwrap();
    std::fs::write(
        dir.path().join("r.json"),
        r#"{"signature":"STAT","form_id":"000800","eid":"TestStat","fields":[{"MODL":"x/a.nif"}]}"#,
    )
    .unwrap();
    assert_eq!(modkit(dir.path(), &["esp", "new", "t.esp"]).0, 0);
    assert_eq!(modkit(dir.path(), &["esp", "set-record", "t.esp", "r.json"]).0, 0);
    let archive = fixtures.join("gnrl_v8.ba2");
    let (code, stdout) = modkit(dir.path(), &["esp", "explain", "t.esp", "TestStat", "--asset-root", ".", "--archive", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["assets"][0]["status"], "available");
    assert_eq!(report["edges"][1]["field"], "blocks.0.fields.Name");
    assert_eq!(report["resolution"]["archives"].as_array().unwrap().len(), 1);

    let (code, stdout) = modkit(dir.path(), &["nif", "collision-report", "meshes/x/a.nif"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("\"has_collision\":false"), "{stdout}");
}
