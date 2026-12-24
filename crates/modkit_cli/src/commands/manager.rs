//! `modkit manager`: the option surface (every subcommand, option, default, choice and range) with usage checks.
//! Execution goes through the mod_manager crate's `Agent`; the CLI parses, builds the workflow steps and prints.

use super::ck::parse_group;
use super::{GroupArgs, stub};
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{Args, Parser, Subcommand};
use mod_manager::agent::{Agent, InstallOptions, LaunchOptions, Step};
use mod_manager::host::HostPaths;
use serde_json::{Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "manager", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
struct ManagerCli {
    #[command(subcommand)]
    cmd: Cmd,
}

fn existing_path(text: &str) -> Result<String, String> {
    if std::path::Path::new(text).exists() {
        Ok(text.to_string())
    } else {
        Err(format!("Path \"{text}\" does not exist."))
    }
}

fn non_negative(text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(value) if value >= 0.0 => Ok(value),
        _ => Err(format!("'{text}' is not a float >= 0.")),
    }
}

fn existing_dir(text: &str) -> Result<String, String> {
    if std::path::Path::new(text).is_dir() {
        Ok(text.to_string())
    } else {
        Err(format!("Directory \"{text}\" does not exist."))
    }
}

/// `library_options`: required existing library, optional profile and target.
#[derive(Args, Debug)]
struct LibOpt {
    #[arg(long, required = true, value_parser = existing_path)]
    library: String,
    #[arg(long, default_value = "")]
    profile: String,
    #[arg(long, default_value = "")]
    target: String,
}

