//! Mod-shaped authoring over the `mods/<name>/yaml` workflow.

use super::args::{Pos, Spec};
use super::io::*;
use crate::commands::GroupArgs;
use crate::error::CliError;
use crate::output::Ctx;
use crate::workspace;
use crate::pyjson::py_repr;
use esp_authoring_core::mod_authoring::{build_plugin, get_plugin_ext, serialize_plugin, validate_authoring};
use std::path::{Path, PathBuf};

fn progress(message: &str) {
    println!("{message}");
}

/// `_resolve_mod_game`: explicit `--game`, else `mods/<name>/.game`, else the context game.
fn resolve_mod_game(ctx: &Ctx, fallback: &str, mod_name: &str) -> String {
    if ctx.game_explicit {
        return fallback.to_string();
    }
    let game_file = workspace::app_root().join("mods").join(mod_name).join(".game");
    match std::fs::read_to_string(game_file) {
        Ok(text) => text.trim().to_string(),
        Err(_) => fallback.to_string(),
    }
}

fn patch_yaml_dir(mod_dir: &Path, patch: &str) -> PathBuf {
    mod_dir.join("patches").join(patch).join("yaml")
}

fn patch_plugin_name(mod_dir: &Path, patch: &str) -> String {
    let manifest = patch_yaml_dir(mod_dir, patch).join("plugin.yaml");
    if let Ok(bytes) = std::fs::read(manifest) {
        let text: String = String::from_utf8_lossy(&bytes).chars().take(2048).collect();
        if let Some(line) = text.lines().find_map(|l| l.strip_prefix("plugin:"))
            && let Some(name) = line.split_whitespace().next()
        {
            return name.to_string();
        }
    }
    format!("{patch}.esp")
}

fn list_patches(mod_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(mod_dir.join("patches"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir() && e.path().join("yaml").join("plugin.yaml").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn validate_dir(yaml_dir: &Path) -> Result<(Vec<serde_json::Value>, usize), CliError> {
    validate_authoring(yaml_dir).map_err(esp_err)
}

pub fn build_mod(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("name")]).flag("--skip-validate").flag("--all").val("--patch");
    let Some(run) = begin(args, ctx, &["build-mod"], spec)? else { return Ok(()) };
    let p = &run.p;
    let name = p.pos("name");
    let game = resolve_mod_game(ctx, &run.game, name);
    let mod_dir = workspace::app_root().join("mods").join(name);
    let data_folder = game_data_dir(&game);
    let skip_validate = p.flag("skip_validate");
    let patch_name = p.val("patch");

    if patch_name.is_none() {
        let yaml_dir = mod_dir.join("yaml");
        if !yaml_dir.is_dir() {
            return Err(fail(format!("{} not found", yaml_dir.display())));
        }
        if !skip_validate {
            println!("Validating {name}...");
            let (errors, checked) = validate_dir(&yaml_dir)?;
            if !errors.is_empty() {
                for err in &errors {
                    eprintln!("  ERROR: {}", py_repr(err));
                }
                return Err(fail(format!("Validation found {} error(s)", errors.len())));
            }
            println!("  OK ({checked} FormKeys checked)");
        }
        let output = mod_dir.join(format!("{name}.{}", get_plugin_ext(&mod_dir, None)));
        let mut report = progress;
        build_plugin(&yaml_dir, &output, &game, data_folder.as_deref(), Some(&mut report)).map_err(esp_err)?;
        println!("Built: {}", output.display());
    }

    if p.flag("all") || patch_name.is_some() {
        let patches = match patch_name {
            Some(name) => vec![name.to_string()],
            None => list_patches(&mod_dir),
        };
        if patches.is_empty() {
            println!("No patches found.");
            return Ok(());
        }
        for patch in patches {
            let yaml_dir = patch_yaml_dir(&mod_dir, &patch);
            if !yaml_dir.is_dir() {
                eprintln!("WARNING: {} not found — skipping", yaml_dir.display());
                continue;
            }
            let output = mod_dir.join(patch_plugin_name(&mod_dir, &patch));
            if !skip_validate {
                println!("Validating patch {patch}...");
                match validate_dir(&yaml_dir) {
                    Ok((errors, _)) if !errors.is_empty() => {
                        for err in &errors {
                            eprintln!("  ERROR: {}", py_repr(err));
                        }
                        println!("WARNING: Patch {patch} has {} validation error(s)", errors.len());
                    }
                    Ok((_, checked)) => println!("  OK ({checked} FormKeys checked)"),
                    Err(e) => eprintln!("WARNING: Validation failed for {patch}: {}", e.message),
                }
            }
            let mut report = progress;
            match build_plugin(&yaml_dir, &output, &game, data_folder.as_deref(), Some(&mut report)) {
                Ok(_) => println!("Built patch: {}", output.display()),
                Err(e) => eprintln!("ERROR building patch {patch}: {}", e.message()),
            }
        }
    }
    Ok(())
}

pub fn inspect_mod(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("esp_path")]).val("--name").val("--output-dir");
    let Some(run) = begin(args, ctx, &["inspect-mod"], spec)? else { return Ok(()) };
    let p = &run.p;
    let esp_text = p.pos("esp_path");
    let esp_file = PathBuf::from(esp_text);
    if !esp_file.is_file() {
        return Err(fail(format!("Plugin not found: {esp_text}")));
    }
    let name = p
        .val("name")
        .map(String::from)
        .unwrap_or_else(|| esp_file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let out = match p.val("output_dir") {
        Some(dir) => PathBuf::from(dir),
        None => workspace::app_root().join("mods").join(&name),
    };
    let mut report = progress;
    let yaml_dir = serialize_plugin(&esp_file, &out, &run.game, Some(&mut report)).map_err(esp_err)?;
    println!("Serialized to: {}", yaml_dir.display());
    Ok(())
}

