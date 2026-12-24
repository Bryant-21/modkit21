//! Only the `flags` lines and the renamed keys change; indentation and line endings elsewhere are left alone.

use std::fs;
use std::path::{Path, PathBuf};

use mk_build::yaml_edit::{HeaderFlags, replace_header_flags};
use serde_json::Value;

pub const HEADER_FLAG_MASTER: u64 = 0x0000_0001;
pub const HEADER_FLAG_LOCALIZED: u64 = 0x0000_0080;
pub const HEADER_FLAG_LIGHT: u64 = 0x0000_0200;
pub const MASTER: &str = "MasterFile";
pub const LOCALIZED: &str = "Localized";
pub const LIGHT: &str = "LightPlugin";
pub const HEADER_FLAG_SYMBOLS: [(&str, u64); 3] =
    [(MASTER, HEADER_FLAG_MASTER), (LOCALIZED, HEADER_FLAG_LOCALIZED), (LIGHT, HEADER_FLAG_LIGHT)];

fn name_bit(name: &str) -> Option<u64> {
    HEADER_FLAG_SYMBOLS.iter().find(|(n, _)| *n == name).map(|(_, bit)| *bit)
}

/// Accepts names, ints, hex strings, lists of those, and `{raw: ..}` / `{flags: ..}` mappings.
pub fn header_flag_bits(flags: &Value) -> Result<u64, String> {
    match flags {
        Value::Array(items) => items.iter().try_fold(0, |bits, item| Ok(bits | header_flag_bits(item)?)),
        Value::Object(map) => header_flag_bits(map.get("raw").or_else(|| map.get("flags")).unwrap_or(&Value::Null)),
        Value::Number(n) => n.as_u64().ok_or_else(|| format!("invalid flags value {n}")),
        Value::Null => Ok(0),
        Value::Bool(b) => Ok(*b as u64),
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return Ok(0);
            }
            name_bit(text).map_or_else(
                || u64::from_str_radix(text, 16).map_err(|_| format!("invalid flags value {text:?}")),
                Ok,
            )
        }
    }
}

fn plugin_yaml(mod_dir: &Path) -> PathBuf {
    mod_dir.join("yaml").join("plugin.yaml")
}

fn read_doc(path: &Path) -> Result<(String, Value), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc = serde_saphyr::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((text, doc))
}

fn header_flags(doc: &Value) -> &Value {
    doc.get("header").and_then(|h| h.get("flags")).unwrap_or(&Value::Null)
}

pub fn has_header_flag(mod_dir: &Path, bit: u64) -> bool {
    read_doc(&plugin_yaml(mod_dir))
        .ok()
        .filter(|(_, doc)| doc.is_object())
        .and_then(|(_, doc)| header_flag_bits(header_flags(&doc)).ok())
        .is_some_and(|bits| bits & bit != 0)
}

pub fn is_light_tagged(mod_dir: &Path) -> bool {
    has_header_flag(mod_dir, HEADER_FLAG_LIGHT)
}

pub fn is_master_tagged(mod_dir: &Path) -> bool {
    has_header_flag(mod_dir, HEADER_FLAG_MASTER)
}

fn missing_yaml(mod_dir: &Path) -> String {
    format!("No canonical plugin.yaml found under {}", mod_dir.join("yaml").display())
}

/// Writes flags back as a name list when only known bits are set, else an 8-digit upper-case hex string;
/// returns the `plugin:` value (`None` for a non-mapping doc).
fn edit_flags(mod_dir: &Path, add: &[&str], remove: &[&str]) -> Result<Option<String>, String> {
    let path = plugin_yaml(mod_dir);
    if !path.is_file() {
        return Err(missing_yaml(mod_dir));
    }
    let (text, doc) = read_doc(&path)?;
    if !doc.is_object() {
        return Ok(None);
    }
    let mut bits = header_flag_bits(header_flags(&doc))?;
    for name in remove {
        bits &= !name_bit(name).ok_or_else(|| format!("unknown flag {name}"))?;
    }
    for name in add {
        bits |= name_bit(name).ok_or_else(|| format!("unknown flag {name}"))?;
    }
    let known = HEADER_FLAG_SYMBOLS.iter().fold(0, |acc, (_, bit)| acc | bit);
    let hex = format!("{bits:08X}");
    let names: Vec<&str> = HEADER_FLAG_SYMBOLS.iter().filter(|(_, bit)| bits & bit != 0).map(|(n, _)| *n).collect();
    let value = if bits & !known != 0 { HeaderFlags::Scalar(&hex) } else { HeaderFlags::Names(&names) };
    let edited = replace_header_flags(&text, value).map_err(|e| format!("{}: {e}", path.display()))?;
    // The whole file is rewritten in text mode, so it ends up with `\r\n` on Windows.
    fs::write(&path, crate::text_mode(&universal_newlines(&edited))).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(match doc.get("plugin") {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }))
}

