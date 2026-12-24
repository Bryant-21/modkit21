//! `modkit mod`: mod lifecycle. Deploy, dry-run planning, undeploy and
//! the loose-asset commands run through mk_build with the native hooks.

use super::GroupArgs;
use super::build::{check_choice, game_data_dir, gib_to_bytes, map_build, resolve_mod_game};
use super::git::{echo_with_warning_log, git_error, settings_from_env};
use super::mod_import::{ImportArgs, migrate_mod, serialize_plugin};
use crate::workspace;
use super::data::{parse, route};
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{Parser, Subcommand};
use mk_build::deploy_plan::{PlanOptions, plan_deploy};
use mk_build::scaffold::{CreateArgs, create_mod};
use mk_build::deployer::{DeployOptions, deploy_mod};
use mk_build::hooks_native::NativeHooks;
use mk_build::loose_deploy::{LooseDeployOptions, deploy_loose_assets};
use mk_build::loose_files as loose;
use mk_build::native_release::{self, ReleaseOptions, StageOptions};
use mk_build::nexus;
use mk_build::papyrus::{PapyrusOptions, compile_papyrus};
use mk_build::undeploy::{UndeployOptions, undeploy_mod};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "mod", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
struct ModCli {
    #[arg(long, allow_hyphen_values = true)]
    game: Option<String>,
    #[command(subcommand)]
    command: ModCmd,
}

#[derive(Subcommand, Debug)]
enum ModCmd {
    Create {
        name: String,
        #[arg(long = "plugin-type", default_value = "esl")]
        plugin_type: String,
        #[arg(long, allow_hyphen_values = true)]
        mod_prefix: Option<String>,
        #[arg(long)]
        no_git: bool,
    },
    Import {
        source_dir: String,
        name: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        mod_prefix: Option<String>,
        #[arg(long)]
        no_git: bool,
    },
    Deploy {
        name: String,
        #[arg(long)]
        skip_build: bool,
        #[arg(long)]
        skip_pack: bool,
        #[arg(long = "skip-compile", alias = "skip-papyrus-compile")]
        skip_papyrus_compile: bool,
        #[arg(long)]
        esp_only: bool,
        #[arg(long, allow_hyphen_values = true)]
        source: Option<String>,
        #[arg(long)]
        preserve_xse_inis: bool,
        #[arg(long)]
        no_esp: bool,
        #[arg(long)]
        xbox: bool,
        #[arg(long)]
        ps: bool,
        #[arg(long, default_value_t = 0)]
        pc_max_res: u32,
        #[arg(long, default_value_t = 0)]
        xbox_max_res: u32,
        #[arg(long, default_value_t = 0)]
        ps_max_res: u32,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
        #[arg(long, default_value_t = 16.0)]
        archive_max_size_gb: f64,
        #[arg(long)]
        expanded_archives: bool,
        #[arg(long, default_value = "og")]
        ba2_target: String,
        #[arg(long = "all")]
        deploy_all: bool,
        #[arg(long, allow_hyphen_values = true)]
        patch: Option<String>,
        #[arg(long)]
        loose: bool,
        #[arg(long)]
        dry_run: bool,
    },
    DeployLooseFile {
        name: String,
        asset_path: String,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
    },
    UndeployLooseFile {
        name: String,
        asset_path: String,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    Compile {
        name: String,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
        #[arg(long)]
        verify_stock: bool,
    },
    Inspect {
        mod_path: String,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        extract_textures: bool,
        #[arg(long)]
        skip_authoring_yaml: bool,
        #[arg(long)]
        all_plugins: bool,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
    },
    ImportLoose {
        name: String,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
    },
    Release {
        name: String,
        #[arg(long, allow_hyphen_values = true)]
        version: Option<String>,
        #[arg(long)]
        no_commit: bool,
        /// One zip per patch plugin (patches/<name>/yaml), <patch>-<version>.zip, with its archives and loose files
        #[arg(long)]
        per_patch: bool,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
    },
    /// Release each mod (unless its zip is already built and tagged) and publish it to Nexus: a dry run unless
    /// --yes or a typed "yes".
    Publish {
        #[arg(required = true)]
        mods: Vec<String>,
        #[arg(long, allow_hyphen_values = true)]
        version: String,
        /// Folder of <notes>.md release notes; the Nexus changelog is their New, Works with, Fixed and Changed bullets
        #[arg(long, allow_hyphen_values = true)]
        notes: Option<String>,
        #[arg(long)]
        yes: bool,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
    },
    TranslateUi {
        name: String,
        #[arg(long, allow_hyphen_values = true)]
        table: String,
        #[arg(long)]
        retranslate: bool,
        /// Defaults to the folder holding the table's `<TABLE>_en.txt` (else assets/translations); never F4SE/, which the regen ship deletes.
        #[arg(long)]
        out: Option<String>,
    },
    Undeploy {
        name: String,
        #[arg(long, allow_hyphen_values = true)]
        data_dir: Option<String>,
        #[arg(long = "all")]
        undeploy_all: bool,
        #[arg(long, allow_hyphen_values = true)]
        patch: Option<String>,
        #[arg(long)]
        loose: bool,
        #[arg(long)]
        no_esp: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, allow_hyphen_values = true)]
        source: Option<String>,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <ModCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    if route("mod", &args.args)?.is_none() {
        return Ok(());
    }
    let cli = parse::<ModCli>("mod", &args.args)?;
    let mut ctx = ctx.clone();
    if let Some(game) = cli.game {
        ctx.game = game;
    }
    match cli.command {
        ModCmd::Create { name, plugin_type, mod_prefix, no_git } => create(&name, &plugin_type, mod_prefix, no_git, &ctx),
        ModCmd::Import { source_dir, name, mod_prefix, no_git } => {
            import(&source_dir, name.as_deref(), mod_prefix, no_git, &ctx)
        }
        ModCmd::Deploy {
            name,
            skip_build,
            skip_pack,
            skip_papyrus_compile,
            esp_only,
            source,
            preserve_xse_inis,
            no_esp,
            xbox,
            ps,
            pc_max_res,
            xbox_max_res,
            ps_max_res,
            data_dir,
            archive_max_size_gb,
            expanded_archives,
            ba2_target,
            deploy_all,
            patch,
            loose,
            dry_run,
        } => deploy(
            DeployArgs {
                name,
                skip_build,
                skip_pack,
                skip_papyrus_compile,
                esp_only,
                source,
                preserve_xse_inis,
                no_esp,
                xbox,
                ps,
                pc_max_res,
                xbox_max_res,
                ps_max_res,
                data_dir,
                archive_max_size_gb,
                expanded_archives,
                ba2_target,
                deploy_all,
                patch,
                loose,
                dry_run,
            },
            &ctx,
        ),
        ModCmd::DeployLooseFile { name, asset_path, data_dir } => deploy_loose_file(&name, &asset_path, data_dir, &ctx),
        ModCmd::UndeployLooseFile { name, asset_path, data_dir, dry_run } => {
            undeploy_loose_file(&name, &asset_path, data_dir, dry_run, &ctx)
        }
        ModCmd::Compile { name, data_dir, verify_stock } => compile(&name, data_dir, verify_stock, &ctx),
        ModCmd::Inspect { mod_path, force, extract_textures, skip_authoring_yaml, all_plugins, .. } => inspect(
            &mod_path,
            InspectFlags { force, extract_textures, skip_authoring_yaml, all_plugins },
            &ctx,
        ),
        ModCmd::ImportLoose { name, data_dir } => import_loose(&name, data_dir, &ctx),
        ModCmd::Release { name, version, no_commit, per_patch, data_dir } => release(&name, version, !no_commit, per_patch, data_dir, &ctx),
        ModCmd::Publish { mods, version, notes, yes, data_dir } => publish(&mods, &version, notes.as_deref(), yes, data_dir, &ctx),
        ModCmd::TranslateUi { name, table, retranslate, out } => translate_ui(&name, &table, retranslate, out.as_deref(), &ctx),
        ModCmd::Undeploy { name, data_dir, undeploy_all, patch, loose, no_esp, dry_run, source } => undeploy(
            &UndeployArgs { name, data_dir, undeploy_all, patch, loose, no_esp, dry_run, source },
            &ctx,
        ),
    }
}

