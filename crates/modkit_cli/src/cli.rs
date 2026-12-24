//! The clap app. Global options go before the subcommand, as in the Click app
//! (`modkit --format compact --limit 20 esp query <plugin> --type WEAP`).

use crate::catalog;
use crate::commands::{self, GroupArgs};
use crate::error::CliError;
use crate::output::Ctx;
use crate::query::{ReportOptions, parse_predicate};
use crate::workspace;
use clap::error::{ContextKind, ErrorKind};
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

pub const FORMATS: [&str; 5] = ["json", "pretty", "compact", "table", "jsonl"];

#[derive(Parser, Debug)]
#[command(name = "modkit", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
pub struct Root {
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    game: String,
    #[arg(long = "format", default_value = "json", allow_hyphen_values = true)]
    fmt: String,
    #[arg(long = "db-dir", default_value = "", allow_hyphen_values = true)]
    db_dir: String,
    #[arg(long, allow_hyphen_values = true)]
    fields: Option<String>,
    #[arg(long = "where", allow_hyphen_values = true)]
    where_: Vec<String>,
    #[arg(long, allow_hyphen_values = true)]
    items: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    limit: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    offset: Option<String>,
    #[arg(long = "count-only")]
    count_only: bool,
    #[arg(long = "group-by", allow_hyphen_values = true)]
    group_by: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    output: Option<String>,
    #[arg(long)]
    pub help: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct VersionArgs {
    #[arg(long)]
    pub workspace: Option<PathBuf>,
    #[arg(long)]
    pub help: bool,
}

#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct CapabilitiesArgs {
    #[arg(long = "command", allow_hyphen_values = true)]
    pub command_filter: Option<String>,
    #[arg(long)]
    pub help: bool,
}

#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct DoctorArgs {
    #[arg(long)]
    pub workspace: Option<PathBuf>,
    #[arg(long = "source")]
    pub sources: Vec<PathBuf>,
    #[arg(long)]
    pub help: bool,
}

#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct HelpArgs {
    #[arg(long)]
    pub help: bool,
    #[command(subcommand)]
    pub sub: Option<HelpSub>,
}

#[derive(Subcommand, Debug)]
pub enum HelpSub {
    #[command(disable_help_flag = true)]
    Search {
        query: Option<String>,
        #[arg(long)]
        help: bool,
    },
}

/// One variant per Click group. Ported groups use real subcommands; the rest take their raw arguments (`GroupArgs`).
#[derive(Subcommand, Debug)]
pub enum Command {
    Version(VersionArgs),
    Capabilities(CapabilitiesArgs),
    Doctor(DoctorArgs),
    Help(HelpArgs),
    Anim(GroupArgs),
    Archive(GroupArgs),
    Behavior(GroupArgs),
    Build(GroupArgs),
    Ck(GroupArgs),
    Cloth(GroupArgs),
    Data(GroupArgs),
    Esp(GroupArgs),
    Git(GroupArgs),
    Havok(GroupArgs),
    Manager(GroupArgs),
    Material(GroupArgs),
    Mod(GroupArgs),
    Nif(GroupArgs),
    Previs(GroupArgs),
    #[cfg(feature = "re")]
    Re(GroupArgs),
    Regen(GroupArgs),
    Save(GroupArgs),
    Setup(GroupArgs),
    Swf(GroupArgs),
    Texture(GroupArgs),
    Weapon(GroupArgs),
    World(GroupArgs),
}

/// `--format` as the user wrote it, scanned before parsing so even usage errors honor it (Click's
/// `ModkitGroup.main` does the same).
pub fn prescan_format(args: &[String]) -> String {
    let mut fmt = "json".to_string();
    for (i, arg) in args.iter().enumerate() {
        if arg == "--format" && i + 1 < args.len() {
            fmt = args[i + 1].clone();
        } else if let Some(value) = arg.strip_prefix("--format=") {
            fmt = value.to_string();
        }
    }
    fmt
}