/// A required existing library and a required profile.
#[derive(Args, Debug)]
struct LibReq {
    #[arg(long, required = true, value_parser = existing_path)]
    library: String,
    #[arg(long, required = true)]
    profile: String,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum Cmd {
    Actions,
    Workflow {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(long, default_value = "")]
        steps: String,
        #[arg(long = "file")]
        request_file: Option<PathBuf>,
        #[arg(long)]
        apply: bool,
    },
    Profiles {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(default_value = "list", value_parser = ["list", "create", "clone", "rename", "delete", "restore", "backup"])]
        action: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long = "id", default_value = "")]
        identifier: String,
        #[arg(long)]
        apply: bool,
    },
    Mods {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(default_value = "list", value_parser = ["list", "enable", "disable", "move", "organize", "edit", "uninstall", "restore", "undo"])]
        action: String,
        #[arg(long = "mod")]
        mods: Vec<String>,
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u64))]
        priority: u64,
        #[arg(long, default_value = "{}")]
        changes: String,
        #[arg(long, default_value = "")]
        operation: String,
        #[arg(long)]
        apply: bool,
    },
    Plugins {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(long, default_value = "")]
        order: String,
        #[arg(long, default_value = "")]
        enabled: String,
        #[arg(long, default_value = "")]
        locked: String,
        #[arg(long)]
        sort: bool,
        #[arg(long = "update-masterlist", requires = "sort")]
        update_masterlist: bool,
        #[arg(long)]
        apply: bool,
    },
    Files {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(long)]
        archives: bool,
    },
    Saves {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(long = "global")]
        global_saves: bool,
        #[arg(long, value_parser = existing_dir)]
        folder: Option<String>,
        #[arg(long, default_value = "")]
        inspect: String,
    },
    Executables {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(default_value = "list", value_parser = ["list", "save", "remove"])]
        action: String,
        #[arg(long, default_value = "{}")]
        definition: String,
        #[arg(long = "id", default_value = "")]
        identifier: String,
        #[arg(long)]
        apply: bool,
    },
    Targets {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long = "game-root", value_parser = existing_dir)]
        game_root: Option<String>,
        #[arg(long = "id", default_value = "")]
        identifier: String,
        #[arg(long)]
        apply: bool,
    },
    Updates {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(long)]
        check: bool,
        #[arg(long)]
        files: bool,
    },
    Downloads {
        #[command(flatten)]
        lib: LibOpt,
        #[arg(default_value = "list", value_parser = ["list", "download", "resume", "remove"])]
        action: String,
        #[arg(long, default_value = "")]
        nxm: String,
        #[arg(long = "id", default_value = "")]
        identifier: String,
        #[arg(long)]
        apply: bool,
    },
    Instances {
        #[arg(long)]
        root: Option<String>,
    },
    CreateInstance {
        #[arg(long, required = true)]
        library: String,
        #[arg(long, default_value = "fo4")]
        game: String,
        #[arg(long = "game-root", required = true, value_parser = existing_dir)]
        game_root: String,
        #[arg(long, default_value = "Default")]
        name: String,
    },
    Install {
        #[command(flatten)]
        lib: LibReq,
        #[arg(long, required = true, value_parser = existing_path)]
        package: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, default_value = "{}")]
        choices: String,
        #[arg(long)]
        manual: bool,
        #[arg(long, default_value = "")]
        root: String,
        #[arg(long, default_value = "")]
        replace: String,
        #[arg(long, default_value = "")]
        overlay: String,
        #[arg(long, default_value = "")]
        target: String,
        #[arg(long, default_value = "mo2", value_parser = ["mo2", "schema"])]
        policy: String,
        #[arg(long)]
        disabled: bool,
        #[arg(long, default_value = "{}")]
        adjustments: String,
        #[arg(long, default_value = "replace", value_parser = ["replace", "merge"])]
        mode: String,
        #[arg(long, default_value = "")]
        expect: String,
        #[arg(long)]
        apply: bool,
    },
    CreateMod {
        #[arg(long, required = true)]
        library: String,
        #[arg(long, required = true)]
        profile: String,
        #[arg(long, default_value = "")]
        after: String,
        name: String,
    },
    Sync {
        #[arg(long, required = true, value_parser = existing_path)]
        mo2: String,
        #[arg(long, required = true)]
        library: String,
    },
    Archives {
        #[command(flatten)]
        lib: LibReq,
        #[arg(long, default_value = "")]
        archive: String,
        #[arg(long, default_value = "")]
        member: String,
        #[arg(long, default_value = "")]
        target: String,
    },
    Launch {
        #[command(flatten)]
        lib: LibReq,
        #[arg(long, default_value = "f4se")]
        exe: String,
        #[arg(long = "mcp-port", value_parser = clap::value_parser!(u16).range(1..))]
        mcp_port: Option<u16>,
        #[arg(long = "disable-mcp")]
        disable_mcp: bool,
        #[arg(long = "isolate-documents", overrides_with = "shared_documents")]
        isolate_documents: bool,
        #[arg(long = "shared-documents", overrides_with = "isolate_documents")]
        shared_documents: bool,
        #[arg(long = "ini")]
        overrides: Vec<String>,
        #[arg(long = "ini-source", default_value = "auto", value_parser = ["auto", "profile", "global"])]
        ini_source: String,
        #[arg(long = "agent-defaults")]
        agent_defaults: bool,
        #[arg(long = "accept-minimal-ini")]
        accept_minimal_ini: bool,
        #[arg(long = "wait-game", default_value = "0.0", value_parser = non_negative)]
        wait_game: f64,
        #[arg(long = "dry-run")]
        dry_run: bool,
        #[arg(long, value_parser = existing_path)]
        mods: Option<String>,
        #[arg(long, value_parser = existing_path)]
        plugins: Option<String>,
        #[arg(long = "add-mod", value_parser = existing_path)]
        add_mods: Vec<String>,
        #[arg(long)]
        enable: Vec<String>,
        #[arg(long)]
        disable: Vec<String>,
        /// Data-relative path or glob the game sees as absent for this launch (repeatable).
        #[arg(long)]
        hide: Vec<String>,
        #[arg(long = "allow-missing")]
        allow_missing: bool,
        /// Agent-chosen session name (letters, digits, . _ -): every launch with it reuses one
        /// session folder, cleared first, instead of adding a new one.
        #[arg(long)]
        session: Option<String>,
    },
    Categories {
        #[arg(long, required = true, value_parser = existing_path)]
        library: String,
        #[arg(long, default_value = "fallout4")]
        game: String,
        #[arg(long)]
        refresh: bool,
        #[arg(long = "import")]
        merge: bool,
    },
    Nexus {
        #[command(subcommand)]
        cmd: NexusCmd,
    },
    Status {
        #[arg(long, required = true, value_parser = existing_path)]
        library: String,
        #[arg(long, default_value = "")]
        session: String,
    },
    LaunchOptions {
        #[command(flatten)]
        lib: LibReq,
        #[arg(long = "isolate-documents", overrides_with = "shared_documents")]
        isolate_documents: bool,
        #[arg(long = "shared-documents", overrides_with = "isolate_documents")]
        shared_documents: bool,
    },
    Stop {
        #[arg(long, required = true, value_parser = existing_path)]
        library: String,
        #[arg(long, required = true, value_parser = clap::value_parser!(u64).range(1..))]
        pid: u64,
        #[arg(long, default_value = "30.0", value_parser = non_negative)]
        timeout: f64,
    },
    ImportSaves {
        #[command(flatten)]
        lib: LibReq,
        #[arg(long, required = true, value_parser = existing_dir)]
        folder: String,
        #[arg(long = "save")]
        names: Vec<String>,
        #[arg(long)]
        latest: bool,
    },
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum NexusCmd {
    Login {
        #[arg(long)]
        saved: bool,
        #[arg(long = "remember", overrides_with = "session")]
        remember: bool,
        #[arg(long = "session", overrides_with = "remember")]
        session: bool,
    },
    Logout,
    Status,
}

