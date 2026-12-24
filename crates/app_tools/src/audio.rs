use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use audio_native::extract::{decode_fuz, decode_xwm};
use audio_native::weapon::{GunFireParams, LaserBeamParams, generate_gun_fire, generate_laser_beam};
use serde_json::{Value, json};
use tool_window::ToolWindow;
use tool_window::job::JobContext;
use ui_kit::dear_app::imgui::{NumericFormat, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::{begin_form, path_row, scaled};

use crate::common::{Batch, Outcome, float_field, has_ext, half_cpus, int_field, parse_int_csv, run_cancel_buttons, text_field, wav_source_rows};

pub fn audio_worker_count() -> usize {
    half_cpus()
}

pub fn decode_with_tools(src: &Path, target_wav: &Path, target_dir: &Path, keep: bool) -> Result<(), String> {
    if !has_ext(src, &["fuz"]) {
        return decode_xwm(src, target_wav).map(drop);
    }
    if keep {
        let xwm = decode_fuz(src, target_dir, true)?;
        return decode_xwm(&xwm, target_wav).map(drop);
    }
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let xwm = decode_fuz(src, tmp.path(), false)?;
    decode_xwm(&xwm, target_wav).map(drop)
}

/// Returns `(result, error)` lines. Sources sharing a target `.wav` run in one group, in order, on at most `workers` threads.
/// `decode(src, target_wav, target_dir, keep)` converts one source; `keep` copies the intermediate `.xwm`/`.lip`.
pub fn extract_audio<D: Fn(&Path, &Path, &Path, bool) -> Result<(), String> + Sync>(
    input: &Path,
    output_dir: Option<&Path>,
    include_subdirs: bool,
    keep: bool,
    workers: usize,
    decode: &D,
    ctx: Option<&JobContext>,
) -> Outcome {
    let input = std::path::absolute(input).unwrap_or_else(|_| input.to_path_buf());
    let is_audio = |p: &Path| has_ext(p, &["fuz", "xwm"]);
    let tasks: Vec<(PathBuf, String)> = if input.is_file() {
        if is_audio(&input) { vec![(input.clone(), String::new())] } else { Vec::new() }
    } else {
        crate::common::collect_files(&input, is_audio, include_subdirs).into_iter().map(|(p, rel)| (p, rel.unwrap_or_default())).collect()
    };
    let total = tasks.len();
    if total == 0 {
        return Outcome::result("No .fuz or .xwm files found.");
    }

    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<(PathBuf, PathBuf, PathBuf)>> = HashMap::new();
    for (src, rel) in tasks {
        let target_dir = match output_dir {
            Some(out) => out.join(&rel),
            None => src.parent().unwrap_or(Path::new("")).to_path_buf(),
        };
        let _ = std::fs::create_dir_all(&target_dir);
        let wav = target_dir.join(format!("{}.wav", src.file_stem().unwrap_or_default().to_string_lossy()));
        let key = std::path::absolute(&wav).unwrap_or(wav.clone()).to_string_lossy().to_lowercase();
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push((src, wav, target_dir));
    }
    let groups: Vec<_> = order.into_iter().filter_map(|k| groups.remove(&k)).collect();

    let next = AtomicUsize::new(0);
    let counts = Mutex::new((0usize, 0usize));
    let cancelled = || ctx.is_some_and(|c| c.is_cancelled());
    std::thread::scope(|scope| {
        for _ in 0..workers.max(1).min(groups.len()) {
            scope.spawn(|| {
                while let Some(group) = groups.get(next.fetch_add(1, Ordering::Relaxed)) {
                    for (src, wav, dir) in group {
                        if cancelled() {
                            return;
                        }
                        let ok = decode(src, wav, dir, keep).inspect_err(|e| log::warn!("Failed to process {}: {e}", src.display())).is_ok();
                        let mut c = counts.lock().unwrap();
                        if ok { c.0 += 1 } else { c.1 += 1 }
                        if let Some(ctx) = ctx {
                            ctx.report((c.0 + c.1) as u64, total as u64, &src.file_name().unwrap_or_default().to_string_lossy());
                        }
                    }
                }
            });
        }
    });
    let (processed, failed) = *counts.lock().unwrap();
    Outcome {
        result: format!("Processed {processed}, failed {failed} of {total} files."),
        error: if failed > 0 { format!("{failed} file(s) failed to extract.") } else { String::new() },
    }
}

pub struct AudioExtractorTool {
    input: String,
    output_dir: String,
    include_subdirs: bool,
    keep_intermediate: bool,
    folder_mode: bool,
    batch: Batch,
}

impl Default for AudioExtractorTool {
    fn default() -> Self {
        Self { input: String::new(), output_dir: String::new(), include_subdirs: true, keep_intermediate: false, folder_mode: true, batch: Batch::default() }
    }
}

impl AudioExtractorTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        let (input, out) = (PathBuf::from(&self.input), Some(PathBuf::from(&self.output_dir)).filter(|_| !self.output_dir.is_empty()));
        let (subdirs, keep) = (self.include_subdirs, self.keep_intermediate);
        self.batch.start("Audio extract", move |ctx| {
            Ok(extract_audio(&input, out.as_deref(), subdirs, keep, audio_worker_count(), &decode_with_tools, Some(ctx)))
        });
    }
}

