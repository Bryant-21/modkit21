//! `modkit material`: options go to material_upgrade_native in its JSON form; the decisions stay in that crate.

use super::GroupArgs;
use super::archive::{check_choice, check_existing, parse, parse_float, parse_int, resolve};
use super::data::route;
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{ArgAction, Args, Parser, Subcommand};
use material_upgrade_native::options::UpgradeOptions;
use material_upgrade_native::{plan_upgrade_report, run_upgrade};
use serde_json::{Value, json};

const CLASSES: [&str; 9] = [
    "metal", "painted", "wood", "fabric", "stone", "organic", "other", "skin", "grass",
];
const DEFAULT_CLASSES: [&str; 7] = ["metal", "painted", "wood", "fabric", "stone", "organic", "other"];
const METAL_MODES: [&str; 5] = ["fitted", "off", "envmap", "mask", "user-mask"];

#[derive(Parser, Debug)]
#[command(
    name = "material",
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct MaterialCli {
    #[command(subcommand)]
    command: MaterialCmd,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum MaterialCmd {
    #[command(name = "upgrade-v22")]
    UpgradeV22(Box<UpgradeArgs>),
    /// The `read_bgsm`/`read_bgem` dict as JSON, for tools/re probes.
    Dump { path: String },
}

#[derive(Args, Debug)]
struct UpgradeArgs {
    #[arg(required = true, num_args = 1..)]
    sources: Vec<String>,
    #[arg(short = 'o', long = "output")]
    output_dir: Option<String>,
    #[arg(long)]
    dry_run: bool,
    #[arg(long = "class")]
    classes: Vec<String>,
    #[arg(long = "metal", default_value = "fitted")]
    metal_mode: String,
    #[arg(long = "metal-mask-dir")]
    metal_mask_dir: Option<String>,
    #[arg(long = "smoothness-gain", default_value = "1.0")]
    smoothness_gain: String,
    #[arg(long)]
    knee: Option<String>,
    #[arg(long = "materials", action = ArgAction::SetTrue, overrides_with = "no_materials")]
    materials: bool,
    #[arg(long = "no-materials", action = ArgAction::SetTrue, overrides_with = "materials")]
    no_materials: bool,
    #[arg(long = "nifs", action = ArgAction::SetTrue, overrides_with = "no_nifs")]
    nifs: bool,
    #[arg(long = "no-nifs", action = ArgAction::SetTrue, overrides_with = "nifs")]
    no_nifs: bool,
    #[arg(long)]
    terrain: bool,
    #[arg(long = "plugin")]
    plugins: Vec<String>,
    #[arg(long = "terrain-size", default_value = "1024")]
    terrain_size: String,
    #[arg(long = "worldspace")]
    worldspaces: Vec<String>,
    #[arg(long = "terrain-sidecars", action = ArgAction::SetTrue, overrides_with = "no_terrain_sidecars")]
    terrain_sidecars: bool,
    #[arg(long = "no-terrain-sidecars", action = ArgAction::SetTrue, overrides_with = "terrain_sidecars")]
    no_terrain_sidecars: bool,
    #[arg(long = "exclude-file")]
    exclude_file: Option<String>,
    #[arg(long = "prefix")]
    prefixes: Vec<String>,
    #[arg(long, default_value = "4")]
    workers: String,
    #[arg(long = "units", action = ArgAction::SetTrue, overrides_with = "no_units")]
    units: bool,
    #[arg(long = "no-units", action = ArgAction::SetTrue, overrides_with = "units")]
    no_units: bool,
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <MaterialCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    // `dump` is absent from the captured help tree, so `route` would reject it.
    if args.args.first().map(String::as_str) != Some("dump") && route("material", &args.args)?.is_none() {
        return Ok(());
    }
    let cli = parse::<MaterialCli>("material", &args.args)?;
    match cli.command {
        MaterialCmd::UpgradeV22(upgrade) => upgrade_v22(*upgrade, ctx),
        MaterialCmd::Dump { path } => dump(&path, ctx),
    }
}

fn dump(path: &str, ctx: &Ctx) -> Result<(), CliError> {
    check_existing("'PATH'", path, true, false)?;
    let file = resolve(path);
    let bytes = std::fs::read(&file).map_err(CliError::io)?;
    let parsed = if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("bgem")) {
        materials_native::bgem::parse(&bytes).map(serde_json::to_value)
    } else {
        materials_native::bgsm::parse(&bytes).map(serde_json::to_value)
    };
    let data = parsed
        .map_err(|err| CliError::failed(err.to_string()))?
        .map_err(|err| CliError::failed(err.to_string()))?;
    output(data, ctx, None, false, &[file])
}