fn create(name: &str, plugin_type: &str, mod_prefix: Option<String>, no_git: bool, ctx: &Ctx) -> Result<(), CliError> {
    check_choice("--plugin-type", plugin_type, &["esl", "esp", "esm"])?;
    let game = ctx.game.clone();
    let prefix = mod_prefix
        .or_else(|| std::env::var("MOD_PREFIX").ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "B21".to_string());
    let root = workspace::app_root();
    let args = CreateArgs {
        name,
        plugin_type,
        game: &game,
        mod_prefix: &prefix,
        init_git: !no_git,
        gitea: settings_from_env(&game),
        project_root: &root,
    };
    create_mod(&args, &mut echo_with_warning_log).map_err(git_error)?;
    println!("\nNext steps:");
    println!("  1. Write YAML records in yaml/");
    println!("  2. Place assets in data/ (matching game Data/ layout)");
    println!("  3. Deploy: modkit mod deploy {name}");
    Ok(())
}

struct DeployArgs {
    name: String,
    skip_build: bool,
    skip_pack: bool,
    skip_papyrus_compile: bool,
    esp_only: bool,
    source: Option<String>,
    preserve_xse_inis: bool,
    no_esp: bool,
    xbox: bool,
    ps: bool,
    pc_max_res: u32,
    xbox_max_res: u32,
    ps_max_res: u32,
    data_dir: Option<String>,
    archive_max_size_gb: f64,
    expanded_archives: bool,
    ba2_target: String,
    deploy_all: bool,
    patch: Option<String>,
    loose: bool,
    dry_run: bool,
}

