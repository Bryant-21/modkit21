use super::GroupArgs;
use crate::catalog;
use crate::cli::FORMATS;
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::workspace;
use clap::{Parser, Subcommand};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

mod audit;

#[derive(Parser, Debug)]
#[command(name = "data", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
struct DataCli {
    #[arg(long, allow_hyphen_values = true)]
    game: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    format: Option<String>,
    #[command(subcommand)]
    command: DataCmd,
}

#[derive(Subcommand, Debug)]
enum DataCmd {
    Schema {
        field: String,
        #[arg(long, value_parser = clap::value_parser!(u16))]
        form_version: Option<u16>,
    },
    AuditYaml {
        mod_name: String,
        #[arg(long, default_value = "")]
        mods_dir: String,
    },
    Trace {
        mod_name: String,
        #[arg(long = "asset", default_value = "")]
        asset_path: String,
        #[arg(long = "record", default_value = "")]
        record_fk: String,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <DataCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(_) = route("data", &args.args)? else {
        return Ok(());
    };
    let cli = parse::<DataCli>("data", &args.args)?;
    let mut ctx = ctx.clone();
    if let Some(game) = cli.game {
        ctx.game = game;
    }
    if let Some(fmt) = cli.format {
        check_format(&fmt)?;
        ctx.fmt = fmt;
    }
    match cli.command {
        DataCmd::Schema { field, form_version } => schema(&field, form_version, &ctx),
        DataCmd::AuditYaml { mod_name, mods_dir } => audit::run(&mod_name, &mods_dir, &ctx),
        DataCmd::Trace { mod_name, asset_path, record_fk } => trace(&mod_name, &asset_path, &record_fk, &ctx),
    }
}

fn schema(field: &str, form_version: Option<u16>, ctx: &Ctx) -> Result<(), CliError> {
    let parts: Vec<String> = field.to_uppercase().split('.').map(str::to_string).collect();
    let valid = parts.len() == 2 && parts.iter().all(|p| p.len() == 4 && p.is_ascii());
    if !valid {
        return Err(CliError::usage("Expected SIG.SUB, for example RACE.DATA"));
    }
    let text = esp_authoring_core::schema_field_layout(&ctx.game, &parts[0], &parts[1], form_version)
        .map_err(|e| CliError::failed(e.to_string()))?;
    let value: Value = serde_json::from_str(&text).map_err(|e| CliError::failed(e.to_string()))?;
    output(value, ctx, Some("fields"), false, &[])
}

/// Conversion provenance for one mod: the records or assets matching a substring, or an
/// asset-owner summary when neither is given.
fn trace(mod_name: &str, asset_path: &str, record_fk: &str, ctx: &Ctx) -> Result<(), CliError> {
    if !asset_path.is_empty() && !record_fk.is_empty() {
        return Err(CliError::usage("--asset and --record are mutually exclusive"));
    }
    let root = normalize(&workspace::app_root().join("mods"));
    let mod_dir = normalize(&root.join(mod_name));
    if !mod_dir.starts_with(&root) {
        return Err(CliError::bad_parameter("'mod_name'", "Mod name must stay inside mods/"));
    }
    if !mod_dir.is_dir() {
        return Err(CliError::failed(format!("Mod directory not found: {}", mod_dir.display())));
    }
    let file = if record_fk.is_empty() { "asset_provenance.jsonl" } else { "record_provenance.jsonl" };
    let path = mod_dir.join(file);
    if !path.is_file() {
        return Err(CliError::failed(format!("{} not found — run conversion first.", path.display())));
    }
    let query = if asset_path.is_empty() { record_fk } else { asset_path }.to_lowercase();
    let text = std::fs::read_to_string(&path).map_err(CliError::io)?;
    let mut matches: Vec<Value> = Vec::new();
    let mut counts: BTreeMap<(String, String), i64> = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let entry: Value = serde_json::from_str(line)
            .map_err(|e| CliError::failed(format!("{}:{}: {e}", path.display(), index + 1)))?;
        if query.is_empty() {
            let eid = match text_field(&entry, "added_by_record_eid") {
                eid if eid.is_empty() => "(unknown)".to_string(),
                eid => eid,
            };
            *counts.entry((eid, text_field(&entry, "added_by_record_fk"))).or_default() += 1;
        } else {
            let keys: &[&str] = if asset_path.is_empty() { &["form_key", "editor_id"] } else { &["asset_path"] };
            if keys.iter().any(|key| text_field(&entry, key).to_lowercase().contains(&query)) {
                matches.push(entry);
            }
        }
    }
    if query.is_empty() {
        let mut ordered: Vec<((String, String), i64)> = counts.into_iter().collect();
        ordered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        matches = ordered
            .into_iter()
            .map(|((eid, fk), count)| serde_json::json!({"editor_id": eid, "form_key": fk, "asset_count": count}))
            .collect();
    }
    let mode = if !record_fk.is_empty() {
        "records"
    } else if !asset_path.is_empty() {
        "assets"
    } else {
        "summary"
    };
    let report = serde_json::json!({
        "mod": mod_name,
        "provenance_file": path.display().to_string(),
        "mode": mode,
        "matches": matches,
    });
    output(report, ctx, Some("matches"), false, &[])
}

