//! `ck previs | animdata | dialogue` replay the goldens in `$MK_PARITY_DIR/k3/gaps_b` (captured by
//! `tools/parity/capture_cli_k3_gaps_b.py`). CreationKit.exe is a fake that writes the files the real one would, so
//! the real CK and the game are never launched. Skipped unless `MK_PARITY_DIR` is set.

use parity::skip_unless_parity;
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const SKIP_DIRS: [&str; 3] = [".home", ".git", "__pycache__"];

fn modkit(args: &[String], work: &Path, env: &[(String, String)]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_modkit"));
    command
        .args(args)
        .current_dir(work)
        .env("MOD_ROOT", work)
        .env("HOME", work.join(".home"))
        .env("USERPROFILE", work.join(".home"))
        .env_remove("FO4_DIR")
        .env_remove("FO76_DIR")
        .env_remove("FAKE_CK_NOOUT")
        .env_remove("FAKE_CK_BADPLUGIN")
        .stdin(std::process::Stdio::null());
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

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn manifest(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap();
            if rel.components().any(|c| SKIP_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref())) {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else if rel != Path::new(".env") {
                out.insert(rel.to_string_lossy().replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn normalize(text: &str, work: &Path) -> String {
    let raw = work.display().to_string();
    let mut text = text.replace("\r\n", "\n");
    for form in [raw.clone(), raw.replace('\\', "/"), raw.replace('\\', "\\\\")] {
        let re = Regex::new(&format!("(?i){}", regex::escape(&form))).unwrap();
        text = re.replace_all(&text, "{WORK}").into_owned();
    }
    text
}

fn same(expected: &str, actual: &str) -> bool {
    match (serde_json::from_str::<Value>(expected), serde_json::from_str::<Value>(actual)) {
        (Ok(e), Ok(a)) => e == a,
        _ => expected == actual,
    }
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

fn run_case(golden: &Path, case: &Value, scratch: &Path) -> Vec<String> {
    let id = case["id"].as_str().unwrap();
    let work = scratch.join(id).join("W");
    copy_dir(&golden.join("fixtures").join("base"), &work);
    let overlay = case["overlay"].as_str().unwrap();
    if overlay != "base" {
        copy_dir(&golden.join("fixtures").join(overlay), &work);
    }
    std::fs::create_dir_all(work.join(".home")).unwrap();
    let env: Vec<(String, String)> = case["env"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().replace("{WORK}", &work.to_string_lossy()))).collect())
        .unwrap_or_default();
    let before = manifest(&work);
    let (code, stdout, stderr) = modkit(&strings(&case["args"]), &work, &env);
    let after = manifest(&work);

    let mut problems = vec![];
    if code != case["exit_code"].as_i64().unwrap() as i32 {
        problems.push(format!("exit {code} != {}", case["exit_code"]));
    }
    for (stream, actual) in [("stdout", stdout), ("stderr", stderr)] {
        let expected = String::from_utf8_lossy(&std::fs::read(golden.join("out").join(format!("{id}.{stream}"))).unwrap()).into_owned();
        let actual = normalize(&actual, &work);
        if !same(&expected, &actual) {
            problems.push(format!("{stream} differs\n--- expected\n{expected}\n--- actual\n{actual}"));
        }
    }
    let written: Vec<String> = after.iter().filter(|(rel, data)| before.get(*rel) != Some(*data)).map(|(rel, _)| rel.clone()).collect();
    let expected_files = strings(&case["files_written"]);
    if written != expected_files {
        problems.push(format!("files written {written:?} != {expected_files:?}"));
    }
    for rel in &expected_files {
        let Some(bytes) = after.get(rel) else { continue };
        let expected = std::fs::read(golden.join("files").join(id).join(rel)).unwrap();
        // The packed BA2 body differs on every run (two captures differ); only its size is stable.
        let unstable = rel.ends_with(".ba2");
        if (unstable && expected.len() != bytes.len()) || (!unstable && &expected != bytes) {
            problems.push(format!("file {rel}: {} bytes != golden {}", bytes.len(), expected.len()));
        }
    }
    problems
}

fn golden_dir() -> Option<PathBuf> {
    parity::parity_dir().map(|dir| dir.join("k3").join("gaps_b"))
}

#[test]
fn previs_animdata_dialogue_commands_match_baseline_goldens() {
    skip_unless_parity!();
    let golden = golden_dir().expect("parity dir");
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(golden.join("cases.json")).unwrap()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut failures = vec![];
    let cases = spec["cases"].as_array().unwrap();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let problems = run_case(&golden, case, scratch.path());
        if problems.is_empty() {
            eprintln!("PASS {id}");
        } else {
            eprintln!("FAIL {id}");
            failures.push(format!("{id}: {}", problems.join("; ")));
        }
    }
    eprintln!("{} case(s)", cases.len());
    assert!(failures.is_empty(), "previs/animdata/dialogue golden failures:\n{}", failures.join("\n\n"));
}
