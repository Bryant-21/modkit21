use super::GroupArgs;
use super::havok::{behavior_report, missing_command, parse_group, require_file};
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "behavior", disable_help_flag = true, disable_help_subcommand = true)]
struct BehaviorCli {
    #[command(subcommand)]
    command: Option<BehaviorCommand>,
}

#[derive(Subcommand, Debug)]
enum BehaviorCommand {
    Report { path: PathBuf },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <BehaviorCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<BehaviorCli>("behavior", args)? else { return Ok(()) };
    match cli.command {
        None => Err(missing_command(&["behavior"], args)),
        Some(BehaviorCommand::Report { path }) => {
            require_file("'PATH'", &path)?;
            let report = behavior_report(&path)?;
            output(report, ctx, None, false, std::slice::from_ref(&path))
        }
    }
}
