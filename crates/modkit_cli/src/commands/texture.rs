//! `modkit texture`: `inspect` reads DDS metadata through
//! directxtex_native. `recolor` keeps a float32/float64 mix and uint8 truncation in its arithmetic.

use super::GroupArgs;
use super::archive::{check_choice, check_existing, parse, parse_float, parse_int, resolve};
use super::data::route;
use crate::error::{CliError, is_json_format};
use crate::output::{Ctx, output};
use crate::pyjson::float_repr;
use clap::{Parser, Subcommand};
use directxtex_native::dds_io::save_dds_rgba;
use directxtex_native::{read_dds_rgba_image, texdiag_info_bytes};
use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::{Map, Value, json};
use std::io::Cursor;
use std::path::Path;

const RECOLOR_FORMATS: [&str; 5] = ["diffuse", "emissive", "normal", "grayscale", "raw"];

#[derive(Parser, Debug)]
#[command(
    name = "texture",
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct TextureCli {
    #[command(subcommand)]
    command: TextureCmd,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum TextureCmd {
    Inspect {
        path: String,
    },
    Recolor {
        #[command(subcommand)]
        command: RecolorCmd,
    },
    #[command(name = "pbr-to-fo4")]
    PbrToFo4(PbrSet),
}

#[derive(clap::Args, Debug)]
struct PbrSet {
    output_stem: String,
    #[arg(long = "base-color")]
    base_color: String,
    #[arg(long)]
    metallic: Option<String>,
    #[arg(long)]
    roughness: Option<String>,
    #[arg(long)]
    orm: Option<String>,
    #[arg(long)]
    mro: Option<String>,
    #[arg(long, default_value = "fo76")]
    specular_model: String,
    #[arg(long)]
    normal: Option<String>,
    #[arg(long = "normal-green")]
    normal_green: Option<String>,
    #[arg(long = "max-size")]
    max_size: Option<String>,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum RecolorCmd {
    #[command(name = "hue-shift")]
    HueShift {
        input_path: String,
        output_path: String,
        #[arg(long, allow_hyphen_values = true)]
        degrees: String,
        #[arg(long = "format", default_value = "diffuse")]
        fmt: String,
    },
    Tint {
        input_path: String,
        output_path: String,
        #[arg(long)]
        color: String,
        #[arg(long = "format", default_value = "diffuse")]
        fmt: String,
    },
    Colorize {
        input_path: String,
        output_path: String,
        #[arg(long)]
        color: String,
        #[arg(long = "format", default_value = "diffuse")]
        fmt: String,
    },
    Gradient {
        output_path: String,
        #[arg(long = "from")]
        color_from: String,
        #[arg(long = "to")]
        color_to: String,
        #[arg(long, default_value = "256")]
        width: String,
        #[arg(long, default_value = "16")]
        height: String,
        #[arg(long = "format", default_value = "diffuse")]
        fmt: String,
    },
    Analyze {
        input_path: String,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <TextureCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    if route("texture", &args.args)?.is_none() {
        return Ok(());
    }
    let cli = parse::<TextureCli>("texture", &args.args)?;
    match cli.command {
        TextureCmd::Inspect { path } => inspect(&path, ctx),
        TextureCmd::Recolor { command } => recolor(command, ctx),
        TextureCmd::PbrToFo4(set) => pbr_to_fo4(set, ctx),
    }
}

fn pbr_to_fo4(set: PbrSet, ctx: &Ctx) -> Result<(), CliError> {
    let output_stem = &set.output_stem;
    check_choice("'--specular-model'", &set.specular_model, &["fo76", "fo4"])?;
    let fo4 = set.specular_model == "fo4";
    let max_size = match set.max_size.as_deref() {
        Some(text) => u32::try_from(parse_int("'--max-size'", text)?)
            .ok()
            .filter(|size| *size > 0)
            .ok_or_else(|| CliError::bad_parameter("'--max-size'", "must be a positive integer."))?,
        None => u32::MAX,
    };
    let normal_green = match (&set.normal, &set.normal_green) {
        (Some(_), Some(green)) => {
            check_choice("'--normal-green'", green, &["opengl", "directx"])?;
            Some(green.as_str())
        }
        (Some(_), None) => {
            return Err(CliError::usage(
                "--normal needs --normal-green opengl (glTF/Blender/Substance OpenGL, +Y) or directx (-Y).",
            ));
        }
        (None, _) => None,
    };
    let base = load_rgba_f32("'--base-color'", &set.base_color)?;
    let (metallic, roughness, occlusion) = match (&set.orm, &set.mro, &set.metallic, &set.roughness) {
        (Some(orm), None, None, None) => {
            let orm = load_rgba_f32("'--orm'", orm)?;
            (channel_to_r(&orm, 2), channel_to_r(&orm, 1), fo4.then_some(orm))
        }
        (None, Some(mro), None, None) => {
            let mro = load_rgba_f32("'--mro'", mro)?;
            let roughness = channel_to_r(&mro, 1);
            let occlusion = fo4.then(|| channel_to_r(&mro, 2));
            (mro, roughness, occlusion)
        }
        (None, None, Some(metallic), Some(roughness)) => {
            (load_rgba_f32("'--metallic'", metallic)?, load_rgba_f32("'--roughness'", roughness)?, None)
        }
        _ => {
            return Err(CliError::usage(
                "Pass --metallic and --roughness, or one packed map: --orm (G roughness, B metallic) or --mro (R metallic, G roughness).",
            ));
        }
    };

    let converted = if fo4 {
        materials_native::texture_convert::fo4_shader_pbr_pixels(
            plane(&base), plane(&metallic), plane(&roughness), occlusion.as_ref().map(plane),
        )
    } else {
        materials_native::texture_convert::metal_roughness_to_fo4_pixels(
            &base.2,
            &metallic.2,
            &roughness.2,
            base.0 as usize,
            base.1 as usize,
            metallic.0 as usize,
            metallic.1 as usize,
            roughness.0 as usize,
            roughness.1 as usize,
            materials_native::texture_convert::TextureConversionParamsPayload::default().into(),
        )
    }
    .map_err(|err| CliError::failed(err.to_string()))?;

    let mut written = vec![
        write_fo4_dds(&format!("{output_stem}_d.dds"), base.0, base.1, &converted.diffuse, "BC7_UNORM", max_size)?,
        write_fo4_dds(&format!("{output_stem}_s.dds"), base.0, base.1, &converted.specgloss, "BC5_UNORM", max_size)?,
    ];
    if let (Some(path), Some(green)) = (&set.normal, normal_green) {
        let (width, height, rgba) = load_normal(path)?;
        let mut normal = materials_native::texture_convert::fo76_normalized_normal_to_fo4_pixels(
            &rgba,
            width as usize,
            height as usize,
        )
        .map_err(|err| CliError::failed(err.to_string()))?;
        // FO4 normals are DirectX (green -Y): vanilla `_n` only integrate to a height field that way.
        if green == "opengl" {
            normal.chunks_exact_mut(4).for_each(|px| px[1] = 1.0 - px[1]);
        }
        written.push(write_fo4_dds(&format!("{output_stem}_n.dds"), width, height, &normal, "BC5_UNORM", max_size)?);
    }
    output(json!({ "written": written }), ctx, None, false, &[])
}

type RgbaF32 = (u32, u32, Vec<f32>);

fn plane(image: &RgbaF32) -> (usize, usize, &[f32]) {
    (image.0 as usize, image.1 as usize, &image.2)
}

fn load_rgba_f32(hint: &str, raw: &str) -> Result<RgbaF32, CliError> {
    check_existing(hint, raw, true, false)?;
    let image = load_input(raw)?;
    let (width, height) = image.dimensions();
    Ok((width, height, image.into_raw().into_iter().map(|v| f32::from(v) / 255.0).collect()))
}

/// The PBR kernel samples R of each scalar map.
fn channel_to_r(image: &RgbaF32, channel: usize) -> RgbaF32 {
    let pixels = image.2.chunks_exact(4).flat_map(|px| [px[channel], 0.0, 0.0, 1.0]).collect();
    (image.0, image.1, pixels)
}

/// Signed BC5 (Starfield) decodes with its negative half clamped away; shift it to unsigned first.
fn load_normal(raw: &str) -> Result<RgbaF32, CliError> {
    check_existing("'--normal'", raw, true, false)?;
    let path = Path::new(raw);
    if is_dds(path)
        && directxtex_native::read_dds_probe(path).map_err(CliError::failed)?.dxgi_format
            == materials_native::bc5_snorm::DXGI_FORMAT_BC5_SNORM
    {
        let mut bytes = std::fs::read(path).map_err(CliError::io)?;
        if !materials_native::bc5_snorm::shift_bc5_snorm_dds(&mut bytes).map_err(|err| CliError::failed(err.to_string()))? {
            return Err(CliError::failed("unsupported signed BC5 DDS header"));
        }
        let image = directxtex_native::read_dds_rgba_image_bytes(&bytes).map_err(CliError::failed)?;
        return Ok((image.width, image.height, image.rgba.into_iter().map(|v| f32::from(v) / 255.0).collect()));
    }
    load_rgba_f32("'--normal'", raw)
}

/// BACUP's texture-engine writer: u8 rounding, box mip chain (top levels dropped down to `max_size`),
/// GPU BC7 with the CPU encoder as fallback.
fn write_fo4_dds(path: &str, width: u32, height: u32, rgba: &[f32], format: &str, max_size: u32) -> Result<Value, CliError> {
    let rgba_u8: Vec<u8> = rgba.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    let mut chain = directxtex_native::rgba8_box_mip_chain(width, height, &rgba_u8).map_err(CliError::failed)?;
    let oversized = chain.iter().take_while(|(w, h, _)| (*w).max(*h) > max_size).count();
    chain.drain(..oversized.min(chain.len() - 1));
    let (out_width, out_height, mips) = (chain[0].0, chain[0].1, chain.len());
    let gpu_bc7 = |chain: std::sync::Arc<directxtex_native::Rgba8MipChain>, srgb: bool| {
        let levels: Vec<(u32, u32, &[u8])> = chain.iter().map(|(w, h, px)| (*w, *h, px.as_slice())).collect();
        directxtex_native::compress_bc7_gpu_batch(&levels, srgb).map_err(Into::into)
    };
    let bytes = directxtex_native::encode_dds_from_owned_rgba8_chain(chain, format, true, Some(&gpu_bc7))
        .map_err(CliError::failed)?;
    if let Some(parent) = Path::new(path).parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    std::fs::write(path, bytes).map_err(CliError::io)?;
    Ok(json!({ "path": path, "format": format, "width": out_width, "height": out_height, "mip_levels": mips }))
}

fn inspect(raw: &str, ctx: &Ctx) -> Result<(), CliError> {
    check_existing("'PATH'", raw, true, false)?;
    let path = resolve(raw);
    let info = texdiag_info_bytes(&path).map_err(CliError::failed)?;
    let bytes = std::fs::metadata(&path).map_err(CliError::io)?.len();
    let srgb = info.format_name.to_uppercase().contains("SRGB");
    output(
        json!({
            "path": path.display().to_string(),
            "bytes": bytes,
            "width": info.width,
            "height": info.height,
            "depth": info.depth,
            "mip_levels": info.mip_levels,
            "array_size": info.array_size,
            "dxgi_format": info.format_bits,
            "format": info.format_name,
            "dimension": info.dimension,
            "alpha_mode": info.alpha_mode,
            "is_cubemap": info.is_cubemap,
            "is_compressed": info.is_compressed,
            "has_alpha": info.has_alpha,
            "is_dx10": info.is_dx10,
            "is_xbox": info.is_xbox,
            "is_power_of_two": info.is_power_of_two,
            "bits_per_pixel": info.bits_per_pixel,
            "bits_per_color": info.bits_per_color,
            "image_count": info.image_count,
            "file_size": info.file_size,
            "srgb": srgb,
        }),
        ctx,
        None,
        false,
        &[],
    )
}

fn recolor(command: RecolorCmd, ctx: &Ctx) -> Result<(), CliError> {
    match command {
        RecolorCmd::HueShift {
            input_path,
            output_path,
            degrees,
            fmt,
        } => {
            let degrees = parse_float("'--degrees'", &degrees)?;
            check_format(&fmt)?;
            let img = load_input(&input_path)?;
            save_output(&hue_shift(&img, degrees), &output_path, &fmt)?;
            println!("Hue shifted by {}\u{b0} -> {output_path}", float_repr(degrees));
            Ok(())
        }
        RecolorCmd::Tint {
            input_path,
            output_path,
            color: color_typed,
            fmt,
        } => {
            let color = parse_color(&color_typed)?;
            check_format(&fmt)?;
            let img = load_input(&input_path)?;
            save_output(&tint(&img, color), &output_path, &fmt)?;
            println!("Tinted with {color_typed} -> {output_path}");
            Ok(())
        }
        RecolorCmd::Colorize {
            input_path,
            output_path,
            color: color_typed,
            fmt,
        } => {
            let color = parse_color(&color_typed)?;
            check_format(&fmt)?;
            let img = load_input(&input_path)?;
            save_output(&colorize(&img, color), &output_path, &fmt)?;
            println!("Colorized to {color_typed} -> {output_path}");
            Ok(())
        }
        RecolorCmd::Gradient {
            output_path,
            color_from,
            color_to,
            width,
            height,
            fmt,
        } => {
            let from = parse_color(&color_from)?;
            let to = parse_color(&color_to)?;
            let width = u32::try_from(parse_int("'--width'", &width)?)
                .map_err(|_| CliError::failed("negative dimensions are not allowed"))?;
            let height = u32::try_from(parse_int("'--height'", &height)?)
                .map_err(|_| CliError::failed("negative dimensions are not allowed"))?;
            check_format(&fmt)?;
            save_output(&gradient(from, to, width, height)?, &output_path, &fmt)?;
            println!(
                "Gradient {} -> {} saved to {output_path}",
                tuple_text(&from),
                tuple_text(&to)
            );
            Ok(())
        }
        RecolorCmd::Analyze { input_path } => {
            check_existing("'INPUT_PATH'", &input_path, true, true)?;
            let img = load_input(&input_path)?;
            let mut json_ctx = ctx.clone();
            if !is_json_format(&json_ctx.fmt) {
                json_ctx.fmt = "json".into();
            }
            output(analyze(&img), &json_ctx, None, false, &[])
        }
    }
}

fn check_format(fmt: &str) -> Result<(), CliError> {
    check_choice("'--format'", fmt, &RECOLOR_FORMATS)
}

/// `load_input`: DDS through directxtex_native, anything else through the image decoders.
fn load_input(input_path: &str) -> Result<RgbaImage, CliError> {
    let path = Path::new(input_path);
    if is_dds(path) {
        let dds = read_dds_rgba_image(path).map_err(CliError::failed)?;
        return RgbaImage::from_raw(dds.width, dds.height, dds.rgba)
            .ok_or_else(|| CliError::failed("DDS pixel buffer does not match its size"));
    }
    image::open(path)
        .map(|img| img.to_rgba8())
        .map_err(|err| CliError::failed(err.to_string()))
}

/// `save_output` + `png_to_dds`: raw writes PNG bytes (a `.dds` name becomes `.png`), other formats
/// write BC-compressed DDS, and any other extension is saved by its image format.
fn save_output(img: &RgbaImage, output_path: &str, fmt: &str) -> Result<(), CliError> {
    let path = Path::new(output_path);
    if fmt == "raw" {
        let target = if is_dds(path) {
            path.with_extension("png")
        } else {
            path.to_path_buf()
        };
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|err| CliError::failed(err.to_string()))?;
        return std::fs::write(&target, png).map_err(CliError::io);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    if is_dds(path) {
        let format = match fmt {
            "normal" => "BC5_UNORM",
            "grayscale" => "BC4_UNORM",
            _ => "BC7_UNORM",
        };
        return save_dds_rgba(
            path,
            img.width(),
            img.height(),
            img.as_raw(),
            format,
            false,
            false,
            true,
        )
        .map_err(CliError::failed);
    }
    img.save(path).map_err(|err| CliError::failed(err.to_string()))
}

fn is_dds(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dds"))
}

/// `parse_color`: `R,G,B` or `#RRGGBB`.
fn parse_color(text: &str) -> Result<(u8, u8, u8), CliError> {
    let s = text.trim();
    let bad = || CliError::failed(format!("Color must be R,G,B or #RRGGBB, got: {s}"));
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).map_err(|_| bad());
        return Ok((channel(0..2)?, channel(2..4)?, channel(4..6)?));
    }
    let parts: Vec<i64> = s
        .split(',')
        .map(|p| p.trim().parse::<i64>().map_err(|_| bad()))
        .collect::<Result<_, _>>()?;
    match parts.as_slice() {
        [r, g, b] => {
            let channel = |v: &i64| u8::try_from(*v).map_err(|_| bad());
            Ok((channel(r)?, channel(g)?, channel(b)?))
        }
        _ => Err(bad()),
    }
}

fn tuple_text(color: &(u8, u8, u8)) -> String {
    format!("({}, {}, {})", color.0, color.1, color.2)
}

fn to_u8(x: f32) -> u8 {
    (x * 255.0).clamp(0.0, 255.0) as u8
}

/// Applies `f` to each pixel's RGB in [0, 1]; alpha is kept.
fn map_rgb(img: &RgbaImage, f: impl Fn(f32, f32, f32) -> [f32; 3]) -> RgbaImage {
    let mut out = img.clone();
    for px in out.pixels_mut() {
        let [r, g, b] = f(px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
        px[0] = to_u8(r);
        px[1] = to_u8(g);
        px[2] = to_u8(b);
    }
    out
}

/// Hue in [0, 1), saturation, value.
fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let maxc = r.max(g).max(b);
    let diff = maxc - r.min(g).min(b);
    let mut h = 0.0f32;
    if diff > 0.0 {
        h = if maxc == r {
            ((g - b) / diff).rem_euclid(6.0)
        } else if maxc == g {
            (b - r) / diff + 2.0
        } else {
            (r - g) / diff + 4.0
        };
    }
    let s = if maxc > 0.0 { diff / maxc } else { 0.0 };
    (h / 6.0, s, maxc)
}

/// Sector table; the fractional part is float64 because numpy promotes it there.
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let scaled = h * 6.0;
    let i = scaled as i32;
    let f = f64::from(scaled) - f64::from(i);
    let p = v * (1.0 - s);
    let q = (f64::from(v) * (1.0 - f * f64::from(s))) as f32;
    let t = (f64::from(v) * (1.0 - (1.0 - f) * f64::from(s))) as f32;
    match i.rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// Python `colorsys.rgb_to_hsv` (float64).
fn colorsys_rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let maxc = r.max(g).max(b);
    let minc = r.min(g).min(b);
    if minc == maxc {
        return (0.0, 0.0, maxc);
    }
    let range = maxc - minc;
    let (rc, gc, bc) = ((maxc - r) / range, (maxc - g) / range, (maxc - b) / range);
    let h = if r == maxc {
        bc - gc
    } else if g == maxc {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    ((h / 6.0).rem_euclid(1.0), range / maxc, maxc)
}

fn hue_shift(img: &RgbaImage, degrees: f64) -> RgbaImage {
    let shift = (degrees / 360.0) as f32;
    map_rgb(img, |r, g, b| {
        let (h, s, v) = rgb_to_hsv(r, g, b);
        hsv_to_rgb((h + shift).rem_euclid(1.0), s, v)
    })
}

fn tint(img: &RgbaImage, color: (u8, u8, u8)) -> RgbaImage {
    let factors = [color.0, color.1, color.2].map(|c| (f64::from(c) / 255.0) as f32);
    let mut out = img.clone();
    for px in out.pixels_mut().filter(|px| px[3] > 0) {
        for (channel, factor) in px.0[..3].iter_mut().zip(factors) {
            *channel = (f32::from(*channel) * factor).clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn colorize(img: &RgbaImage, color: (u8, u8, u8)) -> RgbaImage {
    let (hue, sat, _) = colorsys_rgb_to_hsv(
        f64::from(color.0) / 255.0,
        f64::from(color.1) / 255.0,
        f64::from(color.2) / 255.0,
    );
    let (hue, sat) = (hue as f32, sat as f32);
    map_rgb(img, |r, g, b| {
        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
        hsv_to_rgb(hue, sat, lum)
    })
}

fn gradient(from: (u8, u8, u8), to: (u8, u8, u8), width: u32, height: u32) -> Result<RgbaImage, CliError> {
    if width == 1 {
        return Err(CliError::failed("division by zero"));
    }
    let mut img = RgbaImage::new(width, height);
    for x in 0..width {
        let t = f64::from(x) / f64::from(width - 1);
        let mix = |a: u8, b: u8| (f64::from(a) * (1.0 - t) + f64::from(b) * t) as u8;
        let px = Rgba([mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2), 255]);
        for y in 0..height {
            img.put_pixel(x, y, px);
        }
    }
    Ok(img)
}

/// `analyze`: dominant colors and hue distribution over pixels with alpha above 10.
fn analyze(img: &RgbaImage) -> Value {
    let visible: Vec<[f64; 3]> = img
        .pixels()
        .filter(|px| px[3] > 10)
        .map(|px| [f64::from(px[0]), f64::from(px[1]), f64::from(px[2])])
        .collect();
    if visible.is_empty() {
        return json!({"error": "All pixels are transparent"});
    }
    let n = visible.len() as f64;
    let avg_color: Vec<i64> = (0..3)
        .map(|c| (visible.iter().map(|p| p[c]).sum::<f64>() / n) as i64)
        .collect();

    let mut sat_hues = Vec::new();
    let mut sat_diffs = Vec::new();
    let mut max_values = Vec::with_capacity(visible.len());
    let mut gray = 0usize;
    for [r, g, b] in &visible {
        let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
        let maxc = r.max(g).max(b);
        let diff = maxc - r.min(g).min(b);
        max_values.push(maxc);
        if diff <= 0.05 {
            gray += 1;
            continue;
        }
        sat_diffs.push(diff);
        let hue = if maxc == r {
            ((g - b) / diff).rem_euclid(6.0) * 60.0
        } else if maxc == g {
            ((b - r) / diff + 2.0) * 60.0
        } else {
            ((r - g) / diff + 4.0) * 60.0
        };
        sat_hues.push(hue);
    }

    let hue_ranges = [
        ("Red", 0.0, 22.5),
        ("Orange", 22.5, 45.0),
        ("Yellow", 45.0, 75.0),
        ("Green", 75.0, 165.0),
        ("Cyan", 165.0, 195.0),
        ("Blue", 195.0, 265.0),
        ("Purple", 265.0, 325.0),
        ("Magenta", 325.0, 360.0),
    ];
    let total_sat = sat_hues.len().max(1) as f64;
    let mut distribution = Map::new();
    for (name, lo, hi) in hue_ranges {
        let count = sat_hues.iter().filter(|h| **h >= lo && **h < hi).count() as f64;
        let pct = count / total_sat * 100.0;
        if pct > 1.0 {
            distribution.insert(name.into(), json!(format!("{pct:.0}%")));
        }
    }

    let mean = |values: &[f64]| {
        if values.is_empty() {
            0.0
        } else {
            values.iter().sum::<f64>() / values.len() as f64
        }
    };
    let gray_pct = gray as f64 / n * 100.0;
    let suggestion = if gray_pct > 60.0 {
        "Use 'tint' (gray base)"
    } else {
        "Use 'hue-shift' or 'colorize' (colored base)"
    };
    json!({
        "dimensions": format!("{}x{}", img.width(), img.height()),
        "avg_color_rgb": avg_color,
        "avg_saturation": format!("{:.2}", mean(&sat_diffs)),
        "avg_brightness": format!("{:.2}", mean(&max_values)),
        "gray_pixels": format!("{gray_pct:.0}%"),
        "hue_distribution": distribution,
        "suggestion": suggestion,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbr_to_fo4_reads_orm_flips_opengl_green_and_drops_mips_to_max_size() {
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, rgba: [u8; 4]| {
            let path = dir.path().join(name);
            RgbaImage::from_pixel(16, 16, Rgba(rgba)).save(&path).unwrap();
            path.display().to_string()
        };
        let stem = dir.path().join("out/bike").display().to_string();
        let set = PbrSet {
            output_stem: stem.clone(),
            base_color: png("base.png", [128, 128, 128, 255]),
            metallic: None,
            roughness: None,
            // R unused, G roughness 0.2, B fully metallic.
            orm: Some(png("orm.png", [0, 51, 255, 255])),
            mro: None,
            specular_model: "fo76".into(),
            normal: Some(png("normal.png", [128, 64, 255, 255])),
            normal_green: Some("opengl".into()),
            max_size: Some("4".into()),
        };
        let ctx = Ctx {
            game: "fo4".into(),
            game_explicit: false,
            fmt: "json".into(),
            db_dir: dir.path().into(),
            report: Default::default(),
        };
        pbr_to_fo4(set, &ctx).unwrap();

        for (suffix, format) in [("d", "BC7_UNORM"), ("s", "BC5_UNORM"), ("n", "BC5_UNORM")] {
            let info = texdiag_info_bytes(Path::new(&format!("{stem}_{suffix}.dds"))).unwrap();
            assert_eq!((info.width, info.height, info.mip_levels), (4, 4, 3), "_{suffix}");
            assert_eq!(info.format_name, format, "_{suffix}");
        }
        let texel = |suffix: &str| {
            let image = read_dds_rgba_image(Path::new(&format!("{stem}_{suffix}.dds"))).unwrap();
            [0, 1, 2].map(|channel| i32::from(image.rgba[channel]))
        };
        let near = |actual: i32, expected: i32| (actual - expected).abs() <= 2;
        // Metal `_d` = 0.33 x linear F0 (0.216), sRGB-encoded: 75, not the base grey 128.
        assert!(texel("d").iter().all(|c| near(*c, 75)), "_d {:?}", texel("d"));
        // `_s` = fitted metal mask 0.530, gloss 0.8.
        let s = texel("s");
        assert!(near(s[0], 135) && near(s[1], 204), "_s {s:?}");
        let n = texel("n");
        assert!(near(n[0], 128) && near(n[1], 191), "_n {n:?}");
    }

    #[test]
    fn pbr_to_fo4_shader_uses_occlusion_from_either_packing() {
        let dir = tempfile::tempdir().unwrap();
        let stem = dir.path().join("test").display().to_string();
        let path = dir.path().join("map.png").display().to_string();
        let ctx = Ctx {
            game: "fo4".into(),
            game_explicit: false,
            fmt: "json".into(),
            db_dir: dir.path().into(),
            report: Default::default(),
        };
        let convert = |flag: &str, map: [u8; 4]| {
            RgbaImage::from_pixel(4, 4, Rgba(map)).save(&path).unwrap();
            let cli = TextureCli::try_parse_from([
                "texture", "pbr-to-fo4", &stem, "--base-color", &path, flag, &path,
                "--specular-model", "fo4",
            ]).unwrap();
            let TextureCmd::PbrToFo4(set) = cli.command else { unreachable!() };
            pbr_to_fo4(set, &ctx).unwrap();
            let image = read_dds_rgba_image(Path::new(&format!("{stem}_s.dds"))).unwrap();
            [image.rgba[0], image.rgba[1]]
        };
        let exposed = convert("--orm", [255, 128, 0, 255]);
        assert_eq!(exposed, convert("--mro", [0, 128, 255, 255]));
        let recess = convert("--orm", [0, 128, 0, 255]);
        assert!(exposed[0] > recess[0] && (97..=101).contains(&exposed[1]));
        assert_eq!(exposed[1], recess[1]);
    }
}
