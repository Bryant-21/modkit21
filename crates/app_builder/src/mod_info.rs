use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::plugin_edit::{is_light_tagged, is_master_tagged};

/// ripgrep/fd/ast-grep read this when sweeping `mods/`; explicit `mods/<name>` paths still search.
pub const MODS_IGNORE_FILE: &str = ".ignore";
pub const PLUGIN_TYPES: [&str; 3] = ["esp", "esm", "esl"];
pub const XSE_COLOR: [f32; 4] = [0.90, 0.68, 0.18, 1.0];
pub const DEFAULT_MOD_COLOR: [f32; 4] = [0.22, 0.44, 0.88, 1.0];
/// Masters every mod may use regardless of Creation status (Skyrim's Update.esm is effectively base game).
const UNRESTRICTED_EXTRA_MASTERS: [&str; 1] = ["update.esm"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModKind {
    Mod,
    Xse,
    Combined,
}

impl ModKind {
    pub fn has_xse(self) -> bool {
        self != ModKind::Mod
    }
}

fn file_name(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn has_yaml_file(dir: &Path) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return has_yaml_file(&path);
        }
        path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"))
    })
}

/// `xmake.lua` + `src/` make it an extender plugin; a plugin file or any yaml makes it an authored mod.
pub fn mod_kind(mod_dir: &Path) -> ModKind {
    let is_xse = mod_dir.join("xmake.lua").is_file() && mod_dir.join("src").is_dir();
    let name = file_name(mod_dir);
    let authored = ["esp", "esm", "esl"].iter().any(|ext| mod_dir.join(format!("{name}.{ext}")).is_file())
        || has_yaml_file(&mod_dir.join("yaml"));
    match (is_xse, authored) {
        (true, true) => ModKind::Combined,
        (true, false) => ModKind::Xse,
        _ => ModKind::Mod,
    }
}

/// `.game` → extender name; no file or an unknown game gives `F4SE`.
pub fn xse_name_for(mod_dir: &Path) -> &'static str {
    fs::read_to_string(mod_dir.join(".game"))
        .ok()
        .and_then(|game| mk_build::layout::xse_plugin_dir_for(game.trim()))
        .unwrap_or("F4SE")
}

/// Extension from `plugin.yaml`'s `plugin:` line, else `<name>.esl/.esm/.esp` beside it, else `esp`.
pub fn plugin_ext(mod_dir: &Path) -> &'static str {
    if let Ok(text) = fs::read_to_string(mod_dir.join("yaml").join("plugin.yaml")) {
        let head: String = text.chars().take(2048).collect();
        // `^plugin:\s*(\S+)` in multiline mode: `\s*` may cross line ends.
        let value = head
            .match_indices("plugin:")
            .find(|(at, _)| *at == 0 || head[..*at].ends_with('\n'))
            .and_then(|(at, _)| head[at + 7..].split_whitespace().next());
        if let Some(value) = value {
            let lower = value.to_lowercase();
            if let Some(ext) = PLUGIN_TYPES.iter().find(|ext| lower.ends_with(&format!(".{ext}"))) {
                return ext;
            }
        }
    }
    let name = file_name(mod_dir);
    ["esl", "esm", "esp"].into_iter().find(|ext| mod_dir.join(format!("{name}.{ext}")).is_file()).unwrap_or("esp")
}

fn esp_tags(mod_dir: &Path) -> Option<String> {
    let tags: Vec<&str> = [(is_master_tagged(mod_dir), "Master"), (is_light_tagged(mod_dir), "Light")]
        .into_iter()
        .filter_map(|(on, tag)| on.then_some(tag))
        .collect();
    (!tags.is_empty()).then(|| format!("ESP ({})", tags.join(", ")))
}

/// `ESP`, `ESM`, `ESL`, `ESP (Master, Light)`, or `N/A` when no plugin file exists.
pub fn plugin_type_label(mod_dir: &Path, mod_name: &str) -> String {
    if plugin_ext(mod_dir) == "esp" {
        if let Some(label) = esp_tags(mod_dir) {
            return label;
        }
    }
    for ext in ["esp", "esm", "esl"] {
        if mod_dir.join(format!("{mod_name}.{ext}")).is_file() {
            if ext == "esp" {
                if let Some(label) = esp_tags(mod_dir) {
                    return label;
                }
            }
            return ext.to_uppercase();
        }
    }
    "N/A".into()
}

pub fn plugin_text_color(mod_dir: &Path) -> [f32; 4] {
    let ext = plugin_ext(mod_dir);
    if (ext == "esp" && is_master_tagged(mod_dir)) || ext == "esm" {
        [0.88, 0.30, 0.28, 1.0]
    } else if ext == "esp" && is_light_tagged(mod_dir) {
        [0.30, 0.62, 0.88, 1.0]
    } else if ext == "esl" {
        [0.24, 0.78, 0.32, 1.0]
    } else {
        DEFAULT_MOD_COLOR
    }
}