/// `--all` selects every patch, `--patch NAME` one patch, neither none (Python `patches`).
fn patch_selection(deploy_all: bool, patch: Option<String>) -> Option<Vec<String>> {
    if deploy_all { Some(vec!["all".to_string()]) } else { patch.map(|name| vec![name]) }
}

/// `<mod>/<out>/<table>_<language>.txt` from the mod's `translations::Text` calls and its hand-listed data labels
/// (`<mod>/translations/<table>.labels.txt`); the machine translations come from the offline NLLB tool, and the
/// state that keeps hand edits lives in `<mod>/translations/`.
fn translate_ui(name: &str, table: &str, retranslate: bool, out: Option<&str>, ctx: &Ctx) -> Result<(), CliError> {
    use mk_build::ui_translation as ui;
    let root = workspace::app_root();
    let mod_dir = root.join("mods").join(name);
    if !mod_dir.is_dir() {
        return Err(CliError::failed(format!("no mod folder {}", mod_dir.display())));
    }
    let out = match out {
        Some(out) => out.to_string(),
        None => ui::mod_tables(&mod_dir).into_iter().find(|(t, _)| t == table).map_or_else(|| ui::TABLE_DIRS[0].to_string(), |(_, dir)| dir),
    };
    let (keys, reports) =
        ui::update_mod_table(&mod_dir, table, &out, retranslate, &root.join("tools/translate_nllb")).map_err(CliError::failed)?;
    output(json!({ "table": table, "out": out, "keys": keys, "languages": reports }), ctx, None, false, &[])
}

fn release(name: &str, version: Option<String>, commit: bool, per_patch: bool, data_dir: Option<String>, ctx: &Ctx) -> Result<(), CliError> {
    let game = resolve_mod_game(ctx, name);
    let game_data = game_data_dir(&game, data_dir)?;
    let root = workspace::app_root();
    let options = ReleaseOptions {
        stage: StageOptions { project_root: &root, mod_name: name, game: &game, game_data_dir: &game_data },
        version,
        commit,
        per_patch,
    };
    let zips = native_release::release(&options, &NativeHooks, &mut |message: &str| eprintln!("{message}"))
        .map_err(|e| map_build("modkit mod release", e))?;
    let zips: Vec<String> = zips.iter().map(|zip| zip.display().to_string()).collect();
    match zips.as_slice() {
        [zip] => output(json!({ "zip": zip }), ctx, None, false, &[]),
        _ => output(json!({ "zips": zips }), ctx, None, false, &[]),
    }
}

struct Publishing {
    name: String,
    zip: PathBuf,
    released: bool,
    changelog: String,
    plan: nexus::Plan,
}

fn publish(mods: &[String], version: &str, notes: Option<&str>, yes: bool, data_dir: Option<String>, ctx: &Ctx) -> Result<(), CliError> {
    let root = workspace::app_root();
    let client = nexus::Client::from_env(&root).map_err(CliError::failed)?;
    let mut work = Vec::new();
    for name in mods {
        let entry = nexus::find(name).ok_or_else(|| CliError::usage(format!("{name} has no Nexus page in mk_build::nexus::MODS")))?;
        let mod_dir = root.join("mods").join(entry.folder);
        let project = native_release::NativeProject::detect(&mod_dir).map_err(|e| map_build("modkit mod publish", e))?;
        let zip = mod_dir.join("release").join(format!("{}-{version}.zip", project.target));
        let tagged = mk_build::git_ops::git(&mod_dir, &["rev-parse", "-q", "--verify", &format!("refs/tags/v{version}")])
            .is_ok_and(|out| out.status.success());
        let changelog = match notes {
            Some(dir) => {
                let path = Path::new(dir).join(format!("{}.md", entry.notes));
                let text = std::fs::read_to_string(&path).map_err(|e| CliError::failed(format!("{}: {e}", path.display())))?;
                nexus::changelog_from_markdown(&text)
            }
            None => String::new(),
        };
        let plan = client.plan(entry, version).map_err(|e| CliError::failed(format!("{name}: reading Nexus: {e}")))?;
        let released = tagged && zip.is_file();
        work.push(Publishing { name: entry.folder.to_string(), zip, released, changelog, plan });
    }
    for item in &work {
        let build = if item.released { "built and tagged" } else { "to build: modkit mod release, commit and tag" };
        eprintln!("{} [{build}]\n{}", item.name, item.plan.describe(&item.zip, &item.changelog));
    }
    if !yes && !confirmed() {
        let plans: Vec<Value> = work.iter().map(|i| json!({ "mod": i.name, "zip": i.zip, "released": i.released, "uploaded": i.plan.uploaded, "changelog_posted": i.plan.changelog_posted })).collect();
        return output(json!({ "dry_run": true, "mods": plans }), ctx, None, false, &[]);
    }
    let game = resolve_mod_game(ctx, &work[0].name);
    let game_data = game_data_dir(&game, data_dir)?;
    for item in &work {
        let step = |what: &str, e: String| CliError::failed(format!("{}: {what} failed: {e}", item.name));
        if !item.released {
            let options = ReleaseOptions {
                stage: StageOptions { project_root: &root, mod_name: &item.name, game: &game, game_data_dir: &game_data },
                version: Some(version.to_string()),
                commit: true,
                per_patch: false,
            };
            native_release::release(&options, &NativeHooks, &mut |message: &str| eprintln!("{message}")).map_err(|e| step("release", e.to_string()))?;
        }
        client.publish(&item.plan, &item.zip, &item.changelog, &mut |message: &str| eprintln!("{message}")).map_err(|e| step("Nexus", e))?;
    }
    output(json!({ "published": work.iter().map(|i| &i.name).collect::<Vec<_>>(), "version": version }), ctx, None, false, &[])
}

