use super::git::{echo_with_warning_log, git_error};
use crate::error::CliError;
use std::path::{Path, PathBuf};

pub(super) use mk_build::scaffold::MigrateArgs as ImportArgs;

pub(super) fn migrate_mod(args: &ImportArgs) -> Result<PathBuf, CliError> {
    mk_build::scaffold::migrate_mod(args, &mut echo_with_warning_log).map_err(git_error)
}

/// `serialize`: plugin to an authoring directory at `yaml_dir`, announcing it on stdout.
pub(super) fn serialize_plugin(plugin: &Path, yaml_dir: &Path, game: &str) -> Result<(), String> {
    mk_build::scaffold::serialize_plugin(plugin, yaml_dir, game, &mut |line| println!("{line}"))
}