fn failed(error: mod_manager::error::Error) -> CliError {
    CliError::failed(error.to_string())
}

fn agent(ctx: &Ctx) -> Agent {
    let code_root = crate::workspace::find_project_root().unwrap_or_default();
    let exe = std::env::current_exe().unwrap_or_default();
    Agent::new(HostPaths::new(ctx.db_dir.clone(), code_root, exe))
}

fn report(ctx: &Ctx, result: mod_manager::error::Result<Value>) -> Result<(), CliError> {
    output(result.map_err(failed)?, ctx, None, false, &[])
}

fn read_json(text: &str, label: &str) -> Result<Value, CliError> {
    serde_json::from_str(text).map_err(|_| CliError::bad_parameter(label, "Use valid JSON."))
}

fn step(action: &str, args: Vec<Value>, options: Value) -> Value {
    json!({"action": action, "args": args, "options": options})
}

fn run_steps(ctx: &Ctx, lib: &LibOpt, steps: &Value, apply: bool) -> Result<(), CliError> {
    let parsed = Step::parse_all(&steps.to_string()).map_err(failed)?;
    let result = agent(ctx).workflow(Path::new(&lib.library), &lib.profile, &lib.target, &parsed, apply);
    report(ctx, result)
}

fn prompt_key() -> Result<String, CliError> {
    eprint!("Nexus API key: ");
    let _ = std::io::stderr().flush();
    #[cfg(windows)]
    let restore = hide_input();
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    #[cfg(windows)]
    if let Some((handle, mode)) = restore {
        unsafe { windows_sys::Win32::System::Console::SetConsoleMode(handle, mode) };
        eprintln!();
    }
    read.map_err(CliError::io)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

#[cfg(windows)]
fn hide_input() -> Option<(windows_sys::Win32::Foundation::HANDLE, u32)> {
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
    };
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        let mut mode = 0;
        (GetConsoleMode(handle, &mut mode) != 0).then(|| {
            SetConsoleMode(handle, mode & !ENABLE_ECHO_INPUT);
            (handle, mode)
        })
    }
}

