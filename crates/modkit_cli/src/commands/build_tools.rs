use super::mod_group::group_digits;
use crate::error::CliError;
use crate::output::Ctx;
use crate::workspace;
use bsarchive_native::archive_api::{ExtractEvent, extract_archive_impl};
use mk_index::extraction as ex;
use mk_index::strip_master::{read_header, strip_master_bytes};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Prints the problem on stdout and exits 1 without an error line.
fn fail_quietly(message: String) -> ! {
    println!("{message}");
    std::process::exit(1)
}

pub(super) fn strip_master(esp_path: &str, master_name: &str, output: Option<&str>) -> Result<(), CliError> {
    let data = std::fs::read(esp_path).map_err(CliError::io)?;
    let header = read_header(&data).unwrap_or_else(|message| fail_quietly(format!("ERROR: {message}")));
    println!("TES4 header: {} bytes of subrecord data", header.data_size);
    println!("\nCurrent masters:");
    for (index, master) in header.masters.iter().enumerate() {
        println!("  [{index}] {} (offset {}, {} bytes)", master.name, master.offset, master.total_size);
    }
    let (stripped, report) = strip_master_bytes(&data, master_name)
        .unwrap_or_else(|message| fail_quietly(format!("\nERROR: {message}")));
    println!("\nRemoving master [{}]: {master_name}", report.removed_index);
    if report.missing_data_subrecord {
        let got = report.next_kind.as_deref().unwrap_or("EOF");
        println!("WARNING: Expected DATA subrecord after MAST, got {got}");
    }
    let start = 24 + header.masters[report.removed_index].offset;
    println!("  Removing {} bytes at offset {start}-{}", report.bytes_removed, start + report.bytes_removed);
    println!("  Old TES4 data size: {}", report.old_data_size);
    println!("  New TES4 data size: {}", report.new_data_size);
    println!("\n  WARNING: FormIDs referencing master index {} are now orphaned!", report.removed_index);
    println!("  The game may resolve them incorrectly or as NULL.");
    let target = output.unwrap_or(esp_path);
    std::fs::write(target, stripped).map_err(CliError::io)?;
    println!("\nSaved to: {target}");
    Ok(())
}

pub(super) fn gen_classxml(exe: &str, game_data: &str, out_dir: &str) -> Result<(), CliError> {
    let dump = havok_native::asset::classxml::dump_fo4_classxml(Path::new(exe), Path::new(game_data), Path::new(out_dir))
        .map_err(|e| CliError::failed(e.to_string()))?;
    println!("Wrote {} classes to {out_dir}", dump.classes);
    println!("{} signatures match the game's packfiles ({} packfiles read)", dump.checked, dump.packfiles);
    if !dump.conflicting.is_empty() {
        println!("{} classes with conflicting packfile signatures, not checked:\n  {}", dump.conflicting.len(), dump.conflicting.join("\n  "));
    }
    if !dump.undecoded.is_empty() {
        let starts: Vec<String> = dump.undecoded.iter().map(|va| format!("{va:#x}")).collect();
        println!("{} class set-up routines not decoded: {}", starts.len(), starts.join(", "));
    }
    Ok(())
}

pub(super) struct ExtractArgs {
    pub install_dir: Option<String>,
    pub output_dir: Option<String>,
    pub smart: bool,
    pub workers: Option<usize>,
    pub file_workers: usize,
    pub unreal_usmap: Option<String>,
}

