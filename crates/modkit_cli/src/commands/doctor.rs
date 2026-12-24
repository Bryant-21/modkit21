//! `modkit doctor`: build freshness and search-index timestamps. `native` is always empty because everything is
//! linked into this executable.

use crate::build_info;
use crate::cli::DoctorArgs;
use crate::commands::print_help;
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::timefmt::iso_utc;
use crate::workspace;
use serde_json::{Value, json};
use std::path::Path;
use std::time::SystemTime;

pub fn run(args: &DoctorArgs, ctx: &Ctx) -> Result<(), CliError> {
    if args.help {
        return print_help(&["doctor".into()]);
    }
    let root = args.workspace.clone().unwrap_or_else(workspace::app_root);
    let newest_source = args
        .sources
        .iter()
        .filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .max();
    let mut indexes: Vec<Value> = vec![];
    if let Ok(entries) = std::fs::read_dir(&ctx.db_dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths.iter().filter(|p| p.is_file() && is_index_file(p)) {
            let Ok(meta) = std::fs::metadata(path) else { continue };
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let freshness = match newest_source {
                None => "unknown",
                Some(newest) if modified < newest => "older_than_inputs",
                Some(_) => "not_older_than_inputs",
            };
            indexes.push(json!({
                "path": path.canonicalize().unwrap_or_else(|_| path.clone()).display().to_string().trim_start_matches(r"\\?\"),
                "bytes": meta.len(),
                "modified_at": iso_utc(modified),
                "freshness": freshness,
            }));
        }
    }
    let receipt = build_info::receipt();
    output(
        json!({
            "executable": std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
            "frozen": true,
            "workspace": root.display().to_string(),
            "build": receipt,
            "cli_source_freshness": build_info::freshness(&root),
            "native": [],
            "db_dir": ctx.db_dir.display().to_string(),
            "indexes": indexes,
            "index_freshness_method": "Modification-time comparison only; does not prove index content matches inputs.",
        }),
        ctx,
        None,
        false,
        &[],
    )
}

fn is_index_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_lowercase().as_str(), "db" | "sqlite" | "sqlite3"))
}
