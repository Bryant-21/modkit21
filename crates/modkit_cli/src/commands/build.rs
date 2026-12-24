use super::GroupArgs;
use super::build_tools;
use super::data::{parse, route};
use super::havok::graph_differences;
use crate::pyjson::py_repr;
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::workspace;
use clap::{Parser, Subcommand};
use esp_authoring_core::plugin_runtime::validate_authoring_native;
use mk_build::packer::{PackOptions, pack_mod};
use mk_build::BuildError;
use mk_build::hooks_native::NativeHooks;
use mk_core::fo4_version::detect_fo4_version;
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "build", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
struct BuildCli {
    #[arg(long, allow_hyphen_values = true)]
    game: Option<String>,
    #[command(subcommand)]
    command: BuildCmd,
}

#[derive(Subcommand, Debug)]
enum BuildCmd {
    Extract {
        #[arg(long, allow_hyphen_values = true)]
        install_dir: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        output_dir: Option<String>,
        #[arg(long)]
        smart: bool,
        #[arg(long)]
        workers: Option<usize>,
        #[arg(long, default_value_t = 8)]
        file_workers: usize,
        #[arg(long, allow_hyphen_values = true)]
        unreal_usmap: Option<String>,
    },
    Pack {
        mod_name: String,
        #[arg(long)]
        pc: bool,
        #[arg(long)]
        xbox: bool,
        #[arg(long)]
        ps: bool,
        #[arg(long, default_value_t = 0)]
        pc_max_res: u32,
        #[arg(long)]
        pc_effects_max_res: Option<u32>,
        #[arg(long, default_value_t = 0)]
        xbox_max_res: u32,
        #[arg(long)]
        xbox_effects_max_res: Option<u32>,
        #[arg(long, default_value_t = 0)]
        ps_max_res: u32,
        #[arg(long)]
        ps_effects_max_res: Option<u32>,
        #[arg(long, default_value_t = 16.0)]
        archive_max_size_gb: f64,
        #[arg(long)]
        expanded_archives: bool,
        #[arg(long, default_value = "og")]
        ba2_target: String,
    },
    Validate {
        mod_name: String,
        #[arg(long)]
        verbose: bool,
    },
    StripMaster {
        esp_path: String,
        master_name: String,
        #[arg(long)]
        output: Option<String>,
    },
    PackHkx {
        xml_path: String,
        hkx_path: String,
        #[arg(long)]
        verify: bool,
    },
    UnpackHkx {
        hkx_path: String,
        xml_path: Option<String>,
    },
    GenClassxml {
        exe: String,
        game_data: String,
        out_dir: String,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <BuildCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    if route("build", &args.args)?.is_none() {
        return Ok(());
    }
    let cli = parse::<BuildCli>("build", &args.args)?;
    let mut ctx = ctx.clone();
    if let Some(game) = cli.game {
        ctx.game = game;
    }
    match cli.command {
        BuildCmd::Extract { install_dir, output_dir, smart, workers, file_workers, unreal_usmap } => {
            build_tools::extract(&ctx, build_tools::ExtractArgs { install_dir, output_dir, smart, workers, file_workers, unreal_usmap })
        }
        BuildCmd::Pack {
            mod_name,
            pc,
            xbox,
            ps,
            pc_max_res,
            pc_effects_max_res,
            xbox_max_res,
            xbox_effects_max_res,
            ps_max_res,
            ps_effects_max_res,
            archive_max_size_gb,
            expanded_archives,
            ba2_target,
        } => pack(
            &mod_name,
            PackFlags {
                pc,
                xbox,
                ps,
                pc_max_res,
                pc_effects_max_res,
                xbox_max_res,
                xbox_effects_max_res,
                ps_max_res,
                ps_effects_max_res,
                archive_max_size_gb,
                expanded_archives,
                ba2_target,
            },
            &ctx,
        ),
        BuildCmd::Validate { mod_name, verbose } => validate(&mod_name, verbose),
        BuildCmd::StripMaster { esp_path, master_name, output } => {
            build_tools::strip_master(&esp_path, &master_name, output.as_deref())
        }
        BuildCmd::PackHkx { xml_path, hkx_path, verify } => pack_hkx(&xml_path, &hkx_path, verify, &ctx),
        BuildCmd::UnpackHkx { hkx_path, xml_path } => unpack_hkx(&hkx_path, xml_path),
        BuildCmd::GenClassxml { exe, game_data, out_dir } => build_tools::gen_classxml(&exe, &game_data, &out_dir),
    }
}

pub(super) fn map_build(_command: &str, error: BuildError) -> CliError {
    CliError::failed(error.to_string())
}

/// Python `_resolve_mod_game`: an explicit `--game` wins, then `mods/<name>/.game`, then the default.
pub(super) fn resolve_mod_game(ctx: &Ctx, mod_name: &str) -> String {
    let game_file = workspace::app_root().join("mods").join(mod_name).join(".game");
    if !ctx.game_explicit
        && game_file.is_file()
        && let Ok(text) = std::fs::read_to_string(&game_file)
    {
        return text.trim().to_string();
    }
    ctx.game.clone()
}

/// Python `_resolve_game_data_dir`: `<GAME>_DIR` from the environment (`.env` is loaded at startup).
pub(super) fn game_data_dir(game: &str, data_dir: Option<String>) -> Result<PathBuf, CliError> {
    if let Some(dir) = data_dir {
        return Ok(PathBuf::from(dir));
    }
    let var = format!("{}_DIR", game.to_uppercase());
    match std::env::var(&var).ok().filter(|v| !v.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir).join("Data")),
        None => Err(CliError::failed(format!("{var} is not set in .env or environment"))),
    }
}