pub fn parse(args: &[String]) -> Result<Root, CliError> {
    Root::try_parse_from(std::iter::once("modkit").chain(args.iter().map(String::as_str))).map_err(click_style)
}

/// Rewords clap's errors into Click's wording (the messages ship inside the JSON error body).
fn click_style(error: clap::Error) -> CliError {
    let context = |kind| error.get(kind).map(|v| v.to_string());
    let arg = context(ContextKind::InvalidArg);
    let message = match (error.kind(), arg) {
        (ErrorKind::UnknownArgument, Some(arg)) if arg.starts_with('-') => {
            format!("No such option '{}'.", arg.split(['=', ' ']).next().unwrap_or(&arg))
        }
        (ErrorKind::UnknownArgument, Some(arg)) => format!("Got unexpected extra argument ({arg})"),
        (ErrorKind::InvalidSubcommand, _) => {
            format!("No such command '{}'.", context(ContextKind::InvalidSubcommand).unwrap_or_default())
        }
        (ErrorKind::InvalidValue | ErrorKind::NoEquals, Some(arg)) => {
            format!("Option '{}' requires an argument.", arg.split(' ').next().unwrap_or(&arg))
        }
        _ => {
            let rendered = error.render().to_string();
            rendered.lines().next().unwrap_or("").trim_start_matches("error: ").to_string()
        }
    };
    CliError::usage(message)
}

fn range_value(option: &str, text: &str) -> Result<u64, CliError> {
    match text.trim().parse::<i128>() {
        Ok(n) if n >= 0 => Ok(u64::try_from(n).unwrap_or(u64::MAX)),
        Ok(n) => Err(CliError::usage(format!("Invalid value for '{option}': {n} is not in the range x>=0."))),
        Err(_) => Err(CliError::usage(format!("Invalid value for '{option}': '{text}' is not a valid integer range."))),
    }
}

impl Root {
    /// The Click group callback: resolves defaults from the environment and validates options.
    pub fn context(&self) -> Result<Ctx, CliError> {
        if !FORMATS.contains(&self.fmt.as_str()) {
            let choices = FORMATS.map(|f| format!("'{f}'")).join(", ");
            return Err(CliError::usage(format!(
                "Invalid value for '--format': '{}' is not one of {choices}.",
                self.fmt
            )));
        }
        let limit = self.limit.as_deref().map(|t| range_value("--limit", t)).transpose()?;
        let offset = self.offset.as_deref().map_or(Ok(0), |t| range_value("--offset", t))?;
        for predicate in &self.where_ {
            parse_predicate(predicate)?;
        }
        let game_explicit = !self.game.is_empty();
        let game = if game_explicit { self.game.clone() } else { std::env::var("DEFAULT_GAME").unwrap_or_else(|_| "fo4".into()) };
        let db_dir = [self.db_dir.clone(), std::env::var("MODKIT_DB_DIR").unwrap_or_default()]
            .into_iter()
            .find(|d| !d.is_empty())
            .map_or_else(workspace::default_db_dir, PathBuf::from);
        Ok(Ctx {
            game,
            game_explicit,
            fmt: self.fmt.clone(),
            db_dir,
            report: ReportOptions {
                fields: self.fields.clone(),
                where_: self.where_.clone(),
                items: self.items.clone(),
                limit,
                offset,
                count_only: self.count_only,
                group_by: self.group_by.clone(),
                output: self.output.clone(),
            },
        })
    }
}

pub fn run(root: Root) -> Result<(), CliError> {
    if root.help {
        println!("{}", catalog::help_text(&[]).unwrap_or_default());
        return Ok(());
    }
    let ctx = root.context()?;
    let Some(command) = root.command else {
        return Err(CliError::usage(catalog::help_text(&[]).unwrap_or_default()));
    };
    commands::dispatch(command, &ctx)
}
