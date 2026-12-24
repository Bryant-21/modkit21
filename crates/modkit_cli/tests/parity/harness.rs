//! Replays every CLI case (`$MK_PARITY_DIR/cli/g2/cases.json`) against the built `modkit` and reports stdout, stderr
//! and exit code per group. A group is the case's first subcommand (the first positional argument after the global
//! options); cases without one keep the CLI label. Other test targets reuse this with
//! `#[path = "parity/harness.rs"] mod harness;`.

use parity::json_diff;
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const KNOWN_GAPS: &[(&str, &str)] = &[];

/// Cases never run or compared.
pub const EXCLUDED: &[(&str, &str)] = &[(
    "doctor-json",
    "golden records the Python creation_lib._native module and frozen=false; the Rust doctor reports Rust build info by design",
)];

/// Command-catalog snapshots that still list `esp cell-slice-roots` and the `--worldspace` options of
/// `esp placed-models` / `esp delete-placed-by-base`, which were deleted.
pub const RETIRED_CATALOG_CASES: [&str; 18] = [
    "capabilities-json",
    "capabilities-pretty",
    "capabilities-compact",
    "capabilities-jsonl",
    "capabilities-query",
    "capabilities-count",
    "capabilities-group-by",
    "help-esp",
    "help-esp_cell-slice-roots",
    "help-esp_delete-placed-by-base",
    "help-esp_placed-models",
    "help-search-0",
    "help-search-limit-fields",
    "help-search-offset",
    "help-search-where",
    "help-search-items",
    "help-search-pretty",
    "help-search-output-file",
];

/// Report keys of deleted options, ignored in the goldens that still carry them.
const RETIRED_KEYS: &[(&str, &str)] = &[("esp-placed-models", "worldspace")];

/// Global options that consume the following argument.
const VALUE_OPTIONS: [&str; 10] =
    ["--game", "--format", "--db-dir", "--fields", "--where", "--items", "--limit", "--offset", "--group-by", "--output"];

#[derive(Debug, Default)]
pub struct GroupReport {
    pub group: String,
    pub cases: usize,
    pub pass: usize,
    pub gaps: Vec<String>,
    pub excluded: usize,
    pub failures: Vec<String>,
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

pub fn group_of(case: &Value) -> String {
    let args = strings(&case["args"]);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if VALUE_OPTIONS.contains(&arg.as_str()) {
            rest.next();
        } else if !arg.starts_with('-') {
            return arg.clone();
        }
    }
    case["group"].as_str().unwrap_or_default().to_string()
}

/// `data` subcommands that survived the removal of the creation-data indexes.
const KEPT_DATA: [&str; 3] = ["audit-yaml", "schema", "trace"];

/// Cases of the deleted `index` group and `data` index queries, plus root help, which listed them.
#[allow(dead_code)] // shared with sibling test targets that include this file
pub fn retired_command(case: &Value) -> bool {
    let args = strings(&case["args"]);
    let mut positional = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if VALUE_OPTIONS.contains(&arg.as_str()) {
            rest.next();
        } else if !arg.starts_with('-') {
            positional.push(arg.as_str());
        }
    }
    match positional.as_slice() {
        ["index", ..] => true,
        ["data", rest @ ..] => !rest.first().is_some_and(|sub| KEPT_DATA.contains(sub)),
        [] => args.iter().any(|a| a == "--help"),
        _ => false,
    }
}

fn load_cases(golden: &Path) -> Vec<Value> {
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(golden.join("cases.json")).unwrap()).unwrap();
    spec["cases"].as_array().unwrap().clone()
}

