use std::path::{Path, PathBuf};

use directxtex_native::texture_resize::{ResizeOptions, Resample, batch_resize};
use serde_json::{Value, json};
use tool_window::ToolWindow;
use tool_window::job::JobContext;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::{begin_form, combo_field, semantic_color};

use crate::common::{Batch, Outcome, file_row, has_ext, parse_int_csv, run_or_cancel, source_output_rows, text_field, thousands};

/// The fields the inspector shows; `None` where the source did not provide them.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DdsInfo {
    pub file: String,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mip_count: u32,
    pub format: String,
    pub dxgi: Option<(String, u32)>,
    pub dimension: Option<String>,
    pub alpha_mode: Option<String>,
    pub bits_per_pixel: Option<usize>,
    pub error: Option<String>,
}

const DXGI_NAMES: &[(u32, &str)] = &[
    (0, "UNKNOWN"),
    (71, "BC1_UNORM"),
    (72, "BC1_UNORM_SRGB"),
    (74, "BC2_UNORM"),
    (75, "BC2_UNORM_SRGB"),
    (77, "BC3_UNORM"),
    (78, "BC3_UNORM_SRGB"),
    (80, "BC4_UNORM"),
    (81, "BC4_SNORM"),
    (83, "BC5_UNORM"),
    (84, "BC5_SNORM"),
    (95, "BC6H_UF16"),
    (96, "BC6H_SF16"),
    (98, "BC7_UNORM"),
    (99, "BC7_UNORM_SRGB"),
    (28, "R8G8B8A8_UNORM"),
    (29, "R8G8B8A8_UNORM_SRGB"),
    (87, "B8G8R8A8_UNORM"),
    (61, "R8_UNORM"),
];

const FOURCC_NAMES: &[(&[u8; 4], &str)] = &[
    (b"DXT1", "DXT1 (BC1)"),
    (b"DXT2", "DXT2"),
    (b"DXT3", "DXT3 (BC2)"),
    (b"DXT4", "DXT4"),
    (b"DXT5", "DXT5 (BC3)"),
    (b"ATI1", "ATI1 (BC4)"),
    (b"ATI2", "ATI2 (BC5)"),
    (b"BC4U", "BC4_UNORM"),
    (b"BC4S", "BC4_SNORM"),
    (b"BC5U", "BC5_UNORM"),
    (b"BC5S", "BC5_SNORM"),
    (b"DX10", "DX10 (extended header)"),
];

/// Native texdiag first, raw header parse as the fallback.
pub fn read_dds_info(path: &Path) -> DdsInfo {
    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Ok(n) = directxtex_native::texdiag_info_bytes(path) {
        return DdsInfo {
            file,
            size_bytes: n.file_size,
            width: n.width,
            height: n.height,
            depth: n.depth,
            mip_count: n.mip_levels,
            dxgi: Some((n.format_name.clone(), n.format_bits)),
            format: n.format_name,
            dimension: Some(n.dimension),
            alpha_mode: Some(n.alpha_mode),
            bits_per_pixel: Some(n.bits_per_pixel),
            error: None,
        };
    }
    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut info = DdsInfo { file, size_bytes, ..Default::default() };
    let header = std::fs::read(path).map(|b| b[..b.len().min(148)].to_vec()).unwrap_or_default();
    if header.len() < 128 || &header[..4] != b"DDS " {
        info.error = Some("Not a valid DDS file".into());
        return info;
    }
    let u32_at = |o: usize| u32::from_le_bytes(header[o..o + 4].try_into().unwrap());
    info.height = u32_at(12);
    info.width = u32_at(16);
    info.depth = u32_at(24);
    info.mip_count = u32_at(28);
    let fourcc = &header[84..88];
    info.format = FOURCC_NAMES
        .iter()
        .find(|(cc, _)| cc.as_slice() == fourcc)
        .map(|(_, name)| name.to_string())
        .unwrap_or_else(|| format!("fourCC={}", String::from_utf8_lossy(fourcc)));
    if fourcc == b"DX10" && header.len() >= 148 {
        let dxgi = u32_at(128);
        let name = DXGI_NAMES.iter().find(|(v, _)| *v == dxgi).map(|(_, n)| n.to_string()).unwrap_or(format!("DXGI_{dxgi}"));
        info.format = name.clone();
        info.dxgi = Some((name, dxgi));
    }
    info
}

