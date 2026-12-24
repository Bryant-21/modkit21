//! `nif open|new|save|close`: file-backed editing sessions (`~/.modkit/sessions`).

use super::{emit, fail, leaf_args, normpath_abs};
use crate::error::CliError;
use crate::output::Ctx;
use crate::session::SessionStore;
use clap::Parser;
use nif_core_native::model::{NifFile, NifValue};
use serde_json::{Map, Value, json};

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct OpenArgs {
    path: String,
}

fn block_name(nif: &NifFile, index: usize) -> String {
    match nif.blocks.get(index).and_then(|b| b.get_field("Name")) {
        Some(NifValue::String(name)) => name.clone(),
        _ => String::new(),
    }
}

pub fn open(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: OpenArgs = leaf_args("open", rest)?;
    let path = normpath_abs(&args.path);
    if !std::path::Path::new(&path).is_file() {
        return fail(format!("File not found: {path}"), ctx);
    }
    let result = (|| -> Result<Value, String> {
        let mut nif = NifFile::load(&path).map_err(|e| e.to_string())?;
        let session = SessionStore::default()
            .open(&path, |state| nif.save(Some(state.to_path_buf())).map_err(std::io::Error::other))
            .map_err(|e| e.to_string())?;
        let mut type_counts = Map::new();
        for block in &nif.blocks {
            let count = type_counts.get(&block.type_name).and_then(Value::as_i64).unwrap_or(0);
            type_counts.insert(block.type_name.clone(), json!(count + 1));
        }
        let v = nif.header.version;
        Ok(json!({
            "session_id": session,
            "version": format!("{}.{}.{}.{}", v.0, v.1, v.2, v.3),
            "bs_version": nif.header.bs_version,
            "block_count": nif.blocks.len(),
            "root": {
                "id": nif.blocks.first().map_or(-1, |b| b.block_id as i64),
                "type": nif.blocks.first().map(|b| b.type_name.clone()).unwrap_or_default(),
                "name": block_name(&nif, 0),
            },
            "block_types": type_counts,
        }))
    })();
    match result {
        Ok(data) => emit(data, ctx),
        Err(error) => fail(error, ctx),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct NewArgs {
    #[arg(long, default_value = "FO4")]
    game: String,
    path: String,
}

pub fn new(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: NewArgs = leaf_args("new", rest)?;
    let mut nif = NifFile::new(&args.game);
    let result = SessionStore::default()
        .open(&normpath_abs(&args.path), |state| nif.save(Some(state.to_path_buf())).map_err(std::io::Error::other));
    match result {
        Ok(session) => {
            emit(json!({"session_id": session, "game": args.game, "root_block_id": 0, "path": args.path}), ctx)
        }
        Err(error) => fail(error.to_string(), ctx),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct SaveArgs {
    session_id: String,
    #[arg(long, default_value = "")]
    path: String,
}

/// `_load_nif_or_error`: a missing session prints to stderr and exits 1 without the JSON envelope.
pub(crate) fn missing_session(session_id: &str) -> CliError {
    eprintln!("Error: No session '{session_id}'");
    std::process::exit(1)
}

pub fn save(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: SaveArgs = leaf_args("save", rest)?;
    let (state, original) = SessionStore::default().load(&args.session_id).map_err(|_| missing_session(&args.session_id))?;
    let target = if args.path.is_empty() { original } else { args.path.clone() };
    if target.is_empty() {
        return fail("No path specified and no original path in session", ctx);
    }
    let target = normpath_abs(&target);
    let result = (|| -> Result<(), String> {
        if let Some(parent) = std::path::Path::new(&target).parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut nif = NifFile::load(&state).map_err(|e| e.to_string())?;
        nif.save(Some(target.clone().into())).map_err(|e| e.to_string())
    })();
    match result {
        Ok(()) => emit(json!({"saved": target}), ctx),
        Err(error) => fail(error, ctx),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CloseArgs {
    session_id: String,
}

pub fn close(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: CloseArgs = leaf_args("close", rest)?;
    if SessionStore::default().close(&args.session_id) {
        emit(json!({"closed": args.session_id}), ctx)
    } else {
        fail(format!("No session '{}'", args.session_id), ctx)
    }
}
