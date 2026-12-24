use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use directxtex_native::texture_resize::{Resample, resize_rgba};
use serde_json::{Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::dialogs::{pick_file, pick_folder, pick_save_file};
use ui_kit::widgets::{begin_form, combo_field, path_row, scaled};

use crate::common::{Batch, Outcome, collect_files, file_row, folder_or_file_row, has_ext, int_field, text_field, thousands};

pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// DDS through DirectXTex, everything else through `image`.
pub fn load_rgba(path: &Path) -> Result<Rgba, String> {
    if has_ext(path, &["dds"]) {
        let img = directxtex_native::read_dds_rgba_image(path)?;
        return Ok(Rgba { width: img.width, height: img.height, pixels: img.rgba });
    }
    let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?.to_rgba8();
    Ok(Rgba { width: img.width(), height: img.height(), pixels: img.into_raw() })
}

type Lines = Arc<Mutex<Vec<String>>>;

fn draw_lines(ui: &Ui, lines: &Lines, heading: Option<&str>) {
    let lines = lines.lock().unwrap_or_else(|e| e.into_inner());
    if lines.is_empty() {
        return;
    }
    ui.spacing();
    ui.separator();
    if let Some(h) = heading {
        ui.text(h);
    }
    for line in lines.iter() {
        ui.text(line);
    }
}

const REPORT_EXTS: [&str; 5] = ["png", "jpg", "jpeg", "bmp", "tga"];

/// Counts of every RGB colour over each image downsampled (nearest) to at most 256 per axis.
#[derive(Debug, Default)]
pub struct ColorStats {
    pub files: usize,
    pub pixels: u64,
    /// `(rgb, count, first-seen order)`.
    counts: HashMap<[u8; 3], (u64, usize)>,
}

impl ColorStats {
    pub fn add(&mut self, img: &Rgba) {
        let (w, h) = (img.width as usize, img.height as usize);
        let (sw, sh) = (w.min(256), h.min(256));
        let small = if (sw, sh) == (w, h) { img.pixels.clone() } else { resize_rgba(&img.pixels, w, h, sw, sh, Resample::Nearest) };
        for p in small.chunks_exact(4) {
            let next = self.counts.len();
            self.counts.entry([p[0], p[1], p[2]]).or_insert((0, next)).0 += 1;
        }
        self.pixels += (sw * sh) as u64;
    }

    pub fn unique(&self) -> usize {
        self.counts.len()
    }

    /// Count descending, ties in first-seen order.
    pub fn most_common(&self, n: usize) -> Vec<([u8; 3], u64)> {
        let mut all: Vec<_> = self.counts.iter().map(|(c, (n, order))| (*c, *n, *order)).collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
        all.into_iter().take(n).map(|(c, n, _)| (c, n)).collect()
    }

    pub fn report_lines(&self, top_n: usize) -> Vec<String> {
        let mut lines = vec![
            format!("Files analyzed: {}", self.files),
            format!("Total pixels sampled: {}", thousands(self.pixels)),
            format!("Unique colors: {}", thousands(self.unique() as u64)),
            String::new(),
            format!("Top {top_n} colors (R, G, B) — count — %:"),
        ];
        for ([r, g, b], count) in self.most_common(top_n) {
            let pct = if self.pixels > 0 { count as f64 / self.pixels as f64 * 100.0 } else { 0.0 };
            lines.push(format!("  ({r:3}, {g:3}, {b:3})  {:>8}  {pct:5.1}%", thousands(count)));
        }
        lines
    }
}

pub struct ColorReportTool {
    input: String,
    recurse: bool,
    top_n: i32,
    lines: Lines,
    batch: Batch,
}

impl Default for ColorReportTool {
    fn default() -> Self {
        Self { input: String::new(), recurse: true, top_n: 20, lines: Lines::default(), batch: Batch::default() }
    }
}

impl ColorReportTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        if self.input.is_empty() {
            self.batch.error = "Please select an input path.".into();
            return;
        }
        self.lines.lock().unwrap().clear();
        let (input, recurse, top_n, lines) = (PathBuf::from(&self.input), self.recurse, self.top_n as usize, self.lines.clone());
        self.batch.start("Color report", move |ctx| {
            let files: Vec<PathBuf> = if input.is_file() {
                vec![input]
            } else {
                collect_files(&input, |p| has_ext(p, &REPORT_EXTS), recurse).into_iter().map(|(p, _)| p).collect()
            };
            let total = files.len();
            if total == 0 {
                return Ok(Outcome::result("No image files found."));
            }
            let mut stats = ColorStats { files: total, ..Default::default() };
            for (i, path) in files.iter().enumerate() {
                if ctx.is_cancelled() {
                    break;
                }
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                ctx.report(i as u64, total as u64, &format!("Analyzing: {name}"));
                match load_rgba(path) {
                    Ok(img) => stats.add(&img),
                    Err(e) => log::warn!("Failed to analyze {}: {e}", path.display()),
                }
            }
            *lines.lock().unwrap() = stats.report_lines(top_n);
            ctx.report(total as u64, total as u64, "Done");
            Ok(Outcome::result(format!("Analysis complete: {total} files, {} unique colors", thousands(stats.unique() as u64))))
        });
    }
}

