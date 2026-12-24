//! One file per Click group, each exposing `run(args, ctx)`; unported groups delegate to [`stub`].
//! `--help` is served from the captured help text (see `catalog`) so it matches the Click output.

pub mod anim;
mod anim_retarget;
pub mod archive;
pub mod behavior;
pub mod build;
mod build_tools;
pub mod capabilities;
pub mod ck;
pub mod cloth;
pub mod data;
pub mod doctor;
pub mod esp;
pub mod git;
pub mod havok;
pub mod help;
pub mod manager;
pub mod material;
mod missing_textures;
pub mod mod_group;
mod mod_import;
pub mod nif;
pub mod weapon;
pub mod previs;
pub mod save;
#[cfg(feature = "re")]
pub mod re;
pub mod regen;
pub mod setup;
mod setup_window;
pub mod swf;
pub mod texture;
pub mod version;
pub mod world;

use crate::catalog;
use crate::cli::Command;
use crate::error::CliError;
use crate::output::Ctx;
use clap::Args;

/// Everything after a group name, unparsed.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct GroupArgs {
    #[arg(num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

pub fn dispatch(command: Command, ctx: &Ctx) -> Result<(), CliError> {
    match command {
        Command::Version(a) => version::run(&a),
        Command::Capabilities(a) => capabilities::run(&a, ctx),
        Command::Doctor(a) => doctor::run(&a, ctx),
        Command::Help(a) => help::run(&a, ctx),
        Command::Anim(a) => anim::run(&a, ctx),
        Command::Archive(a) => archive::run(&a, ctx),
        Command::Behavior(a) => behavior::run(&a, ctx),
        Command::Build(a) => build::run(&a, ctx),
        Command::Ck(a) => ck::run(&a, ctx),
        Command::Cloth(a) => cloth::run(&a, ctx),
        Command::Data(a) => data::run(&a, ctx),
        Command::Esp(a) => esp::run(&a, ctx),
        Command::Git(a) => git::run(&a, ctx),
        Command::Havok(a) => havok::run(&a, ctx),
        Command::Manager(a) => manager::run(&a, ctx),
        Command::Material(a) => material::run(&a, ctx),
        Command::Mod(a) => mod_group::run(&a, ctx),
        Command::Nif(a) => nif::run(&a, ctx),
        Command::Previs(a) => previs::run(&a, ctx),
        #[cfg(feature = "re")]
        Command::Re(a) => re::run(&a, ctx),
        Command::Regen(a) => regen::run(&a, ctx),
        Command::Save(a) => save::run(&a, ctx),
        Command::Setup(a) => setup::run(&a, ctx),
        Command::Swf(a) => swf::run(&a, ctx),
        Command::Texture(a) => texture::run(&a, ctx),
        Command::Weapon(a) => weapon::run(&a, ctx),
        Command::World(a) => world::run(&a, ctx),
    }
}

pub fn print_help(path: &[String]) -> Result<(), CliError> {
    match catalog::help_text(path) {
        Some(text) => {
            println!("{text}");
            Ok(())
        }
        None => Err(CliError::failed(format!("No help for {}", path.join(" ")))),
    }
}

/// Behavior of a group that is registered but not ported: help works, usage errors match Click,
/// anything that would run a command fails with the distinct `NOT_YET_PORTED` exit code.
pub fn stub(group: &str, args: &[String]) -> Result<(), CliError> {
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
            pending = Some(arg);
            break;
        }
    }
    if args.iter().take_while(|a| *a != "--").any(|a| a == "--help") {
        return print_help(&path);
    }
    if catalog::is_group(&path) {
        let help = catalog::help_text(&path).unwrap_or_default();
        return Err(match (pending, args.is_empty()) {
            (Some(name), _) => CliError::usage(format!("No such command '{name}'.")),
            (None, true) => CliError::usage(help),
            (None, false) => CliError::usage("Missing command."),
        });
    }
    Err(CliError::not_yet_ported(&format!("modkit {}", path.join(" "))))
}

#[cfg(test)]
mod catalog_drift {
    use crate::catalog;

    fn check(command: &clap::Command, path: &mut Vec<String>, drift: &mut Vec<String>) {
        let Some(help) = catalog::help_text(path) else {
            drift.push(format!("missing entry: {}", path.join(" ")));
            return;
        };
        let capability = catalog::command_catalog().iter().find(|c| c["command"] == format!("modkit {}", path.join(" ")));
        for arg in command.get_arguments().filter(|a| !a.is_hide_set()) {
            if let Some(long) = arg.get_long().filter(|l| *l != "help") {
                if !help.contains(&format!("--{long}")) {
                    drift.push(format!("{}: --{long} not in help", path.join(" ")));
                }
                let listed = capability.is_some_and(|c| {
                    c["parameters"].as_array().into_iter().flatten().any(|p| {
                        ["opts", "secondary_opts"].iter().any(|k| p[k].as_array().into_iter().flatten().any(|o| o == &format!("--{long}")))
                    })
                });
                if !listed {
                    drift.push(format!("{}: --{long} not in capabilities", path.join(" ")));
                }
            }
            if let Some(short) = arg.get_short() {
                if !help.contains(&format!("-{short}")) {
                    drift.push(format!("{}: -{short} not in help", path.join(" ")));
                }
            }
        }
        for sub in command.get_subcommands().filter(|s| !s.is_hide_set() && s.get_name() != "help") {
            path.push(sub.get_name().to_string());
            check(sub, path, drift);
            path.pop();
        }
    }

    #[test]
    fn every_clap_command_and_option_has_help() {
        let groups = [
            ("anim", super::anim::command()),
            ("archive", super::archive::command()),
            ("behavior", super::behavior::command()),
            ("build", super::build::command()),
            ("ck", super::ck::command()),
            ("cloth", super::cloth::command()),
            ("data", super::data::command()),
            ("git", super::git::command()),
            ("havok", super::havok::command()),
            ("manager", super::manager::command()),
            ("material", super::material::command()),
            ("mod", super::mod_group::command()),
            ("previs", super::previs::command()),
            ("save", super::save::command()),
            ("setup", super::setup::command()),
            ("swf", super::swf::command()),
            ("texture", super::texture::command()),
            ("weapon", super::weapon::command()),
            ("world", super::world::command()),
        ];
        let mut drift = Vec::new();
        for (name, command) in &groups {
            check(command, &mut vec![name.to_string()], &mut drift);
        }
        assert!(drift.is_empty(), "catalog drift:\n{}", drift.join("\n"));
    }
}