pub fn info_lines(info: &DdsInfo) -> Vec<String> {
    if let Some(error) = &info.error {
        return vec![error.clone()];
    }
    let mut lines = vec![
        format!("File: {}", info.file),
        format!("Size: {} x {}", info.width, info.height),
        format!("Mipmaps: {}", info.mip_count),
        format!("Format: {}", info.format),
    ];
    if let Some((name, value)) = &info.dxgi {
        lines.push(format!("DXGI: {name} ({value})"));
    }
    if let Some(v) = &info.dimension {
        lines.push(format!("Dimension: {v}"));
    }
    if let Some(v) = &info.alpha_mode {
        lines.push(format!("Alpha: {v}"));
    }
    if let Some(v) = info.bits_per_pixel {
        lines.push(format!("BPP: {v}"));
    }
    lines.push(format!("File size: {} bytes", thousands(info.size_bytes)));
    if info.depth > 1 {
        lines.push(format!("Depth: {}", info.depth));
    }
    lines
}

#[derive(Default)]
pub struct DdsInspectorTool {
    path: String,
    info: Option<DdsInfo>,
}

impl DdsInspectorTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn refresh(&mut self) {
        let path = Path::new(&self.path);
        self.info = (!self.path.is_empty() && path.is_file()).then(|| read_dds_info(path));
    }
}

impl ToolWindow for DdsInspectorTool {
    fn id(&self) -> &'static str {
        "dds_inspector"
    }
    fn title(&self) -> &str {
        "DDS Inspector"
    }
    fn description(&self) -> &str {
        "View DDS file properties"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        let mut changed = false;
        begin_form(ui, "##dds_inspector", 160.0, || {
            changed = file_row(ui, "DDS File", &mut self.path, "Select DDS file", &[("DDS", "*.dds"), ("All", "*.*")]);
        });
        if changed || ui.button("Refresh") {
            self.refresh();
        }
        ui.separator();
        match &self.info {
            Some(info) if info.error.is_some() => ui.text_colored(semantic_color(ui, "error"), info.error.as_deref().unwrap_or_default()),
            Some(info) => info_lines(info).iter().for_each(|l| ui.text(l)),
            None => ui.text_disabled("Select a DDS file to inspect."),
        }
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {}
}

#[derive(Debug, Default, PartialEq)]
pub struct PngReport {
    pub processed: usize,
    pub failed: usize,
}

pub fn batch_to_png(input: &Path, output: &Path, recurse: bool, ctx: Option<&JobContext>) -> PngReport {
    let mut report = PngReport::default();
    let files = crate::common::collect_files(input, |p| has_ext(p, &["dds"]), recurse);
    let total = files.len() as u64;
    if total == 0 {
        return report;
    }
    let _ = std::fs::create_dir_all(output);
    for (i, (path, rel_dir)) in files.iter().enumerate() {
        if ctx.is_some_and(|c| c.is_cancelled()) {
            break;
        }
        let rel = Path::new(rel_dir.as_deref().unwrap_or("")).join(path.file_name().unwrap_or_default());
        let out_png = output.join(rel.with_extension("png"));
        let message = match dds_to_png(path, &out_png) {
            Ok(()) => {
                report.processed += 1;
                format!("Converted: {}", rel.display())
            }
            Err(e) => {
                report.failed += 1;
                log::warn!("Failed to convert {}: {e}", path.display());
                format!("ERROR {}: {e}", rel.display())
            }
        };
        if let Some(c) = ctx {
            c.report(i as u64 + 1, total, &message);
        }
    }
    report
}