fn isolate(isolate_documents: bool, shared_documents: bool) -> Option<bool> {
    if isolate_documents {
        Some(true)
    } else if shared_documents {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <ManagerCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<ManagerCli>("manager", &args.args)? else {
        return stub("manager", &args.args);
    };
    match cli.cmd {
        Cmd::Actions => report(ctx, Ok(agent(ctx).actions())),
        Cmd::Workflow { lib, steps, request_file, apply } => {
            if steps.is_empty() == request_file.is_none() {
                return Err(CliError::usage("Provide exactly one of --steps or --file."));
            }
            let text = match &request_file {
                Some(path) => {
                    let text = std::fs::read_to_string(path).map_err(|e| {
                        CliError::usage(format!("Invalid value for '--file': '{}': {e}", path.display()))
                    })?;
                    text.trim_start_matches('\u{feff}').to_string()
                }
                None => steps,
            };
            let steps = read_json(&text, "--steps/--file")?;
            run_steps(ctx, &lib, &steps, apply)
        }
        Cmd::Profiles { lib, action, name, identifier, apply } => {
            let (method, args) = match action.as_str() {
                "list" => ("profiles", vec![]),
                "create" => ("create_profile", vec![json!(name)]),
                "clone" => ("create_profile", vec![json!(name), json!(true)]),
                "rename" => ("rename_profile", vec![json!(name)]),
                "delete" => ("delete_profile", vec![json!(identifier)]),
                "restore" => ("restore_profile", vec![json!(identifier)]),
                _ => ("backup_profile", vec![]),
            };
            run_steps(ctx, &lib, &json!([step(method, args, json!({}))]), apply)
        }
        Cmd::Mods { lib, action, mods, priority, changes, operation, apply } => {
            if matches!(action.as_str(), "enable" | "disable" | "move" | "organize" | "edit" | "uninstall")
                && mods.is_empty()
            {
                return Err(CliError::usage("Provide --mod for this action."));
            }
            let mut steps = Vec::new();
            match action.as_str() {
                "enable" | "disable" | "move" | "organize" => {
                    let options = match action.as_str() {
                        "enable" | "disable" => json!({"enabled": action == "enable"}),
                        "move" => json!({"priority": priority}),
                        _ => read_json(&changes, "--changes")?,
                    };
                    steps.push(step("bulk_organize", vec![json!(mods)], options));
                }
                "edit" => {
                    let options = read_json(&changes, "--changes")?;
                    for item in &mods {
                        steps.push(step("customize", vec![json!(item)], options.clone()));
                    }
                }
                "uninstall" => {
                    for item in &mods {
                        steps.push(step("review_owned", vec![json!(item)], json!({})));
                        if apply {
                            steps.push(step("uninstall", vec![], json!({})));
                        }
                    }
                }
                "restore" => {
                    steps.push(step("review_restore", vec![json!(operation)], json!({})));
                    if apply {
                        steps.push(step("restore", vec![], json!({})));
                    }
                }
                _ => steps.push(step(if action == "list" { "mods" } else { "undo_organization" }, vec![], json!({}))),
            }
            run_steps(ctx, &lib, &Value::Array(steps), apply)
        }
        Cmd::Plugins { lib, order, enabled, locked, sort, update_masterlist, apply } => {
            if sort {
                if !(order.is_empty() && enabled.is_empty() && locked.is_empty()) {
                    return Err(CliError::usage("--sort uses the saved order; drop --order/--enabled/--locked."));
                }
                let mut steps = vec![step("sort_plugins", vec![], json!({"refresh_masterlist": update_masterlist}))];
                if apply {
                    steps.push(step("apply_plugins", vec![], json!({})));
                }
                return run_steps(ctx, &lib, &Value::Array(steps), apply);
            }
            let mut options = serde_json::Map::new();
            for (key, text) in [("order", order), ("enabled", enabled), ("locked", locked)] {
                if !text.is_empty() {
                    options.insert(key.into(), read_json(&text, &format!("--{key}"))?);
                }
            }
            let mut steps = vec![step("review_plugins", vec![], Value::Object(options))];
            if apply {
                steps.push(step("apply_plugins", vec![], json!({})));
            }
            run_steps(ctx, &lib, &Value::Array(steps), apply)
        }
        Cmd::Files { lib, archives } => {
            let action = if archives { "inspect_combined_data" } else { "inspect_files" };
            run_steps(ctx, &lib, &json!([step(action, vec![], json!({}))]), false)
        }
        Cmd::Saves { lib, global_saves, folder, inspect } => {
            if folder.is_some() && global_saves {
                return Err(CliError::usage("Choose --folder or --global."));
            }
            let mut steps = vec![match folder {
                Some(folder) if !folder.is_empty() => step("inspect_source_saves", vec![json!(folder)], json!({})),
                _ => step(if global_saves { "inspect_global_saves" } else { "inspect_saves" }, vec![], json!({})),
            }];
            if !inspect.is_empty() {
                steps.push(step("inspect_save_plugins", vec![json!(inspect)], json!({})));
            }
            run_steps(ctx, &lib, &Value::Array(steps), false)
        }
        Cmd::Executables { lib, action, definition, identifier, apply } => {
            let one = match action.as_str() {
                "list" => step("executables", vec![], json!({})),
                "save" => step("save_executable", vec![], read_json(&definition, "--definition")?),
                _ => step("remove_executable", vec![json!(identifier)], json!({})),
            };
            run_steps(ctx, &lib, &json!([one]), apply)
        }
        Cmd::Targets { lib, name, game_root, identifier, apply } => {
            let chosen = game_root.filter(|root| !root.is_empty());
            let mut steps = vec![match &chosen {
                Some(root) => step("review_target", vec![json!(name), json!(root), json!(identifier)], json!({})),
                None => step("targets", vec![], json!({})),
            }];
            if chosen.is_some() && apply {
                steps.push(step("apply_target", vec![], json!({"automatic": false})));
            }
            run_steps(ctx, &lib, &Value::Array(steps), apply)
        }
        Cmd::Updates { lib, check, files } => {
            run_steps(ctx, &lib, &json!([step("updates", vec![], json!({"check": check, "files": files}))]), false)
        }
        Cmd::Downloads { lib, action, nxm, identifier, apply } => {
            let (method, args) = match action.as_str() {
                "list" => ("downloads", vec![]),
                "download" => ("download", vec![json!(nxm)]),
                "resume" => ("resume_download", vec![json!(identifier)]),
                _ => ("remove_download_job", vec![json!(identifier)]),
            };
            run_steps(ctx, &lib, &json!([step(method, args, json!({}))]), apply)
        }
        Cmd::Instances { root } => report(ctx, agent(ctx).instances(root.as_deref().map(Path::new))),
        Cmd::CreateInstance { library, game, game_root, name } => {
            report(ctx, agent(ctx).create_instance(Path::new(&library), &game, Path::new(&game_root), &name))
        }
        Cmd::Install {
            lib, package, name, choices, manual, root, replace, overlay, target, policy, disabled, adjustments,
            mode, expect, apply,
        } => {
            let selection = serde_json::from_str::<Value>(&choices)
                .map_err(|_| CliError::bad_parameter("--choices", "Use a JSON object for choices."))?;
            let adjustments = read_json(&adjustments, "--adjustments")?;
            let options = serde_json::from_value::<InstallOptions>(json!({
                "choices": selection, "adjustments": adjustments, "name": name, "manual": manual,
                "root": root, "replace": replace, "overlay": overlay, "target": target, "policy": policy,
                "disabled": disabled, "mode": mode, "expect": expect, "apply": apply,
            }))
            .map_err(|e| CliError::failed(e.to_string()))?;
            report(ctx, agent(ctx).install(Path::new(&lib.library), &lib.profile, Path::new(&package), &options))
        }
        Cmd::CreateMod { library, profile, after, name } => {
            report(ctx, agent(ctx).empty_mod(Path::new(&library), &profile, &name, &after))
        }
        Cmd::Sync { mo2, library } => report(ctx, agent(ctx).sync(Path::new(&mo2), Path::new(&library))),
        Cmd::Archives { lib, archive, member, target } => {
            report(ctx, agent(ctx).archives(Path::new(&lib.library), &lib.profile, &archive, &member, &target))
        }
        Cmd::Launch {
            lib, exe, mcp_port, disable_mcp, isolate_documents, shared_documents, overrides, ini_source,
            agent_defaults, accept_minimal_ini, wait_game, dry_run, mods, plugins, add_mods, enable, disable,
            hide, allow_missing, session,
        } => {
            let options = LaunchOptions {
                overrides,
                agent_defaults,
                ini_source,
                accept_minimal_ini,
                wait_game,
                dry_run,
                mcp_port,
                disable_mcp,
                isolate_documents: isolate(isolate_documents, shared_documents),
                mods: mods.map(Into::into),
                plugins: plugins.map(Into::into),
                add_mods: add_mods.into_iter().map(Into::into).collect(),
                enable,
                disable,
                hide,
                allow_missing,
                session,
            };
            report(ctx, agent(ctx).launch(Path::new(&lib.library), &lib.profile, &exe, &options))
        }
        Cmd::Categories { library, game, refresh, merge } => {
            report(ctx, agent(ctx).categories(Path::new(&library), &game, refresh, merge, ""))
        }
        Cmd::Nexus { cmd } => match cmd {
            NexusCmd::Login { saved, session, .. } => {
                let key = if saved { String::new() } else { prompt_key()? };
                report(ctx, agent(ctx).nexus_auth("login", &key, !session))
            }
            NexusCmd::Logout => report(ctx, agent(ctx).nexus_auth("logout", "", false)),
            NexusCmd::Status => report(ctx, agent(ctx).nexus_auth("status", "", false)),
        },
        Cmd::Status { library, session } => report(ctx, agent(ctx).status(Path::new(&library), Some(&session))),
        Cmd::LaunchOptions { lib, isolate_documents, shared_documents } => report(
            ctx,
            agent(ctx).launch_options(
                Path::new(&lib.library),
                &lib.profile,
                isolate(isolate_documents, shared_documents),
            ),
        ),
        Cmd::Stop { library, pid, timeout } => {
            let pid = u32::try_from(pid).map_err(|_| CliError::failed("Process id is out of range."))?;
            report(ctx, agent(ctx).stop(Path::new(&library), pid, timeout))
        }
        Cmd::ImportSaves { lib, folder, names, latest } => report(
            ctx,
            agent(ctx).import_saves(Path::new(&lib.library), &lib.profile, &names, latest, Some(Path::new(&folder))),
        ),
    }
}