/// Python `gib_to_bytes`.
pub(super) fn gib_to_bytes(gib: f64) -> Result<u64, CliError> {
    if gib <= 0.0 {
        return Err(CliError::failed("archive max size must be greater than 0 GiB"));
    }
    Ok((gib * 1024f64.powi(3)) as u64)
}

/// Click's `Choice` check for a value the parser accepted as free text.
pub(super) fn check_choice(hint: &str, value: &str, choices: &[&str]) -> Result<(), CliError> {
    if choices.contains(&value) {
        return Ok(());
    }
    let listed = choices.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ");
    Err(CliError::usage(format!("Invalid value for '{hint}': '{value}' is not one of {listed}.")))
}

struct PackFlags {
    pc: bool,
    xbox: bool,
    ps: bool,
    pc_max_res: u32,
    pc_effects_max_res: Option<u32>,
    xbox_max_res: u32,
    xbox_effects_max_res: Option<u32>,
    ps_max_res: u32,
    ps_effects_max_res: Option<u32>,
    archive_max_size_gb: f64,
    expanded_archives: bool,
    ba2_target: String,
}

fn pack(mod_name: &str, flags: PackFlags, ctx: &Ctx) -> Result<(), CliError> {
    check_choice("--ba2-target", &flags.ba2_target, &["auto", "og", "nextgen"])?;
    let game = resolve_mod_game(ctx, mod_name);
    let archive_max_bytes = gib_to_bytes(flags.archive_max_size_gb)?;
    let pc = flags.pc || (!flags.xbox && !flags.ps);
    let root = workspace::app_root();
    let game_dir = std::env::var(format!("{}_DIR", game.to_uppercase())).unwrap_or_default();
    if game == "fo4" && flags.ba2_target == "auto" && detect_fo4_version(&game_dir).is_none() {
        eprintln!(
            "WARNING:modkit.packer:Could not detect Fallout4.exe version; using nextgen BA2s. Set --ba2-target og for an older install."
        );
    }
    let options = PackOptions {
        pc,
        xbox: flags.xbox,
        ps: flags.ps,
        pc_max_res: flags.pc_max_res,
        pc_effects_max_res: flags.pc_effects_max_res,
        xbox_max_res: flags.xbox_max_res,
        xbox_effects_max_res: flags.xbox_effects_max_res,
        ps_max_res: flags.ps_max_res,
        ps_effects_max_res: flags.ps_effects_max_res,
        game: game.clone(),
        game_dir,
        project_root: Some(root.clone()),
        resource_dir: Some(root.join("resource")),
        archive_max_bytes: Some(archive_max_bytes),
        expanded_archives: flags.expanded_archives,
        fo4_ba2_target: flags.ba2_target.clone(),
        ..PackOptions::new(mod_name)
    };
    pack_mod(&options, &NativeHooks).map_err(|e| map_build("modkit build pack", e))?;
    output(
        json!({"mod": mod_name, "game": game, "requested_ba2_target": flags.ba2_target, "result": null}),
        ctx,
        None,
        false,
        &[],
    )
}