impl ToolWindow for ColorReportTool {
    fn id(&self) -> &'static str {
        "color_report"
    }
    fn title(&self) -> &str {
        "Color Report"
    }
    fn description(&self) -> &str {
        "Analyze texture color usage"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##color_report", 160.0, || {
            folder_or_file_row(ui, "Input", &mut self.input, "Select folder with images", &[("Images", "*.png *.jpg *.dds *.bmp"), ("All", "*.*")]);
        });
        ui.checkbox("Include subdirectories", &mut self.recurse);
        begin_form(ui, "##color_report_opts", 160.0, || {
            int_field(ui, "Top N colors", &mut self.top_n, Some(1), Some(100));
        });
        ui.spacing();
        ui.separator();
        if self.batch.running() {
            if ui.button_with_size("Cancel", [scaled(ui, 120.0), 0.0]) {
                self.batch.cancel();
            }
        } else if ui.button_with_size("Analyze", [scaled(ui, 120.0), 0.0]) {
            self.start();
        }
        draw_lines(ui, &self.lines, Some("Report:"));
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

pub const ICON_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
const INPUT_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "tga", "webp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Svg,
    Ico,
}

impl ImageFormat {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Ico => "ico",
        }
    }
}

/// Keeps the path when it already ends in `ext` (any case), else replaces the suffix.
fn with_suffix(path: &Path, ext: &str) -> PathBuf {
    if has_ext(path, &[ext]) { path.to_path_buf() } else { path.with_extension(ext) }
}

pub fn convert_image_to_ico(source: &Path, output: &Path, size: u32) -> Result<PathBuf, String> {
    let output = with_suffix(output, "ico");
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let img = load_rgba(source)?;
    let icon = resize_rgba(&img.pixels, img.width as usize, img.height as usize, size as usize, size as usize, Resample::Lanczos);
    image::save_buffer_with_format(&output, &icon, size, size, image::ExtendedColorType::Rgba8, image::ImageFormat::Ico)
        .map_err(|e| e.to_string())?;
    Ok(output)
}

pub fn convert_image_to_svg(source: &Path, output: &Path) -> Result<PathBuf, String> {
    let output = with_suffix(output, "svg");
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let img = load_rgba(source)?;
    let config = vtracer::Config {
        color_mode: vtracer::ColorMode::Color,
        hierarchical: vtracer::Hierarchical::Stacked,
        filter_speckle: 4,
        color_precision: 6,
        path_precision: Some(8),
        ..Default::default() // mode: spline

    };
    let color = vtracer::ColorImage { pixels: img.pixels, width: img.width as usize, height: img.height as usize };
    let svg = vtracer::convert(color, config)?.to_string();
    std::fs::write(&output, svg).map_err(|e| e.to_string())?;
    Ok(output)
}

fn convert_one(source: &Path, output: &Path, format: ImageFormat, icon_size: u32) -> Result<PathBuf, String> {
    match format {
        ImageFormat::Ico => convert_image_to_ico(source, output, icon_size),
        ImageFormat::Svg => convert_image_to_svg(source, output),
    }
}

pub fn collect_images(dir: &Path, include_subdirs: bool) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = collect_files(dir, |p| has_ext(p, &INPUT_EXTS), include_subdirs).into_iter().map(|(p, _)| p).collect();
    files.sort();
    files
}

