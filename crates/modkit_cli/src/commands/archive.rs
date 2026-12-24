//! `modkit archive` on the bsarchive_native crate. Its argument helpers reproduce Click's behavior and are
//! shared with `texture` and `material`.

use super::GroupArgs;
use super::data::route;
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::pyjson::py_repr_str;
use bsarchive_native::{archive_info, extract_archive_impl, extract_one_impl, list_archive_files};
use clap::error::{ContextKind, ErrorKind};
use clap::{Parser, Subcommand};
use serde_json::json;
use std::path::{Component, Path, PathBuf};

#[derive(Parser, Debug)]
#[command(
    name = "archive",
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct ArchiveCli {
    #[command(subcommand)]
    command: ArchiveCmd,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum ArchiveCmd {
    List {
        archive_path: String,
    },
    Extract {
        archive_path: String,
        file_path: String,
        #[arg(long = "output-dir")]
        output_dir: String,
    },
    #[command(name = "extract-all")]
    ExtractAll {
        archive_path: String,
        #[arg(long = "output-dir")]
        output_dir: String,
        #[arg(long, default_value = "0")]
        workers: String,
    },
    #[command(name = "missing-textures")]
    MissingTextures {
        mod_dir: String,
        game_data: String,
        #[arg(long)]
        all: bool,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <ArchiveCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    if route("archive", &args.args)?.is_none() {
        return Ok(());
    }
    let cli = parse::<ArchiveCli>("archive", &args.args)?;
    match cli.command {
        ArchiveCmd::List { archive_path } => list(&archive_path, ctx),
        ArchiveCmd::Extract {
            archive_path,
            file_path,
            output_dir,
        } => extract(&archive_path, &file_path, &output_dir, ctx),
        ArchiveCmd::ExtractAll {
            archive_path,
            output_dir,
            workers,
        } => extract_all(&archive_path, &output_dir, &workers, ctx),
        ArchiveCmd::MissingTextures { mod_dir, game_data, all } => {
            super::missing_textures::run(&resolve(&mod_dir), &resolve(&game_data), all, ctx)
        }
    }
}

fn existing_archive(archive_path: &str) -> Result<PathBuf, CliError> {
    let archive = resolve(archive_path);
    if !archive.is_file() {
        return Err(CliError::failed(format!("Archive not found: {}", archive.display())));
    }
    Ok(archive)
}

fn list(archive_path: &str, ctx: &Ctx) -> Result<(), CliError> {
    let archive = existing_archive(archive_path)?;
    let files = list_archive_files(&archive).map_err(CliError::failed)?;
    let info = archive_info(&archive).map_err(CliError::failed)?;
    let mut sorted = files.clone();
    sorted.sort();
    let payload = json!({
        "format": info.format,
        "version": info.version,
        "file_count": files.len(),
        "compressed": info.compressed,
        "path": archive.display().to_string(),
        "archive_name": file_name(&archive),
        "backend": "native",
        "files": sorted,
    });
    output(payload, ctx, None, false, &[])
}

fn extract(archive_path: &str, file_path: &str, output_dir: &str, ctx: &Ctx) -> Result<(), CliError> {
    let archive = existing_archive(archive_path)?;
    let member = normalize_member_path(file_path)?;
    let out_dir = resolve(output_dir);
    std::fs::create_dir_all(&out_dir).map_err(CliError::io)?;
    let target = member.split('/').fold(out_dir, |dir, part| dir.join(part));
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    let data = extract_one_impl(&archive, &member).map_err(CliError::failed)?;
    std::fs::write(&target, data).map_err(CliError::io)?;
    output(
        json!({
            "archive": archive.display().to_string(),
            "file": member,
            "written": target.display().to_string(),
            "backend": "native",
        }),
        ctx,
        None,
        false,
        &[],
    )
}

fn extract_all(archive_path: &str, output_dir: &str, workers: &str, ctx: &Ctx) -> Result<(), CliError> {
    let archive = existing_archive(archive_path)?;
    let out_dir = resolve(output_dir);
    std::fs::create_dir_all(&out_dir).map_err(CliError::io)?;
    let workers = match parse_int("'--workers'", workers)?.max(0) {
        0 => std::thread::available_parallelism().map_or(1, usize::from),
        n => n as usize,
    };
    let count = extract_archive_impl(&archive, &out_dir, workers, None).map_err(CliError::failed)?;
    output(
        json!({
            "archive": archive.display().to_string(),
            "output_dir": out_dir.display().to_string(),
            "file_count": count,
            "backend": "native",
        }),
        ctx,
        None,
        false,
        &[],
    )
}

/// `_normalize_member_path`: forward slashes, lowercase, no absolute or `..` members.
fn normalize_member_path(file_path: &str) -> Result<String, CliError> {
    let value = file_path.trim().replace('\\', "/");
    if value.is_empty() {
        return Err(CliError::failed("Archive member path cannot be empty"));
    }
    if value.starts_with('/') || value.split('/').any(|part| part == "..") {
        return Err(CliError::failed(format!("Unsafe archive member path: {file_path}")));
    }
    let parts: Vec<&str> = value
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    Ok(parts.join("/").to_lowercase())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Python `Path(text).expanduser().resolve()`: canonical when the path exists, else the canonical
/// parent plus the file name. Returns the path without the Windows `\\?\` prefix.
pub(super) fn resolve(text: &str) -> PathBuf {
    let expanded = match (
        text.strip_prefix('~'),
        std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")),
    ) {
        (Some(rest), Ok(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            format!("{home}{rest}")
        }
        _ => text.to_string(),
    };
    let absolute = std::path::absolute(&expanded).unwrap_or_else(|_| PathBuf::from(&expanded));
    let strip = |p: PathBuf| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    if let Ok(real) = absolute.canonicalize() {
        return strip(real);
    }
    match (
        absolute.parent().and_then(|p| p.canonicalize().ok()),
        absolute.components().next_back(),
    ) {
        (Some(parent), Some(Component::Normal(name))) => strip(parent).join(name),
        _ => absolute,
    }
}

/// Click's `click.Path(exists=True, file_okay=..., dir_okay=...)` check, with Click's wording.
pub(super) fn check_existing(hint: &str, raw: &str, file_okay: bool, dir_okay: bool) -> Result<(), CliError> {
    let path = Path::new(raw);
    let kind = match (file_okay, dir_okay) {
        (true, false) => "File",
        (false, true) => "Directory",
        _ => "Path",
    };
    let shown = py_repr_str(raw);
    if !path.exists() {
        return Err(CliError::bad_parameter(hint, format!("{kind} {shown} does not exist.")));
    }
    if path.is_dir() && !dir_okay {
        return Err(CliError::bad_parameter(hint, format!("{kind} {shown} is a directory.")));
    }
    if !path.is_dir() && !file_okay {
        return Err(CliError::bad_parameter(hint, format!("{kind} {shown} is a file.")));
    }
    Ok(())
}

/// Click's `click.Choice` check.
pub(super) fn check_choice(hint: &str, value: &str, choices: &[&str]) -> Result<(), CliError> {
    if choices.contains(&value) {
        return Ok(());
    }
    let listed = choices.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ");
    Err(CliError::usage(format!(
        "Invalid value for {hint}: '{value}' is not one of {listed}."
    )))
}

/// Click's `type=int` conversion.
pub(super) fn parse_int(hint: &str, text: &str) -> Result<i64, CliError> {
    text.trim()
        .parse()
        .map_err(|_| CliError::bad_parameter(hint, format!("'{text}' is not a valid integer.")))
}

/// Click's `type=float` conversion.
pub(super) fn parse_float(hint: &str, text: &str) -> Result<f64, CliError> {
    text.trim()
        .parse()
        .map_err(|_| CliError::bad_parameter(hint, format!("'{text}' is not a valid float.")))
}

pub(super) fn parse<T: Parser>(group: &str, args: &[String]) -> Result<T, CliError> {
    T::try_parse_from(std::iter::once(group.to_string()).chain(args.iter().cloned())).map_err(usage_error)
}

/// Click's usage errors, worded as Click words them.
pub(super) fn usage_error(error: clap::Error) -> CliError {
    let arg = error
        .get(ContextKind::InvalidArg)
        .map(ToString::to_string)
        .unwrap_or_default();
    let first = arg.lines().next().unwrap_or_default().trim();
    let token = first
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_end_matches(',');
    match error.kind() {
        ErrorKind::MissingRequiredArgument if token.starts_with('-') => {
            CliError::usage(format!("Missing option '{token}'."))
        }
        ErrorKind::MissingRequiredArgument => {
            let name = token.trim_start_matches('<').split('>').next().unwrap_or_default();
            let dots = if token.ends_with("...") { "..." } else { "" };
            CliError::usage(format!("Missing argument '{name}{dots}'."))
        }
        ErrorKind::UnknownArgument if token.starts_with('-') => CliError::usage(format!(
            "No such option '{}'.",
            token.split('=').next().unwrap_or(token)
        )),
        ErrorKind::UnknownArgument => CliError::usage(format!("Got unexpected extra argument ({first})")),
        _ => {
            let rendered = error.render().to_string();
            CliError::usage(
                rendered
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("error: ")
                    .to_string(),
            )
        }
    }
}
