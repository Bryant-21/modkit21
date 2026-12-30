//! `modkit previs check|build`: load-order sources (plugin, MO2 profile) feeding the previs crate's checker.

use super::GroupArgs;
use super::havok::{missing_command, parse_group, require_dir, require_file};
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{Args, Parser, Subcommand};
use previs_native::build::{self, BuildOptions, LoadOrderSpec};
use previs_native::detect::{self, CheckRequest};
use previs_sources::{LoadOrder, SourceError, from_mo2_profile, from_modbox_profile, from_plugin};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "previs", disable_help_flag = true, disable_help_subcommand = true)]
pub struct PrevisCli {
    #[command(subcommand)]
    command: Option<PrevisCommand>,
}

#[derive(Subcommand, Debug)]
enum PrevisCommand {
    Check(SourceArgs),
    Build(BuildArgs),
}

#[derive(Args, Debug)]
struct SourceArgs {
    /// MO2 profile folder (<instance>/profiles/<name>).
    #[arg(long = "mo2-profile")]
    mo2_profile: Option<PathBuf>,
    /// ModBox21 mod-manager profile name or id ('' = first profile).
    #[arg(long = "modbox-profile")]
    modbox_profile: Option<String>,
    /// ModBox21 mod-manager library (default: the toolkit's library).
    #[arg(long)]
    library: Option<PathBuf>,
    /// With --plugin: check it against this plugin it doesn't master (e.g. PPF.esm), loaded before it. Repeatable.
    #[arg(long)]
    against: Vec<PathBuf>,
    /// One plugin, checked with its masters.
    #[arg(long)]
    plugin: Option<PathBuf>,
    /// Fallout 4 install folder (default: FO4_DIR).
    #[arg(long = "game-dir")]
    game_dir: Option<PathBuf>,
    /// Also report inconsistencies between Bethesda plugins alone (PRP-style full scan).
    #[arg(long = "include-base-conflicts")]
    include_base_conflicts: bool,
    /// Treat previs/precombines a mod deliberately disabled as broken.
    #[arg(long = "restore-disabled")]
    restore_disabled: bool,
    /// Rebuild precombined cells with at least N mod references left out of the precombines.
    #[arg(long, allow_hyphen_values = true)]
    unprecombined: Option<i64>,
    #[arg(long, allow_hyphen_values = true)]
    workers: Option<i64>,
}

#[derive(Args, Debug)]
struct BuildArgs {
    #[command(flatten)]
    source: SourceArgs,
    /// Folder for the patch plugin, its BA2, CSG and CDX (install it as a mod, loaded last).
    #[arg(long = "output")]
    output_dir: PathBuf,
    /// Patch file name; its extension follows --plugin-type.
    #[arg(long = "name")]
    patch_name: Option<String>,
    /// Scratch folder for the seed and loose output (default: <output>-work; wiped first).
    #[arg(long = "work-dir")]
    work_dir: Option<PathBuf>,
    #[arg(long, default_value = "broken", value_parser = ["broken", "plugin", "all"])]
    scope: String,
    /// Same as --scope plugin: every cell the --plugin touches.
    #[arg(long = "all-cells")]
    all_cells: bool,
    #[arg(long = "output-mode", default_value = "patch", value_parser = ["patch", "plugin"])]
    output_mode: String,
    /// An esm keeps its place ahead of plain plugins; it is written as an esp when it masters one.
    #[arg(long = "plugin-type", default_value = "esm", value_parser = ["esp", "esm"])]
    plugin_type: String,
    /// Leave the meshes and tomes loose instead of packing <Name> - Main.ba2.
    #[arg(long = "no-pack")]
    no_pack: bool,
    /// Keep the CK's 4096-unit previs cull distance on models smaller than 100 units.
    #[arg(long = "small-model-cull")]
    small_model_cull: bool,
    /// Let closed doors outdoors hide what is behind them, as doors indoors do.
    #[arg(long = "outdoor-door-gates")]
    outdoor_door_gates: bool,
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <PrevisCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<PrevisCli>("previs", args)? else { return Ok(()) };
    match cli.command {
        None => Err(missing_command(&["previs"], args)),
        Some(PrevisCommand::Check(source)) => {
            let spec = load_order(&source, ctx)?;
            check(ctx, &source, &spec)
        }
        Some(PrevisCommand::Build(build)) => build_command(&build, ctx),
    }
}

