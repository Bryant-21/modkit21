//! `modkit ck`: `dialogue`, `previs` and `animdata` drive the Creation Kit through the ck crate. The previs plugin
//! merge is `esp_authoring_core::previs_merge`; animdata's pre-check is the `EditorSession` validator.

use super::{GroupArgs, stub};
use crate::error::CliError;
use crate::output::Ctx;
use crate::workspace;
use ck_native::automation::{
    AnimDataOptions, CkError, CkJob, ProcessRunner, export_dialogue, generate_anim_data, run_previs,
};
use ck_native::native_steps::{CheckLine, NativePrevisMerger, check_plugin_errors_before_animdata as check_plugin};
use mk_build::deployer::{DeployOptions, deploy_mod};
use mk_build::hooks_native::NativeHooks;
use clap::error::ErrorKind;
use clap::{ArgAction, Parser, Subcommand};
use regex::Regex;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "ck", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
struct CkCli {
    #[arg(long)]
    game: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum Cmd {
    Previs {
        name: String,
        #[arg(long = "clean", action = ArgAction::SetTrue, overrides_with = "no_clean")]
        clean: bool,
        #[arg(long = "no-clean", action = ArgAction::SetTrue, overrides_with = "clean")]
        no_clean: bool,
    },
    Dialogue {
        name: String,
    },
    Animdata {
        name: String,
    },
    /// Generate AnimTextData without launching the Creation Kit.
    Animtext {
        name: String,
    },
}

/// Parses a group's arguments. `Ok(None)` means the stub owns the outcome (help, missing or unknown
/// command), which keeps those messages identical to the other unported groups.
pub(super) fn parse_group<T: Parser>(group: &str, args: &[String]) -> Result<Option<T>, CliError> {
    if args.iter().any(|a| a == "--help") {
        return Ok(None);
    }
    match T::try_parse_from(std::iter::once(group).chain(args.iter().map(String::as_str))) {
        Ok(cli) => Ok(Some(cli)),
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::DisplayHelp
                    | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                    | ErrorKind::MissingSubcommand
                    | ErrorKind::InvalidSubcommand
            ) =>
        {
            Ok(None)
        }
        Err(e) => {
            let rendered = e.render().to_string();
            let first = rendered.lines().next().unwrap_or_default();
            Err(CliError::usage(first.trim_start_matches("error: ").to_string()))
        }
    }
}

/// `.env` value for `key`: the process environment first, then the workspace `.env` file.
pub(super) fn env_or_dotenv(key: &str) -> String {
    if let Some(value) = std::env::var(key).ok().filter(|v| !v.is_empty()) {
        return value;
    }
    let Ok(text) = fs::read_to_string(workspace::app_root().join(".env")) else {
        return String::new();
    };
    let prefix = format!("{key}=");
    text.lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix(&prefix))
        .map(|value| value.trim().trim_matches('"').trim_matches('\'').to_string())
        .unwrap_or_default()
}

/// `--game` when given on the root, else the mod's `.game` file, else the group/default game.
pub(super) fn resolve_mod_game(game: &str, explicit: bool, name: &str) -> String {
    if explicit {
        return game.to_string();
    }
    let game_file = workspace::app_root().join("mods").join(name).join(".game");
    if game_file.is_file() {
        return fs::read_to_string(game_file).map(|text| text.trim().to_string()).unwrap_or_default();
    }
    game.to_string()
}

struct Target {
    game: String,
    game_dir: PathBuf,
    mod_dir: PathBuf,
}

fn target(game_base: &str, explicit: bool, name: &str) -> Result<Target, CliError> {
    let game = resolve_mod_game(game_base, explicit, name);
    let key = format!("{}_DIR", game.to_uppercase());
    let value = env_or_dotenv(&key);
    if value.is_empty() {
        return Err(CliError::failed(format!("{key} is not set in .env or environment")));
    }
    let mod_dir = workspace::app_root().join("mods").join(name);
    if !mod_dir.is_dir() {
        return Err(CliError::failed(format!("Mod directory not found: {}", mod_dir.display())));
    }
    Ok(Target { game, game_dir: Path::new(&value).components().collect(), mod_dir })
}

/// Plugin extension from `yaml/plugin.yaml`, else the first sibling plugin file, else `esp`.
fn plugin_ext(mod_dir: &Path) -> String {
    let yaml = fs::read_to_string(mod_dir.join("yaml").join("plugin.yaml")).unwrap_or_default();
    let head: String = yaml.chars().take(2048).collect();
    let plugin_line = Regex::new(r"(?m)^plugin:\s*(\S+)").expect("static regex");
    let ext_pattern = Regex::new(r"(?i)\.(es[plm])$").expect("static regex");
    if let Some(plugin) = plugin_line.captures(&head).map(|c| c[1].to_string())
        && let Some(ext) = ext_pattern.captures(&plugin).map(|c| c[1].to_ascii_lowercase())
    {
        return ext;
    }
    let mut names: Vec<String> = fs::read_dir(mod_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| ext_of(name).is_some())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.first().and_then(|name| ext_of(name)).unwrap_or_else(|| "esp".to_string())
}

fn ext_of(name: &str) -> Option<String> {
    let ext = Path::new(name).extension()?.to_string_lossy().to_ascii_lowercase();
    matches!(ext.as_str(), "esl" | "esp" | "esm").then_some(ext)
}

fn ck_failure(error: CkError) -> CliError {
    CliError::failed(error.to_string())
}

