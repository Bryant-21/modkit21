//! Replays the CLI `esp` goldens for the write subcommands against the built `modkit`.
//! Each case copies `g2/fixtures` into a fresh work dir, runs there with `MOD_ROOT` and an isolated home, then
//! compares exit code, stdout, stderr and every file the golden run wrote. Skipped unless `MK_PARITY_DIR` is set.

#[path = "parity/harness.rs"]
#[allow(dead_code)] // the shared harness serves other test targets too
mod harness;

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const WRITE_COMMANDS: [&str; 32] = [
    "set-record", "delete-record", "copy-record", "copy", "merge", "set-field", "remove-formid-subrecord",
    "repair-term-marker-parameters", "delete-matching", "delete-placed-by-base", "delete-cell-children",
    "strip-record-subrecords", "retain-race-subgraphs", "disable-quest-autostart", "strip-distant-lod",
    "strip-empty-refr-xrgd", "strip-cell-achr-pose", "rename", "clean", "compact-esl", "masters-add",
    "masters-remove", "masters-reorder", "export", "export-authoring", "import", "build-authoring", "build",
    "new", "build-mod", "inspect-mod", "import-mod",
];

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// `esp <leaf>` written as `masters-add` for the masters group; `None` for non-esp or option-only calls.
fn esp_leaf(args: &[String]) -> Option<String> {
    let mut rest = args.iter().skip_while(|a| *a != "esp").skip(1).peekable();
    while let Some(arg) = rest.peek() {
        if arg.as_str() == "--game" {
            rest.next();
            rest.next();
        } else if arg.starts_with('-') {
            rest.next();
        } else {
            break;
        }
    }
    let first = rest.next()?;
    if first == "masters" { rest.next().map(|sub| format!("masters-{sub}")) } else { Some(first.clone()) }
}