/// One file (to `output_file`, or `<output_dir or its folder>/<stem>.<fmt>`) or a folder mirrored under
/// `output_dir` (default `<folder>_converted`); stops at the first failure.
pub fn convert_images(
    input: &Path,
    format: ImageFormat,
    output_dir: Option<&Path>,
    output_file: Option<&Path>,
    icon_size: u32,
    include_subdirs: bool,
    mut each: impl FnMut(usize, usize, &Path) -> bool,
) -> Result<Vec<PathBuf>, String> {
    if input.is_file() {
        let output = match output_file {
            Some(file) => with_suffix(file, format.ext()),
            None => output_dir.unwrap_or_else(|| input.parent().unwrap_or(Path::new(""))).join(stem_with(input, format)),
        };
        each(0, 1, input);
        return Ok(vec![convert_one(input, &output, format, icon_size)?]);
    }
    if !input.is_dir() {
        return Err(format!("Input path does not exist: {}", input.display()));
    }
    if output_file.is_some() {
        return Err("Output file can only be used with a single input image.".into());
    }
    let target = output_dir.map(Path::to_path_buf).unwrap_or_else(|| {
        let name = input.file_name().unwrap_or_default().to_string_lossy();
        input.with_file_name(format!("{name}_converted"))
    });
    let files = collect_images(input, include_subdirs);
    let mut written = Vec::new();
    for (i, file) in files.iter().enumerate() {
        if !each(i, files.len(), file) {
            break;
        }
        let rel_dir = file.parent().and_then(|p| p.strip_prefix(input).ok()).unwrap_or(Path::new(""));
        written.push(convert_one(file, &target.join(rel_dir).join(stem_with(file, format)), format, icon_size)?);
    }
    Ok(written)
}

fn stem_with(path: &Path, format: ImageFormat) -> String {
    format!("{}.{}", path.file_stem().unwrap_or_default().to_string_lossy(), format.ext())
}

pub struct ImageUtilsTool {
    input: String,
    output_dir: String,
    output_file: String,
    format_idx: usize,
    icon_size_idx: usize,
    include_subdirs: bool,
    batch: Batch,
}

impl Default for ImageUtilsTool {
    fn default() -> Self {
        Self {
            input: String::new(),
            output_dir: String::new(),
            output_file: String::new(),
            format_idx: 0,
            icon_size_idx: 6,
            include_subdirs: false,
            batch: Batch::default(),
        }
    }
}

impl ImageUtilsTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn format(&self) -> ImageFormat {
        if self.format_idx == 0 { ImageFormat::Svg } else { ImageFormat::Ico }
    }

    pub fn start(&mut self) {
        if self.input.is_empty() {
            self.batch.error = "Please select an input image or folder.".into();
            return;
        }
        if !self.output_file.is_empty() && Path::new(&self.input).is_dir() {
            self.batch.error = "Output file can only be used with a single input image.".into();
            return;
        }
        let input = PathBuf::from(&self.input);
        let output_dir = Some(PathBuf::from(&self.output_dir)).filter(|_| !self.output_dir.is_empty());
        let output_file = Some(PathBuf::from(&self.output_file)).filter(|_| !self.output_file.is_empty());
        let (format, size, subdirs) = (self.format(), ICON_SIZES[self.icon_size_idx], self.include_subdirs);
        self.batch.start("Image convert", move |ctx| {
            if !input.is_file() && collect_images(&input, subdirs).is_empty() {
                return Ok(Outcome::result("No supported image files found."));
            }
            let written = convert_images(&input, format, output_dir.as_deref(), output_file.as_deref(), size, subdirs, |i, n, file| {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                ctx.report(i as u64, n as u64, &format!("Converting: {name}"));
                !ctx.is_cancelled()
            })?;
            ctx.report(1, 1, "Done");
            Ok(Outcome::result(format!("Done: {} converted", written.len())))
        });
    }
}

