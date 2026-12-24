//! One job runs build ESP → previs → anim data → audio → pack → zip + metadata after old archives are backed up.
//! Previs and anim data failures are warnings; any other failure restores the backup and opens the release error popup.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use log::Level;
use mk_build::archive_plan::{discover_mod_archives, gib_to_bytes, precombine_sidecar_names};
use mk_build::hooks::BuildHooks;
use mk_build::hooks_native::NativeHooks;
use mk_build::native_release::{
    NativeProject, StageOptions, finish_zip, parse_version, patch_stems, per_patch_zips, restore_versions, stage, write_zip,
};
use mk_build::git_ops::git;
use mk_build::deployer::is_patches_only;
use mk_build::layout::always_loose_files;
use mk_build::packer::{PackOptions, pack_mod_with_progress, patch_data_dirs};
use mk_build::plugin_source::resolve_plugin_source;
use mk_build::ui_translation::{missing_lines, mod_tables, table_files, update_mod_table};
use serde_json::{Value, json};

use super::audio_jobs::process_audio;
use super::ck_jobs::CkTarget;
use super::translate::nllb_tool_dir;
use crate::app::ModBuilderApp;
use crate::mod_info::{ModKind, fmt_size, plugin_ext, xse_name_for};
use crate::mod_settings::ModSettings;
use crate::release_metadata::{Entry, latest_tracked_version, render_release_notes, sanitize_release_token, update_release_history, write_mod_version};
use crate::settings::{self, PC_RES_OPTIONS, PC_RES_VALUES};

type Emit<'a> = &'a mut (dyn FnMut(&str) + Send);

const ARCHIVE_EXTENSIONS: [&str; 2] = [".ba2", ".bsa"];
const BACKUP_DIR: &str = "_release_archive_backup";

fn res(idx: usize) -> u32 {
    PC_RES_VALUES.get(idx).copied().unwrap_or(0)
}

/// Console resolutions stay 0 unless that console is ticked.
pub fn release_pack_options(ms: &ModSettings, mod_name: &str, archive_max_gb: f64, workers: usize) -> PackOptions<'static> {
    let mut options = PackOptions::new(mod_name);
    // OG 1.10.163 reads only v1 BA2s and AE reads both; "auto" follows the local Fallout4.exe and shipped v8.
    options.fo4_ba2_target = "og".into();
    options.xbox = ms.release_xbox;
    options.ps = ms.release_ps;
    options.pc_max_res = res(ms.release_pc_max_res_idx);
    options.pc_effects_max_res = Some(res(ms.release_pc_effects_max_res_idx.unwrap_or(ms.release_pc_max_res_idx)));
    options.xbox_effects_max_res = Some(0);
    options.ps_effects_max_res = Some(0);
    if ms.release_xbox {
        options.xbox_max_res = res(ms.release_xbox_max_res_idx);
        options.xbox_effects_max_res = Some(res(ms.release_xbox_effects_max_res_idx.unwrap_or(ms.release_xbox_max_res_idx)));
    }
    if ms.release_ps {
        options.ps_max_res = res(ms.release_ps_max_res_idx);
        options.ps_effects_max_res = Some(res(ms.release_ps_effects_max_res_idx.unwrap_or(ms.release_ps_max_res_idx)));
    }
    options.archive_max_bytes = gib_to_bytes(archive_max_gb).ok();
    options.expanded_archives = ms.release_expanded_archives;
    options.archive_workers = workers;
    options
}

pub struct ReleasePlan {
    pub mod_name: String,
    /// `Xse` and `Combined` also build and ship the extender plugin, and bump its version.
    pub kind: ModKind,
    pub mod_dir: PathBuf,
    pub game: String,
    pub project_root: PathBuf,
    pub game_dir: Result<PathBuf, String>,
    pub ms: ModSettings,
    pub archive_max_gb: f64,
    pub asset_workers: usize,
    pub transcription_fallback: String,
    pub version: String,
    pub previous_version: String,
    /// The version the mod moves on to after the release; blank stays.
    pub next_version: String,
    pub notes: String,
    pub options: Vec<String>,
}

impl ReleasePlan {
    fn ck(&self) -> CkTarget {
        CkTarget {
            mod_name: self.mod_name.clone(),
            game: self.game.clone(),
            game_dir: self.game_dir.clone(),
            mod_dir: self.mod_dir.clone(),
            plugin_ext: plugin_ext(&self.mod_dir).to_string(),
        }
    }

    /// The plugin file deploy writes: `plugin.yaml`'s `plugin:` name, else `<folder>.<ext>`.
    fn plugin_file(&self) -> String {
        resolve_plugin_source(&self.mod_dir, None, &NativeHooks)
            .ok()
            .and_then(|(_, plugin)| plugin.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| format!("{}.{}", self.mod_name, plugin_ext(&self.mod_dir)))
    }

    fn patches_only(&self) -> bool {
        is_patches_only(&self.mod_dir, None, &NativeHooks).unwrap_or(false)
    }