fn spellings(work: &Path) -> Vec<String> {
    let mut paths = vec![work.to_string_lossy().into_owned()];
    if let Ok(real) = work.canonicalize() {
        paths.push(real.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    }
    paths.into_iter().flat_map(|p| [p.replace('\\', "\\\\"), p.replace('\\', "/"), p]).collect()
}

fn normalize(text: &str, work: &[String]) -> String {
    let mut text = text.replace("\r\n", "\n");
    for spelling in work {
        text = text.replace(spelling.as_str(), "{WORK}");
    }
    text
}

fn first_diff(expected: &str, actual: &str) -> String {
    let (mut e, mut a) = (expected.lines(), actual.lines());
    for n in 1.. {
        match (e.next(), a.next()) {
            (None, None) => return "no line differs".into(),
            (x, y) if x != y => return format!("line {n}: expected {:?} got {:?}", x.unwrap_or("<eof>"), y.unwrap_or("<eof>")),
            _ => {}
        }
    }
    unreachable!()
}

/// Goldens that recorded a failure ("failed to remove record"); the record is removed instead.
const INTENDED_DELETE_FIXES: [&str; 3] = ["esp-delete-record", "esp-delete-record-referenced", "esp-delete-record-cascade"];

fn modkit_in(work: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .args(args)
        .current_dir(work)
        .env("MOD_ROOT", work)
        .env("HOME", work.join(".home"))
        .env("USERPROFILE", work.join(".home"))
        .output()
        .expect("run modkit");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

fn check_intended_delete(case: &Value, work: &Path, code: i32, stdout: &str) -> Vec<String> {
    let args: Vec<&str> = case["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    let record = args[3];
    let cascade = args.contains(&"--cascade");
    let mut problems = vec![];
    if code != 0 {
        problems.push(format!("exit {code} != 0"));
    }
    let Ok(result) = serde_json::from_str::<Value>(stdout) else { return vec![format!("stdout not JSON: {stdout}")] };
    if result["deleted"] != record || result["dry_run"] != false || result["output"] != "a.esp" || result["plugin"] != "a.esp" {
        problems.push(format!("unexpected success payload: {result}"));
    }
    if cascade && result["cascade"].is_null() {
        problems.push("cascade summary missing".into());
    }
    let (_, after) = modkit_in(work, &["esp", "delete-matching", "a.esp", "--match", record, "--dry-run"]);
    if serde_json::from_str::<Value>(&after).map_or(true, |v| v["matched"] != 0) {
        problems.push(format!("record still present: {after}"));
    }
    problems
}

fn run_case(parity: &Path, case: &Value, scratch: &Path) -> Vec<String> {
    let id = case["id"].as_str().unwrap();
    let args: Vec<String> = case["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    let work = scratch.join(id);
    copy_tree(&parity.join("fixtures"), &work);
    std::fs::write(work.join(".env"), "MOD_PREFIX=\"B21\"\nDEFAULT_GAME=\"fo4\"\n").unwrap();
    std::fs::create_dir_all(work.join(".home")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .args(&args)
        .current_dir(&work)
        .env("MOD_ROOT", &work)
        .env("HOME", work.join(".home"))
        .env("USERPROFILE", work.join(".home"))
        .env_remove("FO4_DIR")
        .env_remove("MODKIT_DB_DIR")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run modkit");
    if INTENDED_DELETE_FIXES.contains(&id) {
        return check_intended_delete(case, &work, out.status.code().unwrap_or(-1), &String::from_utf8_lossy(&out.stdout));
    }
    let names = spellings(&work);
    let mut problems = vec![];
    let code = out.status.code().unwrap_or(-1);
    if i64::from(code) != case["exit_code"].as_i64().unwrap() {
        problems.push(format!("exit {code} != {}", case["exit_code"]));
    }
    for (stream, bytes) in [("stdout", &out.stdout), ("stderr", &out.stderr)] {
        let golden = std::fs::read(parity.join("out").join(format!("{id}.{stream}"))).unwrap();
        let expected = String::from_utf8_lossy(&golden).replace("\r\n", "\n");
        let actual = normalize(&String::from_utf8_lossy(bytes), &names);
        if expected != actual {
            problems.push(format!("{stream}: {}", first_diff(&expected, &actual)));
        }
    }
    let unstable: Vec<&str> =
        case["unstable_files"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if let Some(files) = case["files_written"].as_object() {
        for rel in files.keys() {
            let actual: PathBuf = work.join(rel);
            let Ok(bytes) = std::fs::read(&actual) else {
                problems.push(format!("file {rel} not written"));
                continue;
            };
            if unstable.contains(&rel.as_str()) {
                continue;
            }
            let golden = std::fs::read(parity.join("files").join(id).join(rel)).unwrap();
            if golden != bytes {
                problems.push(format!("file {rel}: {} bytes != golden {}", bytes.len(), golden.len()));
            }
        }
    }
    problems
}

#[test]
fn esp_write_commands_match_baseline_goldens() {
    let Some(parity) = std::env::var_os("MK_PARITY_DIR").map(|d| PathBuf::from(d).join("cli").join("g2")) else {
        eprintln!("MK_PARITY_DIR not set; skipping");
        return;
    };
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(parity.join("cases.json")).unwrap()).unwrap();
    let cases: Vec<&Value> = spec["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| {
            let args: Vec<String> = c["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
            esp_leaf(&args).is_some_and(|leaf| WRITE_COMMANDS.contains(&leaf.as_str()))
                && !harness::RETIRED_CATALOG_CASES.contains(&c["id"].as_str().unwrap())
        })
        .collect();
    assert!(!cases.is_empty(), "no esp write cases in the goldens");
    let scratch = tempfile::tempdir().unwrap();
    let mut failures = vec![];
    for case in &cases {
        let problems = run_case(&parity, case, scratch.path());
        let id = case["id"].as_str().unwrap();
        if problems.is_empty() {
            eprintln!("PASS {id}");
        } else {
            eprintln!("FAIL {id}: {}", problems.join("; "));
            failures.push(format!("{id}: {}", problems.join("; ")));
        }
    }
    eprintln!("{} esp write cases, {} failed", cases.len(), failures.len());
    assert!(failures.is_empty(), "esp write golden failures:\n{}", failures.join("\n"));
}
