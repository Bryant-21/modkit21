//! PlayStation Converter: a Fallout 4 plugin's PC BA2s -> extracted, HKX/NIF/BTO converted and repacked as
//! native `_ps.ba2` archives.

use std::path::{Path, PathBuf};

use mk_build::packer::{PackOptions, pack_mod};
use serde_json::{Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::{begin_form, path_row, scaled};

use crate::common::{Batch, Outcome, has_ext};
use crate::havok::{PS4_WORKERS, Ps4BatchResult, run_ps4_asset_batch};
use crate::nif_validator::report::resolve_lenient;

fn is_plugin(path: &Path) -> bool {
    has_ext(path, &["esm", "esp", "esl"])
}

fn stem_lower(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn name_lower(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn sorted_files(dir: &Path, keep: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_file() && keep(p)).collect()).unwrap_or_default();
    files.sort_by_key(|p| name_lower(p));
    files
}

/// `<plugin stem> - *.ba2` beside the plugin, excluding `_ps` archives.
pub fn discover_ba2_archives(plugin: &Path) -> Vec<PathBuf> {
    if !is_plugin(plugin) || !plugin.is_file() {
        return Vec::new();
    }
    let prefix = format!("{} - ", stem_lower(plugin));
    sorted_files(plugin.parent().unwrap_or(Path::new("")), |p| has_ext(p, &["ba2"]) && name_lower(p).starts_with(&prefix) && !stem_lower(p).ends_with("_ps"))
}

fn ps_outputs(dest: &Path, stem: &str) -> Vec<PathBuf> {
    let prefix = format!("{} - ", stem.to_lowercase());
    sorted_files(dest, |p| {
        let name = name_lower(p);
        name.starts_with(&prefix) && name.ends_with("_ps.ba2")
    })
}

pub fn validate_conversion_inputs(plugin: &Path, archives: &[PathBuf], output: &Path) -> Result<(PathBuf, Vec<PathBuf>, PathBuf), String> {
    let plugin = resolve_lenient(plugin);
    if !is_plugin(&plugin) {
        return Err("Select a Fallout 4 ESM, ESP, or ESL plugin".into());
    }
    if !plugin.is_file() {
        return Err(format!("Plugin not found: {}", plugin.display()));
    }
    let archives: Vec<PathBuf> = archives.iter().map(|a| resolve_lenient(a)).collect();
    if archives.is_empty() {
        return Err("Select at least one PC BA2 archive".into());
    }
    for archive in &archives {
        if !has_ext(archive, &["ba2"]) || !archive.is_file() {
            return Err(format!("BA2 archive not found: {}", archive.display()));
        }
        if stem_lower(archive).ends_with("_ps") {
            return Err(format!("Select a PC archive, not a PlayStation archive: {}", archive.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    let dest = resolve_lenient(output);
    if dest.exists() && !dest.is_dir() {
        return Err(format!("Output is not a directory: {}", dest.display()));
    }
    Ok((plugin, archives, dest))
}

/// `(archive, data dir, workers)`.
pub type Extractor<'a> = dyn Fn(&Path, &Path, usize) -> Result<(), String> + 'a;
/// `(source, output, skip_existing, workers)`.
pub type AssetConverter<'a> = dyn Fn(&Path, &Path, bool, usize) -> Ps4BatchResult + 'a;
pub type Packer<'a> = dyn Fn(PackOptions<'_>) -> Result<(), String> + 'a;

pub struct ConversionSteps<'a> {
    pub extract: &'a Extractor<'a>,
    pub convert: &'a AssetConverter<'a>,
    pub pack: &'a Packer<'a>,
}

pub struct ConversionResult {
    pub plugin: PathBuf,
    pub archives: Vec<PathBuf>,
    pub asset_conversion: Ps4BatchResult,
    pub at9_audio: bool,
}

fn native_extract(archive: &Path, data: &Path, workers: usize) -> Result<(), String> {
    bsarchive_native::extract_archive_impl(archive, data, workers, None).map(drop)
}

fn native_convert(source: &Path, output: &Path, skip: bool, _workers: usize) -> Ps4BatchResult {
    run_ps4_asset_batch(source, output, skip)
}

fn native_pack(opts: PackOptions<'_>) -> Result<(), String> {
    let encode = |wav: &Path, at9: &Path| audio_native::atrac9::encode_wav(wav, at9).map_err(mk_build::error::BuildError::Message);
    let opts = PackOptions { at9_encoder: opts.ps_at9.then_some(&encode as mk_build::packer::At9Encoder), ..opts };
    pack_mod(&opts, &mk_build::hooks_native::NativeHooks).map_err(|e| e.to_string())
}

pub fn convert_mod_to_playstation(
    plugin: &Path,
    archives: &[PathBuf],
    output: &Path,
    replace_existing: bool,
    convert_wav_to_at9: bool,
    progress: &dyn Fn(usize, usize, &str),
) -> Result<ConversionResult, String> {
    let steps = ConversionSteps { extract: &native_extract, convert: &native_convert, pack: &native_pack };
    convert_mod_to_playstation_with(plugin, archives, output, replace_existing, convert_wav_to_at9, progress, &steps)
}

pub fn convert_mod_to_playstation_with(
    plugin: &Path,
    archives: &[PathBuf],
    output: &Path,
    replace_existing: bool,
    convert_wav_to_at9: bool,
    progress: &dyn Fn(usize, usize, &str),
    steps: &ConversionSteps<'_>,
) -> Result<ConversionResult, String> {
    let (plugin, archives, dest) = validate_conversion_inputs(plugin, archives, output)?;
    let stem = plugin.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let existing = if dest.is_dir() { ps_outputs(&dest, &stem) } else { Vec::new() };
    if !existing.is_empty() && !replace_existing {
        let names: Vec<String> = existing.iter().take(3).map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        return Err(format!("PlayStation archive already exists: {}. Enable replacement to overwrite it.", names.join(", ")));
    }
    let total = archives.len() + 2;
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let tmp = tempfile::Builder::new().prefix("playstation-converter-").tempdir().map_err(|e| e.to_string())?;
    let data = tmp.path().join("mods").join(&stem).join("data");
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    for (i, archive) in archives.iter().enumerate() {
        progress(i, total, &format!("Extracting {}", archive.file_name().unwrap_or_default().to_string_lossy()));
        (steps.extract)(archive, &data, PS4_WORKERS)?;
    }
    progress(archives.len(), total, "Converting HKX, NIF, and BTO assets");
    let conversion = (steps.convert)(&data, &data, false, PS4_WORKERS);
    if let Some((path, error)) = conversion.errors.first() {
        return Err(format!("Asset conversion failed for {path}: {error}"));
    }
    progress(archives.len() + 1, total, "Packing PlayStation BA2 archives");
    let opts = PackOptions {
        pc: false,
        ps: true,
        project_root: Some(tmp.path().to_path_buf()),
        archive_output_dir: Some(dest.clone()),
        archive_workers: PS4_WORKERS,
        ps_at9: convert_wav_to_at9,
        ..PackOptions::new(&stem)
    };
    (steps.pack)(opts)?;
    let outputs = ps_outputs(&dest, &stem);
    if outputs.is_empty() {
        return Err("Packing completed without producing a PlayStation BA2 archive".into());
    }
    progress(total, total, "Complete");
    Ok(ConversionResult { plugin, archives: outputs, asset_conversion: conversion, at9_audio: convert_wav_to_at9 })
}

#[derive(Default)]
pub struct PlayStationConverterTool {
    pub plugin_path: String,
    pub archive_paths: Vec<String>,
    pub output_dir: String,
    pub replace_existing: bool,
    pub convert_wav_to_at9: bool,
    pub batch: Batch,
}

impl PlayStationConverterTool {
    pub fn set_plugin(&mut self, plugin: &str) {
        self.plugin_path = plugin.to_owned();
        let path = Path::new(plugin);
        self.output_dir = path.parent().unwrap_or(Path::new("")).display().to_string();
        self.archive_paths = discover_ba2_archives(path).iter().map(|p| p.display().to_string()).collect();
    }

    fn plugin_dir(&self) -> String {
        if self.plugin_path.is_empty() { String::new() } else { Path::new(&self.plugin_path).parent().unwrap_or(Path::new("")).display().to_string() }
    }

    pub fn start(&mut self) {
        let (plugin, output) = (PathBuf::from(&self.plugin_path), self.output_dir.clone());
        let archives: Vec<PathBuf> = self.archive_paths.iter().map(PathBuf::from).collect();
        let (replace, at9) = (self.replace_existing, self.convert_wav_to_at9);
        self.batch.start("PlayStation conversion", move |ctx| {
            let result = convert_mod_to_playstation(&plugin, &archives, Path::new(&output), replace, at9, &|d, t, m| ctx.report(d as u64, t as u64, m))?;
            Ok(Outcome::result(format!(
                "Created {} PlayStation archive(s); converted {} HKX/NIF/BTO asset(s). Output: {output}",
                result.archives.len(),
                result.asset_conversion.converted
            )))
        });
    }
}

impl ToolWindow for PlayStationConverterTool {
    fn id(&self) -> &'static str {
        "playstation_converter"
    }
    fn title(&self) -> &str {
        "PlayStation Converter"
    }
    fn description(&self) -> &str {
        "Convert a Fallout 4 plugin's PC BA2 assets and build native _ps.ba2 archives"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 560.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let running = self.batch.running();
        ui.text_wrapped("Select one Fallout 4 plugin and its PC BA2 archives. The plugin is not modified; its filename determines the new _ps.ba2 archive names.");
        ui.spacing();
        let before = self.plugin_path.clone();
        let (mut pick_plugin, mut pick_output) = (false, false);
        begin_form(ui, "##playstation_converter_inputs", 160.0, || {
            pick_plugin = path_row(ui, "Plugin", &mut self.plugin_path);
            pick_output = path_row(ui, "Output folder", &mut self.output_dir);
        });
        if running {
            self.plugin_path = before;
        } else {
            if self.plugin_path != before && Path::new(&self.plugin_path).is_file() && is_plugin(Path::new(&self.plugin_path)) {
                let plugin = self.plugin_path.clone();
                self.set_plugin(&plugin);
            }
            if pick_plugin && let Some(p) = pick_file("Select Fallout 4 plugin", &[("Fallout 4 plugins", "*.esm *.esp *.esl")], &self.plugin_dir()) {
                self.set_plugin(&p.display().to_string());
            }
            if pick_output && let Some(p) = pick_folder("Select PlayStation BA2 output folder", &self.output_dir) {
                self.output_dir = p.display().to_string();
            }
        }
        ui.separator_with_text("PC BA2 archives");
        if ui.button("Add BA2...")
            && !running
            && let Some(p) = pick_file("Select PC BA2 archive", &[("BA2 archives", "*.ba2")], &self.plugin_dir())
        {
            let p = p.display().to_string();
            if !self.archive_paths.contains(&p) {
                self.archive_paths.push(p);
                self.archive_paths.sort_by_key(|a| a.to_lowercase());
            }
        }
        ui.same_line();
        if ui.button("Find matching BA2s") && !running && !self.plugin_path.is_empty() {
            self.archive_paths = discover_ba2_archives(Path::new(&self.plugin_path)).iter().map(|p| p.display().to_string()).collect();
        }
        if self.archive_paths.is_empty() {
            ui.text_disabled("No BA2 archives selected");
        }
        let mut remove = None;
        for (i, archive) in self.archive_paths.iter().enumerate() {
            let _id = ui.push_id(i);
            if ui.small_button("Remove") && !running {
                remove = Some(i);
            }
            ui.same_line();
            ui.text_wrapped(archive);
        }
        if let Some(i) = remove {
            self.archive_paths.remove(i);
        }
        ui.separator();
        ui.checkbox("Replace existing _ps.ba2 archives", &mut self.replace_existing);
        ui.checkbox("Convert WAV/XWM audio to ATRAC9", &mut self.convert_wav_to_at9);
        if self.convert_wav_to_at9 {
            ui.text_disabled("Uses the built-in native ATRAC9 encoder.");
        }
        ui.text_disabled("HKX, NIF, and BTO conversion uses 16 worker threads.");
        let can_convert = !self.plugin_path.is_empty() && !self.archive_paths.is_empty() && !self.output_dir.is_empty() && !running;
        let clicked = {
            let _disabled = ui.begin_disabled_with_cond(!can_convert);
            ui.button_with_size("Build PlayStation Archives", [scaled(ui, 220.0), 0.0])
        };
        if clicked {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({"replace_existing": self.replace_existing, "convert_wav_to_at9": self.convert_wav_to_at9})
    }
    fn default_settings(&self) -> Value {
        json!({"replace_existing": false, "convert_wav_to_at9": false})
    }
    fn apply_settings(&mut self, saved: &Value) {
        self.replace_existing = saved.get("replace_existing").and_then(Value::as_bool).unwrap_or(false);
        self.convert_wav_to_at9 = saved.get("convert_wav_to_at9").and_then(Value::as_bool).unwrap_or(false);
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn touch(path: &Path) {
        std::fs::write(path, b"").unwrap();
    }

    fn ok_result(converted: usize, errors: Vec<(String, String)>) -> Ps4BatchResult {
        Ps4BatchResult { converted, skipped: 0, errors, workers: PS4_WORKERS, files: converted }
    }

    fn write_ps(opts: &PackOptions<'_>) -> Result<(), String> {
        let dest = opts.archive_output_dir.clone().unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join(format!("{} - Main_ps.ba2", opts.mod_name)), b"ps").unwrap();
        Ok(())
    }

    #[test]
    fn discover_ba2_archives_matches_plugin_and_excludes_ps() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        for name in ["Example.esp", "Example - Main.ba2", "Example - Textures.ba2", "Example - Main_ps.ba2", "Other - Main.ba2"] {
            touch(&t.join(name));
        }
        assert_eq!(discover_ba2_archives(&t.join("Example.esp")), [t.join("Example - Main.ba2"), t.join("Example - Textures.ba2")]);
    }

    #[test]
    fn conversion_extracts_converts_and_packs_ps_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let (plugin, archive) = (t.join("Example.esl"), t.join("Example - Main.ba2"));
        touch(&plugin);
        touch(&archive);
        let calls = Mutex::new(Vec::new());
        let extract = |src: &Path, data: &Path, workers: usize| {
            calls.lock().unwrap().push(format!("extract {} {workers}", src.file_name().unwrap().to_string_lossy()));
            std::fs::create_dir_all(data.join("Meshes")).unwrap();
            std::fs::write(data.join("Meshes/test.hkx"), b"pc").unwrap();
            Ok(())
        };
        let convert = |src: &Path, dst: &Path, skip: bool, workers: usize| {
            assert!(src == dst && !skip);
            calls.lock().unwrap().push(format!("convert {workers}"));
            ok_result(1, Vec::new())
        };
        let pack = |opts: PackOptions<'_>| {
            calls.lock().unwrap().push(format!("pack {} {} {}", opts.mod_name, opts.pc, opts.ps));
            write_ps(&opts)
        };
        let steps = ConversionSteps { extract: &extract, convert: &convert, pack: &pack };
        let result = convert_mod_to_playstation_with(&plugin, std::slice::from_ref(&archive), &t.join("output"), false, false, &|_, _, _| {}, &steps).unwrap();
        assert_eq!(calls.into_inner().unwrap(), ["extract Example - Main.ba2 16", "convert 16", "pack Example false true"]);
        assert_eq!(result.archives.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(), ["Example - Main_ps.ba2"]);
    }

    #[test]
    fn conversion_requires_replace_for_existing_ps_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        touch(&t.join("Example.esm"));
        touch(&t.join("Example - Main.ba2"));
        std::fs::create_dir(t.join("output")).unwrap();
        std::fs::write(t.join("output/Example - Main_ps.ba2"), b"old").unwrap();
        let err = convert_mod_to_playstation(&t.join("Example.esm"), &[t.join("Example - Main.ba2")], &t.join("output"), false, false, &|_, _, _| {}).err().unwrap();
        assert!(err.contains("Enable replacement"), "{err}");
    }

    #[test]
    fn conversion_does_not_pack_when_asset_conversion_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        touch(&t.join("Example.esp"));
        touch(&t.join("Example - Main.ba2"));
        let extract = |_: &Path, _: &Path, workers: usize| {
            assert_eq!(workers, 16);
            Ok(())
        };
        let convert = |_: &Path, _: &Path, _: bool, _: usize| ok_result(0, vec![("bad.hkx".into(), "invalid".into())]);
        let steps = ConversionSteps { extract: &extract, convert: &convert, pack: &|_| panic!("packer should not run") };
        let err = convert_mod_to_playstation_with(&t.join("Example.esp"), &[t.join("Example - Main.ba2")], &t.join("output"), false, false, &|_, _, _| {}, &steps).err().unwrap();
        assert!(err.contains("bad.hkx"), "{err}");
    }
}
