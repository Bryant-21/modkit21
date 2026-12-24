use super::GroupArgs;
use super::havok::{missing_command, parse_group};
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{Args, Parser, Subcommand};
use serde_json::Value;
use std::path::{Path, PathBuf};
use world_renderer_native::extract;
use world_renderer_native::model::{
    CellBounds, OfflineRenderJob, Report, RenderSettings, SupportedGame, WorldSession, WorldSessionConfig,
};
use world_renderer_native::{offline, query, records};

#[derive(Parser, Debug)]
#[command(name = "world", disable_help_flag = true, disable_help_subcommand = true)]
pub struct WorldCli {
    #[command(subcommand)]
    command: Option<WorldCommand>,
}

#[derive(Subcommand, Debug)]
enum WorldCommand {
    ListWorldspaces(SourceArgs),
    Inspect(InspectArgs),
    Render(RenderArgs),
}

#[derive(Args, Debug)]
struct SourceArgs {
    #[arg(long = "plugin")]
    plugins: Vec<PathBuf>,
    #[arg(long = "data-path")]
    data_paths: Vec<PathBuf>,
    #[arg(long = "archive")]
    archives: Vec<PathBuf>,
}

#[derive(Args, Debug)]
struct BoundsArgs {
    #[arg(long = "min-x", default_value_t = -1, allow_hyphen_values = true)]
    min_x: i32,
    #[arg(long = "min-y", default_value_t = -1, allow_hyphen_values = true)]
    min_y: i32,
    #[arg(long = "max-x", default_value_t = 1, allow_hyphen_values = true)]
    max_x: i32,
    #[arg(long = "max-y", default_value_t = 1, allow_hyphen_values = true)]
    max_y: i32,
}

impl BoundsArgs {
    fn cells(&self) -> CellBounds {
        CellBounds { min_x: self.min_x, min_y: self.min_y, max_x: self.max_x, max_y: self.max_y }
    }
}

#[derive(Args, Debug)]
struct InspectArgs {
    #[command(flatten)]
    source: SourceArgs,
    #[arg(long)]
    worldspace: String,
    #[command(flatten)]
    bounds: BoundsArgs,
}

#[derive(Args, Debug)]
struct RenderArgs {
    output_path: PathBuf,
    #[command(flatten)]
    source: SourceArgs,
    #[arg(long)]
    worldspace: String,
    #[command(flatten)]
    bounds: BoundsArgs,
    #[arg(long, default_value_t = 1920, allow_hyphen_values = true)]
    width: i32,
    #[arg(long, default_value_t = 1080, allow_hyphen_values = true)]
    height: i32,
    #[arg(long = "report")]
    report_path: Option<PathBuf>,
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <WorldCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<WorldCli>("world", args)? else { return Ok(()) };
    match cli.command {
        None => Err(missing_command(&["world"], args)),
        Some(WorldCommand::ListWorldspaces(source)) => {
            let session = open_session(ctx, &source)?;
            let report = records::list_worldspaces(&session).map_err(failed)?;
            output(serde_json::to_value(report).map_err(failed)?, ctx, None, false, &[])
        }
        Some(WorldCommand::Inspect(args)) => {
            let session = open_session(ctx, &args.source)?;
            let scene = extract::load_worldspace(&session, &args.worldspace, args.bounds.cells(), RenderSettings::default())
                .map_err(failed)?;
            let report = query::scene_stats(&scene);
            output(serde_json::to_value(report).map_err(failed)?, ctx, None, false, &[])
        }
        Some(WorldCommand::Render(args)) => {
            if args.width <= 0 || args.height <= 0 {
                return Err(CliError::failed("width and height must be positive"));
            }
            let session = open_session(ctx, &args.source)?;
            let scene = extract::load_worldspace(&session, &args.worldspace, args.bounds.cells(), RenderSettings::default())
                .map_err(failed)?;
            let job = OfflineRenderJob {
                output_path: args.output_path.to_string_lossy().into_owned(),
                width: args.width as u32,
                height: args.height as u32,
                camera: None,
                settings: None,
            };
            let report = offline::render_world_scene_offscreen(&scene, &job).map_err(failed)?;
            if let Some(path) = &args.report_path {
                write_report_file(path, &report)?;
            }
            output(serde_json::to_value(report).map_err(failed)?, ctx, None, false, &[])
        }
    }
}

fn open_session(ctx: &Ctx, source: &SourceArgs) -> Result<WorldSession, CliError> {
    let game = serde_json::from_value::<SupportedGame>(Value::String(ctx.game.trim().to_lowercase()))
        .map_err(|_| CliError::failed(format!("Unsupported world renderer game: {}", ctx.game)))?;
    let names = |paths: &[PathBuf]| paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    Ok(WorldSession::from_config(WorldSessionConfig {
        game,
        plugin_paths: names(&source.plugins),
        data_paths: names(&source.data_paths),
        archive_paths: names(&source.archives),
    }))
}

fn write_report_file(path: &Path, report: &Report) -> Result<(), CliError> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    std::fs::write(path, offline::report_file_text(report)).map_err(failed)
}

fn failed(error: impl std::fmt::Display) -> CliError {
    CliError::failed(error.to_string())
}