fn golden_dir() -> Option<PathBuf> {
    parity::parity_dir().map(|dir| dir.join("cli").join("g2"))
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

fn run_modkit(args: &[String], cwd: &Path, home: &Path, env: &[(String, String)]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(cwd)
        .env("MOD_ROOT", cwd)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("MODKIT_DB_DIR")
        .env_remove("FO4_DIR")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run modkit");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The work dir (any slash or escape spelling, any drive-letter case) to `{WORK}`.
fn normalize_actual(text: &str, work: &Path) -> String {
    let raw = work.display().to_string();
    let mut text = text.to_string();
    for form in [raw.clone(), raw.replace('\\', "/"), raw.replace('\\', "\\\\")] {
        let re = Regex::new(&format!("(?i){}", regex::escape(&form))).unwrap();
        text = re.replace_all(&text, "{WORK}").into_owned();
    }
    text
}

fn drop_keys(value: &mut Value, keys: &[String]) {
    if let Value::Object(map) = value {
        for key in keys {
            map.shift_remove(key);
        }
        if let Some(meta) = map.get_mut("meta") {
            drop_keys(meta, keys);
        }
    }
}

/// Compares JSON documents (or JSON lines) structurally, so key order and whitespace do not count.
/// Anything else is compared as text.
fn compare(expected: &str, actual: &str, keys: &[String]) -> Vec<String> {
    if let (Ok(mut e), Ok(mut a)) = (serde_json::from_str::<Value>(expected), serde_json::from_str::<Value>(actual)) {
        drop_keys(&mut e, keys);
        drop_keys(&mut a, keys);
        return json_diff(&e, &a);
    }
    let lines = |text: &str| -> Option<Vec<Value>> {
        text.lines().map(|line| serde_json::from_str::<Value>(line).ok()).collect()
    };
    if let (Some(e), Some(a)) = (lines(expected), lines(actual)) {
        if e.len() == a.len() {
            return e
                .into_iter()
                .zip(a)
                .enumerate()
                .flat_map(|(i, (mut e, mut a))| {
                    drop_keys(&mut e, keys);
                    drop_keys(&mut a, keys);
                    json_diff(&e, &a).into_iter().map(move |d| format!("line {i}{d}"))
                })
                .collect();
        }
    }
    let kept = |text: &str| {
        text.lines()
            .filter(|line| !keys.iter().any(|k| line.trim_start().starts_with(&format!("{k} "))))
            .collect::<Vec<_>>()
            .join("\n")
    };
    if kept(expected) == kept(actual) { vec![] } else { vec!["text differs".to_string()] }
}

fn apply_masks(text: &str, masks: &[Regex]) -> String {
    masks.iter().fold(text.to_string(), |acc, re| re.replace_all(&acc, "<MASK>").into_owned())
}

/// Replays one case in a fresh copy of its fixtures. Returns the problems found (empty = match).
fn replay_case(golden: &Path, case: &Value) -> Vec<String> {
    let id = case["id"].as_str().unwrap();
    let mut keys = strings(&case["ignore_keys"]);
    keys.extend(RETIRED_KEYS.iter().filter(|(case, _)| *case == id).map(|(_, key)| key.to_string()));
    let masks: Vec<Regex> = strings(&case["mask"]).iter().map(|m| Regex::new(m).unwrap()).collect();
    let work = tempfile::tempdir().unwrap();
    let home = work.path().join(".home");
    std::fs::create_dir_all(&home).unwrap();
    if case["fixtures"].as_str() == Some("fixtures") {
        copy_dir(&golden.join("fixtures"), work.path());
    }
    if let Some(pre) = case["pre"].as_array() {
        for step in pre {
            run_modkit(&strings(step), work.path(), &home, &[]);
        }
    }
    let env: Vec<(String, String)> = case["env"]
        .as_object()
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect())
        .unwrap_or_default();
    let (code, stdout, stderr) = run_modkit(&strings(&case["args"]), work.path(), &home, &env);

    let mut problems = vec![];
    let expected_code = case["exit_code"].as_i64().unwrap() as i32;
    if code != expected_code {
        problems.push(format!("exit {code} != {expected_code}"));
    }
    let read = |ext: &str| std::fs::read_to_string(golden.join("out").join(format!("{id}.{ext}"))).unwrap();
    for (name, actual, expected) in [("stdout", &stdout, read("stdout")), ("stderr", &stderr, read("stderr"))] {
        // Some goldens were captured through a text-mode pipe that already turned CRLF into LF; only
        // goldens that carry CR bytes prove the recorded line endings, so only those compare them.
        let actual = normalize_actual(actual, work.path());
        let actual = if expected.contains('\r') { actual } else { actual.replace("\r\n", "\n") };
        let eols = |t: &str| (t.matches("\r\n").count(), t.matches('\n').count() - t.matches("\r\n").count());
        if eols(&expected) != eols(&actual) {
            problems.push(format!("{name}: line endings differ (CRLF, LF) {:?} != {:?}", eols(&expected), eols(&actual)));
        }
        let actual = apply_masks(&actual, &masks);
        // the previs-check golden was captured with the Python prog name
        let expected = apply_masks(&expected.replace("python -m cli.main ", "modkit "), &masks);
        for diff in compare(&expected, &actual, &keys) {
            problems.push(format!("{name}: {diff}"));
        }
    }
    problems
}

fn replay_cases(golden: &Path, cases: &[Value]) -> Vec<GroupReport> {
    let mut reports: BTreeMap<String, GroupReport> = BTreeMap::new();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let report = reports.entry(group_of(case)).or_default();
        report.cases += 1;
        if let Some((_, reason)) = EXCLUDED.iter().find(|(gap, _)| *gap == id) {
            report.excluded += 1;
            eprintln!("excluded {id}: {reason}");
            continue;
        }
        if RETIRED_CATALOG_CASES.contains(&id) {
            report.excluded += 1;
            eprintln!("excluded {id}: catalog snapshot predates the full-plugin-only cut");
            continue;
        }
        if retired_command(case) {
            report.excluded += 1;
            eprintln!("excluded {id}: command removed with the creation-data indexes");
            continue;
        }
        let problems = replay_case(golden, case);
        let gap = KNOWN_GAPS.iter().find(|(gap, _)| *gap == id);
        match (problems.is_empty(), gap) {
            (true, _) => report.pass += 1,
            (false, Some(_)) => report.gaps.push(id.to_string()),
            (false, None) => report.failures.push(format!("{id}: {}", problems.join("; "))),
        }
    }
    reports
        .into_iter()
        .map(|(group, report)| GroupReport { group, ..report })
        .collect()
}