fn confirmed() -> bool {
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        eprintln!("Dry run. Pass --yes to publish.");
        return false;
    }
    eprint!("Type yes to release and publish the above: ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    answer.trim().eq_ignore_ascii_case("yes")
}

fn deploy(args: DeployArgs, ctx: &Ctx) -> Result<(), CliError> {
    check_choice("--ba2-target", &args.ba2_target, &["auto", "og", "nextgen"])?;
    let game = resolve_mod_game(ctx, &args.name);
    let game_data = game_data_dir(&game, args.data_dir.clone())?;
    let archive_max_bytes = gib_to_bytes(args.archive_max_size_gb)?;
    if args.no_esp && args.source.is_some() {
        return Err(CliError::failed("--source cannot be combined with --no-esp"));
    }
    if args.loose && (args.deploy_all || args.patch.is_some() || args.no_esp) {
        return Err(CliError::failed("--loose does not support --all/--patch/--no-esp"));
    }
    let root = workspace::app_root();
    let mod_dir = root.join("mods").join(&args.name);
    let source = args.source.map(PathBuf::from);
    let patches = patch_selection(args.deploy_all, args.patch);
    let mut emit_stderr = |message: &str| eprintln!("{message}");

    if args.dry_run {
        let plan = PlanOptions {
            source,
            no_esp: args.no_esp,
            esp_only: args.esp_only && !args.loose,
            loose: args.loose,
            skip_build: args.skip_build,
            skip_pack: args.skip_pack,
            skip_papyrus_compile: args.skip_papyrus_compile,
            preserve_xse_inis: args.preserve_xse_inis,
            patches,
            fo4_ba2_target: args.ba2_target,
            ..PlanOptions::new(&game)
        };
        let value = plan_deploy(&mod_dir, &game_data, &plan, &NativeHooks).map_err(|e| map_build("modkit mod deploy --dry-run", e))?;
        return output(value, ctx, Some("operations"), false, &[]);
    }

    if args.loose {
        let mut options = LooseDeployOptions::new(&game, &game_data, &root);
        options.skip_build = args.skip_build;
        options.skip_papyrus_compile = args.skip_papyrus_compile;
        options.preserve_xse_inis = args.preserve_xse_inis;
        options.source = source.as_deref();
        let result = deploy_loose_assets(&args.name, &options, &NativeHooks, &mut emit_stderr)
            .map_err(|e| map_build("modkit mod deploy --loose", e))?;
        return output(json!(result), ctx, None, false, &[]);
    }

    let options = DeployOptions {
        game: game.clone(),
        game_data_dir: game_data,
        source,
        no_esp: args.no_esp,
        esp_only: args.esp_only,
        skip_build: args.skip_build,
        skip_pack: args.skip_pack,
        skip_papyrus_compile: args.skip_papyrus_compile,
        preserve_xse_inis: args.preserve_xse_inis,
        xbox: args.xbox,
        ps: args.ps,
        pc_max_res: args.pc_max_res,
        xbox_max_res: args.xbox_max_res,
        ps_max_res: args.ps_max_res,
        patches,
        project_root: Some(root.clone()),
        resource_dir: Some(root.join("resource")),
        archive_max_bytes: Some(archive_max_bytes),
        expanded_archives: args.expanded_archives,
        fo4_ba2_target: args.ba2_target,
        ..DeployOptions::default()
    };
    let result = deploy_mod(&args.name, &options, &NativeHooks, &mut emit_stderr)
        .map_err(|e| map_build("modkit mod deploy", e))?;
    output(
        json!({
            "plugin_deployed": result.plugin_deployed,
            "archives_deployed": result.archives_deployed,
            "strings_deployed": result.strings_deployed,
            "loose_files_deployed": result.loose_files_deployed,
            "patches_deployed": result.patches_deployed,
            "preserved_xse_inis": result.preserved_xse_inis,
        }),
        ctx,
        None,
        false,
        &[],
    )
}

fn deploy_loose_file(name: &str, asset_path: &str, data_dir: Option<String>, ctx: &Ctx) -> Result<(), CliError> {
    let game = resolve_mod_game(ctx, name);
    let data = game_data_dir(&game, data_dir)?;
    loose::deploy_loose_file(
        name,
        Path::new(asset_path),
        &game,
        &data,
        &workspace::app_root(),
        &mut |message: &str| println!("{message}"),
    )
    .map_err(|e| map_build("modkit mod deploy-loose-file", e))?;
    Ok(())
}

