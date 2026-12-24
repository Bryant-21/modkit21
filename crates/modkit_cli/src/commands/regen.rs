//! `modkit regen ...` forwards to `regen-ab` (crates/regen_ab), the stage-tap A/B harness. It links the conversion
//! crates, which modkit does not, so it ships as its own binary beside modkit.

use super::GroupArgs;
use crate::error::CliError;
use crate::output::Ctx;

const EXE: &str = if cfg!(windows) { "regen-ab.exe" } else { "regen-ab" };

pub fn run(args: &GroupArgs, _ctx: &Ctx) -> Result<(), CliError> {
    let sibling = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(EXE))).filter(|p| p.is_file());
    let exe = sibling.unwrap_or_else(|| EXE.into());
    let status = std::process::Command::new(&exe).args(&args.args).status().map_err(|error| {
        CliError::failed(format!("cannot run {}: {error}. Build it with `cargo build --release -p regen_ab`", exe.display()))
    })?;
    match status.code() {
        Some(0) => Ok(()),
        // regen-ab already printed its report or error; keep its exit code (1 = differences, 2 = error).
        code => std::process::exit(code.unwrap_or(2)),
    }
}