/// Replays every CLI case of one group. Empty (no cases) when `MK_PARITY_DIR` is unset.
#[allow(dead_code)] // shared with sibling test targets that include this file
pub fn replay_group(name: &str) -> GroupReport {
    let Some(golden) = golden_dir() else {
        return GroupReport { group: name.to_string(), ..Default::default() };
    };
    let cases: Vec<Value> = load_cases(&golden).into_iter().filter(|c| group_of(c) == name).collect();
    replay_cases(&golden, &cases).into_iter().find(|r| r.group == name).unwrap_or(GroupReport {
        group: name.to_string(),
        ..Default::default()
    })
}

/// Replays every CLI case, grouped. Empty when `MK_PARITY_DIR` is unset.
pub fn replay_all() -> Vec<GroupReport> {
    let Some(golden) = golden_dir() else {
        return vec![];
    };
    let mut reports = replay_cases(&golden, &load_cases(&golden));
    reports.extend(replay_re());
    reports
}

/// The `re` goldens (`$MK_PARITY_DIR/k3/re`, same layout as the CLI goldens, cases carry their own env). Empty when absent.
#[allow(dead_code)] // shared with sibling test targets that include this file
pub fn replay_re() -> Vec<GroupReport> {
    let Some(dir) = parity::parity_dir().map(|dir| dir.join("k3").join("re")).filter(|d| d.join("cases.json").is_file())
    else {
        return vec![];
    };
    replay_cases(&dir, &load_cases(&dir))
}

pub fn print_table(reports: &[GroupReport], allowlist: &[&str]) {
    eprintln!("{:<14} {:>6} {:>6} {:>5} {:>8} {:>6}  {}", "group", "cases", "pass", "fail", "gap", "excl", "asserted");
    for r in reports {
        let asserted = if allowlist.contains(&r.group.as_str()) { "yes" } else { "no" };
        eprintln!(
            "{:<14} {:>6} {:>6} {:>5} {:>8} {:>6}  {}",
            r.group,
            r.cases,
            r.pass,
            r.failures.len(),
            r.gaps.len(),
            r.excluded,
            asserted
        );
    }
    let total: usize = reports.iter().map(|r| r.cases).sum();
    let pass: usize = reports.iter().map(|r| r.pass).sum();
    let fail: usize = reports.iter().map(|r| r.failures.len()).sum();
    eprintln!("total: {total} cases, {pass} pass, {fail} fail");
}