fn undeploy_loose_file(name: &str, asset_path: &str, data_dir: Option<String>, dry_run: bool, ctx: &Ctx) -> Result<(), CliError> {
    let game = resolve_mod_game(ctx, name);
    let data = game_data_dir(&game, data_dir)?;
    let removed = loose::undeploy_loose_file(
        name,
        Path::new(asset_path),
        Some(&data),
        &workspace::app_root(),
        dry_run,
        &mut |message: &str| eprintln!("{message}"),
    )
    .map_err(|e| map_build("modkit mod undeploy-loose-file", e))?;
    output(json!({"mod": name, "dry_run": dry_run, "files": removed}), ctx, Some("files"), false, &[])
}

fn compile(name: &str, data_dir: Option<String>, verify_stock: bool, ctx: &Ctx) -> Result<(), CliError> {
    let game = resolve_mod_game(ctx, name);
    let data = game_data_dir(&game, data_dir)?;
    let mod_dir = workspace::app_root().join("mods").join(name);
    if !mod_dir.is_dir() {
        return Err(CliError::failed(format!("Mod not found: {}", mod_dir.display())));
    }
    let options = PapyrusOptions { verify_stock, ..PapyrusOptions::default() };
    let compiled = compile_papyrus(&mod_dir, &game, &data, &options, &mut |message: &str| eprintln!("{message}"))
        .map_err(|e| map_build("modkit mod compile", e))?;
    let stock_verified = if verify_stock { compiled } else { 0 };
    output(json!({"mod": name, "compiled": compiled, "stock_verified": stock_verified}), ctx, None, false, &[])
}

#[derive(Clone, Copy)]
struct InspectFlags {
    force: bool,
    extract_textures: bool,
    skip_authoring_yaml: bool,
    all_plugins: bool,
}

/// Python `inspect_mod`: console summary, YAML serialization, archive extraction, asset catalog and
/// `inspection_report.json`. `--data-dir` is accepted and ignored: the serializer discards its
/// data folder and locates strings next to the plugin.
fn inspect(mod_path: &str, flags: InspectFlags, ctx: &Ctx) -> Result<(), CliError> {
    if !Path::new(mod_path).is_dir() {
        return Err(CliError::failed(format!("Not a directory: {mod_path}")));
    }
    let root = PathBuf::from(super::build::resolved(Path::new(mod_path)));
    let mod_name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
    println!("=== Inspecting: {mod_name} ===");
    println!("Path: {}\n", root.display());

    println!("--- Plugins ---");
    let plugins = detect_plugins(&root);
    for plugin in &plugins {
        println!("  {} ({} bytes, {})", plugin.name, group_digits(plugin.size), plugin.kind);
    }
    if plugins.is_empty() {
        println!("  (none found)");
    }

    let yaml = if !flags.skip_authoring_yaml && !plugins.is_empty() {
        println!("\n--- ESP YAML Serialization ---");
        serialize_plugins(&root, &plugins, &ctx.game, flags)
    } else {
        if flags.skip_authoring_yaml {
            println!("\n--- ESP YAML Serialization --- (skipped)");
        }
        json!({"serialized": [], "skipped": [], "errors": []})
    };

    println!("\n--- Archives ---");
    let (archives, extracted_any, textures_any) = extract_archives(&root, flags);
    if !extracted_any && !textures_any {
        println!("  (no BA2/BSA archives found)");
    }

    println!("\n--- Scripts ---");
    let scripts = decompile_scripts(&root, flags.force);
    if scripts["pex_files"].as_array().is_some_and(Vec::is_empty) {
        println!("  (no PEX scripts found)");
    }

    println!("\n--- Assets ---");
    let (assets, total_files) = catalog_assets(&root);
    for (category, entry) in &assets {
        let count = entry["count"].as_u64().unwrap_or(0);
        if count > 0 {
            println!("  {category}: {count}");
        }
    }

    let report = json!({
        "mod_name": mod_name,
        "mod_path": root.display().to_string(),
        "game": ctx.game,
        "plugins": plugins.iter().map(|p| json!({"name": p.name, "size_bytes": p.size, "type": p.kind})).collect::<Vec<_>>(),
        "yaml_serialization": yaml,
        "archives": archives,
        "scripts": scripts,
        "assets": assets,
        "total_files": total_files,
        "timestamp": crate::timefmt::iso_utc(std::time::SystemTime::now()),
    });
    let report_path = root.join("inspection_report.json");
    let text = serde_json::to_string_pretty(&report).map_err(|e| CliError::failed(e.to_string()))?;
    std::fs::write(&report_path, text).map_err(CliError::io)?;
    println!("\n=== Report written to: {} ===", report_path.display());
    Ok(())
}

struct PluginFile {
    name: String,
    size: u64,
    kind: &'static str,
}

