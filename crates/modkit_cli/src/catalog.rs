//! Command metadata captured from the Click command tree (`data/help.json`, `data/capabilities.json`).
//! `--help`, `capabilities` and `help search` are served from it, so their text and ordering match for every command.

use serde_json::Value;
use std::sync::OnceLock;

struct HelpEntry {
    path: Vec<String>,
    group: bool,
    help: String,
}

fn help_entries() -> &'static [HelpEntry] {
    static ENTRIES: OnceLock<Vec<HelpEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let raw: Vec<Value> = serde_json::from_str(include_str!("../data/help.json")).expect("data/help.json");
        raw.iter()
            .map(|e| HelpEntry {
                path: e["path"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect(),
                group: e["group"].as_bool().unwrap(),
                help: e["help"].as_str().unwrap().to_string(),
            })
            .filter(|e| cfg!(feature = "re") || e.path != ["re"])
            .map(|mut e| {
                if !cfg!(feature = "re") && e.path.is_empty() {
                    e.help = e.help.split_inclusive('\n').filter(|line| !line.starts_with("  re ")).collect();
                }
                e
            })
            .collect()
    })
}

/// Click's `--help` text for a command path (empty path is the root), without the trailing newline.
pub fn help_text(path: &[String]) -> Option<&'static str> {
    help_entries().iter().find(|e| e.path == path).map(|e| e.help.trim_end_matches('\n'))
}

pub fn is_group(path: &[String]) -> bool {
    help_entries().iter().any(|e| e.path == path && e.group)
}

pub fn has_child(path: &[String], name: &str) -> bool {
    help_entries().iter().any(|e| e.path.len() == path.len() + 1 && e.path.starts_with(path) && e.path[path.len()] == name)
}

pub fn capabilities_data() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut data: Value = serde_json::from_str(include_str!("../data/capabilities.json")).expect("data/capabilities.json");
        if !cfg!(feature = "re") {
            data["commands"].as_array_mut().expect("commands").retain(|c| c["command"] != "modkit re");
        }
        data
    })
}

pub fn command_catalog() -> &'static [Value] {
    capabilities_data()["commands"].as_array().expect("commands")
}