fn master_search_paths(game: &str, plugin_file: &Path) -> Vec<PathBuf> {
    let parent = plugin_file.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut paths = vec![parent];
    let dir = env_or_dotenv(&format!("{}_DIR", game.to_uppercase()));
    if !dir.is_empty() {
        let data = Path::new(&dir).join("Data");
        if !paths.contains(&data) {
            paths.push(data);
        }
    }
    paths
}

/// `_check_plugin_errors_before_animdata`: non-error issues are echoed, errors abort.
fn check_plugin_errors_before_animdata(plugin_file: &Path, game: &str) -> Result<(), CliError> {
    check_plugin(plugin_file, game, master_search_paths(game, plugin_file), &mut |kind, line| match kind {
        CheckLine::Log => eprintln!("{line}"),
        CheckLine::Issue => println!("{line}"),
    })
    .map_err(ck_failure)
}

fn animdata(game_base: &str, explicit: bool, name: &str) -> Result<(), CliError> {
    let target = target(game_base, explicit, name)?;
    let ext = plugin_ext(&target.mod_dir);
    let game_data_dir = target.game_dir.join("Data");
    let animtext_dir = target.mod_dir.join("data").join("meshes").join("AnimTextData");
    let mut say = |msg: &str| println!("{msg}");
    if animtext_dir.exists() {
        fs::remove_dir_all(&animtext_dir).map_err(CliError::io)?;
        say(&format!("Cleared stale AnimTextData before deploy: {}", animtext_dir.display()));
    }
    let root = workspace::app_root();
    let options = DeployOptions {
        game: target.game.clone(),
        game_data_dir: game_data_dir.clone(),
        project_root: Some(root.clone()),
        resource_dir: Some(root.join("resource")),
        ..DeployOptions::default()
    };
    deploy_mod(name, &options, &NativeHooks, &mut say).map_err(|e| super::build::map_build("modkit ck animdata", e))?;
    check_plugin_errors_before_animdata(&target.mod_dir.join(format!("{name}.esp")), &target.game)?;
    say("ESP error check passed before AnimTextData generation.");
    let job = CkJob {
        mod_name: name,
        game: &target.game,
        game_dir: &target.game_dir,
        game_data_dir: &game_data_dir,
        mod_dir: &target.mod_dir,
        plugin_ext: &ext,
    };
    let anim_options = AnimDataOptions { deploy_loose_data: false, ..AnimDataOptions::default() };
    match generate_anim_data(&job, &anim_options, &mut ProcessRunner, &mut say).map_err(ck_failure)? {
        Some(path) => println!("Output: {}", path.display()),
        None => println!("No AnimTextData was generated \u{2014} mod may not have animation bindings"),
    }
    Ok(())
}

fn animtext(game_base: &str, explicit: bool, name: &str) -> Result<(), CliError> {
    let target = target(game_base, explicit, name)?;
    let plugin = target.mod_dir.join(format!("{name}.{}", plugin_ext(&target.mod_dir).trim_start_matches('.')));
    let meshes = target.mod_dir.join("data").join("Meshes");
    let extracted = env_or_dotenv("FO4_EXTRACTED_DIR");
    let base = (!extracted.is_empty()).then(|| PathBuf::from(extracted).join("Meshes")).filter(|d| d.is_dir());
    if base.is_none() {
        return Err(CliError::failed("set FO4_EXTRACTED_DIR: vanilla character subgraphs need its Meshes"));
    }
    let count = ck_native::anim_text_data::emit::generate_anim_text_data_from_plugin(&plugin, &target.game, &meshes, &meshes, base.as_deref(), &[], None, None, &mut |msg: &str| println!("{msg}"))
        .map_err(CliError::failed)?;
    println!("Wrote {count} AnimTextData bucket file(s) to {}", meshes.join("AnimTextData").display());
    Ok(())
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <CkCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<CkCli>("ck", &args.args)? else {
        return stub("ck", &args.args);
    };
    let game_base = cli.game.unwrap_or_else(|| ctx.game.clone());
    match cli.cmd {
        Cmd::Previs { name, no_clean, .. } => {
            let target = target(&game_base, ctx.game_explicit, &name)?;
            let ext = plugin_ext(&target.mod_dir);
            let game_data_dir = target.game_dir.join("Data");
            let job = CkJob {
                mod_name: &name,
                game: &target.game,
                game_dir: &target.game_dir,
                game_data_dir: &game_data_dir,
                mod_dir: &target.mod_dir,
                plugin_ext: &ext,
            };
            let mut on_warning = |line: &str| eprintln!("{line}");
            let mut merger = NativePrevisMerger { job: &job, on_warning: &mut on_warning };
            run_previs(&job, !no_clean, &mut ProcessRunner, &mut merger, &mut |msg: &str| println!("{msg}"))
                .map_err(ck_failure)
        }
        Cmd::Animdata { name } => animdata(&game_base, ctx.game_explicit, &name),
        Cmd::Animtext { name } => animtext(&game_base, ctx.game_explicit, &name),
        Cmd::Dialogue { name } => {
            let target = target(&game_base, ctx.game_explicit, &name)?;
            let ext = plugin_ext(&target.mod_dir);
            let game_data_dir = target.game_dir.join("Data");
            let job = CkJob {
                mod_name: &name,
                game: &target.game,
                game_dir: &target.game_dir,
                game_data_dir: &game_data_dir,
                mod_dir: &target.mod_dir,
                plugin_ext: &ext,
            };
            let output = export_dialogue(&job, &mut ProcessRunner, &mut |msg: &str| println!("{msg}"))
                .map_err(ck_failure)?;
            if let Some(path) = output {
                println!("Output: {}", path.display());
            }
            Ok(())
        }
    }
}
