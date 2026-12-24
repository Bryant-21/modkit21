use super::args::{Parsed, Spec};
use crate::commands::{GroupArgs, print_help};
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::workspace;
use esp_authoring_core::error::EspError;
use esp_authoring_core::plugin_api::{LoadOptions, Plugin, SearchHit, SearchOptions};
use esp_authoring_core::record_types::record_type_signature;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct Run {
    pub p: Parsed,
    pub game: String,
}

/// Splits the group's raw arguments into the `esp --game` override and the subcommand's own
/// arguments, serves `--help`, and parses with `spec`. `None` means help was printed.
pub fn begin(args: &GroupArgs, ctx: &Ctx, leaf: &[&str], spec: Spec) -> Result<Option<Run>, CliError> {
    let mut game = ctx.game.clone();
    let mut matched = 0;
    let mut rest = vec![];
    let mut tokens = args.args.iter();
    while let Some(token) = tokens.next() {
        if matched == leaf.len() {
            rest.push(token.clone());
        } else if token == "--game" {
            if let Some(value) = tokens.next() {
                game = value.clone();
            }
        } else if token == "--format" {
            tokens.next();
        } else if token == leaf[matched] {
            matched += 1;
        }
    }
    if rest.iter().take_while(|a| *a != "--").any(|a| a == "--help") {
        let path: Vec<String> = std::iter::once("esp").chain(leaf.iter().copied()).map(String::from).collect();
        print_help(&path)?;
        return Ok(None);
    }
    Ok(Some(Run { p: spec.parse(&rest)?, game }))
}

pub fn fail(message: impl Into<String>) -> CliError {
    CliError::failed(message)
}

pub fn esp_err(error: EspError) -> CliError {
    fail(error.message().to_string())
}

pub fn emit(value: Value, ctx: &Ctx) -> Result<(), CliError> {
    output(value, ctx, None, false, &[])
}

/// `str(Path(text))` on Windows.
pub fn py_path(text: &str) -> String {
    let swapped = text.replace('/', "\\");
    let prefix = if swapped.starts_with("\\\\") {
        "\\\\"
    } else if swapped.starts_with('\\') {
        "\\"
    } else {
        ""
    };
    let parts: Vec<&str> = swapped.split('\\').filter(|s| !s.is_empty() && *s != ".").collect();
    match (prefix, parts.is_empty()) {
        ("", true) => ".".to_string(),
        (_, true) => prefix.to_string(),
        _ => format!("{prefix}{}", parts.join("\\")),
    }
}

pub fn require_plugin(text: &str) -> Result<PathBuf, CliError> {
    let path = PathBuf::from(text);
    if path.is_file() { Ok(path) } else { Err(fail(format!("Plugin not found: {}", py_path(text)))) }
}

/// Where a command writes: `--output`, else the input plugin. Returns the path and its display text.
pub fn target_of(p: &Parsed, plugin_text: &str) -> (PathBuf, String) {
    let text = p.val("output").unwrap_or(plugin_text);
    (PathBuf::from(text), py_path(text))
}

pub fn load_plugin(path: &Path, game: &str, p: &Parsed) -> Result<Plugin, CliError> {
    let options = LoadOptions {
        game: Some(game.to_string()),
        strings_dir: p.val("strings_dir").map(PathBuf::from),
        language: p.val("language").map(String::from),
        ..LoadOptions::default()
    };
    Plugin::load(path, &options).map_err(esp_err)
}

pub fn load_bare(path: &Path, game: &str) -> Result<Plugin, CliError> {
    Plugin::load(path, &LoadOptions { game: Some(game.to_string()), ..LoadOptions::default() }).map_err(esp_err)
}

pub fn save(plugin: &mut Plugin, target: &Path, make_parent: bool) -> Result<(), CliError> {
    if make_parent
        && let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    plugin.save(Some(target)).map_err(esp_err).map(|_| ())
}

pub fn hex6(form_id: u32) -> String {
    format!("{:06X}", form_id & 0x00FF_FFFF)
}

/// Python `int(text, 16)`.
pub fn py_hex(text: &str) -> Option<u64> {
    let t = text.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    if t.is_empty() || t.starts_with('_') || t.ends_with('_') || t.contains("__") {
        return None;
    }
    u64::from_str_radix(&t.replace('_', ""), 16).ok()
}