impl ToolWindow for ImageUtilsTool {
    fn id(&self) -> &'static str {
        "image_utils"
    }
    fn title(&self) -> &str {
        "Image Utils"
    }
    fn description(&self) -> &str {
        "Convert images to SVG or ICO"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let filters = [("Images", "*.png *.jpg *.jpeg *.bmp *.tga *.webp"), ("All", "*.*")];
        begin_form(ui, "##image_utils", 160.0, || {
            if path_row(ui, "Input", &mut self.input)
                && let Some(p) = pick_file("Select image", &filters, &self.input).or_else(|| pick_folder("Select image folder", &self.input))
            {
                self.input = p.display().to_string();
            }
            if path_row(ui, "Output Folder", &mut self.output_dir)
                && let Some(p) = pick_folder("Select output folder", &self.output_dir)
            {
                self.output_dir = p.display().to_string();
            }
            let ext = format!(".{}", self.format().ext());
            let pattern = format!("*{ext}");
            if path_row(ui, "Output File", &mut self.output_file)
                && let Some(p) = pick_save_file("Select output file", &[("Selected Format", &pattern), ("All", "*.*")], &ext, "", "")
            {
                self.output_file = p.display().to_string();
            }
            combo_field(ui, "Format", &["SVG", "ICO"], &mut self.format_idx);
            if self.format() == ImageFormat::Ico {
                combo_field(ui, "Icon Size", &["16", "24", "32", "48", "64", "128", "256"], &mut self.icon_size_idx);
            }
        });
        ui.checkbox("Include subdirectories", &mut self.include_subdirs);
        ui.text_disabled("Output file is used only for single-image input.");
        if !self.output_dir.is_empty() && ui.small_button("Clear Output Folder") {
            self.output_dir.clear();
        }
        if !self.output_file.is_empty() {
            if !self.output_dir.is_empty() {
                ui.same_line();
            }
            if ui.small_button("Clear Output File") {
                self.output_file.clear();
            }
        }
        ui.spacing();
        ui.separator();
        if self.batch.running() {
            if ui.button_with_size("Cancel", [scaled(ui, 120.0), 0.0]) {
                self.batch.cancel();
            }
        } else if ui.button_with_size("Convert", [scaled(ui, 120.0), 0.0]) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn default_settings(&self) -> Value {
        json!({"format": "svg", "icon_size": 256, "include_subdirs": false})
    }
    fn apply_settings(&mut self, s: &Value) {
        self.format_idx = usize::from(s["format"].as_str().unwrap_or("svg") != "svg");
        let size = s["icon_size"].as_u64().unwrap_or(256) as u32;
        self.icon_size_idx = ICON_SIZES.iter().position(|v| *v == size).unwrap_or(6);
        self.include_subdirs = s["include_subdirs"].as_bool().unwrap_or(false);
    }
    fn settings(&self) -> Value {
        json!({"format": self.format().ext(), "icon_size": ICON_SIZES[self.icon_size_idx], "include_subdirs": self.include_subdirs})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

const UPSCALE_TIMEOUT: Duration = Duration::from_secs(300);

/// One chaiNNer CLI call; `Ok(true)` on exit code 0. Output is logged on failure.
pub fn run_chainner(exe: &Path, src: &Path, out: &Path, model: &str, scale: i32, timeout: Duration) -> Result<bool, String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--input").arg(src).arg("--output").arg(out);
    if !model.is_empty() {
        cmd.args(["--model", model]);
    }
    cmd.args(["--scale", &scale.to_string()]).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let drain = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = r {
                let _ = r.read_to_string(&mut s);
            }
            s
        })
    };
    let out_reader = drain(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err_reader = drain(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out after {}s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if !status.success() {
        let text = out_reader.join().unwrap_or_default() + &err_reader.join().unwrap_or_default();
        log::error!("Upscale failed for {}: {text}", src.display());
    }
    Ok(status.success())
}

pub struct ImageUpscalerTool {
    input: String,
    output_dir: String,
    chainner_path: String,
    model_name: String,
    scale: i32,
    batch: Batch,
}

impl Default for ImageUpscalerTool {
    fn default() -> Self {
        Self {
            input: String::new(),
            output_dir: String::new(),
            chainner_path: String::new(),
            model_name: String::new(),
            scale: 2,
            batch: Batch::default(),
        }
    }
}

impl ImageUpscalerTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        if self.input.is_empty() {
            self.batch.error = "Please select an input path.".into();
            return;
        }
        if self.output_dir.is_empty() {
            self.batch.error = "Please select an output folder.".into();
            return;
        }
        let (input, out, exe, model, scale) =
            (PathBuf::from(&self.input), PathBuf::from(&self.output_dir), PathBuf::from(&self.chainner_path), self.model_name.clone(), self.scale);
        self.batch.start("Upscale", move |ctx| {
            if exe.as_os_str().is_empty() || !exe.is_file() {
                return Ok(Outcome::error("chaiNNer executable not found. Please set the path."));
            }
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            let files: Vec<PathBuf> = if input.is_file() {
                vec![input]
            } else {
                collect_files(&input, |p| has_ext(p, &REPORT_EXTS), true).into_iter().map(|(p, _)| p).collect()
            };
            let total = files.len();
            if total == 0 {
                return Ok(Outcome::result("No image files found."));
            }
            let (mut processed, mut failed) = (0, 0);
            for (i, src) in files.iter().enumerate() {
                if ctx.is_cancelled() {
                    break;
                }
                let name = src.file_name().unwrap_or_default();
                ctx.report(i as u64, total as u64, &format!("Upscaling: {}", name.to_string_lossy()));
                match run_chainner(&exe, src, &out.join(name), &model, scale, UPSCALE_TIMEOUT) {
                    Ok(true) => processed += 1,
                    Ok(false) => failed += 1,
                    Err(e) => {
                        log::error!("Upscale crashed for {}: {e}", src.display());
                        failed += 1;
                    }
                }
            }
            ctx.report(total as u64, total as u64, "Done");
            Ok(Outcome::result(format!("Done: {processed} upscaled, {failed} failed")))
        });
    }
}

