//! Workspace root, `.env` loading and the default db dir.

use std::path::{Path, PathBuf};

fn looks_like_project_root(path: &Path) -> bool {
    path.join("Cargo.toml").is_file() && path.join("crates").is_dir()
}

/// `MOD_ROOT` is taken as given; canonicalizing it would add the
/// `\\?\` prefix to every path the commands print.
pub fn find_project_root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("MOD_ROOT").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(root));
    }
    let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    [std::env::current_dir().ok(), exe]
        .into_iter()
        .flatten()
        .find_map(|seed| seed.ancestors().find(|dir| looks_like_project_root(dir)).map(Path::to_path_buf))
}

pub fn app_root() -> PathBuf {
    find_project_root().unwrap_or_else(|| {
        std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
    })
}

pub fn default_db_dir() -> PathBuf {
    app_root().join("data")
}

/// Loads simple KEY=VALUE pairs from the workspace `.env` into the process environment without
/// overriding existing variables.
pub fn load_dotenv_into_environ() {
    let root = find_project_root();
    let env_path = match &root {
        Some(root) => root.join(".env"),
        None => match std::env::current_exe() {
            Ok(exe) => exe.with_file_name(".env"),
            Err(_) => return,
        },
    };
    let Ok(text) = std::fs::read_to_string(&env_path) else { return };
    if let Some(root) = root.filter(|_| std::env::var_os("MOD_ROOT").is_none()) {
        // SAFETY: called once at startup before any other thread is spawned.
        unsafe { std::env::set_var("MOD_ROOT", root) };
    }
    for raw in text.lines() {
        let line = raw.trim();
        let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) else { continue };
        let (key, mut value) = (key.trim(), value.trim().to_string());
        if key.is_empty() || std::env::var_os(key).is_some() {
            continue;
        }
        if value.len() >= 2 && (value.starts_with('"') && value.ends_with('"') || value.starts_with('\'') && value.ends_with('\'')) {
            value = value[1..value.len() - 1].to_string();
        }
        for (env_key, env_val) in std::env::vars() {
            value = value.replace(&format!("${{{env_key}}}"), &env_val).replace(&format!("${env_key}"), &env_val);
        }
        // SAFETY: as above.
        unsafe { std::env::set_var(key, value) };
    }
}
