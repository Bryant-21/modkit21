//! `creation_lib/textures/texture_dirs.py`: texture search order from the toolkit settings.
//!
//! Loose files first, then archives:
//! 1. `additional_paths` (loose), 2. the NIF's dir and its `Data` root, 3. `extracted_dir`,
//! 4. managed mods (`mods/*` whose `.game` matches), 5. `additional_paths` archives, 6. `<root_dir>/Data` archives.
use std::path::{Path, PathBuf};

use mk_core::settings::ToolkitSettings;
use renderer::{AssetContext, GameId};
use serde_json::Value;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct TextureDirs {
    pub texture_dirs: Vec<PathBuf>,
    pub user_archive_dirs: Vec<PathBuf>,
    pub base_archive_dirs: Vec<PathBuf>,
}

fn append_unique(target: &mut Vec<PathBuf>, p: PathBuf) {
    if !target.contains(&p) {
        target.push(p);
    }
}

fn add_with_data(target: &mut Vec<PathBuf>, p: &Path) {
    append_unique(target, p.to_path_buf());
    let data = p.join("Data");
    if data.is_dir() {
        append_unique(target, data);
    }
}

pub fn build_texture_dirs(
    settings: Option<&ToolkitSettings>,
    game_id: &str,
    nif_path: Option<&Path>,
    mods_root: Option<&Path>,
) -> TextureDirs {
    let mut out = TextureDirs::default();
    let paths = settings
        .map(|s| s.get_game_paths(game_id))
        .unwrap_or_default();
    let text = |key: &str| {
        paths
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };

    let additional: Vec<PathBuf> = paths
        .get("additional_paths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    for p in &additional {
        add_with_data(&mut out.texture_dirs, p);
        add_with_data(&mut out.user_archive_dirs, p);
    }
    if let Some(root) = text("root_dir") {
        add_with_data(&mut out.base_archive_dirs, &root);
    }

    // Mod-local assets go ahead of the extracted/base trees so custom materials resolve first.
    if let Some(nif_dir) = nif_path.and_then(Path::parent) {
        append_unique(&mut out.texture_dirs, nif_dir.to_path_buf());
        let mut p = nif_dir;
        for _ in 0..8 {
            let Some(parent) = p.parent() else { break };
            p = parent;
            if p.parent().is_none() {
                break;
            }
            if p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("data"))
                && p.join("Meshes").is_dir()
            {
                append_unique(&mut out.texture_dirs, p.to_path_buf());
                break;
            }
        }
    }

    if settings.is_some() {
        if let Some(extracted) = text("extracted_dir") {
            add_with_data(&mut out.texture_dirs, &extracted);
        }
        if let Some(mods_root) = mods_root {
            add_managed_mod_dirs(&mut out.texture_dirs, game_id, mods_root);
        }
    }
    out
}

fn add_managed_mod_dirs(texture_dirs: &mut Vec<PathBuf>, game_id: &str, mods_root: &Path) {
    let Ok(entries) = std::fs::read_dir(mods_root) else {
        return;
    };
    let mut mods: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    mods.sort();
    for mod_dir in mods {
        let Ok(game) = std::fs::read_to_string(mod_dir.join(".game")) else {
            continue;
        };
        let data = mod_dir.join("data");
        if game.trim() == game_id && data.is_dir() {
            append_unique(texture_dirs, data);
        }
    }
}

/// `BA2Manager.scan_directories` order: each dir then its `Data`, archives sorted case-insensitively, deduped.
pub fn archive_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in dirs {
        for d in [dir.clone(), dir.join("Data")] {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            let mut paths: Vec<PathBuf> =
                entries.filter_map(Result::ok).map(|e| e.path()).collect();
            paths.sort_by_key(|p| p.to_string_lossy().to_lowercase());
            for p in paths {
                let is_archive = p.is_file()
                    && p.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("ba2") || e.eq_ignore_ascii_case("bsa")
                    });
                let key = std::fs::canonicalize(&p)
                    .unwrap_or_else(|_| p.clone())
                    .to_string_lossy()
                    .to_lowercase();
                if is_archive && seen.insert(key) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// The renderer's asset context: loose dirs, then user archives, then base-game archives.
pub fn asset_context(
    settings: Option<&ToolkitSettings>,
    game_id: &str,
    nif_path: Option<&Path>,
    mods_root: Option<&Path>,
) -> AssetContext {
    let dirs = build_texture_dirs(settings, game_id, nif_path, mods_root);
    let archive_dirs: Vec<PathBuf> = dirs
        .user_archive_dirs
        .into_iter()
        .chain(dirs.base_archive_dirs)
        .collect();
    AssetContext {
        texture_dirs: dirs.texture_dirs,
        archives: archive_files(&archive_dirs),
        game: GameId::from_name(game_id).unwrap_or(GameId::Fo4),
    }
}