/// Click's boolean flag pair (`--x/--no-x`): the last one given wins, else the default.
fn toggle(on: bool, off: bool, default: bool) -> bool {
    if on {
        true
    } else if off {
        false
    } else {
        default
    }
}

fn upgrade_v22(a: UpgradeArgs, ctx: &Ctx) -> Result<(), CliError> {
    for source in &a.sources {
        check_existing("'SOURCES...'", source, true, true)?;
    }
    check_choice("'--metal'", &a.metal_mode, &METAL_MODES)?;
    for class in &a.classes {
        check_choice("'--class'", class, &CLASSES)?;
    }
    if let Some(dir) = &a.metal_mask_dir {
        check_existing("'--metal-mask-dir'", dir, false, true)?;
    }
    for plugin in &a.plugins {
        check_existing("'--plugin'", plugin, true, false)?;
    }
    if let Some(file) = &a.exclude_file {
        check_existing("'--exclude-file'", file, true, false)?;
    }
    let smoothness_gain = parse_float("'--smoothness-gain'", &a.smoothness_gain)?;
    let knee = a
        .knee
        .as_deref()
        .map(|knee| parse_float("'--knee'", knee))
        .transpose()?;
    let terrain_size = parse_int("'--terrain-size'", &a.terrain_size)?;
    let workers = parse_int("'--workers'", &a.workers)?;
    let dry_run = a.dry_run;
    if !dry_run && a.output_dir.is_none() {
        return Err(CliError::usage("--output is required unless --dry-run"));
    }
    let exclude_paths: Vec<String> = match &a.exclude_file {
        Some(file) => std::fs::read_to_string(file)
            .map_err(CliError::io)?
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect(),
        None => Vec::new(),
    };
    let classes: Vec<&str> = if a.classes.is_empty() {
        DEFAULT_CLASSES.to_vec()
    } else {
        a.classes.iter().map(String::as_str).collect()
    };
    let include_units = toggle(a.units, a.no_units, false);

    let options = json!({
        "sources": a.sources.iter().map(|s| resolve(s).display().to_string()).collect::<Vec<_>>(),
        "output": a.output_dir.as_deref().map(|dir| resolve(dir).display().to_string()).unwrap_or_default(),
        "classes": classes,
        "metal_mode": a.metal_mode,
        "metal_mask_dir": a.metal_mask_dir.as_deref().map(|dir| resolve(dir).display().to_string()),
        "smoothness_gain": smoothness_gain,
        "knee": knee,
        "include_materials": toggle(a.materials, a.no_materials, true),
        "include_nifs": toggle(a.nifs, a.no_nifs, false),
        "include_terrain": a.terrain,
        "plugins": a.plugins.iter().map(|p| resolve(p).display().to_string()).collect::<Vec<_>>(),
        "terrain_layer_size": terrain_size,
        "terrain_sidecars": toggle(a.terrain_sidecars, a.no_terrain_sidecars, true),
        "terrain_worldspaces": a.worldspaces,
        "exclude_paths": exclude_paths,
        "include_prefixes": a.prefixes,
        "workers": workers,
    });
    let opts = UpgradeOptions::from_json(&options.to_string()).map_err(CliError::usage)?;

    let json_fmt = matches!(ctx.fmt.as_str(), "json" | "jsonl");
    let text = if dry_run {
        plan_upgrade_report(&opts)
    } else {
        let mut progress = |done: usize, total: usize, message: &str| {
            if !json_fmt {
                eprint!("\r{message}: {done}/{total}");
            }
            true
        };
        run_upgrade(&opts, &mut progress)
    }
    .map_err(CliError::failed)?;
    if !dry_run && !json_fmt {
        eprintln!();
    }

    let mut report: Value = serde_json::from_str(&text).map_err(|err| CliError::failed(err.to_string()))?;
    if !include_units {
        if let Some(map) = report.as_object_mut() {
            map.remove("units");
            map.remove("texture_outputs");
        }
        let written = report["result"]["written"].as_array().map(Vec::len);
        if let Some(count) = written {
            report["result"]["written"] = json!(count);
        }
    }
    output(report, ctx, None, false, &[])
}