pub(super) fn extract(ctx: &Ctx, args: ExtractArgs) -> Result<(), CliError> {
    let game = ctx.game.as_str();
    let profile = mk_core::game_profiles::get_profile(game).ok_or_else(|| CliError::failed(format!("'{game}'")))?;
    println!("Extracting game data for {} ({game})", profile.display_name);
    if profile.unreal_content_subpath.is_some() {
        return extract_unreal(game, profile, args);
    }

    let var = format!("{}_DIR", game.to_uppercase());
    let game_dir = std::env::var(&var).unwrap_or_default();
    match args.install_dir.as_deref().filter(|d| !d.is_empty()) {
        Some(dir) if !Path::new(dir).is_dir() => {
            eprintln!("ERROR:modkit.extraction:--install-dir does not exist: {dir}");
        }
        None if !game_dir.is_empty() && !Path::new(&game_dir).is_dir() => {
            eprintln!("WARNING:modkit.extraction:{var}={game_dir} does not exist, trying auto-detect...");
        }
        _ => {}
    }
    let resolved = ex::resolve_install_dir(game, args.install_dir.as_deref(), &game_dir)
        .ok_or_else(|| CliError::failed(format!("Could not find install directory for {}", profile.display_name)))?;
    let data_dir = resolved.join("Data");
    if !data_dir.is_dir() {
        return Err(CliError::failed(format!("Data directory not found: {}", data_dir.display())));
    }
    println!("Install dir: {}", resolved.display());
    println!("Data dir:    {}", data_dir.display());
    let papyrus_source_dir = ex::resolve_papyrus_source_dir(&resolved, game);
    if let Some(dir) = &papyrus_source_dir {
        println!("Papyrus src: {}", dir.display());
    }

    let out = args.output_dir.map_or_else(|| workspace::app_root().join("extracted").join(game), PathBuf::from);
    std::fs::create_dir_all(&out).map_err(CliError::io)?;
    println!("Output dir:  {}", out.display());

    let format = profile.archive_format;
    let archives = ex::find_archives(&data_dir, format);
    if archives.is_empty() {
        return Err(CliError::failed(format!("No {} archives found in {}", format.to_uppercase(), data_dir.display())));
    }
    println!("\nFound {} {} archive(s):", archives.len(), format.to_uppercase());
    for archive in &archives {
        println!("  {}", archive.file_name().unwrap_or_default().to_string_lossy());
    }

    if args.smart && ex::manifest_matches(ex::load_manifest(&out).as_ref(), &data_dir, &archives, papyrus_source_dir.as_deref()) {
        println!("\nSmart check: {} archive(s) unchanged \u{2014} skipping.", archives.len());
        return Ok(());
    }

    let workers = args.workers.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(4)).max(1);
    println!("\nExtracting with {workers} worker(s)...\n");

    let total = archives.len();
    let completed = AtomicUsize::new(0);
    let mut total_files = 0;
    let groups = ex::group_archives_by_update_phase(&archives);
    if groups.len() > 1 {
        println!("Using {} ordered overwrite phases.\n", groups.len());
    }
    for (phase, group) in groups.iter().enumerate() {
        if groups.len() > 1 {
            println!("Phase {}/{}: {} archive(s), {workers} total worker(s)", phase + 1, groups.len(), group.len());
        }
        for batch in ex::plan_archive_extraction_batches(group, workers) {
            total_files += std::thread::scope(|scope| {
                let handles: Vec<_> = batch
                    .iter()
                    .map(|task| {
                        let (out, completed) = (&out, &completed);
                        let file_workers = if args.file_workers > 0 { args.file_workers.min(task.file_workers) } else { task.file_workers };
                        scope.spawn(move || {
                            let name = task.archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            let last_reported = AtomicUsize::new(0);
                            let progress = |event: &ExtractEvent| {
                                let last = last_reported.load(Ordering::Relaxed);
                                if event.completed == event.total || event.completed.saturating_sub(last) >= 5_000 {
                                    last_reported.store(event.completed, Ordering::Relaxed);
                                    println!(
                                        "  {name}: {}/{} file(s)",
                                        group_digits(event.completed as u64),
                                        group_digits(event.total as u64)
                                    );
                                }
                                true
                            };
                            let result = extract_archive_impl(&task.archive, out, file_workers, Some(&progress));
                            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                            match result {
                                Ok(count) => {
                                    println!("[{done}/{total}] {name}: {count} files");
                                    count
                                }
                                Err(error) => {
                                    println!("[{done}/{total}] ERROR {name}: {error}");
                                    0
                                }
                            }
                        })
                    })
                    .collect();
                handles.into_iter().map(|handle| handle.join().unwrap_or(0)).sum::<usize>()
            });
        }
    }
    println!("\nExtraction complete: {total_files} files from {} archives", archives.len());

    if let Some(dir) = &papyrus_source_dir {
        let count = ex::sync_papyrus_sources(dir, &out).map_err(CliError::io)?;
        println!("Papyrus sources mirrored: {count} file(s)");
    }
    println!("Output: {}", out.display());

    let manifest = ex::build_manifest(game, &data_dir, &archives, papyrus_source_dir.as_deref());
    ex::save_manifest(&out, &manifest).map_err(CliError::io)?;
    println!("Manifest saved: {}", out.join(".ba2_manifest.json").display());
    Ok(())
}

/// Remastered games: the GUI's extraction job (legacy BSAs, then the Unreal index into `<out>/.bacup`).
/// Env names follow the regen's pair rule: `OBLIVION_REMASTERED_DIR` / `OBLIVION_REMASTERED_USMAP`.
fn extract_unreal(game: &str, profile: &mk_core::game_profiles::GameProfile, args: ExtractArgs) -> Result<(), CliError> {
    let prefix = profile.env_var_name.strip_suffix("_EXTRACTED_DIR").unwrap_or(profile.env_var_name);
    let game_dir = std::env::var(format!("{prefix}_DIR")).unwrap_or_default();
    let root = ex::resolve_install_dir(game, args.install_dir.as_deref(), &game_dir)
        .ok_or_else(|| CliError::failed(format!("Could not find install directory for {}", profile.display_name)))?;
    let usmap = args.unreal_usmap.or_else(|| std::env::var(format!("{prefix}_USMAP")).ok()).unwrap_or_default();
    let app = mk_core::paths::AppPaths::new(workspace::app_root());
    let source = mk_core::unreal_source::UnrealSource::for_game(game, &root, usmap.into(), &app)
        .ok_or_else(|| CliError::failed(format!("No Unreal install layout under {}", root.display())))?;
    let out = args.output_dir.map_or_else(|| workspace::app_root().join("extracted").join(game), PathBuf::from);
    println!("Install dir: {}\nOutput dir:  {}\nExporter:    {}", root.display(), out.display(), source.exporter.display());
    let job = mk_index::extract_job::ExtractJob { game: game.into(), root, out_dir: out.clone(), smart: args.smart };
    let handle = mk_index::extract_job::extract_games_with_unreal(&[job], vec![source]).map_err(CliError::failed)?;
    let mut last = String::new();
    while !handle.done() {
        let status = handle.status();
        if status != last {
            println!("{status}");
            last = status;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    if let Some(error) = handle.error() {
        return Err(CliError::failed(error));
    }
    println!("Output: {}", out.display());
    Ok(())
}