fn check(ctx: &Ctx, source: &SourceArgs, spec: &LoadOrder) -> Result<(), CliError> {
    let mut options = json!({
        "ignore_base_only": !source.include_base_conflicts,
        "restore_disabled": source.restore_disabled,
    });
    if let Some(threshold) = source.unprecombined {
        options["unprecombined_threshold"] = json!(threshold);
    }
    let request: CheckRequest = serde_json::from_value(spec.request(options)).map_err(failed)?;
    let workers = source.workers.and_then(|w| usize::try_from(w).ok());
    let report = previs_native::worker_pool(workers)
        .install(|| detect::check(&request, &|_: &str, _: usize, _: usize| {}))
        .map_err(failed)?;
    let mut data = serde_json::to_value(&report).map_err(failed)?;
    data["summary"]["load_order"] = json!(spec.label);
    output(data, ctx, Some("cells"), false, &existing_inputs(source))
}

fn build_command(build_args: &BuildArgs, ctx: &Ctx) -> Result<(), CliError> {
    let source = &build_args.source;
    let scope = if build_args.all_cells {
        if build_args.scope == "all" {
            return Err(CliError::usage("--all-cells means --scope plugin; it can't be combined with --scope all"));
        }
        "plugin"
    } else {
        build_args.scope.as_str()
    };
    if (scope == "plugin" || build_args.output_mode == "plugin") && source.plugin.is_none() {
        return Err(CliError::usage("--scope plugin and --output-mode plugin work on one plugin: give --plugin"));
    }
    let name_given = build_args.patch_name.as_deref().filter(|n| !n.is_empty());
    if build_args.output_mode == "plugin" && name_given.is_some() {
        return Err(CliError::usage("--name is for patches; --output-mode plugin keeps the plugin's name"));
    }
    let spec = load_order(source, ctx)?;
    let patch_name = match (name_given, source.against.first(), &source.plugin) {
        (Some(name), ..) => name.to_string(),
        (None, Some(against), Some(plugin)) => format!("{} - {} Patch", stem(plugin), stem(against)),
        _ => build::DEFAULT_PATCH_NAME.to_string(),
    };
    let mut check_options = json!({
        "ignore_base_only": !source.include_base_conflicts,
        "restore_disabled": source.restore_disabled,
        "rebuild_all": scope == "all",
    });
    if let Some(threshold) = source.unprecombined {
        check_options["unprecombined_threshold"] = json!(threshold);
    }
    if scope == "plugin" {
        check_options["rebuild_plugin"] = json!(source.plugin.as_deref().map(file_name));
    }
    let request: CheckRequest = serde_json::from_value(spec.request(check_options)).map_err(failed)?;
    let workers = source.workers.and_then(|w| usize::try_from(w).ok());
    let report = previs_native::worker_pool(workers)
        .install(|| detect::check(&request, &|_: &str, _: usize, _: usize| {}))
        .map_err(failed)?;
    let output_dir = &build_args.output_dir;
    let work_dir = build_args.work_dir.clone().unwrap_or_else(|| {
        let mut name = output_dir.file_name().unwrap_or_default().to_os_string();
        name.push("-work");
        output_dir.with_file_name(name)
    });
    let required_masters: Vec<String> = match &source.plugin {
        Some(plugin) if !source.against.is_empty() => {
            source.against.iter().map(|p| file_name(p)).chain([file_name(plugin)]).collect()
        }
        _ => vec![],
    };
    let today = chrono::Local::now().date_naive();
    let date = previs_native::metadata::pack_generation_date(
        chrono::Datelike::year(&today),
        chrono::Datelike::month(&today),
        chrono::Datelike::day(&today),
    )
    .map_err(failed)?;
    let options = BuildOptions {
        work_dir,
        patch_name,
        into_plugin: if build_args.output_mode == "plugin" { source.plugin.clone() } else { None },
        pack: !build_args.no_pack,
        required_masters,
        plugin_type: build_args.plugin_type.clone(),
        workers,
        small_model_cull: build_args.small_model_cull,
        outdoor_gates: build_args.outdoor_door_gates,
        date,
    };
    let order = LoadOrderSpec { plugins: spec.plugins.clone(), data_sources: spec.data_sources(), base_plugins: spec.base_plugins.clone() };
    let result = build::build_patch(&order, &report, output_dir, &options, &|message| eprintln!("{message}")).map_err(failed)?;
    let outcome = result.patch_outcome.as_ref();
    let text = |path: &Option<PathBuf>| path.as_deref().map_or(Value::Null, |p| json!(path_text(p)));
    let summary = json!({
        "load_order": spec.label,
        "output_mode": build_args.output_mode,
        "patch": text(&result.patch),
        "archive": text(&result.archive),
        "cells_patched": outcome.map_or(0, |o| o.cells.len()),
        "cells_not_rebuilt": outcome.map_or(vec![], |o| o.unchanged.clone()),
        "cells_added": outcome.map_or(vec![], |o| o.added_cells.clone()),
        "skipped": result.skipped(),
        "before": report.summary,
        "after": result.recheck.as_ref().map(|r| &r.summary),
    });
    output(summary, ctx, None, false, &existing_inputs(source))
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// Click validates `exists=True` path options before the command body runs.
fn existing_inputs(source: &SourceArgs) -> Vec<PathBuf> {
    let mut inputs: Vec<PathBuf> = [&source.mo2_profile, &source.library, &source.plugin, &source.game_dir]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    inputs.extend(source.against.iter().cloned());
    inputs
}

/// Source resolution for the CLI: one plugin or one MO2 profile.
fn load_order(source: &SourceArgs, ctx: &Ctx) -> Result<LoadOrder, CliError> {
    if let Some(profile) = &source.mo2_profile {
        require_dir("'--mo2-profile'", profile)?;
    }
    if let Some(library) = &source.library {
        require_dir("'--library'", library)?;
    }
    for against in &source.against {
        require_file("'--against'", against)?;
    }
    if let Some(plugin) = &source.plugin {
        require_file("'--plugin'", plugin)?;
    }
    if let Some(game_dir) = &source.game_dir {
        require_dir("'--game-dir'", game_dir)?;
    }
    let chosen = [source.mo2_profile.is_some(), source.modbox_profile.is_some(), source.plugin.is_some()]
        .iter()
        .filter(|c| **c)
        .count();
    if chosen != 1 {
        return Err(CliError::usage("give exactly one of --mo2-profile, --modbox-profile, --plugin"));
    }
    if !source.against.is_empty() && source.plugin.is_none() {
        return Err(CliError::usage("--against works with --plugin"));
    }
    if let Some(wanted) = &source.modbox_profile {
        let library = source.library.clone().unwrap_or_else(|| ctx.db_dir.join("mod_manager").join("library"));
        return from_modbox_profile(&library, wanted).map_err(source_error);
    }
    let game_dir = match &source.game_dir {
        Some(dir) => dir.clone(),
        None => match std::env::var("FO4_DIR").ok().filter(|v| !v.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => return Err(CliError::failed("FO4_DIR is not set in .env or environment")),
        },
    };
    match (&source.mo2_profile, &source.plugin) {
        (Some(profile), _) => from_mo2_profile(profile, &game_dir).map_err(source_error),
        (None, Some(plugin)) => from_plugin(plugin, &game_dir, &source.against).map_err(source_error),
        (None, None) => unreachable!("exactly one source is checked above"),
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn failed(error: impl std::fmt::Display) -> CliError {
    CliError::failed(error.to_string())
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn source_error(error: SourceError) -> CliError {
    match error {
        SourceError::Failed(message) => CliError::failed(message),
        SourceError::Io(error) => CliError::io(error),
        SourceError::BadParameter { hint, message } => CliError::bad_parameter(hint, message),
    }
}