impl ToolWindow for AudioExtractorTool {
    fn id(&self) -> &'static str {
        "audio_extractor"
    }
    fn title(&self) -> &str {
        "Audio Extractor"
    }
    fn description(&self) -> &str {
        "Extract WAV from FUZ/XWM files"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        if ui.radio_button_bool("Folder", self.folder_mode) {
            self.folder_mode = true;
        }
        ui.same_line();
        if ui.radio_button_bool("Single File", !self.folder_mode) {
            self.folder_mode = false;
        }
        begin_form(ui, "##extractor", 160.0, || {
            if self.folder_mode {
                if path_row(ui, "Input Folder", &mut self.input)
                    && let Some(p) = pick_folder("Select folder with FUZ/XWM files", &self.input)
                {
                    self.input = p.display().to_string();
                }
            } else if path_row(ui, "Input File", &mut self.input)
                && let Some(p) = pick_file("Select audio file", &[("Audio", "*.fuz *.xwm")], &self.input)
            {
                self.input = p.display().to_string();
            }
            if path_row(ui, "Output Dir", &mut self.output_dir)
                && let Some(p) = pick_folder("Select output directory (optional)", &self.output_dir)
            {
                self.output_dir = p.display().to_string();
            }
        });
        ui.text_disabled("Leave empty to output next to input");
        ui.separator();
        if self.folder_mode {
            ui.checkbox("Include subdirectories", &mut self.include_subdirs);
        }
        ui.checkbox("Keep .xwm and .lip files", &mut self.keep_intermediate);
        ui.spacing();
        ui.separator();
        if run_cancel_buttons(ui, &self.batch, !self.input.is_empty()) {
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

pub const GUN_FIRE_GUIDE: &str = r#"# Gun Fire Generator

This turns one good single-shot WAV into auto fire. Give it a few RPMs, pick a shot count, and it writes one WAV per RPM. If there are enough shots, it also writes loop markers.

## Quick setup

1. Pick Source WAV. Must be single shot.
2. Pick Output Dir (optional)
3. Put RPMs in RPMs (CSV), like `450, 600, 750`.
4. Set Shot Count. `8` to `16` is usually enough to hear the loop.
5. Run it. :)

Output names come from the source file. If the name has `single`, the tool swaps it to `auto`; otherwise it adds `_auto`, then appends the RPM.

## Timing and trim

Tail Threshold trims the quiet end of the source shot. Lower keeps more tail. Higher makes the loop tighter, but can chop off useful decay.

Jitter (ms) nudges each shot a little early or late. Keep it small for weapons that should feel mechanical. Set it to `0` for locked timing.

Shot Count is just how many shots get generated. With two or more shots, the tool writes cue and sampler loop markers from the second shot to the last shot.

## Per-shot variation

Pitch Variation adds small pitch drift per shot. Keep it subtle. `0.2` to `0.6` is usually enough.

Gain Variation (dB) changes shot level before the final file gets normalized. If some shots jump out too much, turn this down first.

Random Highpass Filter sometimes thins out one shot. It is useful for breaking up the copy-paste sound.

Tilt EQ is a static tone tilt before generation. Positive is brighter. Negative is heavier.

Bass Reinforcement adds a low-passed copy of the shot for more punch when native filters are available.

Shot Variant Pool prebuilds a small set of shot variants and avoids playing the same variant twice in a row. I find around 6-10 works well.

Early Reflections adds short, quiet delay taps. It gives the shots a little space, but it can smear fast fire. Leave it off unless the burst sounds too dry.

Tonal Color adds subtle brightness changes per shot. It peak-matches after the color change, so it should not make random shots go quiet.

## Tuning notes

If the burst sounds choppy, lower Tail Threshold or reduce Jitter

If it gets washed out, turn off Early Reflections first

If a few shots stand out too much, reduce Gain Variation

If the cadence feels fake, try Shot Variant Pool with low Jitter
"#;

fn first_errors(errors: &[String]) -> String {
    errors.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
}

pub struct GunFireTool {
    source_wav: String,
    output_dir: String,
    rpms_csv: String,
    shot_count: i32,
    tail_threshold: f32,
    pitch_variation: f32,
    gain_variation: f32,
    jitter_ms: i32,
    highpass_enabled: bool,
    tilt_amount: f32,
    base_reinforcement: bool,
    shot_variants_enabled: bool,
    shot_variant_count: i32,
    early_reflections_enabled: bool,
    tone_color_enabled: bool,
    batch: Batch,
}

impl Default for GunFireTool {
    fn default() -> Self {
        Self {
            source_wav: String::new(),
            output_dir: String::new(),
            rpms_csv: "300, 450, 540, 660, 780, 900".into(),
            shot_count: 12,
            tail_threshold: -35.0,
            pitch_variation: 0.5,
            gain_variation: 2.0,
            jitter_ms: 8,
            highpass_enabled: true,
            tilt_amount: 0.0,
            base_reinforcement: false,
            shot_variants_enabled: false,
            shot_variant_count: 8,
            early_reflections_enabled: false,
            tone_color_enabled: false,
            batch: Batch::default(),
        }
    }
}

impl GunFireTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn params(&self, rpms: Vec<u32>) -> GunFireParams {
        GunFireParams {
            rpms,
            shot_count: self.shot_count.max(1) as usize,
            tail_threshold: self.tail_threshold.into(),
            pitch_variation: self.pitch_variation.into(),
            gain_variation: self.gain_variation.into(),
            jitter_ms: self.jitter_ms.into(),
            highpass_enabled: self.highpass_enabled,
            tilt_amount: self.tilt_amount.into(),
            base_reinforcement: self.base_reinforcement,
            shot_variant_count: if self.shot_variants_enabled { self.shot_variant_count as usize } else { 0 },
            early_reflections_enabled: self.early_reflections_enabled,
            tone_color_enabled: self.tone_color_enabled,
        }
    }

    pub fn start(&mut self) {
        let rpms = parse_int_csv(&self.rpms_csv);
        if rpms.is_empty() {
            self.batch.error = "No valid RPM values provided.".into();
            return;
        }
        let rpm_count = rpms.len();
        let (src, out, params) = (PathBuf::from(&self.source_wav), PathBuf::from(&self.output_dir), self.params(rpms));
        self.batch.start("Gun fire", move |ctx| {
            let mut progress = |d: usize, t: usize, m: &str| ctx.report(d as u64, t as u64, m);
            let cancel = || ctx.is_cancelled();
            let r = generate_gun_fire(&src, &out, &params, Some(&mut progress), Some(&cancel), &mut rand::thread_rng())?;
            Ok(Outcome {
                result: format!("Generated {} file(s) for {rpm_count} RPM value(s).", r.files.len()),
                error: if r.errors.is_empty() { String::new() } else { format!("{} error(s): {}", r.errors.len(), first_errors(&r.errors)) },
            })
        });
    }
}