/// `F4SE` for an extender-only entry, `F4SE+ESL` for a combined one.
pub fn xse_plugin_label(mod_dir: &Path, kind: ModKind) -> String {
    let xse = xse_name_for(mod_dir);
    match kind {
        ModKind::Combined => format!("{xse}+{}", plugin_ext(mod_dir).to_uppercase()),
        _ => xse.to_string(),
    }
}

pub fn mod_list_label(mod_name: &str, plugin_label: &str, deployed: bool, ignored: bool) -> String {
    let prefix = if deployed { "* " } else { "" };
    let suffix = if ignored { " (ignored)" } else { "" };
    format!("{prefix}{mod_name} [{plugin_label}]{suffix}")
}

/// Names listed as `/Name/` lines in `mods/.ignore`; other lines are someone else's patterns.
pub fn read_ignored_mods(mods_dir: &Path) -> BTreeSet<String> {
    fs::read_to_string(mods_dir.join(MODS_IGNORE_FILE))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix('/')?.strip_suffix('/').filter(|n| !n.is_empty() && !n.contains('/')))
        .map(str::to_string)
        .collect()
}

/// Removes `/mod_name/` from `mods/.ignore`, then appends it when `ignored`, keeping other lines; an
/// unreadable file is left untouched and the error returned.
pub fn set_mod_ignored(mods_dir: &Path, mod_name: &str, ignored: bool) -> std::io::Result<()> {
    let path = mods_dir.join(MODS_IGNORE_FILE);
    let entry = format!("/{mod_name}/");
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err),
    };
    // Universal newlines in; written back with `\n` only.
    let text = existing.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = text.split_inclusive('\n').map(|l| l.strip_suffix('\n').unwrap_or(l)).collect();
    lines.retain(|line| line.trim() != entry);
    if ignored {
        lines.push(&entry);
    }
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    if fs::write(&path, body).is_err() {
        log::warn!("Could not update {}", path.display());
    }
    Ok(())
}

/// A plugin file in Data (not for extender-only entries), or any staged `<XSE>/` file present in Data.
pub fn is_mod_deployed(mod_dir: &Path, mod_name: &str, kind: ModKind, game_data_dir: Option<&Path>) -> bool {
    let Some(data_dir) = game_data_dir.filter(|d| d.is_dir()) else { return false };
    if kind != ModKind::Xse && ["esp", "esl", "esm"].iter().any(|ext| data_dir.join(format!("{mod_name}.{ext}")).is_file()) {
        return true;
    }
    if kind.has_xse() {
        let xse = xse_name_for(mod_dir);
        let (source, deployed) = (mod_dir.join(xse), data_dir.join(xse));
        if source.is_dir() && deployed.is_dir() {
            return mk_build::undeploy::rglob_files(&source)
                .iter()
                .any(|file| file.strip_prefix(&source).is_ok_and(|rel| deployed.join(rel).is_file()));
        }
    }
    false
}