/// Python `int(text, 0)`.
pub fn py_int_base0(text: &str) -> Option<i64> {
    let t = text.trim();
    let (negative, t) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let lower = t.to_ascii_lowercase();
    let (radix, digits) = match lower.get(..2) {
        Some("0x") => (16, &lower[2..]),
        Some("0o") => (8, &lower[2..]),
        Some("0b") => (2, &lower[2..]),
        _ if lower.len() > 1 && lower.starts_with('0') && lower.chars().any(|c| c != '0') => return None,
        _ => (10, lower.as_str()),
    };
    let value = i64::from_str_radix(&digits.replace('_', ""), radix).ok()?;
    Some(if negative { -value } else { value })
}

/// Local hex FormID, or EditorID (case-insensitive). `None` when neither parses, or the EditorID is ambiguous.
pub fn resolve_record_id(plugin: &Plugin, record_id: &str) -> Result<Option<u32>, CliError> {
    let hex = py_hex(record_id).and_then(|v| u32::try_from(v).ok());
    if let Some(form_id) = hex
        && plugin.record_summary(form_id).map_err(esp_err)?.is_some()
    {
        return Ok(Some(form_id));
    }
    let index = plugin.eid_index().map_err(esp_err)?;
    let lowered = record_id.to_lowercase();
    let hit = index
        .get(record_id)
        .or_else(|| index.iter().find(|(key, _)| key.to_lowercase() == lowered).map(|(_, value)| value));
    if let Some(keys) = hit {
        if keys.len() != 1 {
            return Ok(None);
        }
        return Ok(keys[0].rsplit(':').next().and_then(py_hex).and_then(|v| u32::try_from(v).ok()));
    }
    Ok(hex)
}

pub fn search_mode(p: &Parsed) -> Result<&'static str, CliError> {
    match (p.flag("substring"), p.flag("regex")) {
        (true, true) => Err(fail("--substring and --regex are mutually exclusive.")),
        (_, true) => Ok("regex"),
        (true, _) => Ok("substring"),
        _ => Ok("glob"),
    }
}

pub fn search(plugin: &Plugin, pattern: &str, p: &Parsed) -> Result<Vec<SearchHit>, CliError> {
    let mode = search_mode(p)?;
    let signatures = match p.val("type") {
        Some(record_type) => vec![record_type_signature(record_type).map_err(esp_err)?],
        None => vec![],
    };
    let options = SearchOptions {
        mode: mode.to_string(),
        match_full: p.flag("full"),
        read_full: false,
        signatures,
        case_sensitive: p.flag("case_sensitive"),
        limit: None,
    };
    plugin.search_records(pattern, &options).map_err(esp_err)
}

/// `<GAME>_DIR` from the environment or a `.env` in the project root / cwd, plus `/Data`.
pub fn game_data_dir(game: &str) -> Option<PathBuf> {
    let var = format!("{}_DIR", game.to_uppercase());
    let mut dir = std::env::var(&var).unwrap_or_default();
    if dir.is_empty() {
        let roots = [Some(workspace::app_root()), std::env::current_dir().ok()];
        'roots: for root in roots.into_iter().flatten() {
            let Ok(text) = std::fs::read_to_string(root.join(".env")) else { continue };
            for line in text.lines() {
                if let Some(value) = line.trim().strip_prefix(&format!("{var}=")) {
                    dir = value.trim().trim_matches(['"', '\'']).to_string();
                    break 'roots;
                }
            }
        }
    }
    (!dir.is_empty()).then(|| Path::new(&dir).join("Data"))
}

pub fn master_search_paths(game: &str, plugin_file: &Path) -> Vec<PathBuf> {
    let parent = plugin_file.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut paths = vec![parent];
    if let Some(data) = game_data_dir(game)
        && !paths.contains(&data)
    {
        paths.push(data);
    }
    paths
}

pub fn write_manifest(path: &str, manifest: &Value) -> Result<(), CliError> {
    let file = Path::new(path);
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    let text = crate::pyjson::dumps(manifest, &crate::pyjson::PRETTY);
    std::fs::write(file, text).map_err(CliError::io)
}

/// Session log lines are `LEVEL: message`; Python's logging prints them as `LEVEL:logger:message`.
pub fn print_session_log(lines: Vec<String>) {
    for line in lines {
        match line.split_once(": ") {
            Some((level, message)) => eprintln!("{level}:creation_lib.esp.editor.session:{message}"),
            None => eprintln!("{line}"),
        }
    }
}
