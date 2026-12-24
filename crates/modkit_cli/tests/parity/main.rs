//! CLI parity: replays the CLI goldens (`$MK_PARITY_DIR/cli/g2`) against
//! the built `modkit` and asserts only the groups in `ALLOWLIST`. Other groups are printed as a table.

mod harness;

use parity::skip_unless_parity;
use serde_json::Value;

/// Groups whose cases must all match the goldens.
const ALLOWLIST: &[&str] = &[
    "help", "capabilities", "version", "doctor", "data", "swf", "havok", "anim", "previs", "world", "archive",
    "texture", "material", "build", "mod", "ck", "git", "setup", "manager", "esp", "nif", "re", "cloth", "behavior",
];

fn modkit(args: &[&str]) -> (i32, String, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_modkit")).args(args).output().expect("run modkit");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn allowlisted_groups_match_baseline() {
    skip_unless_parity!();
    let reports = harness::replay_all();
    harness::print_table(&reports, ALLOWLIST);
    let failing: Vec<String> = reports
        .iter()
        .filter(|r| ALLOWLIST.contains(&r.group.as_str()))
        .flat_map(|r| r.failures.iter().map(|f| format!("[{}] {f}", r.group)))
        .collect();
    assert!(failing.is_empty(), "parity failures in allowlisted groups:\n{}", failing.join("\n"));
}

#[test]
fn global_options_must_precede_subcommand() {
    let (code, stdout, _) = modkit(&["--format", "table", "--limit", "1", "version"]);
    assert_eq!(code, 0);
    assert!(stdout.starts_with("modkit "), "{stdout}");
}

#[test]
fn query_options_shape_capabilities_output() {
    let args = ["--fields", "command", "--limit", "2", "--where", "group=true", "capabilities"];
    let (code, stdout, _) = modkit(&args);
    assert_eq!(code, 0);
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["meta"]["returned"], 2);
    assert_eq!(value["meta"]["items"], "commands");
    assert_eq!(value["data"][0].as_object().unwrap().keys().collect::<Vec<_>>(), ["command"]);
}
