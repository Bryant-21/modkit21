//! Drives the git CLI in the mod directory; Gitea repo creation calls the REST API with reqwest.

use super::ck::{env_or_dotenv, parse_group, resolve_mod_game};
use super::{GroupArgs, stub};
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::workspace;
use clap::{Parser, Subcommand};
use mk_build::git_ops::{GitError, git_checkout, git_commit, git_pull, git_push};
pub(super) use mk_build::git_ops::{GiteaSettings, gitea_init};
use serde_json::json;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "git", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
struct GitCli {
    #[arg(long)]
    game: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum Cmd {
    Commit {
        name: String,
        paths: Vec<String>,
        #[arg(long = "all")]
        all: bool,
        #[arg(short = 'm', long = "message")]
        message: Option<String>,
        #[arg(long = "no-push")]
        no_push: bool,
    },
    Push {
        name: String,
    },
    Pull {
        name: String,
    },
    Checkout {
        name: String,
    },
    Init {
        name: String,
        #[arg(long = "gitea-url")]
        gitea_url: Option<String>,
        #[arg(long = "gitea-user")]
        gitea_user: Option<String>,
        #[arg(long = "gitea-org")]
        gitea_org: Option<String>,
        #[arg(long = "gitea-token")]
        gitea_token: Option<String>,
    },
}

use mk_build::git_ops::Creds;

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <GitCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<GitCli>("git", &args.args)? else {
        return stub("git", &args.args);
    };
    let game_base = cli.game.unwrap_or_else(|| ctx.game.clone());
    match cli.cmd {
        Cmd::Commit { name, paths, all, message, no_push } => {
            if paths.is_empty() != all {
                return Err(CliError::usage("Select one or more mod-relative paths, or --all (not both)."));
            }
            let mod_dir = mod_dir(&name)?;
            let selected = (!paths.is_empty()).then_some(paths.as_slice());
            let sha = git_commit(&mod_dir, &name, selected, message.as_deref(), !no_push, &gitea_creds()).map_err(git_error)?;
            let data = json!({
                "mod": name,
                "commit": (!sha.is_empty()).then_some(&sha),
                "paths": selected,
                "pushed": !sha.is_empty() && !no_push,
            });
            output(data, ctx, None, false, &[])
        }
        Cmd::Push { name } => {
            git_push(&mod_dir(&name)?, &gitea_creds()).map_err(git_error)?;
            println!("Push complete.");
            Ok(())
        }
        Cmd::Pull { name } => {
            git_pull(&mod_dir(&name)?, &gitea_creds()).map_err(git_error)?;
            println!("Pull complete.");
            Ok(())
        }
        Cmd::Checkout { name } => {
            git_checkout(&mod_dir(&name)?).map_err(git_error)?;
            println!("Local repository reset to HEAD.");
            Ok(())
        }
        Cmd::Init { name, gitea_url, gitea_user, gitea_org, gitea_token } => {
            let mod_dir = mod_dir(&name)?;
            let game = resolve_mod_game(&game_base, ctx.game_explicit, &name);
            let env = |key: &str, given: &Option<String>| match given {
                Some(value) => value.clone(),
                None => env_or_dotenv(key),
            };
            let org = match gitea_org.filter(|o| !o.is_empty()) {
                Some(org) => org,
                None => {
                    let org = env("GITEA_ORG", &None);
                    if org.is_empty() && !game.is_empty() {
                        env(&format!("GITEA_ORG_{}", game.to_uppercase()), &None)
                    } else {
                        org
                    }
                }
            };
            let settings = GiteaSettings {
                url: env("GITEA_URL", &gitea_url),
                user: env("GITEA_USER", &gitea_user),
                org,
                token: env("GITEA_TOKEN", &gitea_token),
            };
            gitea_init(&mod_dir, &name, &game, &settings, &mut echo_with_warning_log).map_err(git_error)?;
            println!("Git initialization complete.");
            Ok(())
        }
    }
}

fn mod_dir(name: &str) -> Result<PathBuf, CliError> {
    let dir = workspace::app_root().join("mods").join(name);
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(CliError::failed(format!("Directory not found: {}", dir.display())))
    }
}

fn gitea_creds() -> Creds {
    mk_build::git_ops::creds(&env_or_dotenv("GITEA_USER"), &env_or_dotenv("GITEA_TOKEN"))
}

pub(super) fn git_error(error: GitError) -> CliError {
    match error {
        GitError::Failed(message) => CliError::failed(message),
        GitError::Io(error) => CliError::io(error),
    }
}

/// Warnings go to stderr next to the progress line it echoes on stdout.
pub(super) fn echo_with_warning_log(message: &str, warning: bool) {
    println!("{message}");
    if warning {
        eprintln!("WARNING:creation_lib.mod.git_ops:{message}");
    }
}

/// `mod create` / `mod import` settings: `GITEA_*` from the environment or `.env`, with the per-game
/// org (`GITEA_ORG_<GAME>`) behind the plain `GITEA_ORG` override.
pub(super) fn settings_from_env(game: &str) -> GiteaSettings {
    let mut org = env_or_dotenv("GITEA_ORG");
    if org.is_empty() && !game.is_empty() {
        org = env_or_dotenv(&format!("GITEA_ORG_{}", game.to_uppercase()));
    }
    GiteaSettings {
        url: env_or_dotenv("GITEA_URL"),
        user: env_or_dotenv("GITEA_USER"),
        org,
        token: env_or_dotenv("GITEA_TOKEN"),
    }
}