pub fn import_mod(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let spec = Spec::new(vec![Pos::One("name")]).val("--plugin-path").val("--patch");
    let Some(run) = begin(args, ctx, &["import-mod"], spec)? else { return Ok(()) };
    let p = &run.p;
    let name = p.pos("name");
    let game = resolve_mod_game(ctx, &run.game, name);
    let mod_dir = workspace::app_root().join("mods").join(name);

    let (target_yaml, plugin_file) = match p.val("patch") {
        Some(patch) => {
            let yaml = patch_yaml_dir(&mod_dir, patch);
            if !yaml.is_dir() {
                return Err(fail(format!("{} not found — patch not set up", yaml.display())));
            }
            (yaml, patch_plugin_name(&mod_dir, patch))
        }
        None => {
            let yaml = mod_dir.join("yaml");
            if !yaml.is_dir() {
                return Err(fail(format!("{} not found — not a known mod", yaml.display())));
            }
            (yaml, format!("{name}.{}", get_plugin_ext(&mod_dir, None)))
        }
    };
    let esp_file = match p.val("plugin_path") {
        Some(path) => PathBuf::from(path),
        None => match game_data_dir(&game) {
            Some(data) => data.join(&plugin_file),
            None => return Err(fail(format!("Cannot resolve game Data/ dir for {game}"))),
        },
    };
    if !esp_file.is_file() {
        return Err(fail(format!("{} not found. Deploy the mod first, edit in CK, then import.", esp_file.display())));
    }

    let temp_dir = mod_dir.join("_import_tmp");
    if temp_dir.is_dir() {
        std::fs::remove_dir_all(&temp_dir).map_err(CliError::io)?;
    }
    println!("Importing CK changes from {}...", esp_file.display());
    let mut report = progress;
    let result = serialize_plugin(&esp_file, &temp_dir, &game, Some(&mut report)).map_err(esp_err).and_then(|yaml_dir| {
        if target_yaml.is_dir() {
            std::fs::remove_dir_all(&target_yaml).map_err(CliError::io)?;
        }
        move_dir(&yaml_dir, &target_yaml).map_err(CliError::io)
    });
    let _ = std::fs::remove_dir_all(&temp_dir);
    result?;
    println!("Imported CK changes to: {}", target_yaml.display());
    println!("Run 'git diff' to review what changed.");
    Ok(())
}

/// `shutil.move` for a directory: rename, falling back to copy-and-delete across volumes.
fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_tree(from, to)?;
    std::fs::remove_dir_all(from)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