    fn build_patches(&self, emit: Emit) -> Result<(), String> {
        let data_folder = self.game_dir.as_ref().ok().map(|dir| dir.join("Data"));
        for patch in NativeHooks.list_patches(&self.mod_dir).map_err(|e| e.to_string())? {
            let name = NativeHooks.patch_plugin_name(&self.mod_dir, &patch);
            emit(&format!("Building patch {name}"));
            let yaml = NativeHooks.patch_yaml_dir(&self.mod_dir, &patch);
            NativeHooks.build_plugin_for(&yaml, &self.mod_dir.join(&name), &self.game, data_folder.as_deref()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn plugin_stem(&self) -> String {
        let file = self.plugin_file();
        Path::new(&file).file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }

    fn build_esp(&self, emit: Emit) -> Result<(), String> {
        let yaml = self.mod_dir.join("yaml");
        emit(&format!("Building ESP for {}", self.mod_name));
        let errors = NativeHooks.validate_authoring(&yaml).map_err(|e| e.to_string())?;
        if !errors.is_empty() {
            for error in &errors {
                emit(&format!("VALIDATION_ERROR:{error}"));
            }
            return Err(format!("{} validation error(s)", errors.len()));
        }
        let output = self.mod_dir.join(self.plugin_file());
        let data_folder = self.game_dir.as_ref().ok().map(|dir| dir.join("Data"));
        NativeHooks.build_plugin_for(&yaml, &output, &self.game, data_folder.as_deref()).map_err(|e| e.to_string())
    }

    fn pack(&self, emit: Emit) -> Result<(), String> {
        emit(&format!("Packing archives for {}...", self.mod_name));
        let mut options = release_pack_options(&self.ms, &self.mod_name, self.archive_max_gb, self.asset_workers);
        options.game = self.game.clone();
        options.game_dir = self.game_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
        options.project_root = Some(self.project_root.clone());
        options.resource_dir = Some(self.project_root.join("resource"));
        options.plugin_base_name = Some(self.plugin_stem());
        pack_mod_with_progress(&options, &NativeHooks, &mut |line| emit(&format!("  {line}"))).map_err(|e| e.to_string())?;
        emit("Archive packing complete.");
        Ok(())
    }

    /// `(source, name in zip)` for the plugin, archives, precombine sidecars, patch plugins and, with
    /// Localize, the string tables.
    fn payload(&self) -> Vec<(PathBuf, String)> {
        let dir = &self.mod_dir;
        let mut files = Vec::new();
        let mut add = |path: PathBuf, name: String| {
            if path.is_file() {
                files.push((path, name));
            }
        };
        let add_archives = |stem: &str, add: &mut dyn FnMut(PathBuf, String)| {
            for archive in discover_mod_archives(dir, stem, &ARCHIVE_EXTENSIONS).unwrap_or_default() {
                let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
                add(archive, name);
            }
        };
        if !self.patches_only() {
            let plugin = self.plugin_file();
            add(dir.join(&plugin), plugin.clone());
            add_archives(&self.plugin_stem(), &mut add);
            for sidecar in precombine_sidecar_names(&plugin) {
                add(dir.join(&sidecar), sidecar);
            }
        }
        for patch in NativeHooks.list_patches(dir).unwrap_or_default() {
            let name = NativeHooks.patch_plugin_name(dir, &patch);
            add(dir.join(&name), name.clone());
            // A patch's own archives load only beside it.
            add_archives(&Path::new(&name).file_stem().unwrap_or_default().to_string_lossy(), &mut add);
        }
        // What deploy copies loose (deploy_always_loose.json) ships loose too.
        for (target, source) in always_loose_files(dir).unwrap_or_default() {
            add(dir.join(source), target.to_string_lossy().replace('\\', "/"));
        }
        if files.is_empty() || !self.ms.release_localize {
            return files;
        }
        let mut strings: Vec<_> = fs::read_dir(dir.join("Strings")).into_iter().flatten().flatten().map(|e| e.path()).collect();
        strings.sort();
        for path in strings {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if [".STRINGS", ".DLSTRINGS", ".ILSTRINGS"].iter().any(|ext| name.to_uppercase().ends_with(ext)) {
                files.push((path, format!("Strings/{name}")));
            }
        }
        files
    }

    fn write_metadata(&self, release_dir: &Path, files: &[(PathBuf, String)], zip_name: &str) -> Result<Vec<(PathBuf, String)>, String> {
        let version = self.version.trim();
        let Value::Object(entry) = json!({
            "mod": self.mod_name,
            "version": version,
            "previous_version": self.previous_version.trim(),
            "released_at": release_timestamp(chrono::Local::now().naive_local(), &local_tz_name()),
            "game": self.game,
            "plugin": self.plugin_file(),
            "git_commit": git_commit(&self.mod_dir),
            "zip_name": zip_name,
            "archive_max_size_gb": self.archive_max_gb,
            "asset_workers": self.asset_workers,
            "options": self.options,
            "artifacts": files.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>(),
            "notes": self.notes.trim(),
        }) else {
            unreachable!()
        };
        let entry: Entry = entry;
        let io = |e: std::io::Error| e.to_string();
        update_release_history(release_dir, entry.clone()).map_err(io)?;
        let token = if version.is_empty() { "unversioned".to_string() } else { sanitize_release_token(version) };
        let notes_name = format!("Release Notes - {token}.md");
        let body = crate::text_mode(&render_release_notes(&entry));
        fs::write(release_dir.join(&notes_name), &body).map_err(io)?;
        fs::write(release_dir.join("RELEASE_NOTES.md"), &body).map_err(io)?;
        // A native release already wrote .version with the plugin's version files.
        if !version.is_empty() && !self.kind.has_xse() {
            write_mod_version(&self.mod_dir, version).map_err(io)?;
        }
        Ok(vec![
            (release_dir.join(&notes_name), notes_name),
            (release_dir.join("RELEASE_NOTES.md"), "RELEASE_NOTES.md".into()),
            (release_dir.join("CHANGELOG.md"), "CHANGELOG.md".into()),
        ])
    }

    /// The extender plugin staged with its cleaned PDB; a combined mod takes only the extender tree, since
    /// its scripts ship in the archives.
    fn native_payload(&self, project: &NativeProject, release_dir: &Path, emit: Emit) -> Result<Vec<(PathBuf, String)>, String> {
        let game_data = self.game_dir.as_ref().map(|dir| dir.join("Data")).map_err(Clone::clone)?;
        let options = StageOptions { project_root: &self.project_root, mod_name: &self.mod_name, game: &self.game, game_data_dir: &game_data };
        let files = stage(project, &options, true, &release_dir.join("stage"), &NativeHooks, &mut *emit).map_err(|e| e.to_string())?;
        if self.kind == ModKind::Xse {
            return Ok(files);
        }
        let prefix = format!("{}/", xse_name_for(&self.mod_dir));
        Ok(files.into_iter().filter(|(_, name)| name.starts_with(&prefix)).collect())
    }

    pub fn package(&self, native: Option<&NativeProject>, emit: Emit) -> Result<PathBuf, String> {
        let release_dir = self.mod_dir.join("release");
        let fail = |e: String| format!("Release failed while creating the package for {}: {e}", self.mod_name);
        fs::create_dir_all(&release_dir).map_err(|e| fail(e.to_string()))?;
        let mut files = if self.kind == ModKind::Xse { Vec::new() } else { self.payload() };
        if let Some(project) = native {
            files.extend(self.native_payload(project, &release_dir, emit).map_err(fail)?);
        }
        if files.is_empty() {
            return Err(format!("Nothing to package for {}. Build and deploy the mod first.", self.mod_name));
        }
        let version = self.version.trim();
        let zip_name = |stem: &str| match native {
            Some(_) => format!("{stem}-{version}.zip"),
            None if self.ms.release_per_patch && !version.is_empty() => format!("{stem}-{version}.zip"),
            None => format!("{stem}.zip"),
        };
        let main = match native {
            Some(project) => project.target.clone(),
            None => self.mod_name.clone(),
        };
        let groups = if self.ms.release_per_patch {
            if self.mod_dir.join("fomod/ModuleConfig.xml").is_file() {
                return Err(fail("a FOMOD installer is one zip: release it without one zip per patch".into()));
            }
            let stems = patch_stems(&self.mod_dir, &NativeHooks).map_err(|e| fail(e.to_string()))?;
            if stems.is_empty() {
                return Err(fail("it has no patch plugins to zip one by one".into()));
            }
            per_patch_zips(files, &stems, (!self.patches_only()).then_some(main.as_str()))
        } else {
            files = mk_build::fomod::arrange(&self.mod_dir, &release_dir, &self.mod_name, version, files).map_err(fail)?;
            vec![(main, files)]
        };
        let names: Vec<String> = groups.iter().map(|(stem, _)| zip_name(stem)).collect();
        let shipped: Vec<(PathBuf, String)> = groups.iter().flat_map(|(_, files)| files.iter().cloned()).collect();
        let docs = self.write_metadata(&release_dir, &shipped, &names.join(", ")).map_err(fail)?;
        // Only a finish script needs the game folder.
        let game_dir = self.game_dir.clone().unwrap_or_default();
        let mut zip_path = release_dir.clone();
        for ((stem, mut files), name) in groups.into_iter().zip(names) {
            if !self.ms.release_omit_markdown {
                files.extend(docs.iter().cloned());
            }
            zip_path = release_dir.join(&name);
            emit(&format!("Packaging {stem}..."));
            write_zip(&zip_path, &files, &mut *emit).map_err(|e| {
                emit(&format!("ERROR: Release packaging failed: {e}"));
                fail(e)
            })?;
            finish_zip(&self.mod_dir, &zip_path, &game_dir, &mut *emit).map_err(|e| {
                emit(&format!("ERROR: {e}"));
                fail(e)
            })?;
            let size = fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);
            emit(&format!("Created: {} ({})", zip_path.display(), fmt_size(size)));
        }
        emit("=== Release complete ===");
        Ok(zip_path)
    }

    /// A mod with an extender plugin first writes the release version to its version files and builds the
    /// plugin; any failure puts the old version back, a finished release commits the new one.
    pub fn run(&self, emit: Emit) -> Result<(), String> {
        if !self.kind.has_xse() {
            self.run_plugin(None, emit)?;
            if !self.next_version.is_empty() {
                write_mod_version(&self.mod_dir, &self.next_version).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        let name = &self.mod_name;
        let fail = |e: String| format!("Release failed for {name}: {e}");
        let project = NativeProject::detect(&self.mod_dir).map_err(|e| fail(e.to_string()))?;
        let version = self.version.trim();
        if version.is_empty() {
            return Err(fail("set a release version".into()));
        }
        if !self.next_version.is_empty() && parse_version(&self.next_version).is_none() {
            return Err(fail(format!("the next version is not MAJOR.MINOR.PATCH: {}", self.next_version)));
        }
        let dirty = project.dirty_version_files();
        if !dirty.is_empty() {
            return Err(fail(format!("commit or revert the uncommitted version file(s) first: {}", dirty.join(", "))));
        }
        self.refresh_ui_tables(emit).map_err(fail)?;
        emit(&format!("{} {} -> {version}", project.target, project.version));
        let previous = project.set_version(version).map_err(|e| fail(e.to_string()))?;
        let built = project.build(&mut *emit).map_err(|e| {
            emit(&format!("ERROR: {e}"));
            fail(format!("the {} build failed. Check the release log for details.", project.target))
        });
        if let Err(e) = built.and_then(|()| self.run_plugin(Some(&project), emit)) {
            restore_versions(previous);
            emit(&format!("Version restored to {}", project.version));
            return Err(e);
        }
        project.commit(version, &mut *emit).map_err(|e| fail(e.to_string()))?;
        if self.next_version.is_empty() {
            return Ok(());
        }
        project
            .start_next(&self.next_version, emit)
            .map_err(|e| format!("{name} {version} was released, but moving it to {} failed: {e}", self.next_version))
    }

    /// Release check: a UI table behind the sources (new or changed English, a language missing lines) is
    /// translated and committed on its own before the build stages it.
    fn refresh_ui_tables(&self, emit: Emit) -> Result<(), String> {
        for (table, out) in mod_tables(&self.mod_dir) {
            let missing = missing_lines(&self.mod_dir, &table, &out)?;
            if missing == 0 {
                emit(&format!("UI translations: {table} is current in every language"));
                continue;
            }
            emit(&format!("UI translations: {table} has {missing} missing or out-of-date line(s); translating..."));
            let (keys, reports) = update_mod_table(&self.mod_dir, &table, &out, false, &nllb_tool_dir(&self.project_root))?;
            let translated: usize = reports.iter().map(|r| r.translated).sum();
            emit(&format!("UI translations: {table}: {keys} key(s), {translated} line(s) translated"));
            for report in reports.iter().filter(|r| !r.failed.is_empty()) {
                emit(&format!("WARNING: {table} {}: {} line(s) left in English", report.language, report.failed.len()));
            }
            commit_paths(&self.mod_dir, &table_files(&table, &out), &format!("{table}: UI translations for release"), emit)?;
        }
        Ok(())
    }

    fn run_plugin(&self, native: Option<&NativeProject>, emit: Emit) -> Result<(), String> {
        let name = &self.mod_name;
        if self.kind == ModKind::Xse {
            return self.package(native, emit).map(|_| ());
        }
        if self.mod_dir.join("yaml").is_dir() {
            if let Err(e) = self.build_esp(emit) {
                emit(&format!("ERROR: {e}"));
                return Err(format!("Release failed while building the plugin for {name}. Check the release log for details."));
            }
        }
        if let Err(e) = self.build_patches(emit) {
            emit(&format!("ERROR: {e}"));
            return Err(format!("Release failed while building the patch plugins for {name}. Check the release log for details."));
        }
        let ck = self.ck();
        if self.ms.release_previs {
            if let Err(e) = ck.previs(emit) {
                emit(&format!("WARNING: PreVis generation failed ({e}). Continuing release without previs."));
            }
        }
        if self.ms.release_anim_data {
            if let Err(e) = ck.release_anim_data(&self.project_root, self.ms.preserve_xse_inis, emit) {
                emit(&format!("WARNING: Anim data generation failed ({e}). Continuing release without anim data."));
            }
        }
        if self.ms.release_create_fuz || self.ms.release_create_xwm {
            emit(&format!("Processing audio for {name}..."));
            let r = process_audio(
                &self.mod_dir,
                name,
                self.ms.release_create_fuz,
                self.ms.release_create_xwm,
                &self.transcription_fallback,
                emit,
            );
            emit(&format!(
                "Audio done: {} FUZ, {} XWM, {} skipped, {} errors",
                r.fuz.len(),
                r.xwm.len(),
                r.skipped.len(),
                r.errors.len()
            ));
            emit("Packing BA2 archives for release...");
        }
        if self.mod_dir.join("data").is_dir() || !patch_data_dirs(&self.mod_dir, &NativeHooks).unwrap_or_default().is_empty() {
            if let Err(e) = self.pack(emit) {
                emit(&format!("ERROR: {e}"));
                return Err(format!("Release failed while packing archives for {name}. Check the release log for details."));
            }
        }
        self.package(native, emit).map(|_| ())
    }
}

/// Commits only `paths` (relative to `dir`); outside a git repository, or with nothing changed, it does nothing.
fn commit_paths(dir: &Path, paths: &[String], message: &str, emit: Emit) -> Result<(), String> {
    let run = |args: &[&str]| git(dir, args).map_err(|e| e.to_string());
    if !run(&["rev-parse", "--is-inside-work-tree"])?.status.success() {
        return Ok(());
    }
    let existing: Vec<&str> = paths.iter().map(String::as_str).filter(|p| dir.join(p).is_file()).collect();
    let add = run(&[&["add", "--"][..], &existing].concat())?;
    if !add.status.success() {
        return Err(format!("git add: {}", String::from_utf8_lossy(&add.stderr).trim()));
    }
    if run(&[&["diff", "--cached", "--quiet", "--"][..], &existing].concat())?.status.success() {
        return Ok(());
    }
    let commit = run(&[&["commit", "-q", "-m", message, "--only", "--"][..], &existing].concat())?;
    if !commit.status.success() {
        return Err(format!("git commit: {}", String::from_utf8_lossy(&commit.stderr).trim()));
    }
    emit(&format!("Committed: {message}"));
    Ok(())
}

/// `YYYY-MM-DD HH:MM:SS <zone name>` in local time.
pub fn release_timestamp(local: chrono::NaiveDateTime, tz_name: &str) -> String {
    format!("{} {tz_name}", local.format("%Y-%m-%d %H:%M:%S"))
}

#[cfg(windows)]
fn local_tz_name() -> String {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
    // SAFETY: GetTimeZoneInformation only writes the struct we pass.
    let mut info: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    let id = unsafe { GetTimeZoneInformation(&mut info) };
    let name = if id == TIME_ZONE_ID_DAYLIGHT { &info.DaylightName[..] } else { &info.StandardName[..] };
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

#[cfg(not(windows))]
fn local_tz_name() -> String {
    chrono::Local::now().format("%Z").to_string()
}

/// `git rev-parse --short HEAD` in the mod folder; empty when it is not a repo.
fn git_commit(mod_dir: &Path) -> String {
    Command::new("git")
        .arg("-C")
        .arg(mod_dir)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

impl ModBuilderApp {
    pub fn release_option_labels(&self) -> Vec<String> {
        let ms = &self.ms;
        let mut labels: Vec<String> = [
            (ms.release_localize, "Localized strings"),
            (ms.release_xbox, "Xbox BA2 archives"),
            (ms.release_ps, "PlayStation BA2 archives"),
            (ms.release_expanded_archives, "Expanded BA2 archives"),
            (ms.release_create_xwm, "XWM audio conversion"),
            (ms.release_create_fuz, "LIP/FUZ generation"),
            (ms.release_previs, "PreCombines/PreVis generation"),
            (ms.release_anim_data, "Anim data generation"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, label)| label.to_string())
        .collect();
        labels.push(format!("PC max texture size: {}", PC_RES_OPTIONS[ms.release_pc_max_res_idx]));
        if ms.release_expanded_archives {
            labels.push(format!("Archive max size: {:.3} GiB", self.archive_max_size_gb()));
        } else {
            labels.push("Archive layout: Main + Textures (no size cap)".into());
        }
        let workers = self.asset_workers();
        labels.push(format!("Asset workers: {}", if workers > 0 { workers.to_string() } else { "auto".into() }));
        let effects = |max: usize, effects: Option<usize>| PC_RES_OPTIONS[effects.unwrap_or(max)];
        labels.push(format!("PC effects max texture size: {}", effects(ms.release_pc_max_res_idx, ms.release_pc_effects_max_res_idx)));
        if ms.release_xbox {
            labels.push(format!("Xbox max texture size: {}", PC_RES_OPTIONS[ms.release_xbox_max_res_idx]));
            labels.push(format!(
                "Xbox effects max texture size: {}",
                effects(ms.release_xbox_max_res_idx, ms.release_xbox_effects_max_res_idx)
            ));
        }
        if ms.release_ps {
            labels.push(format!("PlayStation max texture size: {}", PC_RES_OPTIONS[ms.release_ps_max_res_idx]));
            labels.push(format!(
                "PlayStation effects max texture size: {}",
                effects(ms.release_ps_max_res_idx, ms.release_ps_effects_max_res_idx)
            ));
        }
        labels
    }
}

impl ModBuilderApp {
    pub fn release_clean_archives(&mut self, mod_name: &str) {
        let mod_dir = self.mods_dir.join(mod_name);
        let backup = mod_dir.join(BACKUP_DIR);
        if backup.is_dir() {
            let _ = fs::remove_dir_all(&backup);
        }
        let _ = fs::create_dir_all(&backup);
        let mut moved = false;
        for archive in discover_mod_archives(&mod_dir, mod_name, &ARCHIVE_EXTENSIONS).unwrap_or_default() {
            let name = archive.file_name().unwrap_or_default().to_owned();
            match fs::rename(&archive, backup.join(&name)) {
                Ok(()) => {
                    moved = true;
                    self.log(Level::Info, format!("Moved old archive to backup: {}", name.to_string_lossy()));
                }
                Err(e) => self.log(Level::Error, format!("Could not back up {}: {e}", archive.display())),
            }
        }
        if moved {
            self.release_archive_backup_dir = Some(backup);
        } else {
            let _ = fs::remove_dir_all(&backup);
            self.release_archive_backup_dir = None;
        }
    }

    pub fn restore_release_archive_backup(&mut self) {
        let Some(backup) = self.release_archive_backup_dir.take() else { return };
        let Some(mod_dir) = backup.parent().map(Path::to_path_buf) else { return };
        if !backup.is_dir() {
            return;
        }
        let mod_name = mod_dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for archive in discover_mod_archives(&mod_dir, &mod_name, &ARCHIVE_EXTENSIONS).unwrap_or_default() {
            let _ = fs::remove_file(archive);
        }
        let mut saved: Vec<PathBuf> = fs::read_dir(&backup).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        saved.sort_by_key(|p| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase());
        for archive in saved {
            let name = archive.file_name().unwrap_or_default().to_owned();
            match fs::rename(&archive, mod_dir.join(&name)) {
                Ok(()) => self.log(Level::Info, format!("Restored old archive: {}", name.to_string_lossy())),
                Err(e) => self.log(Level::Error, format!("Could not restore {}: {e}", archive.display())),
            }
        }
        let _ = fs::remove_dir_all(&backup);
    }

    pub fn discard_release_archive_backup(&mut self) {
        if let Some(backup) = self.release_archive_backup_dir.take() {
            let _ = fs::remove_dir_all(backup);
        }
    }

    pub fn fail_release(&mut self, message: String) {
        self.restore_release_archive_backup();
        self.release_active = false;
        self.running = false;
        self.publish_after_release = None;
        self.release_error_message = message;
        self.release_error_popup_open = true;
    }

    pub fn release_plan(&self) -> Option<ReleasePlan> {
        let mod_dir = self.selected_mod_dir()?;
        let game = self.mod_game();
        let kind = self.selected_kind();
        let mut version = self.release_version.trim().to_string();
        // A blank version on a mod with an extender plugin releases its current one.
        if version.is_empty() && kind.has_xse() {
            version = NativeProject::detect(&mod_dir).map(|p| p.version).unwrap_or_default();
        }
        // The mod may already be on the version being released, so the one before it comes from the history.
        let previous_version = Some(latest_tracked_version(&mod_dir.join("release")))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| self.current_mod_version.clone());
        let previous_version = if previous_version == version { String::new() } else { previous_version };
        Some(ReleasePlan {
            mod_name: self.selected_mod().to_string(),
            kind,
            game_dir: self.resolve_game_dir_path(&game),
            mod_dir,
            game,
            project_root: self.project_root.clone(),
            ms: self.ms.clone(),
            archive_max_gb: self.archive_max_size_gb(),
            asset_workers: self.asset_workers(),
            transcription_fallback: settings::transcription_fallback(&self.ws),
            version,
            previous_version,
            next_version: self.next_version.trim().to_string(),
            notes: self.release_notes.clone(),
            options: self.release_option_labels(),
        })
    }

    pub fn on_release(&mut self) {
        let Some(plan) = self.release_plan() else { return };
        self.last_runner_exit_code = None;
        self.release_log.clear();
        self.release_active = true;
        self.log(Level::Info, format!("=== Release started for {} ===", plan.mod_name));
        self.warn_creation_only_masters();
        self.release_clean_archives(&plan.mod_name);

        let failure = Arc::new(Mutex::new(None::<String>));
        let failure_in_job = Arc::clone(&failure);
        let version = if plan.next_version.is_empty() { plan.version.trim().to_string() } else { plan.next_version.clone() };
        let released = plan.version.trim().to_string();
        let description = format!("Releasing {}", plan.mod_name);
        self.run_fn(
            Box::new(move |emit| {
                plan.run(emit).inspect_err(|message| *failure_in_job.lock().unwrap() = Some(message.clone()))
            }),
            Some(Box::new(move |app: &mut ModBuilderApp| {
                match failure.lock().unwrap().take() {
                    Some(message) => app.fail_release(message),
                    None if app.last_runner_exit_code != Some(0) => app.fail_release("Release failed. Check the release log for details.".into()),
                    None => {
                        app.discard_release_archive_backup();
                        app.release_active = false;
                        if !version.is_empty() {
                            app.release_version = version.clone();
                            app.next_version.clear();
                            app.current_mod_version = version;
                        }
                        if let Some(changelog) = app.publish_after_release.take() {
                            app.plan_nexus_publish(released, changelog);
                        }
                    }
                }
            })),
            &description,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_paths_commits_only_the_named_files() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let run = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(d).output().unwrap().status.success());
        run(&["init", "-q"]);
        run(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
        fs::create_dir_all(d.join("assets/translations")).unwrap();
        fs::write(d.join("assets/translations/X_en.txt"), "a").unwrap();
        fs::write(d.join("other.txt"), "b").unwrap();
        run(&["add", "other.txt"]);
        let mut lines = Vec::new();
        let paths = ["assets/translations/X_en.txt".to_string(), "assets/translations/X_de.txt".to_string()];
        run(&["config", "user.email", "t@t"]);
        run(&["config", "user.name", "t"]);
        commit_paths(d, &paths, "X: UI translations", &mut |l| lines.push(l.to_string())).unwrap();
        assert_eq!(lines, ["Committed: X: UI translations"]);
        let shown = Command::new("git").args(["show", "--name-only", "--format="]).current_dir(d).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&shown.stdout).trim(), "assets/translations/X_en.txt");
        let staged = Command::new("git").args(["diff", "--cached", "--name-only"]).current_dir(d).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&staged.stdout).trim(), "other.txt", "someone else's staged file stays staged, uncommitted");
        lines.clear();
        commit_paths(d, &paths, "X: UI translations", &mut |l| lines.push(l.to_string())).unwrap();
        assert!(lines.is_empty(), "nothing changed, nothing committed");
    }

    fn app_with_mod(tmp: &Path) -> (ModBuilderApp, PathBuf) {
        let mod_dir = tmp.join("mods").join("B21_Test");
        fs::create_dir_all(&mod_dir).unwrap();
        let mut app = ModBuilderApp::blank(tmp.to_path_buf(), None);
        app.mods = vec![crate::app::ModEntry { name: "B21_Test".into(), kind: crate::mod_info::ModKind::Mod, deployed: false }];
        (app, mod_dir)
    }

    fn write_menu(mod_dir: &Path, title: &str) {
        let records = mod_dir.join("yaml/records/MESG");
        fs::create_dir_all(&records).unwrap();
        let plugin = json!({"format_version": 1, "plugin": "B21_Test.esp", "game": "fo4", "header_size": 24,
            "header": {"flags": ["Localized"], "masters": [], "next_object_id": "000801"}});
        fs::write(mod_dir.join("yaml/plugin.json"), plugin.to_string()).unwrap();
        let menu = json!({"form_id": "000800", "eid": "B21_Menu", "fields": [
            {"Name": {"TargetLanguage": "English", "Values": [{"Language": "English", "String": title},
                                                               {"Language": "German", "String": "Kopfgeld"}]}},
            {"Description": {"TargetLanguage": "English", "Values": [{"Language": "English", "String": "Choose a bounty"}]}},
            {"ButtonText": {"TargetLanguage": "English", "Values": [{"Language": "English", "String": "Start hunt"}]}}]});
        fs::write(records.join("B21_Menu.json"), menu.to_string()).unwrap();
    }

    #[test]
    fn release_builds_localized_plugin_and_packages_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, mod_dir) = app_with_mod(tmp.path());
        app.ms.release_localize = true;
        let tables = mod_dir.join("Strings/B21_Test_en.STRINGS");
        write_menu(&mod_dir, "Old bounty title");
        app.release_plan().unwrap().run(&mut |_| {}).unwrap();
        assert!(fs::read(&tables).unwrap().windows(16).any(|w| w == b"Old bounty title"));
        write_menu(&mod_dir, "New bounty title");
        let mut lines = Vec::new();
        app.release_plan().unwrap().run(&mut |l| lines.push(l.to_string())).unwrap();
        let bytes = fs::read(&tables).unwrap();
        assert!(bytes.windows(16).any(|w| w == b"New bounty title") && !bytes.windows(16).any(|w| w == b"Old bounty title"));
        assert_eq!(lines.last().unwrap(), "=== Release complete ===");
        let archive = zip::ZipArchive::new(fs::File::open(mod_dir.join("release/B21_Test.zip")).unwrap()).unwrap();
        let names: Vec<&str> = archive.file_names().collect();
        assert!(names.contains(&"B21_Test.esp") && names.contains(&"Strings/B21_Test_en.STRINGS"), "{names:?}");
        assert!(mod_dir.join("release/release_history.json").is_file());
    }