impl ToolWindow for ImageUpscalerTool {
    fn id(&self) -> &'static str {
        "image_upscaler"
    }
    fn title(&self) -> &str {
        "Image Upscaler"
    }
    fn description(&self) -> &str {
        "AI upscale via chaiNNer"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##upscaler", 160.0, || {
            folder_or_file_row(ui, "Input", &mut self.input, "Select folder with images", &[("Images", "*.png *.jpg *.dds"), ("All", "*.*")]);
            if path_row(ui, "Output", &mut self.output_dir)
                && let Some(p) = pick_folder("Select output folder", &self.output_dir)
            {
                self.output_dir = p.display().to_string();
            }
            file_row(ui, "chaiNNer", &mut self.chainner_path, "Select chaiNNer executable", &[("Executable", "*.exe"), ("All", "*.*")]);
            text_field(ui, "Model", &mut self.model_name);
            ui.text_disabled("  e.g. 4x_NMKD-Siax_200k, 2x_ESRGAN");
            int_field(ui, "Scale", &mut self.scale, Some(1), Some(8));
        });
        ui.spacing();
        ui.separator();
        if crate::common::run_or_cancel(ui, &self.batch) {
            self.start();
        }
        ui.spacing();
        ui.text_disabled("Requires chaiNNer CLI installed separately.");
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn default_settings(&self) -> Value {
        json!({"chainner_path": "", "model_name": "", "scale": 2})
    }
    fn apply_settings(&mut self, s: &Value) {
        self.chainner_path = s["chainner_path"].as_str().unwrap_or_default().to_owned();
        self.model_name = s["model_name"].as_str().unwrap_or_default().to_owned();
        self.scale = s["scale"].as_i64().unwrap_or(2) as i32;
    }
    fn settings(&self) -> Value {
        json!({"chainner_path": self.chainner_path, "model_name": self.model_name, "scale": self.scale})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

pub const QUANT_METHODS: [&str; 6] = ["median_cut", "max_coverage", "fast_octree", "libimagequant", "kmeans_adaptive", "uniform"];
pub const PALETTE_SIZES: [u32; 6] = [256, 192, 128, 96, 64, 32];

fn unique_rgb(rgb: impl Iterator<Item = [u8; 3]>) -> usize {
    rgb.collect::<std::collections::HashSet<_>>().len()
}

/// Quantizes `image` and writes the RGB result to `output` (format from its extension); returns `(colours
/// before, colours after)`.
pub fn quantize_file(image: &Path, output: &Path, method: &str, colors: u32) -> Result<(usize, usize), String> {
    let img = load_rgba(image)?;
    let (w, h) = (img.width as usize, img.height as usize);
    let before = unique_rgb(img.pixels.chunks_exact(4).map(|p| [p[0], p[1], p[2]]));
    let arr = ndarray::Array3::from_shape_vec((h, w, 4), img.pixels).map_err(|e| e.to_string())?;
    let q = palette_native::quantize::quantize_image(&arr, method, colors)?;
    let rgb: Vec<u8> = q.indices.iter().flat_map(|&i| { let p = q.palette[i as usize]; [p[0], p[1], p[2]] }).collect();
    let after = unique_rgb(rgb.chunks_exact(3).map(|p| [p[0], p[1], p[2]]));
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    image::save_buffer(output, &rgb, img.width, img.height, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
    Ok((before, after))
}

pub struct ImageQuantizerTool {
    image_path: String,
    output_path: String,
    method_idx: usize,
    size_idx: usize,
    lines: Lines,
    batch: Batch,
}

impl Default for ImageQuantizerTool {
    fn default() -> Self {
        Self { image_path: String::new(), output_path: String::new(), method_idx: 3, size_idx: 2, lines: Lines::default(), batch: Batch::default() }
    }
}

impl ImageQuantizerTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        if self.image_path.is_empty() || !Path::new(&self.image_path).is_file() {
            self.batch.error = "Please select a valid image file.".into();
            return;
        }
        if self.output_path.is_empty() {
            self.output_path = Path::new(&self.image_path).with_extension("").display().to_string() + "_quantized.png";
        }
        let (image, output, lines) = (PathBuf::from(&self.image_path), PathBuf::from(&self.output_path), self.lines.clone());
        let (method, colors) = (QUANT_METHODS[self.method_idx], PALETTE_SIZES[self.size_idx]);
        self.batch.start("Quantize", move |ctx| {
            ctx.report(0, 2, "Loading image...");
            ctx.report(1, 2, "Quantizing...");
            let (before, after) = quantize_file(&image, &output, method, colors)?;
            *lines.lock().unwrap() = vec![format!("Colors: {before} -> {after} (target: {colors})"), format!("Method: {method}")];
            ctx.report(2, 2, "Done");
            Ok(Outcome::result(format!("Saved: {}", output.file_name().unwrap_or_default().to_string_lossy())))
        });
    }
}