fn dds_to_png(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let img = directxtex_native::read_dds_rgba_image(src)?;
    image::save_buffer(dst, &img.rgba, img.width, img.height, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())
}

pub struct DdsPngExporterTool {
    src_dir: String,
    out_dir: String,
    recurse: bool,
    batch: Batch,
}

impl Default for DdsPngExporterTool {
    fn default() -> Self {
        Self { src_dir: String::new(), out_dir: String::new(), recurse: true, batch: Batch::default() }
    }
}

impl DdsPngExporterTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        if self.src_dir.is_empty() || !Path::new(&self.src_dir).is_dir() {
            self.batch.error = "Please select a valid source folder.".into();
            return;
        }
        if self.out_dir.is_empty() {
            self.batch.error = "Please select an output folder.".into();
            return;
        }
        let (src, out, recurse) = (PathBuf::from(&self.src_dir), self.out_dir.clone(), self.recurse);
        self.batch.start("DDS to PNG", move |ctx| {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            let r = batch_to_png(&src, Path::new(&out), recurse, Some(ctx));
            Ok(Outcome::result(format!("Done: {} converted, {} failed\nOutput: {out}", r.processed, r.failed)))
        });
    }
}

impl ToolWindow for DdsPngExporterTool {
    fn id(&self) -> &'static str {
        "dds_png_exporter"
    }
    fn title(&self) -> &str {
        "DDS to PNG"
    }
    fn description(&self) -> &str {
        "Batch convert DDS to PNG"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##png_exporter", 160.0, || {
            source_output_rows(ui, &mut self.src_dir, &mut self.out_dir, "_png", "Select folder with DDS files", "Select output folder for PNGs");
        });
        ui.separator();
        ui.checkbox("Include subdirectories", &mut self.recurse);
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
        json!({})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

pub const DOWNSCALE_METHODS: [&str; 6] = ["lanczos", "bicubic", "bilinear", "nearest", "box", "hamming"];

/// Digit tokens in 1..=16384, deduplicated, sorted.
pub fn parse_sizes(csv: &str) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for n in parse_int_csv(csv) {
        if (1..=16384).contains(&n) && !out.contains(&n) {
            out.push(n);
        }
    }
    out.sort_unstable();
    out
}

pub struct DdsResizerTool {
    src_dir: String,
    out_dir: String,
    sizes_csv: String,
    ignore_csv: String,
    per_size_subfolders: bool,
    no_upscale: bool,
    generate_mips: bool,
    bc3_convert: bool,
    method_idx: usize,
    batch: Batch,
}

impl Default for DdsResizerTool {
    fn default() -> Self {
        let mut tool = Self {
            src_dir: String::new(),
            out_dir: String::new(),
            sizes_csv: String::new(),
            ignore_csv: String::new(),
            per_size_subfolders: false,
            no_upscale: false,
            generate_mips: false,
            bc3_convert: false,
            method_idx: 0,
            batch: Batch::default(),
        };
        tool.apply_settings(&json!({}));
        tool
    }
}