/// The string value of `key`, or "" when absent or null (Python's `value or ""`).
fn text_field(entry: &Value, key: &str) -> String {
    match entry.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Lexical `Path.resolve()` for paths that may not exist yet: folds `.` and `..` without disk access.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(super) fn check_format(fmt: &str) -> Result<(), CliError> {
    if FORMATS.contains(&fmt) {
        return Ok(());
    }
    let choices = FORMATS.map(|f| format!("'{f}'")).join(", ");
    Err(CliError::usage(format!("Invalid value for '--format': '{fmt}' is not one of {choices}.")))
}

/// Click's group behavior before a subcommand runs: `--help` prints the captured text, a missing or unknown
/// subcommand is a usage error. Returns the subcommand path, or `None` once help has been printed.
pub(super) fn route(group: &str, args: &[String]) -> Result<Option<Vec<String>>, CliError> {
    let mut path = vec![group.to_string()];
    let mut skip_value = false;
    let mut pending = None;
    for arg in args.iter().take_while(|a| *a != "--") {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        if arg.starts_with('-') {
            skip_value = matches!(arg.as_str(), "--game" | "--format");
        } else if catalog::has_child(&path, arg) {
            path.push(arg.clone());
        } else {
            pending = Some(arg.clone());
            break;
        }
    }
    if args.iter().take_while(|a| *a != "--").any(|a| a == "--help") {
        super::print_help(&path)?;
        return Ok(None);
    }
    if catalog::is_group(&path) {
        let help = catalog::help_text(&path).unwrap_or_default();
        return Err(match (pending, args.is_empty()) {
            (Some(name), _) => CliError::usage(format!("No such command '{name}'.")),
            (None, true) => CliError::usage(help),
            (None, false) => CliError::usage("Missing command."),
        });
    }
    Ok(Some(path))
}

pub(super) fn parse<T: Parser>(group: &str, args: &[String]) -> Result<T, CliError> {
    T::try_parse_from(std::iter::once(group.to_string()).chain(args.iter().cloned())).map_err(usage_error)
}

/// Clap's error wording, reworded to Click's where the two differ.
pub(super) fn usage_error(error: clap::Error) -> CliError {
    use clap::error::{ContextKind, ErrorKind};
    let context = |kind| error.get(kind).map(ToString::to_string).unwrap_or_default();
    let message = match error.kind() {
        ErrorKind::MissingRequiredArgument => {
            let name = context(ContextKind::InvalidArg);
            format!("Missing argument '{}'.", name.split(',').next().unwrap_or("").trim().trim_matches(['<', '>']))
        }
        ErrorKind::UnknownArgument => {
            let arg = context(ContextKind::InvalidArg);
            format!("No such option '{}'.", arg.split(['=', ' ']).next().unwrap_or(&arg))
        }
        _ => error.render().to_string().lines().next().unwrap_or("").trim_start_matches("error: ").to_string(),
    };
    CliError::usage(message)
}