/// Python `detect_plugins`: root-level `.esp`, `.esm`, `.esl` files, each group sorted by name.
fn detect_plugins(root: &Path) -> Vec<PluginFile> {
    let mut plugins = Vec::new();
    for kind in ["esp", "esm", "esl"] {
        let mut found: Vec<PluginFile> = root_files(root)
            .into_iter()
            .filter(|path| has_ext(path, kind))
            .map(|path| PluginFile {
                name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                size: path.metadata().map_or(0, |m| m.len()),
                kind,
            })
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        plugins.extend(found);
    }
    plugins
}

fn root_files(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect()
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext))
}

/// Every file under `dir`, skipping the directory `skip` (relative to `root`) when given.
fn files_under(root: &Path, skip: Option<&Path>) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, skip: Option<&Path>, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                let skipped = skip.is_some_and(|s| path.strip_prefix(root).is_ok_and(|rel| lower_components(rel) == lower_components(s)));
                if !skipped {
                    walk(root, &path, skip, out);
                }
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, skip, &mut out);
    out.sort();
    out
}

/// Windows path equality and ordering ignore case.
fn lower_components(path: &Path) -> Vec<String> {
    path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect()
}

/// Python `decompile_scripts`: every `.pex` outside `SCRIPTS/SOURCE` becomes `SCRIPTS/SOURCE/<stem>.psc`.
fn decompile_scripts(root: &Path, force: bool) -> Value {
    let decompiled = Path::new("SCRIPTS").join("SOURCE");
    let output_dir = root.join(&decompiled);
    let mut pex_files: Vec<PathBuf> = files_under(root, Some(&decompiled)).into_iter().filter(|p| has_ext(p, "pex")).collect();
    pex_files.sort_by_key(|p| lower_components(p));
    let relative = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
    let mut results = Vec::new();
    if !pex_files.is_empty() {
        let _ = std::fs::create_dir_all(&output_dir);
    }
    for pex in &pex_files {
        let file_name = pex.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let psc_name = format!("{}.psc", pex.file_stem().unwrap_or_default().to_string_lossy());
        let expected = output_dir.join(&psc_name);
        if expected.exists() && !force {
            results.push(json!({"pex": relative(pex), "psc": psc_name, "success": true, "skipped": true}));
            println!("  Already decompiled: {file_name}");
            continue;
        }
        println!("  Decompiling: {file_name}");
        let source = papyrus_core::pex::parse_pex_file(&pex.to_string_lossy())
            .and_then(|parsed| papyrus_core::decompiler::decompile(&parsed, &Default::default()))
            .map(|ast| papyrus_core::emitter::emit_script(&ast))
            .and_then(|text| {
                // Python's text-mode write translates "\n" to "\r\n" on Windows.
                let text = if cfg!(windows) { text.replace('\n', "\r\n") } else { text };
                std::fs::write(&expected, text).map_err(|e| e.to_string())
            });
        match source {
            Ok(()) => {
                results.push(json!({"pex": relative(pex), "psc": psc_name, "success": true, "skipped": false}));
                println!("  OK: {psc_name}");
            }
            Err(error) => {
                println!("  FAILED: {file_name} \u{2014} {}", error.chars().take(100).collect::<String>());
                results.push(json!({"pex": relative(pex), "psc": null, "success": false, "skipped": false, "error": error}));
            }
        }
    }
    json!({
        "pex_files": pex_files.iter().map(|p| relative(p)).collect::<Vec<_>>(),
        "decompiled_to": decompiled.display().to_string(),
        "results": results,
    })
}