impl ToolWindow for GunFireTool {
    fn id(&self) -> &'static str {
        "gun_fire"
    }
    fn title(&self) -> &str {
        "Gun Fire Generator"
    }
    fn description(&self) -> &str {
        "Generate auto-fire sound files"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##gun_fire", 160.0, || {
            wav_source_rows(ui, &mut self.source_wav, &mut self.output_dir);
            text_field(ui, "RPMs (CSV)", &mut self.rpms_csv);
            int_field(ui, "Shot Count", &mut self.shot_count, Some(1), Some(999));
            float_field(ui, "Tail Threshold (dB)", &mut self.tail_threshold, None, None);
            float_field(ui, "Pitch Variation", &mut self.pitch_variation, None, None);
            float_field(ui, "Gain Variation (dB)", &mut self.gain_variation, None, None);
            int_field(ui, "Jitter (ms)", &mut self.jitter_ms, Some(0), None);
            float_field(ui, "Tilt EQ", &mut self.tilt_amount, None, None);
        });
        ui.separator();
        ui.checkbox("Random Highpass Filter", &mut self.highpass_enabled);
        ui.checkbox("Bass Reinforcement", &mut self.base_reinforcement);
        ui.checkbox("Shot Variant Pool", &mut self.shot_variants_enabled);
        if self.shot_variants_enabled {
            ui.same_line();
            ui.set_next_item_width(scaled(ui, 100.0));
            ui.input_int_config("##shot_variant_count").step(1).step_fast(4).build(&mut self.shot_variant_count);
            self.shot_variant_count = self.shot_variant_count.clamp(2, 32);
        }
        ui.checkbox("Early Reflections", &mut self.early_reflections_enabled);
        ui.checkbox("Tonal Color", &mut self.tone_color_enabled);
        ui.spacing();
        ui.separator();
        let can_run = !self.source_wav.is_empty() && !self.output_dir.is_empty() && !self.rpms_csv.trim().is_empty();
        if run_cancel_buttons(ui, &self.batch, can_run) {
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

pub struct LaserBeamTool {
    source_wav: String,
    output_dir: String,
    loop_duration: f32,
    pitch_variation: f32,
    gain_variation: f32,
    tail_threshold: f32,
    highpass_enabled: bool,
    highpass_cutoff: f32,
    tilt_amount: f32,
    batch: Batch,
}

impl Default for LaserBeamTool {
    fn default() -> Self {
        Self {
            source_wav: String::new(),
            output_dir: String::new(),
            loop_duration: 2.0,
            pitch_variation: 0.3,
            gain_variation: 0.5,
            tail_threshold: -40.0,
            highpass_enabled: false,
            highpass_cutoff: 200.0,
            tilt_amount: 0.0,
            batch: Batch::default(),
        }
    }
}

impl LaserBeamTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        let params = LaserBeamParams {
            loop_duration: self.loop_duration.into(),
            pitch_variation: self.pitch_variation.into(),
            gain_variation: self.gain_variation.into(),
            tail_threshold: self.tail_threshold.into(),
            highpass_enabled: self.highpass_enabled,
            highpass_cutoff: self.highpass_cutoff.into(),
            tilt_amount: self.tilt_amount.into(),
        };
        let (src, out) = (PathBuf::from(&self.source_wav), PathBuf::from(&self.output_dir));
        self.batch.start("Laser beam", move |ctx| {
            let mut progress = |d: usize, t: usize, m: &str| ctx.report(d as u64, t as u64, m);
            let cancel = || ctx.is_cancelled();
            let r = generate_laser_beam(&src, &out, &params, Some(&mut progress), Some(&cancel), &mut rand::thread_rng());
            Ok(Outcome { result: format!("Generated {} beam sound file(s).", r.files.len()), error: first_errors(&r.errors) })
        });
    }
}

