//! `modkit nif`: every leaf is implemented; `stub` only serves paths the
//! leaf dispatcher cannot resolve.

mod ops;
mod process;
mod ragdoll;
pub(crate) mod report;
mod sessions;
mod skinning;
mod strip;
mod validate;

use super::archive::{check_choice, parse};
use super::{GroupArgs, print_help, stub};
use crate::catalog;
use crate::error::CliError;
use crate::output::{Ctx, output};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some((leaf, rest, ctx)) = split(&args.args, ctx)? else { return stub("nif", &args.args) };
    if rest.iter().take_while(|a| *a != "--").any(|a| a == "--help") {
        return print_help(&["nif".to_string(), leaf]);
    }
    crate::session::SessionStore::default().cleanup_stale();
    match leaf.as_str() {
        "features" => validate::features(&rest, &ctx),
        "validate" => validate::validate(&rest, &ctx),
        "render" => emit(super::weapon::nif_render(parse::<super::weapon::NifRenderArgs>("render", &rest)?)?, &ctx),
        "report" => report::report(&rest, &ctx),
        "collision-report" => report::collision_report(&rest, &ctx),
        "creature-ragdoll" => ragdoll::build(&rest, &ctx),
        "open" => sessions::open(&rest, &ctx),
        "new" => sessions::new(&rest, &ctx),
        "save" => sessions::save(&rest, &ctx),
        "close" => sessions::close(&rest, &ctx),
        "inspect" => ops::inspect(&rest, &ctx),
        "modify" => ops::modify(&rest, &ctx),
        "add" => ops::add(&rest, &ctx),
        "remove" => ops::remove(&rest, &ctx),
        "copy" => ops::copy(&rest, &ctx),
        "collision" => ops::collision(&rest, &ctx),
        "rm-collision" => ops::rm_collision(&rest, &ctx),
        "auto-skin" => ops::auto_skin(&rest, &ctx),
        "transfer" => ops::transfer(&rest, &ctx),
        "partitions" => ops::partitions(&rest, &ctx),
        "normalize" => ops::normalize(&rest, &ctx),
        "batch" => ops::batch(&rest, &ctx),
        "vehicle-cut" => ops::vehicle_cut(&rest, &ctx),
        "first-person-arms" => ops::first_person_arms(&rest, &ctx),
        "vehicle-surfaces" => ops::vehicle_surfaces(&rest, &ctx),
        "process" => process::process(&rest, &ctx),
        "strip-all-collision" => strip::strip_all_collision(&rest, &ctx),
        "strip-all-collision-batch" => strip::strip_all_collision_batch(&rest, &ctx),
        "port-cell-nifs" => strip::port_cell_nifs(&rest, &ctx),
        _ => stub("nif", &args.args),
    }
}

/// Leaf name, its arguments, and the ctx with the group's `--format` override applied.
fn split(args: &[String], ctx: &Ctx) -> Result<Option<(String, Vec<String>, Ctx)>, CliError> {
    let mut ctx = ctx.clone();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        if arg == "--format" {
            let value = args.get(index).ok_or_else(|| CliError::usage("Option '--format' requires an argument."))?;
            check_choice("'--format'", value, &["json", "pretty", "compact", "table", "jsonl"])?;
            ctx.fmt = value.clone();
            index += 1;
        } else if arg.starts_with('-') {
            return Ok(None);
        } else if catalog::has_child(&["nif".to_string()], arg) {
            return Ok(Some((arg.clone(), args[index..].to_vec(), ctx)));
        } else {
            return Ok(None);
        }
    }
    Ok(None)
}

fn leaf_args<T: clap::Parser>(name: &str, rest: &[String]) -> Result<T, CliError> {
    parse::<T>(name, rest)
}

/// `output(_error(message), fmt)`: prints the error envelope and exits 1.
fn fail(message: impl Into<String>, ctx: &Ctx) -> Result<(), CliError> {
    output(json!({"error": message.into()}), ctx, None, false, &[])
}

fn emit(data: Value, ctx: &Ctx) -> Result<(), CliError> {
    output(data, ctx, None, false, &[])
}

/// Python `Path.resolve()` for the existing-path and absolute-path cases.
fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let real = absolute.canonicalize().unwrap_or(absolute);
    PathBuf::from(real.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

/// `os.path.normpath(os.path.abspath(path))`.
fn normpath_abs(path: &str) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let mut parts: Vec<std::path::Component> = vec![];
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if matches!(parts.last(), Some(std::path::Component::Normal(_))) {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    parts.iter().collect::<PathBuf>().display().to_string()
}