impl DdsResizerTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn options(&self) -> Result<ResizeOptions, String> {
        if self.src_dir.is_empty() || !Path::new(&self.src_dir).is_dir() {
            return Err("Please select a valid source folder.".into());
        }
        if self.out_dir.is_empty() {
            return Err("Please select an output folder.".into());
        }
        let sizes = parse_sizes(&self.sizes_csv);
        if sizes.is_empty() {
            return Err("Please enter at least one valid size.".into());
        }
        if !self.per_size_subfolders && sizes.len() > 1 {
            return Err("Without per-size subfolders, use only one size to avoid overwrites.".into());
        }
        Ok(ResizeOptions {
            sizes,
            generate_mips: self.generate_mips,
            no_upscale: self.no_upscale,
            per_size_subfolders: self.per_size_subfolders,
            bc3_convert: self.bc3_convert,
            recurse: true,
            method: Resample::from_name(DOWNSCALE_METHODS[self.method_idx.min(5)]),
            ignore: self.ignore_csv.split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect(),
            use_gpu: true,
        })
    }

    pub fn start(&mut self) {
        let opts = match self.options() {
            Ok(opts) => opts,
            Err(e) => {
                self.batch.error = e;
                return;
            }
        };
        let (src, out) = (PathBuf::from(&self.src_dir), self.out_dir.clone());
        self.batch.start("DDS resize", move |ctx| {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            let r = batch_resize(&src, Path::new(&out), &opts, &mut |d, t, m| ctx.report(d as u64, t as u64, m), &|| ctx.is_cancelled());
            Ok(Outcome::result(format!("Done: {} processed, {} failed\nOutput: {out}", r.processed, r.failed)))
        });
    }
}

