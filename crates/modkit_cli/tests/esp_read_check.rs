//! Parity for the `modkit esp` read and check subcommands: replays the CLI `esp` cases of
//! those subcommands (and their `--help`) against the built `modkit`. Skipped unless
//! `MK_PARITY_DIR` is set. The other `esp` cases belong to the write and inspection packages.

#[path = "parity/harness.rs"]
#[allow(dead_code)] // the shared harness serves other test targets too
mod harness;

use parity::skip_unless_parity;
use serde_json::Value;

const LEAVES: [&str; 16] = [
    "inspect",
    "list-records",
    "cell-children",
    "quest-dialogue",
    "collect-assets",
    "search",
    "get-record",
    "get-records",
    "diff",
    "header",
    "count",
    "masters list",
    "audit-topology",
    "audit-fnv-quests",
    "check-errors",
    "check-runtime-hazards",
];

/// Ids of the CLI `esp` cases whose subcommand is one of [`LEAVES`].
fn owned_case_ids(golden: &std::path::Path) -> Vec<String> {
    let spec: Value =
        serde_json::from_str(&std::fs::read_to_string(golden.join("cli/g2/cases.json")).unwrap()).unwrap();
    spec["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| harness::group_of(case) == "esp")
        .filter(|case| {
            let args: Vec<&str> = case["args"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            let after: Vec<&str> = args.iter().skip_while(|a| **a != "esp").skip(1).copied().collect();
            let leaf = match after.as_slice() {
                ["masters", "list", ..] => "masters list".to_string(),
                [first, ..] => (*first).to_string(),
                [] => String::new(),
            };
            LEAVES.contains(&leaf.as_str())
        })
        .map(|case| case["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn esp_read_and_check_commands_match_baseline_goldens() {
    skip_unless_parity!();
    let golden = parity::parity_dir().expect("MK_PARITY_DIR");
    let owned = owned_case_ids(&golden);
    assert!(!owned.is_empty(), "no esp read/check cases found in the goldens");
    let report = harness::replay_group("esp");
    let failures: Vec<&String> = report
        .failures
        .iter()
        .filter(|failure| owned.iter().any(|id| failure.starts_with(&format!("{id}: "))))
        .collect();
    eprintln!("esp read/check: {} cases owned, {} failing", owned.len(), failures.len());
    assert!(failures.is_empty(), "esp read/check parity failures:\n{}", failures.iter().map(|f| f.as_str()).collect::<Vec<_>>().join("\n"));
}