impl ToolWindow for ImageQuantizerTool {
    fn id(&self) -> &'static str {
        "image_quantizer"
    }
    fn title(&self) -> &str {
        "Image Quantizer"
    }
    fn description(&self) -> &str {
        "Reduce image to N colors"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##quantizer", 160.0, || {
            file_row(ui, "Image", &mut self.image_path, "Select image", &[("Images", "*.png *.jpg *.jpeg *.dds *.bmp *.tga"), ("All", "*.*")]);
            if path_row(ui, "Output", &mut self.output_path)
                && let Some(p) = pick_save_file("Save quantized image", &[("PNG", "*.png"), ("All", "*.*")], "", "", "")
            {
                self.output_path = p.display().to_string();
            }
            combo_field(ui, "Colors", &["256", "192", "128", "96", "64", "32"], &mut self.size_idx);
            combo_field(ui, "Method", &QUANT_METHODS, &mut self.method_idx);
        });
        ui.spacing();
        ui.separator();
        if self.batch.running() {
            if ui.button_with_size("Cancel", [scaled(ui, 120.0), 0.0]) {
                self.batch.cancel();
            }
        } else if ui.button_with_size("Quantize", [scaled(ui, 120.0), 0.0]) {
            self.start();
        }
        draw_lines(ui, &self.lines, None);
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn default_settings(&self) -> Value {
        json!({"method": "libimagequant", "palette_size": 128})
    }
    fn apply_settings(&mut self, s: &Value) {
        let method = s["method"].as_str().unwrap_or("libimagequant");
        self.method_idx = QUANT_METHODS.iter().position(|m| *m == method).unwrap_or(3);
        let size = s["palette_size"].as_u64().unwrap_or(128) as u32;
        self.size_idx = PALETTE_SIZES.iter().position(|v| *v == size).unwrap_or(2);
    }
    fn settings(&self) -> Value {
        json!({"method": QUANT_METHODS[self.method_idx], "palette_size": PALETTE_SIZES[self.size_idx]})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixture: transparent 64x48 RGBA with a red rectangle inset by 4 px.
    fn fixture(path: &Path, w: u32, h: u32) {
        let mut img = image::RgbaImage::new(w, h);
        for (x, y, p) in img.enumerate_pixels_mut() {
            if x >= 4 && y >= 4 && x < w - 4 && y < h - 4 {
                *p = image::Rgba([255, 0, 0, 255]);
            }
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        img.save(path).unwrap();
    }

    fn ico_size(path: &Path) -> (u32, u32) {
        let img = image::open(path).unwrap();
        (img.width(), img.height())
    }

    #[test]
    fn svg_conversion_writes_paths() {
        let dir = tempfile::tempdir().unwrap();
        fixture(&dir.path().join("in.png"), 64, 48);
        let out = convert_image_to_svg(&dir.path().join("in.png"), &dir.path().join("vec")).unwrap();
        assert_eq!(out.extension().unwrap(), "svg");
        let text = std::fs::read_to_string(out).unwrap();
        let doc = roxmltree::Document::parse(&text).unwrap();
        assert_eq!(doc.root_element().tag_name().name(), "svg");
        assert!(doc.descendants().any(|n| n.tag_name().name() == "path" && n.tag_name().namespace() == Some("http://www.w3.org/2000/svg")));
    }

    #[test]
    fn folder_and_single_file_batches_to_ico() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fixture(&src.join("b.png"), 20, 20);
        fixture(&src.join("a.png"), 20, 20);
        std::fs::write(src.join("notes.txt"), "x").unwrap();
        let out = dir.path().join("icons");
        let written = convert_images(&src, ImageFormat::Ico, Some(&out), None, 16, false, |_, _, _| true).unwrap();
        let names: Vec<_> = written.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a.ico", "b.ico"]);
        assert!(written.iter().all(|p| p.parent() == Some(out.as_path()) && ico_size(p) == (16, 16)));
        assert_eq!(
            convert_images(&src, ImageFormat::Ico, None, Some(Path::new("x.ico")), 16, false, |_, _, _| true).unwrap_err(),
            "Output file can only be used with a single input image."
        );
        let (unused_dir, out_file) = (dir.path().join("unused"), dir.path().join("chosen.ico"));
        let written = convert_images(&src.join("a.png"), ImageFormat::Ico, Some(&unused_dir), Some(&out_file), 24, false, |_, _, _| true).unwrap();
        assert_eq!(written.as_slice(), std::slice::from_ref(&out_file));
        assert!(!unused_dir.exists());
        assert_eq!(ico_size(&out_file), (24, 24));
    }

    #[test]
    fn color_report_counts_and_formats() {
        let mut stats = ColorStats { files: 1, ..Default::default() };
        let mut pixels = [0u8, 0, 0, 255].repeat(3);
        pixels.extend([255, 0, 0, 255]);
        stats.add(&Rgba { width: 2, height: 2, pixels });
        let lines = stats.report_lines(5);
        assert_eq!(lines[..5], ["Files analyzed: 1", "Total pixels sampled: 4", "Unique colors: 2", "", "Top 5 colors (R, G, B) — count — %:"]);
        assert_eq!(lines[5], "  (  0,   0,   0)         3   75.0%");
        assert_eq!(lines[6], "  (255,   0,   0)         1   25.0%");
        let mut big = ColorStats::default();
        big.add(&Rgba { width: 300, height: 10, pixels: vec![7; 300 * 10 * 4] });
        assert_eq!(big.pixels, 2560);
    }

    #[test]
    fn quantizer_writes_rgb_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.png");
        let mut img = image::RgbImage::new(32, 32);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgb([(x * 8) as u8, (y * 8) as u8, 128]);
        }
        img.save(&src).unwrap();
        let mut tool = ImageQuantizerTool::new();
        tool.apply_settings(&json!({"palette_size": 32, "method": "nope"}));
        assert_eq!(tool.settings(), json!({"method": "libimagequant", "palette_size": 32}));
        tool.image_path = src.display().to_string();
        tool.start();
        tool.batch.wait();
        assert_eq!(tool.batch.result, "Saved: in_quantized.png", "{}", tool.batch.error);
        let lines = tool.lines.lock().unwrap().clone();
        assert!(lines[0].starts_with("Colors: 1024 -> ") && lines[0].ends_with("(target: 32)"), "{lines:?}");
        assert_eq!(image::open(dir.path().join("in_quantized.png")).unwrap().color(), image::ColorType::Rgb8);
    }
}