pub fn read_mod_game(mod_dir: &Path, fallback: &str) -> String {
    fs::read_to_string(mod_dir.join(".game"))
        .ok()
        .map(|game| game.trim().to_string())
        .filter(|game| !game.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn plugin_masters(mod_dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(mod_dir.join("yaml").join("plugin.yaml")) else { return Vec::new() };
    let Ok(doc) = serde_saphyr::from_str::<serde_json::Value>(text.strip_prefix('\u{feff}').unwrap_or(&text)) else {
        return Vec::new();
    };
    let masters = doc.get("header").and_then(|h| h.get("masters")).and_then(|m| m.as_array());
    masters
        .into_iter()
        .flatten()
        .map(|m| m.as_str().map_or_else(|| m.to_string(), str::to_string))
        .collect()
}

/// Masters only a verified Bethesda Creation may depend on: the game's DLCs and any `cc*` plugin.
pub fn creation_only_masters(mod_dir: &Path, game: &str) -> Vec<String> {
    let official: Vec<String> = esp_authoring_core::schema_meta::allowlist::official_allowlist(game)
        .into_iter()
        .map(|n| n.to_lowercase())
        .collect();
    let base = official.first().cloned();
    let dlc: BTreeSet<&str> = official
        .iter()
        .skip(1)
        .map(String::as_str)
        .filter(|n| !UNRESTRICTED_EXTRA_MASTERS.contains(n) && Some(*n) != base.as_deref())
        .collect();
    plugin_masters(mod_dir)
        .into_iter()
        .filter(|m| {
            let lower = m.to_lowercase();
            dlc.contains(lower.as_str()) || lower.starts_with("cc")
        })
        .collect()
}

pub fn fmt_size(nbytes: u64) -> String {
    if nbytes < 1024 {
        format!("{nbytes} B")
    } else if nbytes < 1024 * 1024 {
        format!("{:.1} KB", nbytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", nbytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{golden_dir, golden};
    use std::path::PathBuf;

    fn mods() -> PathBuf {
        golden_dir().join("fixtures/mods")
    }

    fn kind_name(kind: ModKind) -> &'static str {
        match kind {
            ModKind::Mod => "mod",
            ModKind::Xse => "xse",
            ModKind::Combined => "combined",
        }
    }

    #[test]
    fn per_mod_facts_match_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("mod_info");
        for (name, row) in g["mods"].as_object().unwrap() {
            let dir = mods().join(name);
            assert_eq!(kind_name(mod_kind(&dir)), row["kind"], "{name} kind");
            assert_eq!(xse_name_for(&dir), row["xse_name"], "{name}");
            assert_eq!(plugin_ext(&dir), row["plugin_ext"], "{name}");
            assert_eq!(plugin_type_label(&dir, name), row["plugin_type_label"], "{name}");
            assert_eq!(read_mod_game(&dir, "FALLBACK"), row["read_game"], "{name}");
            assert_eq!(serde_json::json!(plugin_masters(&dir)), row["masters"], "{name}");
            for (game, key) in [("fo4", "fo4"), ("skyrimse", "skyrimse"), ("nogame", "unknown")] {
                let got = serde_json::json!(creation_only_masters(&dir, game));
                assert_eq!(got, row[format!("creation_only_masters_{key}")], "{name} {game}");
            }
            assert_eq!(is_light_tagged(&dir), row["light"], "{name}");
            assert_eq!(is_master_tagged(&dir), row["master"], "{name}");
            let color: Vec<f64> = plugin_text_color(&dir).iter().map(|c| (*c as f64 * 1e4).round() / 1e4).collect();
            assert_eq!(serde_json::json!(color), row["color"], "{name}");
        }
        for (name, label) in g["xse_plugin_label"].as_object().unwrap() {
            let dir = mods().join(name);
            assert_eq!(xse_plugin_label(&dir, mod_kind(&dir)), *label, "{name}");
        }
    }

    #[test]
    fn ignore_file_matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("mod_info");
        let dir = tempfile::tempdir().unwrap();
        let ign = dir.path();
        assert!(read_ignored_mods(ign).is_empty());
        set_mod_ignored(ign, "Alpha", true).unwrap();
        set_mod_ignored(ign, "Beta", true).unwrap();
        set_mod_ignored(ign, "Alpha", true).unwrap();
        let read = || fs::read_to_string(ign.join(MODS_IGNORE_FILE)).unwrap();
        assert_eq!(read(), g["ignore_after_adds"]);
        set_mod_ignored(ign, "Alpha", false).unwrap();
        assert_eq!(read(), g["ignore_after_remove"]);
        fs::write(ign.join(MODS_IGNORE_FILE), b"# comment\n/Keep/\n/Nested/Path/\nplain\n\n/Beta/\r\n").unwrap();
        let parsed: Vec<_> = read_ignored_mods(ign).into_iter().collect();
        assert_eq!(serde_json::json!(parsed), g["ignore_parsed_mixed"]);
        set_mod_ignored(ign, "New", true).unwrap();
        assert_eq!(read(), g["ignore_mixed_rewritten"]);
        set_mod_ignored(ign, "Zed", false).unwrap();
        assert_eq!(read(), g["ignore_remove_absent_rewrites"]);
    }

    #[test]
    fn unreadable_ignore_file_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MODS_IGNORE_FILE);
        let bytes = b"/Keep/\n\xff\xfe not utf-8\n";
        fs::write(&path, bytes).unwrap();
        assert!(set_mod_ignored(dir.path(), "New", true).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn deployed_matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = &golden("mod_info")["deployed"];
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("gamedata");
        crate::test_support::copy_tree(&golden_dir().join("fixtures/gamedata"), &data);
        // The expected values were recorded before this DLL was written.
        fs::remove_file(data.join("F4SE/Plugins/Combined.dll")).ok();
        for name in ["Plain", "EslMod", "XseOnly", "Combined", "Master"] {
            let dir = mods().join(name);
            assert_eq!(is_mod_deployed(&dir, name, mod_kind(&dir), Some(&data)), g[name], "{name}");
        }
        assert!(!is_mod_deployed(&mods().join("Plain"), "Plain", ModKind::Mod, None));
        assert!(!is_mod_deployed(&mods().join("Plain"), "Plain", ModKind::Mod, Some(&tmp.path().join("nope"))));
        assert_eq!(is_mod_deployed(&mods().join("XseOnly"), "Plain", ModKind::Xse, Some(&data)), g["xse_kind_ignores_esp"]);
        fs::create_dir_all(data.join("F4SE/Plugins")).unwrap();
        fs::write(data.join("F4SE/Plugins/Combined.dll"), "").unwrap();
        assert_eq!(is_mod_deployed(&mods().join("Combined"), "Combined", ModKind::Combined, Some(&data)), g["Combined_after_dll"]);
    }
}
