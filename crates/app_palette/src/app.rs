//! Port of `ui/palette/app.py` `PaletteApp`. Drawing lives in `panel.rs`.
use std::path::{Path, PathBuf};

use ndarray::{Array2, Array3, Axis, concatenate, s};
use palette_native::remap::{
    PaletteResult, PaletteZone, assign_columns, auto_convert, build_final_strip, build_gradient, build_remap_texture,
    build_variant_gradient, sample_variant_colors, zones_from_remap,
};
use serde_json::{Map, Value, json};
use tool_window::job::BackgroundJob;

use crate::adjust::{AdjustParams, adjust_row};
use crate::imaging::{
    apply_row, file_stem, grey_to_rgba, load_luma, load_rgba, resize_grey_nearest, scaled_strip,
    scaled_up, strip_suffix, thumbnail_size, to_gray_image, to_rgba_image,
};
use crate::textures::{Slot, TextureSlots};

pub const TAB_NAMES: [&str; 4] = ["auto", "manual", "variants", "adjust"];
pub const WIDTHS: [usize; 3] = [32, 64, 128];
pub const FROM_RESULT: &str = "(from current result)";
pub const MAX_VARIANTS: usize = 128 / 4;

pub fn zone_max(width: usize) -> i32 {
    match width {
        32 => 14,
        64 => 24,
        128 => 32,
        _ => 12,
    }
}

pub struct ManualZone {
    pub avg_color: [f32; 3],
    pub zone: PaletteZone,
}

pub struct Variant {
    pub name: String,
    pub path: String,
    pub colors: Vec<[f32; 3]>,
}

#[derive(Default)]
pub struct AdjustState {
    pub palette: Option<Array3<u8>>,
    pub palette_path: String,
    pub output_path: String,
    pub base_index: i32,
    pub params: AdjustParams,
    pub preview: Option<Array3<u8>>,
    pub dirty: bool,
}

pub struct PaletteApp {
    pub source_path: String,
    pub output_path: String,
    pub n_zones: i32,
    pub gradient_width: usize,
    pub active_tab: usize,

    pub result: Option<PaletteResult>,
    pub job: Option<BackgroundJob<PaletteResult>>,
    pub status_msg: String,
    pub error_msg: String,

    pub debug_preview: bool,
    pub banded: bool,
    pub paint_index: f32,
    pub applied_dirty: bool,
    pub remap_small: Option<Array2<u8>>,
    pub tex_dirty: bool,

    pub manual_zones: Vec<ManualZone>,

    pub variant_remap: Option<Array2<u8>>,
    pub variant_zones: Option<Vec<PaletteZone>>,
    pub variants: Vec<Variant>,
    pub variant_gradient: Option<Array3<u8>>,
    pub remap_path: String,
    pub var_band_index: i32,
    pub variant_output_path: String,

    pub adjust: AdjustState,
    pub textures: TextureSlots,
}

impl Default for PaletteApp {
    fn default() -> Self {
        Self {
            source_path: String::new(),
            output_path: String::new(),
            n_zones: 6,
            gradient_width: 32,
            active_tab: 0,
            result: None,
            job: None,
            status_msg: String::new(),
            error_msg: String::new(),
            debug_preview: false,
            banded: false,
            paint_index: 1.0,
            applied_dirty: false,
            remap_small: None,
            tex_dirty: false,
            manual_zones: Vec::new(),
            variant_remap: None,
            variant_zones: None,
            variants: Vec::new(),
            variant_gradient: None,
            remap_path: String::new(),
            var_band_index: 0,
            variant_output_path: String::new(),
            adjust: AdjustState { dirty: true, ..AdjustState::default() },
            textures: TextureSlots::default(),
        }
    }
}