fn non_empty_dir(path: &Path) -> bool {
    path.is_dir() && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

pub(super) fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Python `_serialize_plugins`: main plugin to `yaml/`, optional patches to `patches/<stem>/yaml/`.
fn serialize_plugins(root: &Path, plugins: &[PluginFile], game: &str, flags: InspectFlags) -> Value {
    let (mut serialized, mut skipped, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    let take = if flags.all_plugins { plugins.len() } else { 1 };
    for (i, plugin) in plugins.iter().take(take).enumerate() {
        let stem = Path::new(&plugin.name).file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let (yaml_dir, label) = if i == 0 {
            (root.join("yaml"), "yaml".to_string())
        } else {
            let legacy = root.join(format!("yaml_{stem}"));
            if legacy.is_dir() && !flags.force {
                (legacy, format!("yaml_{stem}"))
            } else {
                (root.join("patches").join(&stem).join("yaml"), format!("patches/{stem}/yaml"))
            }
        };
        if non_empty_dir(&yaml_dir) && !flags.force {
            let file_count = files_under(&yaml_dir, None).len();
            skipped.push(json!({
                "plugin": plugin.name,
                "yaml_dir": label,
                "file_count": file_count,
                "reason": "already serialized (use --force to redo)",
            }));
            println!("  Already serialized: {} ({file_count} YAML files)", plugin.name);
            continue;
        }
        println!("  Serializing: {} -> {label}/", plugin.name);
        if i > 0 && yaml_dir.exists() {
            let _ = std::fs::remove_dir_all(&yaml_dir);
        }
        match serialize_plugin(&root.join(&plugin.name), &yaml_dir, game) {
            Ok(()) => {
                let file_count = files_under(&yaml_dir, None).len();
                serialized.push(json!({"plugin": plugin.name, "yaml_dir": label, "file_count": file_count}));
                println!("  Serialized {file_count} YAML files");
            }
            Err(error) => {
                println!("  ERROR: {error}");
                errors.push(json!({"plugin": plugin.name, "error": error}));
            }
        }
    }
    if !flags.all_plugins {
        for extra in plugins.iter().skip(1) {
            skipped.push(json!({
                "plugin": extra.name,
                "reason": "optional patch \u{2014} re-run with --all-plugins to serialize",
            }));
            println!("  NOTE: {} is an optional patch (re-run with --all-plugins to include)", extra.name);
        }
    }
    json!({"serialized": serialized, "skipped": skipped, "errors": errors})
}

/// Python `extract_archives`: root-level `.ba2`/`.bsa` into `<stem>/`. Returns the report, whether any
/// archive was extracted or already extracted, and whether a texture archive was skipped.
fn extract_archives(root: &Path, flags: InspectFlags) -> (Value, bool, bool) {
    let mut archives: Vec<PathBuf> =
        root_files(root).into_iter().filter(|p| has_ext(p, "ba2") || has_ext(p, "bsa")).collect();
    archives.sort_by_key(|p| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase());
    let (mut extracted, mut skipped_textures, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    for archive in archives {
        let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let stem = archive.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if stem.contains(" - Textures") && !flags.extract_textures {
            println!("  Skipping texture archive: {name}");
            skipped_textures.push(name);
            continue;
        }
        let out = root.join(&stem);
        if non_empty_dir(&out) && !flags.force {
            let file_count = files_under(&out, None).len();
            println!("  Already extracted: {name} ({file_count} files)");
            extracted.push(json!({"name": name, "extracted_to": stem, "file_count": file_count, "skipped": true}));
            continue;
        }
        println!("  Extracting: {name} -> {stem}/");
        let result = std::fs::create_dir_all(&out)
            .map_err(|e| e.to_string())
            .and_then(|()| bsarchive_native::archive_api::extract_archive_impl(&archive, &out, workers, None));
        match result {
            Ok(file_count) => {
                println!("  Extracted {file_count} files");
                extracted.push(json!({"name": name, "extracted_to": stem, "file_count": file_count, "skipped": false}));
            }
            Err(error) => {
                println!("  ERROR extracting {name}: {error}");
                errors.push(json!({"name": name, "error": error}));
            }
        }
    }
    let (has_extracted, has_textures) = (!extracted.is_empty(), !skipped_textures.is_empty());
    let report = json!({"extracted": extracted, "skipped_textures": skipped_textures, "errors": errors});
    (report, has_extracted, has_textures)
}

/// Python `catalog_assets`: file counts per category, the voice and animation-data entries, and the
/// total file count (excluding `inspection_report.json`).
fn catalog_assets(root: &Path) -> (BTreeMap<String, Value>, usize) {
    const CATEGORIES: [(&str, &[&str]); 9] = [
        ("meshes", &[".nif"]),
        ("textures", &[".dds"]),
        ("materials", &[".bgsm", ".bgem"]),
        ("animations", &[".hkx"]),
        ("sounds", &[".wav", ".xwm"]),
        ("scripts_pex", &[".pex"]),
        ("scripts_psc", &[".psc"]),
        ("plugins", &[".esp", ".esm", ".esl"]),
        ("archives", &[".ba2", ".bsa"]),
    ];
    let mut counts: BTreeMap<&str, (usize, BTreeSet<String>)> = CATEGORIES.iter().map(|(c, _)| (*c, (0, BTreeSet::new()))).collect();
    let (mut voice_types, mut anim_count, mut anim_dirs, mut total) = (BTreeSet::new(), 0usize, BTreeSet::new(), 0usize);
    let skip = Path::new("SCRIPTS").join("SOURCE");
    for path in files_under(root, Some(&skip)) {
        if path.file_name().is_some_and(|n| n == "inspection_report.json") {
            continue;
        }
        total += 1;
        let rel: Vec<String> = path.strip_prefix(root).unwrap_or(&path).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let lower: Vec<String> = rel.iter().map(|p| p.to_lowercase()).collect();
        let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
        let top_dir = |rel: &[String]| Path::new(&rel[0]).join(&rel[1]).display().to_string();
        if ext == ".txt" && lower.iter().any(|p| p == "animtextdata") {
            anim_count += 1;
            if rel.len() >= 2 {
                anim_dirs.insert(top_dir(&rel));
            }
            continue;
        }
        if ext == ".fuz" {
            if let Some(idx) = lower.iter().position(|p| p == "voice")
                && idx + 2 < rel.len()
            {
                voice_types.insert(rel[idx + 2].clone());
            }
            counts.entry("sounds").or_default().0 += 1;
            continue;
        }
        if let Some((category, _)) = CATEGORIES.iter().find(|(_, exts)| exts.contains(&ext.as_str())) {
            let entry = counts.entry(*category).or_default();
            entry.0 += 1;
            if rel.len() >= 2 {
                entry.1.insert(top_dir(&rel));
            }
        }
    }
    let mut assets: BTreeMap<String, Value> = BTreeMap::new();
    for (category, (count, dirs)) in counts {
        let mut entry = json!({"count": count});
        if !dirs.is_empty() {
            entry["top_dirs"] = json!(dirs);
        }
        assets.insert(category.to_string(), entry);
    }
    if !voice_types.is_empty() {
        let count = files_under(root, None).iter().filter(|p| has_ext(p, "fuz")).count();
        assets.insert("voice".to_string(), json!({"count": count, "voice_types": voice_types}));
    }
    if anim_count > 0 {
        assets.insert("animation_data".to_string(), json!({"count": anim_count, "top_dirs": anim_dirs}));
    }
    (assets, total)
}

fn import_loose(name: &str, data_dir: Option<String>, ctx: &Ctx) -> Result<(), CliError> {
    let game = resolve_mod_game(ctx, name);
    let data = game_data_dir(&game, data_dir)?;
    let summary = loose::import_loose_assets(
        name,
        Some(&data),
        &workspace::app_root(),
        &mut |message: &str| println!("{message}"),
    )
    .map_err(|e| map_build("modkit mod import-loose", e))?;
    println!("Done \u{2014} {} changed, {} new, {} missing", summary.changed, summary.new, summary.missing);
    Ok(())
}

struct UndeployArgs {
    name: String,
    data_dir: Option<String>,
    undeploy_all: bool,
    patch: Option<String>,
    loose: bool,
    no_esp: bool,
    dry_run: bool,
    source: Option<String>,
}

fn undeploy(args: &UndeployArgs, ctx: &Ctx) -> Result<(), CliError> {
    let game = resolve_mod_game(ctx, &args.name);
    let data = game_data_dir(&game, args.data_dir.clone())?;
    if args.source.is_some() && (args.loose || args.no_esp) {
        return Err(CliError::usage("--source is only used when undeploying a plugin without --loose/--no-esp"));
    }
    if !args.loose {
        return undeploy_plugin(args, &game, data, ctx);
    }
    if args.undeploy_all || args.patch.is_some() || args.no_esp {
        return Err(CliError::failed("--loose does not support --all/--patch/--no-esp"));
    }
    let dry_run = args.dry_run;
    let removed = loose::undeploy_loose_assets(
        &args.name,
        Some(&data),
        &workspace::app_root(),
        dry_run,
        false,
        &mut |message: &str| {
            if !dry_run {
                eprintln!("{message}");
            }
        },
    )
    .map_err(|e| map_build("modkit mod undeploy --loose", e))?;
    if removed.is_empty() && !dry_run {
        return Err(CliError::failed(format!("No loose deployment found for {}", args.name)));
    }
    output(json!({"mod": args.name, "dry_run": dry_run, "files": removed}), ctx, Some("files"), false, &[])
}

/// Non-loose undeploy: removes the plugin, archives and loose files deployed for the mod.
fn undeploy_plugin(args: &UndeployArgs, game: &str, game_data: PathBuf, ctx: &Ctx) -> Result<(), CliError> {
    let options = UndeployOptions {
        game: game.to_string(),
        game_data_dir: game_data,
        no_esp: args.no_esp,
        dry_run: args.dry_run,
        source: args.source.as_deref().map(PathBuf::from),
        patches: patch_selection(args.undeploy_all, args.patch.clone()),
        project_root: Some(workspace::app_root()),
    };
    let dry_run = args.dry_run;
    let removed = undeploy_mod(&args.name, &options, &NativeHooks, &mut |message: &str| {
        if !dry_run {
            eprintln!("{message}");
        }
    })
    .map_err(|e| map_build("modkit mod undeploy", e))?;
    if removed.is_empty() && !dry_run {
        return Err(CliError::failed(format!("No deployed files found for {}", args.name)));
    }
    output(json!({"mod": args.name, "dry_run": dry_run, "files": removed}), ctx, Some("files"), false, &[])
}

fn import(source_dir: &str, name: Option<&str>, mod_prefix: Option<String>, no_git: bool, ctx: &Ctx) -> Result<(), CliError> {
    let prefix = mod_prefix
        .or_else(|| std::env::var("MOD_PREFIX").ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "B21".to_string());
    let root = workspace::app_root();
    migrate_mod(&ImportArgs {
        source_dir,
        name,
        game: &ctx.game,
        mod_prefix: &prefix,
        init_git: !no_git,
        gitea: settings_from_env(&ctx.game),
        project_root: &root,
    })
    .map(|_| ())
}