fn validate(mod_name: &str, verbose: bool) -> Result<(), CliError> {
    println!("Validating {mod_name}...");
    let yaml_dir = workspace::app_root().join("mods").join(mod_name).join("yaml");
    if !yaml_dir.is_dir() {
        return Err(CliError::failed(format!("{} not found", yaml_dir.display())));
    }
    let (errors, checked) = validate_authoring_native(&yaml_dir.to_string_lossy())
        .map_err(|e| CliError::failed(e.to_string()))?;
    if verbose {
        println!("Scanned {checked} FormKey reference(s) under {}", yaml_dir.display());
    }
    if errors.is_empty() {
        println!("OK \u{2014} {checked} FormKey references validated, no errors.");
        return Ok(());
    }
    println!("\nVALIDATION ERRORS ({}):\n", errors.len());
    for (file, line, formkey, reason) in &errors {
        println!("  {file}:{line}");
        println!("    {formkey} \u{2014} {reason}");
        println!();
    }
    println!("{} error(s) in {checked} FormKey references checked. Build aborted.", errors.len());
    std::process::exit(1);
}

fn pack_hkx(xml_path: &str, hkx_path: &str, verify: bool, ctx: &Ctx) -> Result<(), CliError> {
    let xml = std::fs::read_to_string(xml_path).map_err(CliError::io)?;
    let binary = havok_native::api::havok_xml_to_hkx(&xml).map_err(|e| CliError::failed(e.to_string()))?;
    if verify {
        let decoded = havok_native::api::havok_hkx_to_xml(&binary).map_err(|e| CliError::failed(e.to_string()))?;
        let differences = graph_differences(&xml, &decoded)?;
        if let Some(first) = differences.first() {
            return Err(CliError::failed(format!(
                "HKX verification failed: {} decoded field differences; first: {}. Output was not written.",
                differences.len(),
                py_repr(first)
            )));
        }
    }
    std::fs::write(hkx_path, &binary).map_err(CliError::io)?;
    output(
        json!({"output": resolved(Path::new(hkx_path)), "bytes": binary.len(), "verified": verify}),
        ctx,
        None,
        false,
        &[],
    )
}

fn unpack_hkx(hkx_path: &str, xml_path: Option<String>) -> Result<(), CliError> {
    let bytes = std::fs::read(hkx_path).map_err(CliError::io)?;
    let xml = havok_native::api::havok_hkx_to_xml(&bytes).map_err(|e| CliError::failed(e.to_string()))?;
    let out = xml_path.unwrap_or_else(|| Path::new(hkx_path).with_extension("xml").display().to_string());
    // Python's text-mode write translates "\n" to "\r\n" on Windows.
    let text = if cfg!(windows) { xml.replace('\n', "\r\n") } else { xml };
    std::fs::write(&out, text).map_err(CliError::io)?;
    println!("Unpacked: {out}");
    Ok(())
}

/// Python `Path.resolve()` for a path that may not exist yet: canonical parent plus the file name.
pub(super) fn resolved(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let strip = |p: PathBuf| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    if let Ok(real) = absolute.canonicalize() {
        return strip(real).display().to_string();
    }
    match (absolute.parent().and_then(|p| p.canonicalize().ok()), absolute.file_name()) {
        (Some(parent), Some(name)) => strip(parent).join(name).display().to_string(),
        _ => absolute.display().to_string(),
    }
}
