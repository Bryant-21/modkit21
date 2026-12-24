//! `esp quest-papyrus`, `esp quest-status`, `esp cell-collision` and `behavior report` replay the goldens in
//! `$MK_PARITY_DIR/c9d`. Skipped unless `MK_PARITY_DIR` is set. Paths compare with `/` separators and the fixture
//! directory masked as `{F}`; file timestamps (`mtime_ns`) are dropped.

use parity::{json_diff, skip_unless_parity};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn normalize(value: &Value, fixtures: &str) -> Value {
    match value {
        Value::Object(map) => Value::Object(map.iter().filter(|(k, _)| *k != "mtime_ns").map(|(k, v)| (k.clone(), normalize(v, fixtures))).collect()),
        Value::Array(items) => Value::Array(items.iter().map(|v| normalize(v, fixtures)).collect()),
        Value::String(text) => Value::String(text.replace('\\', "/").replace(fixtures, "{F}")),
        other => other.clone(),
    }
}

#[test]
fn inspection_matches_baseline() {
    skip_unless_parity!();
    let base: PathBuf = parity::parity_dir().expect("parity dir").join("c9d");
    let fixtures = std::fs::canonicalize(base.join("fixtures")).expect("c9d fixtures");
    let fixtures = fixtures.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(base.join("cases.json")).unwrap()).unwrap();
    let mut failures = vec![];
    for case in spec["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let args: Vec<String> = case["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().replace("{F}", &fixtures.replace(r"\", "/"))).collect();
        let out = Command::new(env!("CARGO_BIN_EXE_modkit")).args(&args).output().expect("run modkit");
        let code = out.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let text = if stdout.trim().is_empty() { String::from_utf8_lossy(&out.stderr).into_owned() } else { stdout };
        let actual = serde_json::from_str::<Value>(&text).map(|v| normalize(&v, &fixtures.replace('\\', "/"))).unwrap_or_else(|_| serde_json::json!({"raw": text}));
        if code != case["exit"].as_i64().unwrap() as i32 {
            failures.push(format!("{id}: exit {code}, expected {}", case["exit"]));
            continue;
        }
        let problems = json_diff(&case["golden"], &actual);
        if !problems.is_empty() {
            failures.push(format!("{id}: {}", problems.into_iter().take(5).collect::<Vec<_>>().join("; ")));
        }
    }
    assert!(failures.is_empty(), "inspection parity failures:\n{}", failures.join("\n"));
}
