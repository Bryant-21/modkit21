//! BSA Extractor, Mass BSA, Folder Renamer, Modlist Merger and Archlist Creator.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use bsarchive_native::pack::{PackFilters, pack_archive};
use serde_json::{Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::{ChildFlags, TableColumnFlags, TableFlags, TableOptions, TableSizingPolicy, Ui};
use ui_kit::dialogs::{pick_file, pick_folder, pick_save_file};
use ui_kit::widgets::{begin_form, combo_field, path_row, scaled};

use crate::common::{Batch, Outcome, collect_files, copy_tree, has_ext, int_field, read_text_py, run_or_cancel, run_pool, text_field, write_text_py};

/// `(label, native archive type, extension)`.
pub const GAME_FORMATS: [(&str, &str, &str); 13] = [
    ("Fallout 4", "fo4", ".ba2"),
    ("Fallout 4 DDS", "fo4dds", ".ba2"),
    ("Fallout 4 Old Gen", "fo4og", ".ba2"),
    ("Fallout 4 Old Gen DDS", "fo4ogdds", ".ba2"),
    ("Fallout 76", "fo76", ".ba2"),
    ("Fallout 76 DDS", "fo76dds", ".ba2"),
    ("Skyrim SE/AE", "sse", ".bsa"),
    ("Skyrim LE", "tes5", ".bsa"),
    ("Fallout 3", "fo3", ".bsa"),
    ("Fallout: New Vegas", "fonv", ".bsa"),
    ("Starfield", "starfield", ".ba2"),
    ("Starfield DDS", "starfielddds", ".ba2"),
    ("Oblivion", "tes4", ".bsa"),
];

fn format_game_key(archive_type: &str) -> Option<&'static str> {
    Some(match archive_type {
        "fo4" | "fo4dds" | "fo4og" | "fo4ogdds" => "fo4",
        "fo76" | "fo76dds" => "fo76",
        "sse" => "skyrimse",
        "starfield" | "starfielddds" => "starfield",
        _ => return None,
    })
}

#[derive(Clone)]
pub struct ArchiveJob {
    pub input: String,
    pub output: String,
    pub pack: bool,
    pub include_subdirs: bool,
    pub format_idx: usize,
    pub compress: bool,
    pub workers: usize,
}

/// Pack target, or the extraction folder for one archive.
pub fn archive_output_for(job: &ArchiveJob, src: &Path, rel: Option<&str>, total: usize) -> PathBuf {
    let out_base = job.output.trim();
    if job.pack {
        if out_base.is_empty() {
            let ext = GAME_FORMATS[job.format_idx].2;
            return PathBuf::from(format!("{}{ext}", src.display().to_string().trim_end_matches(['\\', '/'])));
        }
        return PathBuf::from(out_base);
    }
    if out_base.is_empty() {
        return src.with_extension("");
    }
    if total > 1 {
        let name = src.file_stem().unwrap_or_default();
        return match rel.filter(|r| !r.is_empty() && *r != ".") {
            Some(rel) => Path::new(out_base).join(rel).join(name),
            None => Path::new(out_base).join(name),
        };
    }
    PathBuf::from(out_base)
}

