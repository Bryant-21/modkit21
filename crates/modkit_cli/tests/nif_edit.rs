//! `modkit nif` editing leaves (session, skinning, collision, batch, process, port-cell-nifs) on a skinned FO4 NIF,
//! the vanilla bathrobe (`meshes/clothes/bathrobe/outfitm.nif`) read from FO4_EXTRACTED_DIR; the tests skip when it
//! is absent. Each test runs the built `modkit` with an isolated home. With `MK_BASELINE_DIR` set,
//! `baseline_matches_*` also runs the same commands through `uv run python -m cli.main` and compares the output.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

const SHAPE: &str = "133";
const OTHER_SHAPE: &str = "138";


struct Work {
    dir: tempfile::TempDir,
}

impl Work {
    fn new() -> Option<Self> {
        let cape = havok_native::test_support::game_file("FO4_EXTRACTED_DIR", "meshes/clothes/bathrobe/outfitm.nif")?;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".home")).unwrap();
        std::fs::write(dir.path().join("cape.nif"), cape).unwrap();
        Some(Self { dir })
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).to_string_lossy().into_owned()
    }

    fn run(&self, args: &[&str]) -> (i32, Value, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
            .args(args)
            .current_dir(self.dir.path())
            .env("HOME", self.dir.path().join(".home"))
            .env("USERPROFILE", self.dir.path().join(".home"))
            .env_remove("FO4_EXTRACTED_DIR")
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run modkit");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let value = serde_json::from_str(stdout.trim()).unwrap_or_else(|_| {
            serde_json::from_str(stderr.lines().find(|l| l.starts_with('{')).unwrap_or("null")).unwrap_or(Value::Null)
        });
        (out.status.code().unwrap_or(-1), value, stderr)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, value, stderr) = self.run(args);
        assert_eq!(code, 0, "{args:?} failed: {value} {stderr}");
        value
    }

    fn open(&self, name: &str) -> String {
        let path = self.path(name);
        self.ok(&["nif", "open", &path])["session_id"].as_str().unwrap().to_string()
    }
}

fn error_message(value: &Value) -> &str {
    value["error"]["message"].as_str().unwrap_or_default()
}