    /// A game folder with no readable Fallout4.exe is what "auto" calls next-gen; a release still writes v1.
    #[test]
    fn release_pack_writes_og_v1_gnrl_and_dx10_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, mod_dir) = app_with_mod(tmp.path());
        let write = |rel: &str, bytes: &[u8]| {
            let path = mod_dir.join("data").join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        };
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [(4, 124u32), (8, 0x81007), (12, 4), (16, 4), (20, 8), (28, 1), (76, 32), (80, 4), (108, 0x1000)] {
            dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        dds[84..88].copy_from_slice(b"DXT1");
        dds.extend_from_slice(&[0u8; 8]);
        write("Meshes/a.nif", b"nif-bytes");
        write("Textures/t_d.dds", &dds);
        let mut plan = app.release_plan().unwrap();
        plan.game = "fo4".into();
        plan.game_dir = Ok(tmp.path().join("Fallout 4"));
        plan.pack(&mut |_| {}).unwrap();
        for (name, format) in [("B21_Test - Main.ba2", b"GNRL"), ("B21_Test - Textures.ba2", b"DX10")] {
            let header = fs::read(mod_dir.join(name)).unwrap();
            assert_eq!(&header[..12], [&b"BTDX"[..], &1u32.to_le_bytes(), format].concat(), "{name}");
        }
    }

    #[test]
    fn release_cleanup_removes_all_discovered_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, mod_dir) = app_with_mod(tmp.path());
        let removable = ["B21_Test - Main.ba2", "B21_Test - Meshes1.ba2", "B21_Test - Textures_xbox.ba2", "B21_Test - Textures_ps.ba2", "B21_Test - Main.bsa"];
        let keep = ["B21_Test.ba2", "B21_Test - HiRes.ba2", "B21_Test - Main.zip", "Other - Main.ba2"];
        for name in removable.iter().chain(&keep) {
            fs::write(mod_dir.join(name), b"x").unwrap();
        }
        app.release_clean_archives("B21_Test");
        assert!(removable.iter().all(|n| !mod_dir.join(n).exists()));
        assert!(keep.iter().all(|n| mod_dir.join(n).exists()));
    }

    #[test]
    fn release_package_empty_payload_restores_backed_up_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, mod_dir) = app_with_mod(tmp.path());
        let old = mod_dir.join("B21_Test - Main.ba2");
        fs::write(&old, b"old").unwrap();
        app.release_clean_archives("B21_Test");
        assert!(!old.exists());
        let err = app.release_plan().unwrap().package(None, &mut |_| {}).unwrap_err();
        assert_eq!(err, "Nothing to package for B21_Test. Build and deploy the mod first.");
        app.fail_release(err);
        assert_eq!(fs::read(&old).unwrap(), b"old");
        assert!(app.release_error_popup_open && !mod_dir.join(BACKUP_DIR).exists());
    }

    #[test]
    fn release_package_includes_all_discovered_archives_and_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, mod_dir) = app_with_mod(tmp.path());
        let payload = ["B21_Test.esp", "B21_Test - Meshes1.ba2", "B21_Test - Textures2.ba2", "B21_Test - Main_xbox.ba2", "B21_Test - Main_ps.ba2"];
        for name in payload {
            fs::write(mod_dir.join(name), b"x").unwrap();
        }
        app.release_version = "1.0.0".into();
        let zip_path = app.release_plan().unwrap().package(None, &mut |_| {}).unwrap();
        let archive = zip::ZipArchive::new(fs::File::open(zip_path).unwrap()).unwrap();
        let names: Vec<&str> = archive.file_names().collect();
        for name in payload.iter().chain(&["Release Notes - 1.0.0.md", "RELEASE_NOTES.md", "CHANGELOG.md"]) {
            assert!(names.contains(name), "{name} missing from {names:?}");
        }
        assert!(mod_dir.join("release/release_history.json").is_file());
        assert_eq!(fs::read_to_string(mod_dir.join(".version")).unwrap().trim(), "1.0.0");

        app.ms.release_omit_markdown = true;
        let zip_path = app.release_plan().unwrap().package(None, &mut |_| {}).unwrap();
        let archive = zip::ZipArchive::new(fs::File::open(zip_path).unwrap()).unwrap();
        assert!(!archive.file_names().any(|name| name.ends_with(".md")), "{:?}", archive.file_names().collect::<Vec<_>>());
        assert!(archive.file_names().any(|name| name == "B21_Test.esp"));
        assert!(mod_dir.join("release/CHANGELOG.md").is_file(), "the notes are still written beside the zip");
    }

    #[test]
    fn release_package_lays_out_a_fomod_installer() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut app, mod_dir) = app_with_mod(tmp.path());
        fs::write(mod_dir.join("B21_Test.esp"), b"x").unwrap();
        fs::create_dir_all(mod_dir.join("fomod")).unwrap();
        let config = mod_dir.join("fomod/ModuleConfig.xml");
        fs::write(&config, r#"<config><requiredInstallFiles><folder source="core"/></requiredInstallFiles></config>"#).unwrap();
        app.release_version = "1.0.0".into();
        let zip_path = app.release_plan().unwrap().package(None, &mut |_| {}).unwrap();
        let archive = zip::ZipArchive::new(fs::File::open(zip_path).unwrap()).unwrap();
        let mut names: Vec<&str> = archive.file_names().filter(|n| !n.ends_with(".md")).collect();
        names.sort();
        assert_eq!(names, ["core/B21_Test.esp", "fomod/ModuleConfig.xml", "fomod/info.xml"]);

        fs::write(&config, "<config/>").unwrap();
        let error = app.release_plan().unwrap().package(None, &mut |_| {}).unwrap_err();
        assert!(error.contains("nothing installs core/B21_Test.esp"), "{error}");
    }

    #[test]
    fn release_package_names_the_plugin_from_plugin_yaml() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, mod_dir) = app_with_mod(tmp.path());
        fs::create_dir_all(mod_dir.join("yaml")).unwrap();
        fs::write(mod_dir.join("yaml/plugin.json"), json!({"plugin": "Other.esl", "items": []}).to_string()).unwrap();
        for name in ["Other.esl", "Other - Main.ba2", "B21_Test.esl", "B21_Test - Main.ba2"] {
            fs::write(mod_dir.join(name), b"x").unwrap();
        }
        let zip_path = app.release_plan().unwrap().package(None, &mut |_| {}).unwrap();
        let archive = zip::ZipArchive::new(fs::File::open(zip_path).unwrap()).unwrap();
        let mut names: Vec<&str> = archive.file_names().filter(|n| !n.ends_with(".md")).collect();
        names.sort();
        assert_eq!(names, ["Other - Main.ba2", "Other.esl"]);
    }
}