/// Packs one folder, or extracts every archive in planned worker batches. Returns `(processed, failed)`.
pub fn run_archive_job(job: &ArchiveJob, report: &(dyn Fn(usize, usize, &str) + Sync), cancelled: &(dyn Fn() -> bool + Sync)) -> (usize, usize) {
    let tasks: Vec<(PathBuf, Option<String>)> = if job.pack {
        vec![(std::path::absolute(&job.input).unwrap_or_else(|_| PathBuf::from(&job.input)), None)]
    } else {
        collect_files(Path::new(&job.input), |p| has_ext(p, &["bsa", "ba2"]), job.include_subdirs)
    };
    let total = tasks.len();
    if total == 0 {
        return (0, 0);
    }
    let archive_type = GAME_FORMATS[job.format_idx].1;
    let (processed, failed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let finish = |ok: bool, src: &Path| {
        if ok { &processed } else { &failed }.fetch_add(1, Ordering::SeqCst);
        let done = processed.load(Ordering::SeqCst) + failed.load(Ordering::SeqCst);
        report(done, total, &format!("Processing: {}", src.file_name().unwrap_or_default().to_string_lossy()));
    };
    if job.pack {
        let (src, rel) = &tasks[0];
        let out = archive_output_for(job, src, rel.as_deref(), total);
        log::info!("Native pack {archive_type} -> {}", out.display());
        let result = pack_archive(src, &out, archive_type, job.compress, 9, false, None, None, PackFilters::default());
        if let Err(e) = &result {
            log::error!("Native archive operation failed for {}: {e}", src.display());
        }
        finish(result.is_ok(), src);
    } else {
        let archives: Vec<PathBuf> = tasks.iter().map(|(p, _)| p.clone()).collect();
        let workers = job.workers.max(1);
        for batch in mk_index::extraction::plan_archive_extraction_batches(&archives, workers) {
            let extract = |task: &mk_index::extraction::ArchiveExtractionTask| {
                if cancelled() {
                    return;
                }
                let src = &task.archive;
                let rel = tasks.iter().find(|(p, _)| p == src).and_then(|(_, r)| r.as_deref());
                let out = archive_output_for(job, src, rel, total);
                let name = src.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let progress = |event: &bsarchive_native::ExtractEvent| {
                    let done = processed.load(Ordering::SeqCst) + failed.load(Ordering::SeqCst);
                    report(done, total, &format!("{name}: {}/{} file(s)", crate::common::thousands(event.completed as i64), crate::common::thousands(event.total as i64)));
                    !cancelled()
                };
                log::info!("Native extract {} -> {}", src.display(), out.display());
                let result = std::fs::create_dir_all(&out)
                    .map_err(|e| e.to_string())
                    .and_then(|_| bsarchive_native::extract_archive_impl(src, &out, task.file_workers, Some(&progress)));
                if let Err(e) = &result {
                    log::error!("Native archive operation failed for {}: {e}", src.display());
                }
                finish(result.is_ok(), src);
            };
            run_pool(&batch, workers.min(batch.len()), cancelled, &extract, &mut |_| {});
        }
    }
    report(total, total, "Done");
    (processed.into_inner(), failed.into_inner())
}

pub struct BsaExtractorTool {
    pub input: String,
    pub output: String,
    pub pack_mode: bool,
    pub include_subdirs: bool,
    pub format_idx: usize,
    pub compress: bool,
    pub workers: i32,
    pub batch: Batch,
    /// `(game, dir)` from the last successful unpack, handed to the shell by `sync_settings`.
    pub pending_extracted_dir: Arc<Mutex<Option<(String, String)>>>,
}

impl Default for BsaExtractorTool {
    fn default() -> Self {
        Self {
            input: String::new(),
            output: String::new(),
            pack_mode: false,
            include_subdirs: false,
            format_idx: 0,
            compress: false,
            workers: 4,
            batch: Batch::default(),
            pending_extracted_dir: Arc::default(),
        }
    }
}

impl BsaExtractorTool {
    pub fn start(&mut self) {
        if self.input.is_empty() {
            self.batch.error = "Please select an input path.".into();
            return;
        }
        let job = ArchiveJob {
            input: self.input.clone(),
            output: self.output.clone(),
            pack: self.pack_mode,
            include_subdirs: self.include_subdirs,
            format_idx: self.format_idx.min(GAME_FORMATS.len() - 1),
            compress: self.compress,
            workers: self.workers.clamp(1, 16) as usize,
        };
        let pending = self.pending_extracted_dir.clone();
        self.batch.start("Archive", move |ctx| {
            let (processed, failed) = run_archive_job(&job, &|d, t, m| ctx.report(d as u64, t as u64, m), &|| ctx.is_cancelled());
            if processed + failed == 0 {
                return Ok(Outcome::result("No matching archives to process."));
            }
            if !job.pack
                && processed > 0
                && !job.output.trim().is_empty()
                && let Some(game) = format_game_key(GAME_FORMATS[job.format_idx].1)
            {
                *pending.lock().unwrap() = Some((game.to_owned(), job.output.trim().to_owned()));
            }
            Ok(Outcome::result(if failed > 0 { format!("Done: {processed} OK, {failed} failed") } else { format!("Done: {processed} files processed") }))
        });
    }
}

impl ToolWindow for BsaExtractorTool {
    fn id(&self) -> &'static str {
        "bsa_extractor"
    }
    fn title(&self) -> &str {
        "BSA Extractor"
    }
    fn description(&self) -> &str {
        "Extract/pack Bethesda archives"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let labels: Vec<&str> = GAME_FORMATS.iter().map(|f| f.0).collect();
        let (mut pick_in, mut pick_out) = (false, false);
        begin_form(ui, "##bsa_extractor", 160.0, || {
            pick_in = path_row(ui, "Input", &mut self.input);
            pick_out = path_row(ui, "Output", &mut self.output);
            int_field(ui, "Workers", &mut self.workers, Some(1), Some(16));
            combo_field(ui, "Format", &labels, &mut self.format_idx);
        });
        let archives = [("Archives", "*.bsa *.ba2"), ("All", "*.*")];
        let picked_in = match (pick_in, self.pack_mode) {
            (false, _) => None,
            (true, true) => pick_folder("Select folder to pack", &self.input),
            (true, false) => pick_file("Select archive", &archives, ""),
        };
        if let Some(p) = picked_in {
            self.input = p.display().to_string();
        }
        let picked_out = match (pick_out, self.pack_mode) {
            (false, _) => None,
            (true, true) => pick_save_file("Save archive as", &archives, "", "", ""),
            (true, false) => pick_folder("Select output folder", &self.output),
        };
        if let Some(p) = picked_out {
            self.output = p.display().to_string();
        }
        ui.separator();
        ui.checkbox("Pack mode", &mut self.pack_mode);
        ui.checkbox("Include subdirectories", &mut self.include_subdirs);
        ui.checkbox("Compress (-z)", &mut self.compress);
        ui.spacing();
        ui.separator();
        if run_or_cancel(ui, &self.batch) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({"pack_mode": self.pack_mode, "include_subdirs": self.include_subdirs, "format_idx": self.format_idx, "compress": self.compress, "workers": self.workers})
    }
    fn default_settings(&self) -> Value {
        json!({"pack_mode": false, "include_subdirs": false, "format_idx": 0, "compress": false, "workers": 4})
    }
    fn apply_settings(&mut self, saved: &Value) {
        self.pack_mode = saved.get("pack_mode").and_then(Value::as_bool).unwrap_or(false);
        self.include_subdirs = saved.get("include_subdirs").and_then(Value::as_bool).unwrap_or(false);
        self.format_idx = saved.get("format_idx").and_then(Value::as_u64).map_or(0, |i| (i as usize).min(GAME_FORMATS.len() - 1));
        self.compress = saved.get("compress").and_then(Value::as_bool).unwrap_or(false);
        self.workers = saved.get("workers").and_then(Value::as_i64).map_or(4, |w| w.clamp(1, 16) as i32);
    }
    fn sync_settings(&mut self, settings: &mut mk_core::settings::ToolkitSettings) -> bool {
        let Some((game, dir)) = self.pending_extracted_dir.lock().unwrap().take() else { return false };
        if let Err(e) = settings.set_game_extracted_dir(&game, &dir) {
            log::warn!("Could not save extracted_dir for {game}: {e}");
        }
        true
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

pub const ASSET_DIRS: [&str; 17] = [
    "animations", "grass", "interface", "lodsettings", "materials", "meshes", "music", "programs", "scripts", "seq", "shadersfx", "sound",
    "strings", "terrain", "textures", "video", "vis",
];

pub const GAME_CHOICES: [(&str, &str); 7] = [
    ("Fallout 4", "fo4"),
    ("Fallout 76", "fo76"),
    ("Skyrim SE", "skyrimse"),
    ("Starfield", "starfield"),
    ("Fallout 3", "fo3"),
    ("Fallout: New Vegas", "fnv"),
    ("Oblivion", "oblivion"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct MassBsaMod {
    pub path: PathBuf,
    pub name: String,
    pub has_archive: bool,
    pub asset_dirs: Vec<String>,
    pub plugin_names: Vec<String>,
    pub game: String,
    pub selected: bool,
    pub status: String,
    pub archives_written: Vec<String>,
}

impl MassBsaMod {
    pub fn primary_plugin_stem(&self) -> String {
        self.plugin_names.first().map_or_else(|| self.name.clone(), |p| Path::new(p).file_stem().unwrap_or_default().to_string_lossy().into_owned())
    }

    fn convertible(&self) -> bool {
        !self.has_archive && !self.asset_dirs.is_empty()
    }
}

fn has_files(path: &Path) -> bool {
    path.is_dir()
        && std::fs::read_dir(path).is_ok_and(|entries| entries.flatten().any(|e| e.path().is_file() || (e.path().is_dir() && has_files(&e.path()))))
}

fn sorted_children(dir: &Path) -> Vec<PathBuf> {
    let mut children: Vec<PathBuf> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    children.sort_by_key(|p| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase());
    children
}

pub type GameDetector<'a> = dyn Fn(&Path, &str) -> String + 'a;

fn detect_plugin_game(plugin: &Path, fallback: &str) -> String {
    esp_authoring_core::editor::session::detect_game(plugin, None, fallback)
}

pub fn scan_mo2_mods(root: &Path, default_game: &str) -> Vec<MassBsaMod> {
    scan_mo2_mods_with(root, default_game, &detect_plugin_game)
}

pub fn scan_mo2_mods_with(root: &Path, default_game: &str, detect: &GameDetector<'_>) -> Vec<MassBsaMod> {
    if !root.is_dir() {
        return Vec::new();
    }
    let mut mods = Vec::new();
    for child in sorted_children(root).into_iter().filter(|c| c.is_dir()) {
        let items = sorted_children(&child);
        let has_archive = items.iter().any(|p| p.is_file() && has_ext(p, &["ba2", "bsa"]));
        let asset_dirs: Vec<String> = items
            .iter()
            .filter(|p| p.is_dir())
            .map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned())
            .filter(|n| ASSET_DIRS.contains(&n.to_lowercase().as_str()))
            .filter(|n| has_files(&child.join(n)))
            .collect();
        let mut plugins: Vec<&PathBuf> = items.iter().filter(|p| p.is_file() && has_ext(p, &["esp", "esm", "esl"])).collect();
        let priority = |p: &Path| match p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
            Some("esm") => 0,
            Some("esp") => 1,
            Some("esl") => 2,
            _ => 9,
        };
        plugins.sort_by_key(|p| (priority(p), p.file_name().unwrap_or_default().to_string_lossy().to_lowercase()));
        let game = plugins.first().map_or_else(|| default_game.to_owned(), |p| detect(p, default_game));
        mods.push(MassBsaMod {
            name: child.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            has_archive,
            selected: !asset_dirs.is_empty() && !has_archive,
            status: if asset_dirs.is_empty() { "No loose asset folders" } else { "Ready" }.into(),
            asset_dirs,
            plugin_names: plugins.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect(),
            game,
            path: child,
            archives_written: Vec::new(),
        });
    }
    mods
}

pub fn mass_archive_type(game: &str, textures: bool) -> String {
    let game = game.to_lowercase();
    match game.as_str() {
        "skyrimse" => "sse".into(),
        "skyrim" => "tes5".into(),
        "oblivion" => "tes4".into(),
        "starfield" => if textures { "starfielddds" } else { "starfield" }.into(),
        "fo4" | "fo76" if textures => format!("{game}dds"),
        _ => game,
    }
}

/// `(stage dir, output archive, archive type) -> file count`.
pub type Packer<'a> = dyn Fn(&Path, &Path, &str) -> Result<usize, String> + 'a;

fn native_pack(stage: &Path, out: &Path, archive_type: &str) -> Result<usize, String> {
    pack_archive(stage, out, archive_type, true, 9, false, None, None, PackFilters::default())
}

/// Packs one scanned mod and deletes only the loose asset dirs that were packed.
pub fn convert_mod_to_archives(m: &MassBsaMod) -> Result<Vec<PathBuf>, String> {
    convert_mod_to_archives_with(m, &native_pack)
}

pub fn convert_mod_to_archives_with(m: &MassBsaMod, pack: &Packer<'_>) -> Result<Vec<PathBuf>, String> {
    let profile = mk_core::game_profiles::get_profile(&m.game).ok_or_else(|| format!("Unknown game: {}", m.game))?;
    let ba2 = profile.archive_format == "ba2";
    let ext = if ba2 { ".ba2" } else { ".bsa" };
    let base = m.primary_plugin_stem();
    let (textures, main): (Vec<&String>, Vec<&String>) = m.asset_dirs.iter().partition(|d| d.eq_ignore_ascii_case("textures"));
    let tmp = tempfile::Builder::new().prefix("mass_bsa_").tempdir().map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    for (stage_name, dirs, is_textures) in [("main", main, false), ("textures", textures, true)] {
        if dirs.is_empty() {
            continue;
        }
        let stage = tmp.path().join(stage_name);
        std::fs::create_dir(&stage).map_err(|e| e.to_string())?;
        let mut copied = false;
        for dir in dirs.iter().filter(|d| has_files(&m.path.join(d))) {
            copy_tree(&m.path.join(dir), &stage.join(dir)).map_err(|e| e.to_string())?;
            copied = true;
        }
        if !copied {
            continue;
        }
        let name = match (is_textures, ba2) {
            (true, _) => format!("{base} - Textures{ext}"),
            (false, true) => format!("{base} - Main{ext}"),
            (false, false) => format!("{base}{ext}"),
        };
        let out = m.path.join(name);
        pack(&stage, &out, &mass_archive_type(&m.game, is_textures))?;
        written.push(out);
    }
    for dir in &m.asset_dirs {
        let target = m.path.join(dir);
        if target.is_dir() {
            std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
        }
    }
    Ok(written)
}

pub struct MassBsaTool {
    pub mods_root: String,
    pub default_game_idx: usize,
    pub show_ready_only: bool,
    pub mods: Arc<Mutex<Vec<MassBsaMod>>>,
    pub batch: Batch,
}

impl Default for MassBsaTool {
    fn default() -> Self {
        Self {
            mods_root: String::new(),
            default_game_idx: 0,
            show_ready_only: true,
            mods: Arc::default(),
            batch: Batch::default(),
        }
    }
}

impl MassBsaTool {
    pub fn open_folder_dialog(&mut self) {
        if self.batch.running() {
            return;
        }
        if let Some(p) = pick_folder("Select Mod Organizer mods folder", &self.mods_root) {
            self.mods_root = p.display().to_string();
            self.start_scan();
        }
    }

    pub fn start_scan(&mut self) {
        let root = PathBuf::from(&self.mods_root);
        if !root.is_dir() {
            self.batch.error = format!("Folder does not exist: {}", root.display());
            return;
        }
        let (mods, game) = (self.mods.clone(), GAME_CHOICES[self.default_game_idx.min(GAME_CHOICES.len() - 1)].1);
        self.batch.start("Scan", move |ctx| {
            ctx.report(0, 1, &format!("Scanning {}", root.file_name().unwrap_or_default().to_string_lossy()));
            let scanned = scan_mo2_mods(&root, game);
            let count = scanned.len();
            *mods.lock().unwrap() = scanned;
            ctx.report(1, 1, "Scan complete");
            Ok(Outcome::result(format!("Scanned {count} mod folders.")))
        });
    }

    fn start_convert(&mut self) {
        let selected: Vec<MassBsaMod> = self.mods.lock().unwrap().iter().filter(|m| m.selected && m.convertible()).cloned().collect();
        if selected.is_empty() {
            self.batch.error = "Select at least one mod with loose asset folders.".into();
            return;
        }
        let mods = self.mods.clone();
        self.batch.start("Mass BSA", move |ctx| {
            let (total, mut converted, mut failed) = (selected.len(), 0, 0);
            for (i, m) in selected.iter().enumerate() {
                if ctx.is_cancelled() {
                    break;
                }
                ctx.report(i as u64, total as u64, &format!("Packing {}", m.name));
                let result = convert_mod_to_archives(m);
                let mut list = mods.lock().unwrap();
                let Some(entry) = list.iter_mut().find(|x| x.path == m.path) else { continue };
                match result {
                    Ok(archives) => {
                        entry.archives_written = archives.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
                        entry.status = format!("Packed {} archive(s)", archives.len());
                        entry.has_archive = !archives.is_empty();
                        entry.selected = false;
                        converted += 1;
                    }
                    Err(e) => {
                        log::error!("Mass BSA failed for {}: {e}", m.path.display());
                        entry.status = format!("Failed: {e}");
                        failed += 1;
                    }
                }
            }
            ctx.report(total as u64, total as u64, "Done");
            Ok(Outcome::result(format!("Converted {converted} mod(s). {failed} failed.")))
        });
    }

    fn draw_table(&self, ui: &Ui) {
        let mut mods = self.mods.lock().unwrap();
        let height = (ui.content_region_avail()[1] - scaled(ui, 52.0)).max(scaled(ui, 180.0));
        ui.child_window("##mass_bsa_mods").size([0.0, height]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let flags = TableOptions::new().flags(TableFlags::ROW_BG | TableFlags::BORDERS_INNER_V).sizing_policy(TableSizingPolicy::StretchProp);
            let Some(_table) = ui.begin_table_with_flags("##mass_bsa_table", 5, flags) else { return };
            ui.table_setup_column_fixed_width("", TableColumnFlags::NONE, scaled(ui, 28.0));
            ui.table_setup_column("Mod", TableColumnFlags::NONE, None);
            ui.table_setup_column_fixed_width("Game", TableColumnFlags::NONE, scaled(ui, 80.0));
            ui.table_setup_column("Plugin", TableColumnFlags::NONE, None);
            ui.table_setup_column("Status", TableColumnFlags::NONE, None);
            ui.table_headers_row();
            for (idx, m) in mods.iter_mut().enumerate() {
                if self.show_ready_only && m.has_archive {
                    continue;
                }
                ui.table_next_row();
                ui.table_next_column();
                {
                    let _disabled = ui.begin_disabled_with_cond(!m.convertible());
                    ui.checkbox(format!("##sel_{idx}"), &mut m.selected);
                }
                ui.table_next_column();
                ui.text(&m.name);
                ui.table_next_column();
                ui.text(&m.game);
                ui.table_next_column();
                ui.text(m.plugin_names.first().map_or("(none)", String::as_str));
                ui.table_next_column();
                ui.text(&m.status);
            }
        });
    }
}

impl ToolWindow for MassBsaTool {
    fn id(&self) -> &'static str {
        "mass_bsa"
    }
    fn title(&self) -> &str {
        "Mass BSA"
    }
    fn description(&self) -> &str {
        "Pack loose MO2 mod asset folders into native archives"
    }
    fn default_size(&self) -> [f32; 2] {
        [900.0, 600.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let running = self.batch.running();
        let labels: Vec<&str> = GAME_CHOICES.iter().map(|c| c.0).collect();
        let mut pick = false;
        let (root_changed, scan, convert);
        {
            let _disabled = ui.begin_disabled_with_cond(running);
            let before = self.mods_root.clone();
            begin_form(ui, "##mass_bsa", 160.0, || {
                pick = path_row(ui, "MO2 Mods", &mut self.mods_root);
                combo_field(ui, "Fallback Game", &labels, &mut self.default_game_idx);
            });
            root_changed = self.mods_root != before && Path::new(&self.mods_root).is_dir();
            scan = ui.button_with_size("Scan", [scaled(ui, 120.0), 0.0]);
            ui.same_line();
            if ui.button_with_size("Select All", [scaled(ui, 120.0), 0.0]) {
                self.mods.lock().unwrap().iter_mut().filter(|m| m.convertible()).for_each(|m| m.selected = true);
            }
            ui.same_line();
            if ui.button_with_size("Clear", [scaled(ui, 90.0), 0.0]) {
                self.mods.lock().unwrap().iter_mut().for_each(|m| m.selected = false);
            }
            ui.same_line();
            ui.checkbox("Hide mods with archives", &mut self.show_ready_only);
            let (total, archived, ready, selected) = {
                let mods = self.mods.lock().unwrap();
                let count = |f: &dyn Fn(&MassBsaMod) -> bool| mods.iter().filter(|m| f(m)).count();
                (mods.len(), count(&|m| m.has_archive), count(&|m| m.convertible()), count(&|m| m.selected && m.convertible()))
            };
            ui.text(format!("{archived}/{total} mods have archive files. {ready} need archives. {selected} selected."));
            ui.separator();
            self.draw_table(ui);
            convert = ui.button_with_size("Convert Selected", [scaled(ui, 160.0), 0.0]);
        }
        if pick {
            self.open_folder_dialog();
        } else if root_changed || scan {
            self.start_scan();
        } else if convert {
            self.start_convert();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({"mods_root": self.mods_root, "default_game_idx": self.default_game_idx, "show_ready_only": self.show_ready_only})
    }
    fn default_settings(&self) -> Value {
        Self::default().settings()
    }
    fn apply_settings(&mut self, saved: &Value) {
        if let Some(root) = saved.get("mods_root").and_then(Value::as_str) {
            self.mods_root = root.to_owned();
        }
        self.default_game_idx = saved.get("default_game_idx").and_then(Value::as_i64).map_or(0, |i| i.clamp(0, GAME_CHOICES.len() as i64 - 1) as usize);
        self.show_ready_only = saved.get("show_ready_only").and_then(Value::as_bool).unwrap_or(true);
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

const TEXT_EXTENSIONS: &[&str] = &[
    ".txt", ".py", ".js", ".html", ".css", ".json", ".xml", ".md", ".yml", ".yaml", ".ini", ".cfg", ".conf", ".java", ".cpp", ".c", ".h", ".hpp",
    ".php", ".rb", ".go", ".rs", ".ts", ".jsx", ".tsx", ".vue", ".svelte", ".sql", ".sh", ".bat", ".ps1", ".csv", ".toml", ".env", ".properties",
    ".gradle", ".kt", ".swift", ".dart",
];

/// `'old1,old2'` (each -> new name) or `'old1:new1,old2'`; later duplicates override, first position kept.
pub fn parse_csv_replacements(csv: &str, new_name: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if csv.is_empty() {
        return out;
    }
    let mapped = csv.contains(':');
    for item in csv.split(',') {
        let (old, new) = match item.split_once(':').filter(|_| mapped) {
            Some((old, new)) => (old.trim(), new.trim()),
            None => (item.trim(), new_name),
        };
        match out.iter_mut().find(|(o, _)| o == old) {
            Some(slot) => slot.1 = new.to_owned(),
            None => out.push((old.to_owned(), new.to_owned())),
        }
    }
    out
}

fn apply_replacements(text: &str, replacements: &[(String, String)]) -> String {
    replacements.iter().fold(text.to_owned(), |acc, (old, new)| acc.replace(old.as_str(), new))
}

/// Text files that are not UTF-8 are left alone.
fn replace_in_file(path: &Path, replacements: &[(String, String)]) -> bool {
    let Ok(content) = read_text_py(path) else { return false };
    let updated = apply_replacements(&content, replacements);
    updated != content && write_text_py(path, &updated).is_ok()
}

/// Children first, then this folder's subdirectory and file renames.
fn rename_tree(dir: &Path, replacements: &[(String, String)], cancelled: &dyn Fn() -> bool) {
    let entries = sorted_children(dir);
    for sub in entries.iter().filter(|p| p.is_dir()) {
        if cancelled() {
            return;
        }
        rename_tree(sub, replacements, cancelled);
    }
    let rename = |path: &Path| -> PathBuf {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let renamed = apply_replacements(&name, replacements);
        if renamed == name {
            return path.to_path_buf();
        }
        let target = path.with_file_name(&renamed);
        match std::fs::rename(path, &target) {
            Ok(()) => target,
            Err(e) => {
                log::warn!("Failed to rename {name}: {e}");
                path.to_path_buf()
            }
        }
    };
    entries.iter().filter(|p| p.is_dir()).for_each(|d| drop(rename(d)));
    for file in entries.iter().filter(|p| p.is_file()) {
        let file = rename(file);
        let lower = file.to_string_lossy().to_lowercase();
        if TEXT_EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
            replace_in_file(&file, replacements);
        }
    }
}

pub fn copy_and_rename(source: &Path, new_name: &str, csv: &str, cancelled: &dyn Fn() -> bool) -> Result<PathBuf, String> {
    let replacements = parse_csv_replacements(csv.trim(), new_name.trim());
    let dest = source.parent().unwrap_or(Path::new("")).join(new_name.trim());
    copy_tree(source, &dest).map_err(|e| e.to_string())?;
    if !cancelled() {
        rename_tree(&dest, &replacements, cancelled);
    }
    Ok(dest)
}

#[derive(Default)]
pub struct FolderRenamerTool {
    pub source: String,
    pub new_name: String,
    pub replacements_csv: String,
    pub batch: Batch,
}

impl FolderRenamerTool {
    pub fn start(&mut self) {
        if self.source.is_empty() || !Path::new(&self.source).is_dir() {
            self.batch.error = "Please select a valid source folder.".into();
            return;
        }
        if self.new_name.trim().is_empty() {
            self.batch.error = "Please enter a new folder name.".into();
            return;
        }
        if self.replacements_csv.trim().is_empty() {
            self.batch.error = "Please enter at least one string to replace.".into();
            return;
        }
        let source = PathBuf::from(&self.source);
        let dest = source.parent().unwrap_or(Path::new("")).join(self.new_name.trim());
        if dest.exists() {
            self.batch.error = format!("Destination already exists: {}", dest.display());
            return;
        }
        let (name, csv) = (self.new_name.clone(), self.replacements_csv.clone());
        self.batch.start("Rename", move |ctx| {
            ctx.report(0, 3, "Copying folder...");
            ctx.report(1, 3, "Renaming files and directories...");
            let dest = copy_and_rename(&source, &name, &csv, &|| ctx.is_cancelled())?;
            if ctx.is_cancelled() {
                return Ok(Outcome::default());
            }
            ctx.report(3, 3, "Done");
            Ok(Outcome::result(format!("Folder copied to: {}", dest.display())))
        });
    }
}

impl ToolWindow for FolderRenamerTool {
    fn id(&self) -> &'static str {
        "folder_renamer"
    }
    fn title(&self) -> &str {
        "Folder Renamer"
    }
    fn description(&self) -> &str {
        "Copy folder with string replacements"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let mut pick = false;
        begin_form(ui, "##folder_renamer", 160.0, || {
            pick = path_row(ui, "Source", &mut self.source);
            text_field(ui, "New Name", &mut self.new_name);
            text_field(ui, "Replace", &mut self.replacements_csv);
        });
        if pick && let Some(p) = pick_folder("Select source folder", &self.source) {
            self.source = p.display().to_string();
        }
        ui.text_disabled("CSV: 'old1,old2' or 'old1:new1,old2:new2'");
        ui.spacing();
        ui.separator();
        ui.spacing();
        if self.batch.running() {
            if ui.button_with_size("Cancel", [scaled(ui, 120.0), 0.0]) {
                self.batch.cancel();
            }
        } else if ui.button_with_size("Copy & Rename", [scaled(ui, 160.0), 0.0]) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

const MO2_HEADER: &str = "# This file was automatically generated by Mod Organizer.\n";

fn normalize(line: &str) -> &str {
    let line = line.trim();
    match line.chars().next() {
        Some('+' | '-') => line[1..].trim(),
        _ => line,
    }
}

fn state(line: &str) -> char {
    line.trim().chars().next().filter(|c| matches!(c, '+' | '-')).unwrap_or('-')
}

fn content_lines(path: &Path) -> Result<Vec<String>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = read_text_py(path).map_err(|e| e.to_string())?;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect())
}

#[derive(Default)]
struct Modlist {
    orphans: Vec<String>,
    /// `(lower-case separator name, state, mods)` in file order.
    separators: Vec<(String, char, Vec<String>)>,
}

fn parse_modlist(path: &Path) -> Result<Modlist, String> {
    let mut list = Modlist::default();
    let mut current: Option<usize> = None;
    for line in content_lines(path)? {
        if normalize(&line).to_lowercase().ends_with("_separator") {
            let name = normalize(&line).to_lowercase();
            current = Some(list.separators.iter().position(|s| s.0 == name).unwrap_or_else(|| {
                list.separators.push((name, state(&line), Vec::new()));
                list.separators.len() - 1
            }));
        } else if let Some(i) = current {
            list.separators[i].2.push(line);
        } else {
            list.orphans.push(line);
        }
    }
    Ok(list)
}

pub fn merge_modlists(master: &Path, secondary: &Path, output: &Path) -> Result<String, String> {
    let mut merged = parse_modlist(master)?;
    let extra = parse_modlist(secondary)?;
    let mut existing: HashSet<String> =
        merged.separators.iter().flat_map(|s| &s.2).chain(&merged.orphans).map(|m| normalize(m).to_lowercase()).collect();
    let mut added = 0;
    for (name, sep_state, mods) in extra.separators {
        let new_mods: Vec<String> = mods.into_iter().filter(|m| existing.insert(normalize(m).to_lowercase())).collect();
        if new_mods.is_empty() {
            continue;
        }
        added += new_mods.len();
        match merged.separators.iter_mut().find(|s| s.0 == name) {
            Some(sep) => sep.2.extend(new_mods),
            None => merged.separators.push((name, sep_state, new_mods)),
        }
    }
    for orphan in extra.orphans {
        if existing.insert(normalize(&orphan).to_lowercase()) {
            merged.orphans.push(orphan);
            added += 1;
        }
    }
    if let Some(i) = merged.separators.iter().position(|s| s.0 == "base_separator") {
        let base = merged.separators.remove(i);
        merged.separators.push(base);
    }
    let mut text = String::from(MO2_HEADER);
    merged.orphans.iter().for_each(|m| text.push_str(&format!("{m}\n")));
    for (name, sep_state, mods) in &merged.separators {
        text.push_str(&format!("{sep_state}{name}\n"));
        mods.iter().for_each(|m| text.push_str(&format!("{m}\n")));
    }
    write_text_py(output, &text).map_err(|e| e.to_string())?;
    Ok(format!("Merged modlist: {added} new entries added"))
}

pub fn merge_simple_list(master: &Path, secondary: &Path, output: &Path, file_type: &str) -> Result<String, String> {
    let mut result = content_lines(master)?;
    let mut seen: HashSet<String> = result.iter().map(|l| l.to_lowercase()).collect();
    let mut added = 0;
    for line in content_lines(secondary)? {
        if seen.insert(line.to_lowercase()) {
            result.push(line);
            added += 1;
        }
    }
    let mut text = if file_type == "loadorder" { MO2_HEADER.to_owned() } else { String::new() };
    result.iter().for_each(|l| text.push_str(&format!("{l}\n")));
    write_text_py(output, &text).map_err(|e| e.to_string())?;
    Ok(format!("Merged {file_type}: {added} new items"))
}

pub fn merge_profiles(master: &Path, secondary: &Path, output: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(output).map_err(|e| e.to_string())?;
    Ok(vec![
        merge_modlists(&master.join("modlist.txt"), &secondary.join("modlist.txt"), &output.join("modlist.txt"))?,
        merge_simple_list(&master.join("loadorder.txt"), &secondary.join("loadorder.txt"), &output.join("loadorder.txt"), "loadorder")?,
        merge_simple_list(&master.join("archives.txt"), &secondary.join("archives.txt"), &output.join("archives.txt"), "archives")?,
    ])
}

#[derive(Default)]
pub struct ModlistMergerTool {
    pub master: String,
    pub secondary: String,
    pub output: String,
    pub error: String,
    pub result: String,
}

impl ModlistMergerTool {
    pub fn merge(&mut self) {
        (self.error, self.result) = (String::new(), String::new());
        if self.master.is_empty() || !Path::new(&self.master).is_dir() {
            self.error = "Please select a valid master profile folder.".into();
        } else if self.secondary.is_empty() || !Path::new(&self.secondary).is_dir() {
            self.error = "Please select a valid secondary profile folder.".into();
        } else if self.output.is_empty() {
            self.error = "Please select an output folder.".into();
        } else {
            match merge_profiles(Path::new(&self.master), Path::new(&self.secondary), Path::new(&self.output)) {
                Ok(lines) => self.result = lines.join("\n"),
                Err(e) => self.error = format!("Merge failed: {e}"),
            }
        }
    }
}

impl ToolWindow for ModlistMergerTool {
    fn id(&self) -> &'static str {
        "modlist_merger"
    }
    fn title(&self) -> &str {
        "Modlist Merger"
    }
    fn description(&self) -> &str {
        "Merge two MO2 profiles"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        let picks = [("Master", "Select master profile folder"), ("Secondary", "Select secondary profile folder"), ("Output", "Select output folder")];
        let mut clicked = [false; 3];
        begin_form(ui, "##modlist_merger", 160.0, || {
            clicked[0] = path_row(ui, picks[0].0, &mut self.master);
            clicked[1] = path_row(ui, picks[1].0, &mut self.secondary);
            clicked[2] = path_row(ui, picks[2].0, &mut self.output);
        });
        for (i, field) in [&mut self.master, &mut self.secondary, &mut self.output].into_iter().enumerate() {
            if clicked[i]
                && let Some(p) = pick_folder(picks[i].1, field)
            {
                *field = p.display().to_string();
            }
        }
        ui.spacing();
        ui.separator();
        ui.spacing();
        if ui.button_with_size("Merge Profiles", [scaled(ui, 160.0), 0.0]) {
            self.merge();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        tool_window::chrome::draw_footer::<()>(ui, &mut self.error, &self.result, None);
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {}
}

#[derive(Default)]
pub struct ArchlistCreatorTool {
    pub input_dir: String,
    pub output_file: String,
    pub error: String,
    pub result: String,
}

impl ArchlistCreatorTool {
    pub fn create(&mut self) {
        (self.error, self.result) = (String::new(), String::new());
        if self.input_dir.is_empty() {
            self.error = "Please select a source directory.".into();
        } else if !Path::new(&self.input_dir).is_dir() {
            self.error = format!("Directory does not exist: {}", self.input_dir);
        } else if self.output_file.is_empty() {
            self.error = "Please select an output file path.".into();
        } else {
            match mk_build::archlist::create_archlist(Path::new(&self.input_dir), Path::new(&self.output_file)) {
                Ok(Some(count)) => self.result = format!("Archlist created: {count} files added.\n{}", self.output_file),
                Ok(None) => self.error = "No files found or operation failed.".into(),
                Err(e) => self.error = format!("Failed to create archlist: {e}"),
            }
        }
    }
}

impl ToolWindow for ArchlistCreatorTool {
    fn id(&self) -> &'static str {
        "archlist_creator"
    }
    fn title(&self) -> &str {
        "Archlist Creator"
    }
    fn description(&self) -> &str {
        "Generate .archlist from folder"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        let (mut pick_in, mut pick_out) = (false, false);
        begin_form(ui, "##archlist_creator", 160.0, || {
            pick_in = path_row(ui, "Source", &mut self.input_dir);
            pick_out = path_row(ui, "Save As", &mut self.output_file);
        });
        if pick_in && let Some(p) = pick_folder("Select source directory", &self.input_dir) {
            self.input_dir = p.display().to_string();
        }
        if pick_out && let Some(p) = pick_save_file("Save archlist as", &[("Archlist", "*.achlist *.archlist"), ("All", "*.*")], ".achlist", "", "") {
            self.output_file = p.display().to_string();
        }
        ui.spacing();
        ui.separator();
        ui.spacing();
        if ui.button_with_size("Create Archlist", [scaled(ui, 160.0), 0.0]) {
            self.create();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        tool_window::chrome::draw_footer::<()>(ui, &mut self.error, &self.result, None);
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn archlist_creator_writes_entries_and_validates_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write(&src.join("Meshes/a.nif"), b"x");
        write(&src.join("skip.esp"), b"x");
        let out = tmp.path().join("out.achlist");
        let mut tool = ArchlistCreatorTool { input_dir: src.display().to_string(), ..Default::default() };
        tool.create();
        assert_eq!(tool.error, "Please select an output file path.");
        tool.output_file = out.display().to_string();
        tool.create();
        assert_eq!(tool.result, format!("Archlist created: 1 files added.\n{}", out.display()));
        assert!(std::fs::read_to_string(&out).unwrap().contains("Meshes"));
    }

    #[test]
    fn scan_mo2_mods_hides_archived_mods_but_counts_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for name in ["Loose Mod", "Archived Mod", "Empty Mod"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        write(&root.join("Loose Mod/Meshes/thing.nif"), b"nif");
        write(&root.join("Loose Mod/Patch.esp"), b"plugin");
        write(&root.join("Archived Mod/Existing - Main.ba2"), b"archive");
        let mods = scan_mo2_mods_with(root, "fo4", &|_, _| "skyrimse".into());
        let by = |n: &str| mods.iter().find(|m| m.name == n).unwrap();
        assert!(by("Loose Mod").selected);
        assert_eq!(by("Loose Mod").game, "skyrimse");
        assert_eq!(by("Loose Mod").asset_dirs, ["Meshes"]);
        assert!(by("Archived Mod").has_archive && !by("Archived Mod").selected);
        assert_eq!(by("Empty Mod").status, "No loose asset folders");
    }

    #[test]
    fn convert_mod_to_archives_packs_and_removes_loose_asset_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let mod_dir = tmp.path().join("B21_Test");
        write(&mod_dir.join("Meshes/thing.nif"), b"nif");
        write(&mod_dir.join("Textures/thing.dds"), b"dds");
        write(&mod_dir.join("B21_Test.esp"), b"plugin");
        let calls = Mutex::new(Vec::new());
        let pack = |stage: &Path, out: &Path, kind: &str| {
            let staged: Vec<String> = collect_files(stage, |_| true, true)
                .into_iter()
                .map(|(p, _)| p.strip_prefix(stage).unwrap().to_string_lossy().replace('\\', "/"))
                .collect();
            calls.lock().unwrap().push((stage.file_name().unwrap().to_string_lossy().into_owned(), out.file_name().unwrap().to_string_lossy().into_owned(), kind.to_owned(), staged.clone()));
            std::fs::write(out, b"archive").unwrap();
            Ok(staged.len())
        };
        let m = MassBsaMod {
            path: mod_dir.clone(),
            name: "B21_Test".into(),
            has_archive: false,
            asset_dirs: vec!["Meshes".into(), "Textures".into()],
            plugin_names: vec!["B21_Test.esp".into()],
            game: "fo4".into(),
            selected: false,
            status: "Ready".into(),
            archives_written: Vec::new(),
        };
        let written = convert_mod_to_archives_with(&m, &pack).unwrap();
        let names: Vec<_> = written.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["B21_Test - Main.ba2", "B21_Test - Textures.ba2"]);
        let s = |v: &str| v.to_string();
        assert_eq!(
            calls.into_inner().unwrap(),
            [
                (s("main"), s("B21_Test - Main.ba2"), s("fo4"), vec![s("Meshes/thing.nif")]),
                (s("textures"), s("B21_Test - Textures.ba2"), s("fo4dds"), vec![s("Textures/thing.dds")]),
            ]
        );
        assert!(!mod_dir.join("Meshes").exists() && !mod_dir.join("Textures").exists());
        assert!(mod_dir.join("B21_Test.esp").is_file());
    }

    #[test]
    fn bsa_extractor_packs_then_extracts_a_ba2() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("loose");
        write(&src.join("meshes/a.nif"), b"mesh-bytes");
        write(&src.join("scripts/b.pex"), b"script-bytes");
        let ba2 = tmp.path().join("Test - Main.ba2");
        let mut tool = BsaExtractorTool { input: src.display().to_string(), output: ba2.display().to_string(), pack_mode: true, ..Default::default() };
        tool.start();
        tool.batch.wait();
        assert_eq!((tool.batch.result.as_str(), tool.batch.error.as_str()), ("Done: 1 files processed", ""));
        assert!(ba2.is_file());

        let out = tmp.path().join("extracted");
        let mut tool = BsaExtractorTool { input: ba2.display().to_string(), output: out.display().to_string(), ..Default::default() };
        tool.start();
        tool.batch.wait();
        assert_eq!(tool.batch.result, "Done: 1 files processed");
        assert_eq!(std::fs::read(out.join("meshes/a.nif")).unwrap(), b"mesh-bytes");
        assert_eq!(std::fs::read(out.join("scripts/b.pex")).unwrap(), b"script-bytes");
        assert_eq!(*tool.pending_extracted_dir.lock().unwrap(), Some(("fo4".to_owned(), out.display().to_string())));
    }

    #[test]
    fn archive_output_paths() {
        let job = ArchiveJob { input: String::new(), output: String::new(), pack: false, include_subdirs: true, format_idx: 6, compress: false, workers: 1 };
        assert_eq!(archive_output_for(&job, Path::new("C:/d/a.bsa"), None, 1), Path::new("C:/d/a"));
        let job = ArchiveJob { output: "C:/out".into(), ..job };
        assert_eq!(archive_output_for(&job, Path::new("C:/d/a.bsa"), Some("sub"), 2), Path::new("C:/out/sub/a"));
        assert_eq!(archive_output_for(&job, Path::new("C:/d/a.bsa"), Some(""), 2), Path::new("C:/out/a"));
        assert_eq!(archive_output_for(&job, Path::new("C:/d/a.bsa"), None, 1), Path::new("C:/out"));
        let job = ArchiveJob { output: String::new(), pack: true, ..job };
        assert_eq!(archive_output_for(&job, Path::new("C:/d/loose/"), None, 1), Path::new("C:/d/loose.bsa"));
    }

    #[test]
    fn csv_replacements() {
        let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(parse_csv_replacements("Old,Other", "New"), pairs(&[("Old", "New"), ("Other", "New")]));
        assert_eq!(parse_csv_replacements("a:b, c ,a:d", "N"), pairs(&[("a", "d"), ("c", "N")]));
        assert!(parse_csv_replacements("", "N").is_empty());
    }

    #[test]
    fn folder_renamer_copies_renames_and_rewrites_text() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("OldMod");
        write(&src.join("OldMod_Scripts/OldMod_Main.psc"), b"x");
        write(&src.join("OldMod_Scripts/notes.txt"), b"OldMod line\r\nsecond");
        write(&src.join("binary.dat"), b"OldMod");
        let dest = copy_and_rename(&src, "NewMod", "OldMod", &|| false).unwrap();
        assert_eq!(dest, tmp.path().join("NewMod"));
        assert!(dest.join("NewMod_Scripts/NewMod_Main.psc").is_file());
        let expected: &[u8] = if cfg!(windows) { b"NewMod line\r\nsecond" } else { b"NewMod line\nsecond" };
        assert_eq!(std::fs::read(dest.join("NewMod_Scripts/notes.txt")).unwrap(), expected);
        assert_eq!(std::fs::read(dest.join("binary.dat")).unwrap(), b"OldMod");
        assert!(src.join("OldMod_Scripts/OldMod_Main.psc").is_file());
    }

    #[test]
    fn merges_mo2_profiles() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, out) = (tmp.path().join("a"), tmp.path().join("b"), tmp.path().join("out"));
        write(&a.join("modlist.txt"), b"# header\n+Orphan\n+Base_separator\n+ModA\n-Gameplay_separator\n+ModB\n");
        write(&b.join("modlist.txt"), b"+Gameplay_separator\n-modb\n+ModC\n+Visuals_separator\n+ModD\n+Orphan2\n");
        write(&a.join("loadorder.txt"), b"Fallout4.esm\nA.esp\n");
        write(&b.join("loadorder.txt"), b"fallout4.esm\nB.esp\n");
        let lines = merge_profiles(&a, &b, &out).unwrap();
        assert_eq!(lines, ["Merged modlist: 3 new entries added", "Merged loadorder: 1 new items", "Merged archives: 0 new items"]);
        let read = |n: &str| std::fs::read_to_string(out.join(n)).unwrap().replace("\r\n", "\n");
        assert_eq!(
            read("modlist.txt"),
            "# This file was automatically generated by Mod Organizer.\n+Orphan\n-gameplay_separator\n+ModB\n+ModC\n+visuals_separator\n+ModD\n+Orphan2\n+base_separator\n+ModA\n"
        );
        assert_eq!(read("loadorder.txt"), "# This file was automatically generated by Mod Organizer.\nFallout4.esm\nA.esp\nB.esp\n");
        assert_eq!(read("archives.txt"), "");
    }
}