impl ToolWindow for DdsResizerTool {
    fn id(&self) -> &'static str {
        "dds_resizer"
    }
    fn title(&self) -> &str {
        "DDS Resizer"
    }
    fn description(&self) -> &str {
        "Batch resize DDS textures"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##resizer", 160.0, || {
            source_output_rows(ui, &mut self.src_dir, &mut self.out_dir, "_resized", "Select source folder with DDS files", "Select output folder");
            text_field(ui, "Sizes (CSV)", &mut self.sizes_csv);
            text_field(ui, "Ignore (CSV)", &mut self.ignore_csv);
            combo_field(ui, "Method", &DOWNSCALE_METHODS, &mut self.method_idx);
        });
        ui.text_disabled("  Ignore: subfolder patterns to skip, e.g. temp, *_bak");
        ui.separator();
        ui.checkbox("Per-size subfolders", &mut self.per_size_subfolders);
        ui.checkbox("No upscale (copy if smaller)", &mut self.no_upscale);
        ui.checkbox("Generate mipmaps", &mut self.generate_mips);
        ui.checkbox("Convert BC7 to BC3", &mut self.bc3_convert);
        ui.spacing();
        ui.separator();
        if run_or_cancel(ui, &self.batch) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn default_settings(&self) -> Value {
        json!({
            "sizes_csv": "512,1024,2048",
            "per_size_subfolders": true,
            "no_upscale": true,
            "generate_mips": true,
            "bc3_convert": false,
            "method_idx": 0,
        })
    }
    fn apply_settings(&mut self, s: &Value) {
        self.sizes_csv = s["sizes_csv"].as_str().unwrap_or("512,1024,2048").to_owned();
        self.per_size_subfolders = s["per_size_subfolders"].as_bool().unwrap_or(true);
        self.no_upscale = s["no_upscale"].as_bool().unwrap_or(true);
        self.generate_mips = s["generate_mips"].as_bool().unwrap_or(true);
        self.bc3_convert = s["bc3_convert"].as_bool().unwrap_or(false);
        self.method_idx = s["method_idx"].as_u64().map_or(0, |v| (v as usize).min(DOWNSCALE_METHODS.len() - 1));
    }
    fn settings(&self) -> Value {
        json!({
            "sizes_csv": self.sizes_csv,
            "per_size_subfolders": self.per_size_subfolders,
            "no_upscale": self.no_upscale,
            "generate_mips": self.generate_mips,
            "bc3_convert": self.bc3_convert,
            "method_idx": self.method_idx,
        })
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use directxtex_native::dds_io::save_dds_rgba;

    fn write_dds(path: &Path, w: u32, h: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        save_dds_rgba(path, w, h, &[10u8, 20, 30, 255].repeat((w * h) as usize), "BC7_UNORM", false, false, false).unwrap();
    }

    #[test]
    fn inspector_native_and_header_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let dds = dir.path().join("a.dds");
        write_dds(&dds, 8, 4);
        let lines = info_lines(&read_dds_info(&dds));
        assert_eq!(lines[0], "File: a.dds");
        assert_eq!(lines[1], "Size: 8 x 4");
        assert!(lines.iter().any(|l| l.starts_with("DXGI: BC7_UNORM (98)")), "{lines:?}");

        // A DX10 header the native reader rejects falls back to the raw parse.
        let mut header = vec![0u8; 148];
        header[..4].copy_from_slice(b"DDS ");
        header[12..16].copy_from_slice(&2u32.to_le_bytes());
        header[16..20].copy_from_slice(&3u32.to_le_bytes());
        header[84..88].copy_from_slice(b"DX10");
        header[128..132].copy_from_slice(&12345u32.to_le_bytes());
        let bad = dir.path().join("bad.dds");
        std::fs::write(&bad, &header).unwrap();
        let info = read_dds_info(&bad);
        assert_eq!((info.width, info.height, info.format.as_str()), (3, 2, "DXGI_12345"));
        std::fs::write(&bad, b"nope").unwrap();
        assert_eq!(info_lines(&read_dds_info(&bad)), ["Not a valid DDS file"]);
    }

    #[test]
    fn png_export_mirrors_tree() {
        let dir = tempfile::tempdir().unwrap();
        write_dds(&dir.path().join("in/sub/b.dds"), 4, 4);
        std::fs::write(dir.path().join("in/bad.dds"), b"x").unwrap();
        let r = batch_to_png(&dir.path().join("in"), &dir.path().join("out"), true, None);
        assert_eq!(r, PngReport { processed: 1, failed: 1 });
        assert_eq!(image::open(dir.path().join("out/sub/b.png")).unwrap().width(), 4);
        assert_eq!(batch_to_png(&dir.path().join("in"), &dir.path().join("o2"), false, None), PngReport { processed: 0, failed: 1 });
    }

    #[test]
    fn resizer_validation_and_settings() {
        assert_eq!(parse_sizes("2048; 512,512, 0, 99999, x,1024"), vec![512, 1024, 2048]);
        let mut tool = DdsResizerTool::new();
        assert_eq!(tool.settings(), tool.default_settings());
        assert_eq!(tool.options().unwrap_err(), "Please select a valid source folder.");
        tool.src_dir = env!("CARGO_MANIFEST_DIR").into();
        assert_eq!(tool.options().unwrap_err(), "Please select an output folder.");
        tool.out_dir = "out".into();
        tool.sizes_csv = "x".into();
        assert_eq!(tool.options().unwrap_err(), "Please enter at least one valid size.");
        tool.sizes_csv = "512,1024".into();
        tool.per_size_subfolders = false;
        assert_eq!(tool.options().unwrap_err(), "Without per-size subfolders, use only one size to avoid overwrites.");
        tool.apply_settings(&json!({"method_idx": 3, "sizes_csv": "256"}));
        tool.ignore_csv = " temp , *_bak,".into();
        let opts = tool.options().unwrap();
        assert_eq!((opts.method, opts.sizes, opts.ignore), (Resample::Nearest, vec![256], vec!["temp".to_string(), "*_bak".into()]));
    }

    #[test]
    fn resizer_run_writes_per_size_output() {
        let dir = tempfile::tempdir().unwrap();
        write_dds(&dir.path().join("in/t.dds"), 32, 32);
        let mut tool = DdsResizerTool::new();
        tool.src_dir = dir.path().join("in").display().to_string();
        tool.out_dir = dir.path().join("out").display().to_string();
        tool.sizes_csv = "16,64".into();
        tool.start();
        tool.batch.wait();
        assert!(tool.batch.error.is_empty(), "{}", tool.batch.error);
        assert!(tool.batch.result.starts_with("Done: 2 processed, 0 failed\nOutput: "));
        assert_eq!(directxtex_native::read_dds_probe(&dir.path().join("out/16/t.dds")).unwrap().width, 16);
        assert!(dir.path().join("out/64/t.dds").is_file());
    }
}
