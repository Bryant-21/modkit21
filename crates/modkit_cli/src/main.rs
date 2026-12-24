//! modkit: unified CLI for Bethesda modding tools.

#![allow(dead_code)]

#[macro_use]
mod eol;
mod build_info;
mod catalog;
mod cli;
mod commands;
mod error;
mod output;
use mk_core::py_json as pyjson;
mod query;
mod session;
mod timefmt;
mod watchdog;
mod workspace;

use std::io::Write;

fn flush_and_exit(code: i32) -> ! {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code)
}

fn main() {
    let host = mod_manager::host::HostPaths::new(
        workspace::default_db_dir(),
        workspace::find_project_root().unwrap_or_default(),
        std::env::current_exe().unwrap_or_default(),
    );
    if let Some(code) = host.dispatch_runtime_helper() {
        flush_and_exit(code);
    }
    workspace::load_dotenv_into_environ();
    watchdog::install_parent_death_watchdog(|| flush_and_exit(0));

    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let fmt = cli::prescan_format(&args);
    let result = cli::parse(&args).and_then(cli::run);
    let code = match result {
        Ok(()) => 0,
        Err(e) => {
            error::emit_error(&e.message, &fmt, e.code, e.exit_code);
            e.exit_code
        }
    };
    flush_and_exit(code)
}