fn get_str(settings: &Map<String, Value>, key: &str) -> String {
    settings.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

impl PaletteApp {
    pub fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.source_path = get_str(settings, "last_source_path");
        self.output_path = get_str(settings, "last_output_path");
        self.n_zones = settings.get("n_zones").and_then(Value::as_i64).unwrap_or(6) as i32;
        self.gradient_width = settings.get("gradient_width").and_then(Value::as_u64).unwrap_or(32) as usize;
        let tab = settings.get("active_tab").and_then(Value::as_str).unwrap_or("auto");
        self.active_tab = TAB_NAMES.iter().position(|t| *t == tab).unwrap_or(0);
        self.debug_preview = settings.get("debug_preview").and_then(Value::as_bool).unwrap_or(false);
        self.banded = settings.get("gradient_banded").and_then(Value::as_bool).unwrap_or(false);
        self.paint_index = settings.get("paint_index").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        self.remap_path = get_str(settings, "variant_remap_path");
        self.variant_output_path = get_str(settings, "variant_output_path");
        self.adjust.palette_path = get_str(settings, "adjust_palette_path");
        self.adjust.output_path = get_str(settings, "adjust_output_path");
    }

    pub fn collect_settings(&self) -> Map<String, Value> {
        let value = json!({
            "last_source_path": self.source_path,
            "last_output_path": self.output_path,
            "n_zones": self.n_zones,
            "gradient_width": self.gradient_width,
            "active_tab": TAB_NAMES.get(self.active_tab).copied().unwrap_or("auto"),
            "debug_preview": self.debug_preview,
            "gradient_banded": self.banded,
            "paint_index": self.paint_index,
            "variant_remap_path": self.remap_path,
            "variant_output_path": self.variant_output_path,
            "adjust_palette_path": self.adjust.palette_path,
            "adjust_output_path": self.adjust.output_path,
        });
        let Value::Object(map) = value else { unreachable!("json! object") };
        map
    }

    pub fn set_source(&mut self, path: String) {
        self.source_path = path;
        self.result = None;
        self.tex_dirty = true;
    }

    pub fn set_gradient_width(&mut self, width: usize) {
        self.gradient_width = width;
        self.n_zones = self.n_zones.min(zone_max(width));
        self.result = None;
        self.tex_dirty = true;
    }

    pub fn is_running(&self) -> bool {
        self.job.as_ref().is_some_and(BackgroundJob::is_running)
    }

    fn source_is_file(&self) -> bool {
        !self.source_path.is_empty() && Path::new(&self.source_path).is_file()
    }

    pub fn run_auto(&mut self) {
        if !self.source_is_file() {
            self.error_msg = "Select a valid source texture first.".into();
            return;
        }
        self.error_msg.clear();
        let (path, n_zones, width) = (PathBuf::from(&self.source_path), self.n_zones.max(1) as usize, self.gradient_width);
        self.job = Some(BackgroundJob::spawn("auto_convert", move |ctx| {
            ctx.report(1, 10, "Loading...");
            let img = load_rgba(&path).map_err(|e| e.to_string())?;
            ctx.report(3, 10, "Clustering zones...");
            Ok(auto_convert(&img, n_zones, width))
        }));
    }

    pub fn poll_job(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        if job.is_running() {
            return;
        }
        match job.take_result() {
            Some(Ok(result)) => {
                self.status_msg = format!("Done — {} zones", result.zones.len());
                self.result = Some(result);
                self.tex_dirty = true;
            }
            Some(Err(err)) => {
                log::error!("auto_convert failed: {err}");
                self.error_msg = err.trim_start_matches("auto_convert failed: ").to_owned();
            }
            None => {}
        }
        self.job = None;
    }

    pub fn detect_manual_zones(&mut self) {
        match load_rgba(Path::new(&self.source_path)) {
            Ok(img) => {
                let result = auto_convert(&img, self.n_zones.max(1) as usize, self.gradient_width);
                self.manual_zones =
                    result.zones.into_iter().map(|zone| ManualZone { avg_color: zone.avg_color, zone }).collect();
            }
            Err(err) => self.error_msg = err.to_string(),
        }
    }

    pub fn run_manual(&mut self) {
        if self.manual_zones.is_empty() {
            return;
        }
        if let Err(err) = self.try_run_manual() {
            log::error!("manual generate failed: {err}");
            self.error_msg = err.to_string();
        }
    }

    fn try_run_manual(&mut self) -> anyhow::Result<()> {
        let rgba = load_rgba(Path::new(&self.source_path))?;
        let (h, w, _) = rgba.dim();
        let sorted: Vec<[f32; 3]> = self.manual_zones.iter().map(|z| z.avg_color).collect();
        let mut zones = assign_columns(&sorted, self.gradient_width);
        for (new_zone, orig) in zones.iter_mut().zip(&self.manual_zones) {
            if orig.zone.pixel_mask.dim() == (h, w) {
                new_zone.pixel_mask = orig.zone.pixel_mask.clone();
            }
        }
        let mut label_map = Array2::<i32>::from_elem((h, w), -1);
        for zone in &zones {
            if zone.pixel_mask.dim() == (h, w) {
                ndarray::Zip::from(&mut label_map).and(&zone.pixel_mask).for_each(|label, &hit| {
                    if hit {
                        *label = zone.index as i32;
                    }
                });
            }
        }
        let remap = build_remap_texture(&label_map, &zones);
        let gradient = build_final_strip(&zones, self.gradient_width);
        self.result = Some(PaletteResult { remap, gradient, zones });
        self.tex_dirty = true;
        Ok(())
    }

    pub fn use_result_for_variants(&mut self) {
        let Some(result) = &self.result else { return };
        self.variant_remap = Some(result.remap.clone());
        self.variant_zones = Some(result.zones.clone());
        self.remap_path = FROM_RESULT.into();
        self.variants.clear();
        self.variant_gradient = None;
    }

    pub fn load_remap_from_file(&mut self, path: &str) {
        match load_luma(Path::new(path)) {
            Ok(remap) => {
                self.variant_zones = Some(zones_from_remap(&remap, self.gradient_width));
                self.variant_remap = Some(remap);
                self.remap_path = path.to_owned();
                self.variants.clear();
                self.variant_gradient = None;
            }
            Err(err) => {
                log::error!("Failed to load remap: {err}");
                self.error_msg = err.to_string();
            }
        }
    }

    pub fn add_variant(&mut self, path: &str) {
        let (Some(remap), Some(zones)) = (&self.variant_remap, &self.variant_zones) else { return };
        if zones.is_empty() {
            return;
        }
        match load_rgba(Path::new(path)) {
            Ok(img) => {
                let colors = sample_variant_colors(&img, remap, zones);
                self.variants.push(Variant { name: file_stem(path), path: path.to_owned(), colors });
            }
            Err(err) => {
                log::error!("Failed to add variant: {err}");
                self.error_msg = err.to_string();
            }
        }
    }

    pub fn build_variant_gradient(&mut self) {
        let Some(zones) = &self.variant_zones else { return };
        if self.variants.is_empty() || zones.is_empty() {
            return;
        }
        let colors: Vec<Vec<[f32; 3]>> = self.variants.iter().map(|v| v.colors.clone()).collect();
        let columns: Vec<usize> = zones.iter().map(|z| z.gradient_column).collect();
        let gradient = build_variant_gradient(&colors, &columns, 4, self.gradient_width);
        self.textures.set(Slot::VariantGradient, scaled_strip(&gradient));
        self.variant_gradient = Some(gradient);
        self.compute_variant_applied();
    }

    pub fn variant_band_count(&self) -> i32 {
        self.variant_gradient.as_ref().map_or(0, |g| (g.dim().0 / 4) as i32)
    }

    pub fn compute_variant_applied(&mut self) {
        let (Some(gradient), Some(remap)) = (&self.variant_gradient, &self.variant_remap) else { return };
        if self.var_band_index >= self.variant_band_count() || self.var_band_index < 0 {
            return;
        }
        let row = self.var_band_index as usize * 4;
        // the applied map spans the gradient width, which the strip already has
        let image = apply_row(gradient, row, remap);
        self.textures.set(Slot::VariantApplied, image);
    }

    pub fn save_variant_gradient(&mut self) -> Option<PathBuf> {
        let gradient = self.variant_gradient.as_ref()?;
        let from_file = !self.remap_path.is_empty() && self.remap_path != FROM_RESULT;
        let src_name = if from_file {
            file_stem(&self.remap_path)
        } else if !self.source_path.is_empty() {
            file_stem(&self.source_path)
        } else {
            "texture".into()
        };
        let src_name = strip_suffix(&src_name, &["_remap_d", "_remap", "_d", "_color", "_ColorGuide"]).to_owned();
        let out_dir = first_non_empty(&[&self.variant_output_path, &self.output_path]).unwrap_or_else(|| {
            if from_file { parent_of(&self.remap_path) } else { ".".into() }
        });
        let path = Path::new(&out_dir).join(format!("{src_name}_grad_d.png"));
        let saved = std::fs::create_dir_all(&out_dir)
            .map_err(anyhow::Error::from)
            .and_then(|()| to_rgba_image(gradient).save(&path).map_err(anyhow::Error::from));
        self.finish_save(saved, "variant save", "Saved variant gradient", path)
    }

    pub fn set_adjust_palette(&mut self, palette: Array3<u8>, path: &str) {
        let (h, w, c) = palette.dim();
        if c != 4 {
            self.error_msg = "Palette must be an RGBA image.".into();
            return;
        }
        if h < 4 || h % 4 != 0 {
            self.error_msg = "Palette height must be a multiple of 4 pixels.".into();
            return;
        }
        self.adjust.base_index = self.adjust.base_index.min((h / 4) as i32 - 1);
        self.adjust.palette = Some(palette);
        self.adjust.palette_path = path.to_owned();
        if WIDTHS.contains(&w) {
            self.gradient_width = w;
        }
        self.adjust.dirty = true;
        self.error_msg.clear();
    }

    pub fn use_result_for_adjust(&mut self) {
        if let Some(gradient) = self.result.as_ref().map(|r| r.gradient.clone()) {
            self.set_adjust_palette(gradient, FROM_RESULT);
        }
    }

    pub fn load_adjust_palette_from_file(&mut self, path: &str) {
        match load_rgba(Path::new(path)) {
            Ok(palette) => self.set_adjust_palette(palette, path),
            Err(err) => {
                log::error!("Failed to load palette: {err}");
                self.error_msg = err.to_string();
            }
        }
    }

    pub fn adjust_palette_count(&self) -> i32 {
        self.adjust.palette.as_ref().map_or(0, |p| (p.dim().0 / 4) as i32)
    }

    pub fn refresh_adjust_preview(&mut self) {
        let Some(palette) = &self.adjust.palette else { return };
        let start = self.adjust.base_index.max(0) as usize * 4;
        if start + 4 > palette.dim().0 {
            self.adjust.preview = None;
            self.textures.clear(Slot::AdjustPreview);
            self.textures.clear(Slot::AdjustApplied);
            return;
        }
        let row = palette.slice(s![start..start + 4, .., ..]).to_owned();
        self.textures.set(Slot::AdjustOriginal, scaled_up(&row, 256, 64));
        let preview = adjust_row(&row, &self.adjust.params);
        self.textures.set(Slot::AdjustPreview, scaled_up(&preview, 256, 64));
        self.adjust.preview = Some(preview);
        match self.compute_adjust_applied() {
            Some(image) => self.textures.set(Slot::AdjustApplied, image),
            None => self.textures.clear(Slot::AdjustApplied),
        }
        self.adjust.dirty = false;
    }

    fn compute_adjust_applied(&self) -> Option<image::RgbaImage> {
        let (preview, result) = (self.adjust.preview.as_ref()?, self.result.as_ref()?);
        let (h, w) = result.remap.dim();
        let (tw, th) = thumbnail_size(w as u32, h as u32, 320, 320);
        let small = resize_grey_nearest(&result.remap, tw, th);
        Some(apply_row(preview, 0, &small))
    }

    pub fn append_adjust_palette(&mut self) {
        if self.adjust.palette.is_none() {
            return;
        }
        if self.adjust.dirty || self.adjust.preview.is_none() {
            self.refresh_adjust_preview();
        }
        let (Some(palette), Some(preview)) = (&self.adjust.palette, &self.adjust.preview) else { return };
        let stacked = concatenate(Axis(0), &[palette.view(), preview.view()]).expect("same width and channels");
        self.adjust.base_index = (stacked.dim().0 / 4) as i32 - 1;
        self.adjust.palette = Some(stacked);
        self.adjust.dirty = true;
    }

    pub fn reset_adjust_controls(&mut self) {
        self.adjust.params = AdjustParams::default();
    }

    pub fn save_adjust_palette(&mut self) -> Option<PathBuf> {
        let palette = self.adjust.palette.as_ref()?;
        let path_str = &self.adjust.palette_path;
        let (src_name, default_dir) = if !path_str.is_empty() && path_str != FROM_RESULT {
            (file_stem(path_str), parent_of(path_str))
        } else if !self.source_path.is_empty() {
            (file_stem(&self.source_path), parent_of(&self.source_path))
        } else {
            ("palette".into(), ".".into())
        };
        let out_dir = first_non_empty(&[&self.adjust.output_path, &self.output_path]).unwrap_or(default_dir);
        let path = Path::new(&out_dir).join(format!("{src_name}_hsv.png"));
        let saved = std::fs::create_dir_all(&out_dir)
            .map_err(anyhow::Error::from)
            .and_then(|()| to_rgba_image(palette).save(&path).map_err(anyhow::Error::from));
        self.finish_save(saved, "adjust palette save", "Saved adjusted palette", path)
    }

    /// `_refresh_textures`: remap, source thumbnail, full debug gradient.
    pub fn refresh_textures(&mut self) {
        let Some(result) = &self.result else { return };
        self.textures.set(Slot::Remap, grey_to_rgba(&result.remap));
        self.remap_small = None;
        self.textures.clear(Slot::Source);
        self.textures.clear(Slot::Applied);
        if self.source_is_file()
            && let Ok(src) = load_rgba(Path::new(&self.source_path))
        {
            let (h, w, _) = src.dim();
            let (tw, th) = thumbnail_size(w as u32, h as u32, 256, 256);
            let thumb = image::imageops::resize(&to_rgba_image(&src), tw, th, image::imageops::FilterType::Triangle);
            self.textures.set(Slot::Source, thumb);
            self.remap_small = Some(resize_grey_nearest(&result.remap, tw, th));
        }
        let debug = build_gradient(&result.zones, self.gradient_width, self.banded);
        let scale = (128 / self.gradient_width.max(1)).max(1) as u32;
        let big = image::imageops::resize(
            &to_rgba_image(&debug),
            self.gradient_width as u32 * scale,
            32 * scale,
            image::imageops::FilterType::Nearest,
        );
        self.textures.set(Slot::DebugGradient, big);
        self.applied_dirty = true;
        self.tex_dirty = false;
    }

    /// `_compute_applied`: the remap thumbnail coloured by gradient row `round(paint_index * 31)`.
    pub fn compute_applied(&mut self) {
        let (Some(result), Some(small)) = (&self.result, &self.remap_small) else { return };
        let debug = build_gradient(&result.zones, self.gradient_width, self.banded);
        let row = (self.paint_index * 31.0).round_ties_even().clamp(0.0, 31.0) as usize;
        self.textures.set(Slot::Applied, apply_row(&debug, row, small));
        self.applied_dirty = false;
    }

    /// Writes `<stem>_remap_d.png` and/or `<stem>_grad_d.png`; returns the paths written.
    pub fn save(&mut self, remap: bool, grad: bool) -> Vec<PathBuf> {
        let Some(result) = &self.result else { return Vec::new() };
        let stem = if self.source_path.is_empty() { "texture".into() } else { file_stem(&self.source_path) };
        let stem = strip_suffix(&stem, &["_d", "_color", "_ColorGuide"]).to_owned();
        let out_dir = first_non_empty(&[&self.output_path]).unwrap_or_else(|| {
            if self.source_path.is_empty() { ".".into() } else { parent_of(&self.source_path) }
        });
        let mut written = Vec::new();
        let outcome = (|| -> anyhow::Result<()> {
            std::fs::create_dir_all(&out_dir)?;
            if remap {
                let p = Path::new(&out_dir).join(format!("{stem}_remap_d.png"));
                to_gray_image(&result.remap).save(&p)?;
                log::info!("Saved remap: {}", p.display());
                written.push(p);
            }
            if grad {
                let p = Path::new(&out_dir).join(format!("{stem}_grad_d.png"));
                to_rgba_image(&result.gradient).save(&p)?;
                log::info!("Saved gradient: {}", p.display());
                written.push(p);
            }
            Ok(())
        })();
        if let Err(err) = outcome {
            log::error!("save failed: {err}");
            self.error_msg = err.to_string();
        }
        written
    }

    fn finish_save(&mut self, saved: anyhow::Result<()>, what: &str, done: &str, path: PathBuf) -> Option<PathBuf> {
        match saved {
            Ok(()) => {
                log::info!("{done}: {}", path.display());
                Some(path)
            }
            Err(err) => {
                log::error!("{what} failed: {err}");
                self.error_msg = err.to_string();
                None
            }
        }
    }
}

fn first_non_empty(values: &[&String]) -> Option<String> {
    values.iter().find(|v| !v.is_empty()).map(|v| (*v).clone())
}

/// `str(Path(path).parent)`: "." for a bare file name.
fn parent_of(path: &str) -> String {
    match Path::new(path).parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_string_lossy().into_owned(),
        _ => ".".into(),
    }
}
