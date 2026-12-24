use std::fs;
use std::path::{Path, PathBuf};

use mk_core::py_json::{dumps_indent2, py_str};
use serde_json::{Map, Value};

pub type Entry = Map<String, Value>;

pub fn mod_version_path(mod_dir: &Path) -> PathBuf {
    mod_dir.join(".version")
}

pub fn read_mod_version(mod_dir: &Path) -> String {
    fs::read_to_string(mod_version_path(mod_dir)).map(|v| v.trim().to_string()).unwrap_or_default()
}

pub fn write_mod_version(mod_dir: &Path, version: &str) -> std::io::Result<()> {
    fs::write(mod_version_path(mod_dir), crate::text_mode(&format!("{}\n", version.trim())))
}

pub fn release_history_path(release_dir: &Path) -> PathBuf {
    release_dir.join("release_history.json")
}

/// The object entries of the history list, newest first; anything unreadable gives `[]`.
pub fn read_release_history(release_dir: &Path) -> Vec<Entry> {
    let Ok(text) = fs::read_to_string(release_history_path(release_dir)) else { return Vec::new() };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(items)) => items.into_iter().filter_map(|item| item.as_object().cloned()).collect(),
        _ => Vec::new(),
    }
}

fn get(entry: &Entry, key: &str, default: &str) -> String {
    entry.get(key).map_or_else(|| default.to_string(), py_str)
}

fn truthy(entry: &Entry, key: &str) -> bool {
    match entry.get(key) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Bool(true)) => true,
    }
}

fn version_or_unversioned(entry: &Entry) -> String {
    if truthy(entry, "version") { get(entry, "version", "") } else { "unversioned".into() }
}

fn items(entry: &Entry, key: &str) -> Vec<String> {
    entry
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| py_str(v).trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// Splits on every Unicode line boundary (`\r`, `\x0b`, `\u{2028}`, ...), not only `\n` and `\r\n`.
fn splitlines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let Some(at) = rest.find(['\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}'])
        else {
            out.push(rest);
            break;
        };
        out.push(&rest[..at]);
        let skip = if rest[at..].starts_with("\r\n") { 2 } else { rest[at..].chars().next().map_or(1, char::len_utf8) };
        rest = &rest[at + skip..];
    }
    out
}