#[test]
fn modify_add_remove_copy_round_trip_through_the_session() {
    let Some(work) = Work::new() else { return };
    let session = work.open("cape.nif");
    let modified = work.ok(&["nif", "modify", &session, "2", r#"{"Name": "Renamed", "Translation.x": 5.5}"#]);
    assert_eq!(modified["updated_fields"], json!(["Name", "Translation.x"]));
    let block = work.ok(&["nif", "inspect", "--session", &session, "--block", "2"]);
    assert_eq!(block["fields"]["Name"], "Renamed");
    assert_eq!(block["fields"]["Translation"]["x"], 5.5);

    let (code, value, _) = work.run(&["nif", "modify", &session, "2", "{bad"]);
    assert_eq!((code, error_message(&value)), (1, "Invalid JSON: Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"));
    let (_, value, _) = work.run(&["nif", "modify", &session, "999", "{}"]);
    assert_eq!(error_message(&value), "Block 999 not found");

    let added = work.ok(&["nif", "add", &session, "NiNode", "--attach-to", "0", "--fields-json", r#"{"Name": "Extra"}"#]);
    assert_eq!(added["block_id"], 143);
    let root = work.ok(&["nif", "inspect", "--session", &session, "--block", "0"]);
    assert!(root["fields"]["Children"].as_array().unwrap().contains(&json!(143)));

    assert_eq!(work.ok(&["nif", "remove", &session, "143,9999"])["removed"], 1);
    let (_, value, _) = work.run(&["nif", "remove", &session, "x"]);
    assert_eq!(error_message(&value), "invalid literal for int() with base 10: 'x'");

    let target = work.open("cape.nif");
    let copied = work.ok(&["nif", "copy", &session, SHAPE, &target, "--attach-to", "0"]);
    let map = copied["id_map"].as_object().unwrap();
    assert!(map.contains_key(SHAPE));
    let new_id = map[SHAPE].as_u64().unwrap();
    assert!(new_id >= 143, "{map:?}");
    assert_eq!(work.ok(&["nif", "copy", &session, "9999", &target])["id_map"], json!({}));

    let (code, _, stderr) = work.run(&["nif", "modify", "nosuchsession", "0", "{}"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("No session 'nosuchsession'"), "{stderr}");
}

#[test]
fn collision_generation_removal_and_stripping() {
    let Some(work) = Work::new() else { return };
    let session = work.open("cape.nif");
    let made = work.ok(&["nif", "collision", &session, "--shape-type", "box", "--layer", "CLUTTER", "--mass", "2"]);
    assert_eq!(made["success"], true);
    assert_eq!(made["modified_block_ids"], json!([143, 144]));

    let saved = work.path("with_collision.nif");
    work.ok(&["nif", "save", &session, "--path", &saved]);
    let stripped = work.path("stripped.nif");
    let report = work.ok(&["nif", "strip-all-collision", &saved, "--output", &stripped]);
    assert_eq!(report["removed_collision_roots"], 1);
    assert_eq!(report["cleared_bsx_flags"], 1);
    assert_eq!(report["blocks_before"], 146);
    assert_eq!(report["blocks_after"], 144);

    let removed = work.ok(&["nif", "rm-collision", &session]);
    assert_eq!(removed["success"], true);
    let again = work.ok(&["nif", "rm-collision", &session]);
    assert_eq!(again["description"], "No collision object found on this node");
    let (code, value, _) = work.run(&["nif", "strip-all-collision", &work.path("missing.nif")]);
    assert_eq!(code, 1);
    assert!(error_message(&value).starts_with("File not found: "));
}

#[test]
fn strip_all_collision_batch_reports_each_manifest_row() {
    let Some(work) = Work::new() else { return };
    let session = work.open("cape.nif");
    work.ok(&["nif", "collision", &session, "--shape-type", "box"]);
    let saved = work.path("with_collision.nif");
    work.ok(&["nif", "save", &session, "--path", &saved]);
    let manifest = json!({"items": [
        {"model": "b/ok.nif", "source": saved, "output": work.path("out/ok.nif")},
        {"model": "b/gone.nif", "source": work.path("gone.nif"), "output": work.path("out/gone.nif")},
        {"model": "b/bad.nif"},
    ]});
    std::fs::write(work.path("manifest.json"), manifest.to_string()).unwrap();
    let summary = work.ok(&[
        "nif", "strip-all-collision-batch", &work.path("manifest.json"), "--jobs", "2",
        "--manifest-out", &work.path("report.json"),
    ]);
    assert_eq!(summary["count"], 3);
    assert_eq!(summary["success"], 1);
    let errors: Vec<&str> = summary["errors"].as_array().unwrap().iter().map(|e| e["error"].as_str().unwrap()).collect();
    assert_eq!(errors, ["missing source/output", "source missing"]);
    let report: Value = serde_json::from_str(&std::fs::read_to_string(work.path("report.json")).unwrap()).unwrap();
    assert_eq!(report[0]["model"], "b/bad.nif");
    assert_eq!(report[2]["removed_collision_roots"], 1);
    assert!(Path::new(&work.path("out/ok.nif")).is_file());
}

#[test]
fn skinning_leaves_keep_weights_valid() {
    let Some(work) = Work::new() else { return };
    let session = work.open("cape.nif");
    let validated = work.ok(&["nif", "batch", &format!(r#"[{{"tool":"validate_weights","args":{{"session_id":"{session}","shape_id":{SHAPE}}}}}]"#)]);
    assert_eq!(validated[0]["result"]["total_vertices"], 705);
    assert_eq!(validated[0]["result"]["valid"], true);

    let normalized = work.ok(&["nif", "normalize", &session, "--shape", SHAPE]);
    assert_eq!(normalized["total_vertices"], 705);
    assert_eq!(normalized["max_bones"], 4);

    let parts = work.ok(&["nif", "partitions", &session, "--shape", OTHER_SHAPE]);
    let total: u64 = parts["partition_map"].as_object().unwrap().values().map(|v| v.as_u64().unwrap()).sum();
    assert_eq!(total, parts["total_triangles"].as_u64().unwrap());

    let target = work.open("cape.nif");
    let transfer = work.ok(&["nif", "transfer", &session, SHAPE, &target, OTHER_SHAPE, "--method", "barycentric"]);
    assert_eq!(transfer["transfer_stats"]["method"], "barycentric");
    assert_eq!(transfer["target_vertices"], 2080);
    assert!(transfer["bone_stats"].as_object().is_some_and(|m| !m.is_empty()));

    let reference = work.path("cape.nif");
    let skinned = work.ok(&["nif", "auto-skin", &target, "--shape", OTHER_SHAPE, "--reference", &reference, "--method", "proximity"]);
    assert_eq!(skinned["vertices"], 2080);
    assert_eq!(skinned["transfer_stats"]["method"], "proximity");

    let (code, value, _) = work.run(&["nif", "partitions", &session, "--shape", "130"]);
    assert_eq!(code, 1);
    assert_eq!(error_message(&value), "Block 130 is 'NiNode', expected BSTriShape or subtype");
    let (_, value, _) = work.run(&["nif", "auto-skin", &session, "--shape", SHAPE]);
    assert_eq!(error_message(&value), "No reference_path provided and FO4_EXTRACTED_DIR not set in environment or .env");
    let (_, value, _) = work.run(&["nif", "partitions", &session, "--method", "from_reference"]);
    assert_eq!(error_message(&value), "Block 0 is 'NiNode', expected BSTriShape or subtype");
}

#[test]
fn batch_runs_tools_in_order_and_reports_failures_inline() {
    let Some(work) = Work::new() else { return };
    let session = work.open("cape.nif");
    let commands = json!([
        {"tool": "modify", "args": {"session_id": session, "block_id": 2, "fields": {"Name": "Batch"}}},
        {"tool": "inspect", "args": {"session_id": session, "block_id": 2}},
        {"tool": "remove_blocks", "args": {"session_id": session, "block_ids": [9999]}},
        {"tool": "generate_partitions", "args": {"session_id": session, "shape_id": 138, "bogus": 1}},
        {"tool": "nope", "args": {}},
        {"tool": "modify", "args": {"block_id": 1}},
        {"tool": "inspect", "args": {"session_id": "zzzzzzzz"}},
    ]);
    let out = work.ok(&["nif", "batch", &commands.to_string()]);
    let rows = out.as_array().unwrap();
    assert_eq!(rows[0]["result"]["updated_fields"], json!(["Name"]));
    assert_eq!(rows[1]["result"]["fields"]["Name"], "Batch");
    assert_eq!(rows[2]["result"]["removed"], 0);
    assert_eq!(rows[3]["result"]["error"], "generate_partitions() got an unexpected keyword argument 'bogus'");
    assert!(rows[4]["result"]["error"].as_str().unwrap().starts_with("Unknown tool 'nope'. Valid: add_block, auto_skin,"));
    assert_eq!(rows[5]["result"]["error"], "'session_id'");
    assert_eq!(rows[6]["result"]["error"], "No session 'zzzzzzzz'");
    let persisted = work.ok(&["nif", "inspect", "--session", &session, "--block", "2"]);
    assert_eq!(persisted["fields"]["Name"], "Batch");

    let (code, value, _) = work.run(&["nif", "batch"]);
    assert_eq!((code, error_message(&value)), (1, "Provide exactly one of COMMANDS_JSON or --file"));
    let (_, value, _) = work.run(&["nif", "batch", "not json"]);
    assert_eq!(error_message(&value), "Invalid JSON: Expecting value: line 1 column 1 (char 0)");
}

#[test]
fn process_runs_processors_over_files_and_validates_options() {
    let Some(work) = Work::new() else { return };
    let path = work.path("cape.nif");
    let in_place = work.ok(&["nif", "process", "update-bounds", &path, "--in-place"]);
    assert_eq!((in_place["files"].clone(), in_place["failures"].clone()), (json!(1), json!(0)));
    assert_eq!(in_place["results"][0]["success"], true);
    assert_eq!(in_place["results"][0]["output"], in_place["results"][0]["path"]);

    let out = work.path("named.nif");
    let renamed = work.ok(&["nif", "process", "set-missing-names", &path, "--output", &out]);
    assert_eq!(renamed["results"][0]["changed"], true);
    assert!(Path::new(&out).is_file());

    let report = work.ok(&["nif", "process", "replace-assets", &path, "--search", "basemale", "--replace", "x", "--report-only"]);
    assert_eq!(report["results"][0]["report_only"], true);

    for (args, message) in [
        (vec!["update-bounds", path.as_str()], "Select exactly one of --output or --in-place".to_string()),
        (vec!["update-bounds", path.as_str(), "--report-only"], "--report-only is not valid for this processor".to_string()),
        (vec!["json-converter", path.as_str(), "--in-place"], "json-converter requires --output".to_string()),
        (vec!["update-bounds", "missing.nif", "--in-place"], format!("Path not found: {}", work.dir.path().join("missing.nif").display())),
    ] {
        let mut full = vec!["nif", "process"];
        full.extend(args);
        let (code, value, _) = work.run(&full);
        assert_eq!((code, error_message(&value)), (1, message.as_str()));
    }
    let (code, value, _) = work.run(&["nif", "process", "bogus", &path, "--in-place"]);
    assert_eq!(code, 2);
    assert!(error_message(&value).starts_with("Invalid value for '{update-tangents|"), "{value}");
}

fn record(signature: &str, form_id: u32, subrecords: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut data = vec![];
    for (name, payload) in subrecords {
        data.extend(name.as_bytes());
        data.extend((payload.len() as u16).to_le_bytes());
        data.extend(payload);
    }
    let mut out = vec![];
    out.extend(signature.as_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(form_id.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(131u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(data);
    out
}

fn group(label: [u8; 4], kind: u32, body: Vec<u8>) -> Vec<u8> {
    let mut out = b"GRUP".to_vec();
    out.extend(((24 + body.len()) as u32).to_le_bytes());
    out.extend(label);
    out.extend(kind.to_le_bytes());
    out.extend([0u8; 8]);
    out.extend(body);
    out
}

fn cstr(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// A plugin whose interior cell 000801 places one MISC (000800, model `Test\box.nif`).
fn cell_plugin() -> Vec<u8> {
    let mut hedr = 1.0f32.to_le_bytes().to_vec();
    hedr.extend(3u32.to_le_bytes());
    hedr.extend(0x803u32.to_le_bytes());
    let mut bytes = record("TES4", 0, &[("HEDR", hedr)]);
    bytes.extend(group(*b"MISC", 0, record("MISC", 0x800, &[("EDID", cstr("PortMisc")), ("MODL", cstr("Test\\box.nif"))])));
    let reference = record("REFR", 0x802, &[("NAME", 0x800u32.to_le_bytes().to_vec()), ("DATA", vec![0; 24])]);
    let children = group(0x801u32.to_le_bytes(), 6, group(0x801u32.to_le_bytes(), 9, reference));
    let mut cell = record("CELL", 0x801, &[("EDID", cstr("PortCell")), ("DATA", vec![1, 0])]);
    cell.extend(children);
    let sub_block = group(0u32.to_le_bytes(), 3, cell);
    bytes.extend(group(*b"CELL", 0, group(0u32.to_le_bytes(), 2, sub_block)));
    bytes
}

#[test]
fn port_cell_nifs_converts_placed_base_models_into_the_output_dir() {
    let Some(work) = Work::new() else { return };
    std::fs::write(work.path("PortCells.esp"), cell_plugin()).unwrap();
    std::fs::create_dir_all(work.path("src/Meshes/Test")).unwrap();
    std::fs::copy(work.path("cape.nif"), work.path("src/Meshes/Test/box.nif")).unwrap();
    let session = work.open("cape.nif");
    work.ok(&["nif", "collision", &session, "--shape-type", "box"]);
    work.ok(&["nif", "save", &session, "--path", &work.path("src/Meshes/Test/box.nif")]);

    let args = |extra: &[&'static str]| -> Vec<String> {
        let mut args: Vec<String> = ["--game", "fo4", "nif", "port-cell-nifs", &work.path("PortCells.esp"), "PortCell", "--base-type", "MISC", "--source-dir"]
            .map(String::from)
            .into();
        args.extend([work.path("src"), "--output-dir".into(), work.path("out"), "--source-game".into(), "fo4".into()]);
        args.extend(extra.iter().map(|s| s.to_string()));
        args
    };
    let run = |extra: &[&'static str]| {
        let owned = args(extra);
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        work.run(&refs)
    };
    let (code, value, stderr) = run(&["--strip-collision", "--jobs", "1"]);
    assert_eq!(code, 0, "{value} {stderr}");
    assert_eq!(value["unique_models"], 1);
    assert_eq!(value["converted"], 1);
    assert_eq!(value["stripped_collision"], 1);
    assert_eq!(value["error_count"], 0);
    assert!(Path::new(&work.path("out/Meshes/Test/box.nif")).is_file());

    let (code, value, stderr) = run(&["--model", "Meshes/Other/none.nif"]);
    assert_eq!(code, 1);
    assert_eq!(value["missing_model_filters"], json!(["other/none.nif"]));
    assert!(stderr.contains("1 model filter(s) did not match placed NIFs"), "{stderr}");
}

fn baseline(dir: &Path, work: &Work, args: &[&str]) -> String {
    let out = Command::new("uv")
        .args(["run", "python", "-m", "cli.main"])
        .args(args)
        .current_dir(dir)
        .env("HOME", work.dir.path().join(".home"))
        .env("USERPROFILE", work.dir.path().join(".home"))
        .output()
        .expect("run baseline");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).replace("\r\n", "\n")
}

#[test]
fn baseline_matches_session_leaves() {
    let Ok(dir) = std::env::var("MK_BASELINE_DIR") else { return };
    let dir = PathBuf::from(dir);
    let Some(work) = Work::new() else { return };
    let path = work.path("cape.nif");
    let rust_session = work.open("cape.nif");
    let baseline_session = {
        let out = baseline(&dir, &work, &["nif", "open", &path]);
        serde_json::from_str::<Value>(out.trim()).unwrap()["session_id"].as_str().unwrap().to_string()
    };
    let steps: [&[&str]; 9] = [
        &["nif", "modify", "@S", "2", r#"{"Name": "Q", "Scale": 2.0}"#],
        &["nif", "inspect", "--session", "@S", "--block", "2"],
        &["nif", "add", "@S", "Bogus"],
        &["nif", "remove", "@S", "3,5"],
        &["nif", "collision", "@S", "--shape-type", "box"],
        &["nif", "inspect", "--session", "@S"],
        &["nif", "rm-collision", "@S"],
        &["nif", "partitions", "@S", "--shape", "130"],
        &["nif", "partitions", "@S", "--shape", "999"],
    ];
    for step in steps {
        let mine: Vec<String> = step.iter().map(|a| a.replace("@S", &rust_session)).collect();
        let theirs: Vec<String> = step.iter().map(|a| a.replace("@S", &baseline_session)).collect();
        let mine_refs: Vec<&str> = mine.iter().map(String::as_str).collect();
        let theirs_refs: Vec<&str> = theirs.iter().map(String::as_str).collect();
        let expected = baseline(&dir, &work, &theirs_refs).replace(&baseline_session, "SID");
        let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
            .args(&mine_refs)
            .env("HOME", work.dir.path().join(".home"))
            .env("USERPROFILE", work.dir.path().join(".home"))
            .output()
            .unwrap();
        let actual = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
            .replace("\r\n", "\n")
            .replace(&rust_session, "SID");
        assert_eq!(actual, expected, "step {step:?}");
    }
}