pub fn set_plugin_header_flags(mod_dir: &Path, add: &[&str], remove: &[&str]) -> Result<(), String> {
    edit_flags(mod_dir, add, remove).map(|_| ())
}

fn universal_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn walk(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        }
        out.push(path);
    }
}

/// Replaces `old_key` with `new_key` in every UTF-8 file under `yaml_dir`, and with `rename_paths` in file
/// and folder names too (deepest first; an existing target is left alone).
pub fn rewrite_plugin_key_references(yaml_dir: &Path, old_key: &str, new_key: &str, rename_paths: bool) -> Result<(), String> {
    if old_key.is_empty() || new_key.is_empty() || old_key == new_key || !yaml_dir.is_dir() {
        return Ok(());
    }
    let mut paths = Vec::new();
    walk(yaml_dir, &mut paths);
    for path in paths.iter().filter(|p| p.is_file()) {
        let Ok(text) = fs::read_to_string(path) else { continue };
        if text.contains(old_key) {
            let text = universal_newlines(&text).replace(old_key, new_key);
            fs::write(path, crate::text_mode(&text)).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    if !rename_paths {
        return Ok(());
    }
    let mut targets: Vec<&PathBuf> = paths
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().contains(old_key)))
        .collect();
    targets.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for path in targets {
        let name = path.file_name().unwrap_or_default().to_string_lossy().replace(old_key, new_key);
        let target = path.with_file_name(name);
        if !target.exists() {
            fs::rename(path, &target).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Switches the plugin to `new_ext` (`esp`/`esm`/`esl`): sets or clears `LightPlugin`, then renames the
/// plugin key in the yaml tree (paths too) and each `patches/*/yaml` (contents only).
pub fn set_plugin_type_files(mod_dir: &Path, new_ext: &str, needs_light: bool) -> Result<(), String> {
    let add: &[&str] = if needs_light { &[LIGHT] } else { &[] };
    let Some(old_key) = edit_flags(mod_dir, add, &[LIGHT])? else { return Ok(()) };
    let lower = old_key.to_lowercase();
    let new_key = ["esl", "esm", "esp"]
        .iter()
        .find(|ext| lower.ends_with(&format!(".{ext}")))
        .map_or_else(|| old_key.clone(), |ext| format!("{}{new_ext}", &old_key[..old_key.len() - ext.len()]));
    rewrite_plugin_key_references(&mod_dir.join("yaml"), &old_key, &new_key, true)?;
    let mut patch_dirs: Vec<PathBuf> = fs::read_dir(mod_dir.join("patches"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("yaml"))
        .filter(|p| p.is_dir())
        .collect();
    patch_dirs.sort();
    for dir in patch_dirs {
        rewrite_plugin_key_references(&dir, &old_key, &new_key, false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{golden_dir, copy_tree, golden};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn fixture(name: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dst = tmp.path().join(name);
        copy_tree(&golden_dir().join("fixtures/plugin_edit").join(name), &dst);
        (tmp, dst)
    }

    fn parse(text: &str) -> Value {
        serde_saphyr::from_str(text).unwrap()
    }

    fn comments(text: &str) -> Vec<String> {
        text.lines().filter_map(|l| l.find('#').map(|p| l[p..].trim_end().to_string())).collect()
    }

    fn tree(root: &Path) -> BTreeMap<String, String> {
        let mut paths = Vec::new();
        walk(root, &mut paths);
        paths
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                let bytes = fs::read(&p).unwrap();
                let text = String::from_utf8(bytes.clone()).map_or_else(
                    |_| format!("hex:{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()),
                    |t| t,
                );
                (rel, text)
            })
            .collect()
    }

    /// Parsed values and line ends equal; every comment is still there.
    fn assert_yaml_matches(actual: &str, expected: &str, case: &str) {
        assert_eq!(parse(actual), parse(expected), "{case}");
        let bare_lf = |s: &str| s.replace("\r\n", "").contains('\n');
        let ends = |s: &str| (s.contains("\r\n"), bare_lf(s));
        assert_eq!(ends(actual), ends(expected), "{case}: line ends");
        let ours = comments(actual);
        for c in comments(expected) {
            assert!(ours.contains(&c), "{case}: lost comment {c}");
        }
    }

    #[test]
    fn flag_bits_match_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = &golden("plugin_edit")["header_flag_bits"];
        let inputs = json!({
            "list_names": ["MasterFile", "LightPlugin"], "int": 5, "hex_str": "00000201", "name": "Localized",
            "none": null, "empty": "", "dict_raw": {"raw": "00000080"}, "dict_flags": {"flags": ["MasterFile"]},
            "list_mixed": ["MasterFile", 512],
        });
        for (label, value) in inputs.as_object().unwrap() {
            assert_eq!(header_flag_bits(value).unwrap(), g[label].as_u64().unwrap(), "{label}");
        }
        assert!(header_flag_bits(&json!("zz")).is_err());
    }

    #[test]
    fn tags_match_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("plugin_edit");
        for name in ["FixtureA", "FixtureB", "FixtureC"] {
            let (_tmp, dir) = fixture(name);
            assert_eq!(is_light_tagged(&dir), g["is_tagged"][name]["light"].as_bool().unwrap(), "{name}");
            assert_eq!(is_master_tagged(&dir), g["is_tagged"][name]["master"].as_bool().unwrap(), "{name}");
        }
    }

    #[test]
    fn set_header_flags_matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("plugin_edit");
        let ops: [(&str, &[&str], &[&str]); 6] = [
            ("add_light", &[LIGHT], &[]),
            ("add_master", &[MASTER], &[]),
            ("add_localized", &[LOCALIZED], &[]),
            ("remove_master", &[], &[MASTER]),
            ("remove_light", &[], &[LIGHT]),
            ("add_light_remove_master", &[LIGHT], &[MASTER]),
        ];
        for name in ["FixtureA", "FixtureB", "FixtureC"] {
            for (op, add, remove) in ops {
                let (_tmp, dir) = fixture(name);
                let before = fs::read_to_string(dir.join("yaml/plugin.yaml")).unwrap();
                set_plugin_header_flags(&dir, add, remove).unwrap();
                let after = fs::read_to_string(dir.join("yaml/plugin.yaml")).unwrap();
                let case = format!("flags/{name}/{op}");
                assert_yaml_matches(&after, g[&case]["plugin_yaml"].as_str().unwrap(), &case);
                // Only the flags lines change: every other original line survives verbatim.
                let flags_line = |l: &&str| l.trim_start().starts_with("flags:") || l.trim_start().starts_with("- ");
                for line in before.lines().filter(|l| !flags_line(l)) {
                    assert!(after.lines().any(|a| a == line), "{case}: changed line {line:?}");
                }
            }
        }
        let empty = tempfile::tempdir().unwrap();
        assert!(set_plugin_header_flags(empty.path(), &[LIGHT], &[]).is_err());
        assert!(set_plugin_type_files(empty.path(), "esl", true).is_err());
    }

    fn assert_tree_matches(root: &Path, expected: &Value, case: &str) {
        let actual = tree(root);
        let expected: BTreeMap<String, String> = expected
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect();
        assert_eq!(actual.keys().collect::<Vec<_>>(), expected.keys().collect::<Vec<_>>(), "{case}");
        for (path, text) in &expected {
            if path.ends_with("plugin.yaml") {
                assert_yaml_matches(&actual[path], text, &format!("{case}/{path}"));
            } else {
                assert_eq!(&actual[path], text, "{case}/{path}");
            }
        }
    }

    #[test]
    fn set_plugin_type_files_matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("plugin_edit");
        let cases =
            [("FixtureA", "esl", true), ("FixtureA", "esm", false), ("FixtureB", "esp", false), ("FixtureB", "esl", true), ("FixtureC", "esp", false)];
        for (name, new_ext, light) in cases {
            let (_tmp, dir) = fixture(name);
            set_plugin_type_files(&dir, new_ext, light).unwrap();
            let case = format!("type_files/{name}/{new_ext}_light{}", light as u8);
            assert_tree_matches(&dir, &g[&case], &case);
        }
    }

    #[test]
    fn rewrite_keys_matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("plugin_edit");
        for rename in [true, false] {
            let (_tmp, dir) = fixture("FixtureA");
            rewrite_plugin_key_references(&dir.join("yaml"), "FixtureA.esp", "FixtureA.esl", rename).unwrap();
            let case = format!("rewrite_keys/rename{}", rename as u8);
            assert_tree_matches(&dir, &g[&case], &case);
        }
        let (_tmp, dir) = fixture("FixtureA");
        let before = tree(&dir);
        rewrite_plugin_key_references(&dir.join("yaml"), "FixtureA.esp", "FixtureA.esp", true).unwrap();
        assert_eq!(tree(&dir), before);
    }

    #[test]
    fn flow_header_is_refused_and_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("yaml")).unwrap();
        let text = "plugin: X.esp\nheader: {flags: []}\n";
        fs::write(tmp.path().join("yaml/plugin.yaml"), text).unwrap();
        assert!(set_plugin_header_flags(tmp.path(), &[LIGHT], &[]).is_err());
        assert_eq!(fs::read_to_string(tmp.path().join("yaml/plugin.yaml")).unwrap(), text);
    }
}