pub fn latest_tracked_version(release_dir: &Path) -> String {
    read_release_history(release_dir)
        .iter()
        .map(|entry| get(entry, "version", "").trim().to_string())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

/// Letters, digits, `-`, `_` and `.` survive; anything else becomes `_`; outer `.`/`_` are stripped.
pub fn sanitize_release_token(value: &str) -> String {
    let cleaned: String = value
        .trim()
        .chars()
        .map(|ch| if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') { ch } else { '_' })
        .collect();
    let stripped = cleaned.trim_matches(['.', '_']);
    if stripped.is_empty() { "release".into() } else { stripped.into() }
}

pub fn render_release_notes(entry: &Entry) -> String {
    let mut lines = vec![
        format!("# {} Release Notes", get(entry, "mod", "Mod")),
        String::new(),
        format!("- Version: {}", version_or_unversioned(entry)),
        format!("- Released: {}", get(entry, "released_at", "")),
        format!("- Game: {}", get(entry, "game", "")),
    ];
    let previous = get(entry, "previous_version", "").trim().to_string();
    if !previous.is_empty() {
        lines.push(format!("- Previous Version: {previous}"));
    }
    if truthy(entry, "plugin") {
        lines.push(format!("- Plugin: {}", get(entry, "plugin", "")));
    }
    if truthy(entry, "git_commit") {
        lines.push(format!("- Git Commit: {}", get(entry, "git_commit", "")));
    }
    lines.extend(["".into(), "## Package Options".into()]);
    let options = items(entry, "options");
    if options.is_empty() {
        lines.push("- Default packaging".into());
    }
    lines.extend(options.iter().map(|opt| format!("- {opt}")));
    lines.extend(["".into(), "## Included Files".into()]);
    let artifacts = items(entry, "artifacts");
    if artifacts.is_empty() {
        lines.push("- No packaged artifacts recorded".into());
    }
    lines.extend(artifacts.iter().map(|name| format!("- {name}")));
    lines.extend(["".into(), "## Notes".into()]);
    let notes = get(entry, "notes", "").trim().to_string();
    if notes.is_empty() {
        lines.push("No release notes entered.".into());
    }
    lines.extend(splitlines(&notes).into_iter().map(str::to_string));
    lines.push(String::new());
    lines.join("\n")
}

pub fn render_changelog(entries: &[Entry]) -> String {
    let mut lines = vec!["# Changelog".to_string(), String::new()];
    if entries.is_empty() {
        lines.extend(["No releases recorded.".into(), String::new()]);
        return lines.join("\n");
    }
    for entry in entries {
        lines.extend([format!("## {} ({})", version_or_unversioned(entry), get(entry, "released_at", "")), String::new()]);
        let previous = get(entry, "previous_version", "").trim().to_string();
        if !previous.is_empty() {
            lines.push(format!("- Changes since `{previous}`"));
        }
        let notes = get(entry, "notes", "").trim().to_string();
        if notes.is_empty() {
            lines.push("- No release notes entered.".into());
        }
        lines.extend(splitlines(&notes).into_iter().map(str::to_string));
        if truthy(entry, "git_commit") {
            lines.push(format!("- Git commit: `{}`", get(entry, "git_commit", "")));
        }
        lines.push(String::new());
    }
    lines.join("\n")
}

/// Prepends `entry` (or replaces the newest when version, notes and commit match), then rewrites the history
/// JSON and `CHANGELOG.md`.
pub fn update_release_history(release_dir: &Path, entry: Entry) -> std::io::Result<Vec<Entry>> {
    let mut history = read_release_history(release_dir);
    let same_as_latest = history.first().is_some_and(|latest| {
        !latest.is_empty()
            && ["version", "notes", "git_commit"].iter().all(|k| get(latest, k, "").trim() == get(&entry, k, "").trim())
    });
    if same_as_latest {
        history[0] = entry;
    } else {
        history.insert(0, entry);
    }
    let json = Value::Array(history.iter().cloned().map(Value::Object).collect());
    fs::write(release_history_path(release_dir), crate::text_mode(&format!("{}\n", dumps_indent2(&json))))?;
    fs::write(release_dir.join("CHANGELOG.md"), crate::text_mode(&render_changelog(&history)))?;
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::golden;
    use serde_json::json;

    fn entry(value: Value) -> Entry {
        value.as_object().unwrap().clone()
    }

    fn crlf(v: &Value) -> String {
        v.as_str().unwrap().to_string()
    }

    #[test]
    fn matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("release_metadata");
        let tmp = tempfile::tempdir().unwrap();
        let module = tmp.path().join("ModA");
        fs::create_dir_all(&module).unwrap();
        assert_eq!(read_mod_version(&module), g["version_missing"]);
        write_mod_version(&module, "  1.2.3 ").unwrap();
        assert_eq!(fs::read_to_string(module.join(".version")).unwrap(), crlf(&g["version_file"]));
        assert_eq!(read_mod_version(&module), g["version_read"]);

        let rel = tmp.path().join("release");
        fs::create_dir_all(&rel).unwrap();
        let hist = |dir: &Path| json!(read_release_history(dir));
        assert_eq!(hist(&rel), g["history_missing"]);
        assert_eq!(latest_tracked_version(&rel), g["latest_missing"]);
        for (text, key) in [(r#"{"not": "a list"}"#, "history_not_list"), ("{bad json", "history_bad_json"), (r#"[1, {"version": "9"}, "x"]"#, "history_mixed")] {
            fs::write(rel.join("release_history.json"), text).unwrap();
            assert_eq!(hist(&rel), g[key], "{key}");
        }
        fs::remove_file(rel.join("release_history.json")).unwrap();

        let e1 = json!({"mod": "ModA", "version": "1.0.0", "released_at": "2026-10-01 10:00", "game": "fo4",
            "plugin": "ModA.esp", "git_commit": "abc123", "options": ["Xbox", " ", "PC 2048"],
            "artifacts": ["ModA.zip", "ModA - Main.ba2", ""], "notes": "First line\nSecond line", "previous_version": ""});
        let e2 = json!({"mod": "ModA", "version": "1.1.0", "released_at": "2026-10-02 11:00", "game": "fo4",
            "plugin": "", "git_commit": "", "options": [], "artifacts": [], "notes": "", "previous_version": "1.0.0"});
        let e3 = json!({"mod": "ModA", "version": "", "released_at": "2026-10-03", "game": "fo4"});
        let read = |name: &str| fs::read_to_string(rel.join(name)).unwrap();
        for (e, key) in [(&e1, "update_1"), (&e2, "update_2")] {
            let h = update_release_history(&rel, entry(e.clone())).unwrap();
            assert_eq!(json!(h), g[key]["history"], "{key}");
            assert_eq!(read("release_history.json"), crlf(&g[key]["json"]), "{key}");
            assert_eq!(read("CHANGELOG.md"), crlf(&g[key]["changelog"]), "{key}");
        }
        let mut e2b = e2.clone();
        e2b["released_at"] = json!("2026-10-02 12:30");
        e2b["options"] = json!(["Changed"]);
        let h = update_release_history(&rel, entry(e2b)).unwrap();
        assert_eq!(json!(h), g["update_same_as_latest_replaces"]["history"]);
        assert_eq!(read("release_history.json"), crlf(&g["update_same_as_latest_replaces"]["json"]));
        let h = update_release_history(&rel, entry(e3.clone())).unwrap();
        assert_eq!(json!(h), g["update_3_unversioned"]["history"]);
        assert_eq!(read("CHANGELOG.md"), crlf(&g["update_3_unversioned"]["changelog"]));
        assert_eq!(latest_tracked_version(&rel), g["latest_tracked_version"]);

        assert_eq!(render_changelog(&[]), g["changelog_empty"]);
        assert_eq!(render_release_notes(&entry(e1)), g["notes_full"]);
        assert_eq!(render_release_notes(&entry(e2)), g["notes_minimal"]);
        assert_eq!(render_release_notes(&Entry::new()), g["notes_empty_entry"]);
        assert_eq!(render_release_notes(&entry(e3)), g["notes_unversioned"]);
        for (token, expected) in g["tokens"].as_object().unwrap() {
            assert_eq!(sanitize_release_token(token), *expected, "{token:?}");
        }
    }
}
