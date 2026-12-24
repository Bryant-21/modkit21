use std::path::PathBuf;

use mk_core::settings::{Fo4InstallChoice, ToolkitSettings};
use serde_json::{Map, Value, json};

pub const WORKSPACE_ID: &str = "mod_builder";
pub const TRANSCRIPTION_OPTIONS: [&str; 3] = ["none", "parakeet", "whisper"];
pub const TRANSCRIPTION_LABELS: [&str; 3] =
    ["None (skip WAVs without transcript)", "Parakeet (nvidia/parakeet-tdt-0.6b-v3)", "Whisper (openai-whisper)"];
pub const PC_RES_OPTIONS: [&str; 5] = ["No Limit", "4096", "2048", "1024", "512"];
pub const PC_RES_VALUES: [u32; 5] = [0, 4096, 2048, 1024, 512];

/// `DEFAULT_ARCHIVE_MAX_BYTES` in GiB: the fallback when the stored value is missing or not positive.
pub fn default_archive_max_size_gb() -> f64 {
    mk_build::archive_plan::DEFAULT_ARCHIVE_MAX_BYTES as f64 / 1024f64.powi(3)
}

pub fn workspace_defaults() -> Map<String, Value> {
    let Value::Object(map) = json!({"transcription_fallback": "none", "archive_max_size_gb": 4.0}) else { unreachable!() };
    map
}