impl ToolWindow for LaserBeamTool {
    fn id(&self) -> &'static str {
        "laser_beam"
    }
    fn title(&self) -> &str {
        "Laser Beam Generator"
    }
    fn description(&self) -> &str {
        "Generate looping beam sounds"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##laser_beam", 160.0, || {
            wav_source_rows(ui, &mut self.source_wav, &mut self.output_dir);
            float_field(ui, "Loop Duration (s)", &mut self.loop_duration, None, None);
            float_field(ui, "Pitch Variation", &mut self.pitch_variation, None, None);
            float_field(ui, "Gain Variation (dB)", &mut self.gain_variation, None, None);
            float_field(ui, "Tail Threshold (dB)", &mut self.tail_threshold, None, None);
            float_field(ui, "Tilt EQ", &mut self.tilt_amount, None, None);
        });
        ui.separator();
        ui.checkbox("Highpass Filter", &mut self.highpass_enabled);
        if self.highpass_enabled {
            ui.same_line();
            ui.set_next_item_width(scaled(ui, 120.0));
            ui.input_float_config("##hp_cutoff").step(10.0).step_fast(50.0).display_format(NumericFormat::<f32>::new("%.0f Hz").expect("valid format")).build(&mut self.highpass_cutoff);
        }
        ui.spacing();
        ui.separator();
        let can_run = !self.source_wav.is_empty() && !self.output_dir.is_empty();
        if run_cancel_buttons(ui, &self.batch, can_run) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn xwm_files_convert_in_parallel() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..4 {
            std::fs::write(dir.path().join(format!("v{i}.xwm")), b"x").unwrap();
        }
        // All four must be in flight at once, or the barrier deadlocks.
        let barrier = Barrier::new(4);
        let decode = |_: &Path, wav: &Path, _: &Path, _: bool| {
            barrier.wait();
            std::fs::write(wav, b"RIFF").map_err(|e| e.to_string())
        };
        let out = extract_audio(dir.path(), None, true, false, 4, &decode, None);
        assert_eq!(out, Outcome::result("Processed 4, failed 0 of 4 files."));
        assert_eq!((0..4).filter(|i| dir.path().join(format!("v{i}.wav")).is_file()).count(), 4);
    }

    #[test]
    fn shared_targets_group_and_failures_report() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        for f in ["a.fuz", "a.xwm", "sub/b.xwm", "note.txt"] {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        let out_dir = dir.path().join("out");
        let seen = Mutex::new(Vec::new());
        let decode = |src: &Path, wav: &Path, _: &Path, _: bool| {
            seen.lock().unwrap().push(wav.strip_prefix(&out_dir).unwrap().to_path_buf());
            if has_ext(src, &["fuz"]) { Err("BmlFuzDecode.exe not found".into()) } else { Ok(()) }
        };
        let out = extract_audio(dir.path(), Some(&out_dir), true, false, 2, &decode, None);
        assert_eq!(out.result, "Processed 2, failed 1 of 3 files.");
        assert_eq!(out.error, "1 file(s) failed to extract.");
        let mut seen = seen.lock().unwrap().clone();
        seen.sort();
        assert_eq!(seen, [PathBuf::from("a.wav"), PathBuf::from("a.wav"), Path::new("sub").join("b.wav")]);
        assert_eq!(extract_audio(dir.path(), None, false, false, 2, &|_, _, _, _| Ok(()), None).result, "Processed 2, failed 0 of 2 files.");
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(extract_audio(empty.path(), None, true, false, 2, &decode, None).result, "No .fuz or .xwm files found.");
    }

    #[test]
    fn gun_fire_rpm_validation_and_params() {
        let mut tool = GunFireTool::new();
        tool.rpms_csv = "x; y".into();
        tool.start();
        assert_eq!(tool.batch.error, "No valid RPM values provided.");
        tool.shot_variant_count = 6;
        assert_eq!(tool.params(vec![600]).shot_variant_count, 0);
        tool.shot_variants_enabled = true;
        assert_eq!(tool.params(vec![600]).shot_variant_count, 6);
    }
}