fn py_float(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(*b as u8 as f64),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Floats truncate, numeric strings parse, anything else fails.
fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
        Value::Bool(b) => Some(*b as i64),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn archive_max_size_gb(ws: &Map<String, Value>) -> f64 {
    let fallback = default_archive_max_size_gb();
    match ws.get("archive_max_size_gb") {
        None => fallback,
        Some(value) => py_float(value).filter(|v| *v > 0.0).unwrap_or(fallback),
    }
}

/// The settings page's reading: missing, zero or unreadable shows 4.0 (unlike the builder's 16 GiB fallback).
pub fn settings_page_archive_size_gb(ws: &Map<String, Value>) -> f64 {
    ws.get("archive_max_size_gb").and_then(py_float).filter(|v| *v != 0.0).unwrap_or(4.0)
}

pub fn set_archive_max_size_gb(ws: &mut Map<String, Value>, value: f64) {
    ws.insert("archive_max_size_gb".into(), json!(value.max(0.01)));
}

pub fn move_archives(ws: &Map<String, Value>) -> bool {
    ws.get("move_archives").is_some_and(|v| match v {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    })
}

pub fn set_move_archives(ws: &mut Map<String, Value>, value: bool) {
    ws.insert("move_archives".into(), json!(value));
}

/// `asset_workers` (legacy key `archive_workers`); 0 = auto.
pub fn asset_workers(ws: &Map<String, Value>) -> usize {
    let raw = ws.get("asset_workers").or_else(|| ws.get("archive_workers"));
    raw.map_or(Some(0), py_int).unwrap_or(0).max(0) as usize
}

pub fn set_asset_workers(ws: &mut Map<String, Value>, value: i64) {
    ws.insert("asset_workers".into(), json!(value.max(0)));
}

/// The stored fallback; only `none` is available in this build, any other value behaves as `none`.
pub fn transcription_fallback(ws: &Map<String, Value>) -> String {
    ws.get("transcription_fallback").and_then(Value::as_str).unwrap_or("none").to_string()
}

pub fn root_dir(settings: Option<&ToolkitSettings>, game: &str) -> Option<String> {
    let paths = settings?.get_game_paths(game);
    paths.get("root_dir").and_then(Value::as_str).filter(|r| !r.is_empty()).map(str::to_string)
}

/// Install root for `game`: the selected extra FO4 install, else `paths.<game>.root_dir`.
pub fn resolve_game_dir(settings: Option<&ToolkitSettings>, game: &str, fo4_override: Option<&str>) -> Result<PathBuf, String> {
    if game == "fo4" {
        if let Some(root) = fo4_override {
            return Ok(PathBuf::from(root));
        }
    }
    root_dir(settings, game).map(PathBuf::from).ok_or_else(|| format!("Cannot resolve game directory for {game}"))
}

pub fn resolve_game_data_dir(settings: Option<&ToolkitSettings>, game: &str, fo4_override: Option<&str>) -> Result<PathBuf, String> {
    resolve_game_dir(settings, game, fo4_override)
        .map(|root| root.join("Data"))
        .map_err(|_| format!("Cannot resolve game Data/ dir for {game}"))
}

pub fn fo4_install_choices(settings: Option<&ToolkitSettings>) -> Vec<Fo4InstallChoice> {
    settings.map(ToolkitSettings::get_fo4_install_choices).unwrap_or_default()
}

fn gitea_str(settings: &ToolkitSettings, key: &str) -> String {
    settings.gitea.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// `None` when Gitea is not configured; `INIT_GIT=false` when git is not wanted.
pub fn gitea_env(settings: Option<&ToolkitSettings>, init_git: bool, game: &str) -> Option<Map<String, Value>> {
    let mut env = Map::new();
    if !init_git {
        env.insert("INIT_GIT".into(), json!("false"));
        return Some(env);
    }
    let settings = settings?;
    let (url, username) = (gitea_str(settings, "url"), gitea_str(settings, "username"));
    if url.is_empty() || username.is_empty() {
        return None;
    }
    env.insert("INIT_GIT".into(), json!("true"));
    env.insert("GITEA_URL".into(), json!(url));
    env.insert("GITEA_USER".into(), json!(username));
    let org = settings.gitea.get("orgs").and_then(|o| o.get(game)).and_then(Value::as_str).unwrap_or_default();
    if !org.is_empty() {
        env.insert("GITEA_ORG".into(), json!(org));
    }
    let token = gitea_str(settings, "token");
    if !token.is_empty() {
        env.insert("GITEA_TOKEN".into(), json!(token));
    }
    Some(env)
}

pub fn gitea_settings(env: &Option<Map<String, Value>>) -> mk_build::git_ops::GiteaSettings {
    let get = |key: &str| env.as_ref().and_then(|e| e.get(key)).and_then(Value::as_str).unwrap_or_default().to_string();
    mk_build::git_ops::GiteaSettings { url: get("GITEA_URL"), user: get("GITEA_USER"), org: get("GITEA_ORG"), token: get("GITEA_TOKEN") }
}

/// User and token, only when both are set.
pub fn gitea_creds(settings: Option<&ToolkitSettings>) -> mk_build::git_ops::Creds {
    settings.and_then(|s| mk_build::git_ops::creds(&gitea_str(s, "username"), &gitea_str(s, "token")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn archive_size_reads_and_clamps() {
        assert_eq!(archive_max_size_gb(&Map::new()), 16.0);
        assert_eq!(archive_max_size_gb(&map(json!({"archive_max_size_gb": 2.5}))), 2.5);
        assert_eq!(archive_max_size_gb(&map(json!({"archive_max_size_gb": "3"}))), 3.0);
        assert_eq!(archive_max_size_gb(&map(json!({"archive_max_size_gb": 0}))), 16.0);
        assert_eq!(archive_max_size_gb(&map(json!({"archive_max_size_gb": "x"}))), 16.0);
        let mut ws = map(json!({"archive_max_size_gb": 2.5}));
        set_archive_max_size_gb(&mut ws, 2.75);
        assert_eq!(ws, map(json!({"archive_max_size_gb": 2.75})));
        set_archive_max_size_gb(&mut ws, -1.0);
        assert_eq!(archive_max_size_gb(&ws), 0.01);
    }

    #[test]
    fn move_archives_and_workers_merge_into_existing_settings() {
        let mut ws = map(json!({"archive_max_size_gb": 2.5}));
        set_move_archives(&mut ws, true);
        assert_eq!(ws, map(json!({"archive_max_size_gb": 2.5, "move_archives": true})));
        assert!(move_archives(&ws));
        let mut ws = map(json!({"archive_max_size_gb": 2.5}));
        set_asset_workers(&mut ws, 4);
        assert_eq!(ws, map(json!({"archive_max_size_gb": 2.5, "asset_workers": 4})));
        assert_eq!(asset_workers(&map(json!({"archive_workers": 6}))), 6);
        assert_eq!(asset_workers(&map(json!({"asset_workers": -3}))), 0);
        assert_eq!(asset_workers(&map(json!({"asset_workers": "x"}))), 0);
        set_asset_workers(&mut ws, -2);
        assert_eq!(asset_workers(&ws), 0);
    }

    #[test]
    fn gitea_env_and_creds() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(dir.path().join("s.json"), dir.path().join("e.json"));
        assert_eq!(gitea_env(Some(&settings), false, "fo4"), Some(map(json!({"INIT_GIT": "false"}))));
        assert_eq!(gitea_env(Some(&settings), true, "fo4"), None);
        settings.gitea = map(json!({"url": "https://g", "username": "me", "orgs": {"fo4": "Org"}, "token": "t"}));
        let env = gitea_env(Some(&settings), true, "fo4");
        assert_eq!(env, Some(map(json!({"INIT_GIT": "true", "GITEA_URL": "https://g", "GITEA_USER": "me", "GITEA_ORG": "Org", "GITEA_TOKEN": "t"}))));
        assert_eq!(gitea_settings(&env).org, "Org");
        assert_eq!(gitea_creds(Some(&settings)), Some(("me".into(), "t".into())));
        assert_eq!(gitea_creds(None), None);
    }
}
