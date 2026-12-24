//! CPU previews, selected-asset geometry and artwork import on a worker thread: no GPU context, source mutation or AS3 execution.

use std::path::Path;

use image::{RgbaImage, imageops};
use sha2::{Digest, Sha256};
use swf_native::container::{Signature, assemble};
use swf_native::library_assets::{decode_geometry, encoded_geometry, validate_geometry};
use swf_native::project::merge_shapes;
use swf_native::shapes::ShapeDef;
use swf_native::svg_io::svg_to_shapes;
use swf_native::tags::{DefineShapeTag, SHAPE_TAG_FOR_VERSION, symbol_class_bytes};
use swf_native::trace::{TraceSettings, trace_image_file};
use swf_native::types::{BitWriter, Rect};

use super::catalog::{Asset, Entry, payload};
use crate::document::atomic_write;
use crate::movie::{Movie, MovieTag};

const PREVIEW_VERSION: &str = "native-vector-preview-4";
const IMPORT_LIMIT: u64 = 64 * 1024 * 1024;
const PREVIEW_SYMBOL: &str = "B21_LibraryPreview";

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Decoded shape, canonical geometry JSON, recovery warning and preview digest.
pub fn canonical_asset(asset: &Asset) -> Result<(ShapeDef, Vec<u8>, String, String), String> {
    let (blob, svg) = payload(asset)?;
    let (shape, warning) = decode_geometry(&blob, &svg)?;
    let canonical = encoded_geometry(&shape)?.to_json().into_bytes();
    let digest = sha256_hex(&[PREVIEW_VERSION.as_bytes(), &blob, svg.as_bytes()].concat());
    Ok((shape, canonical, warning, digest))
}

/// A one-shape movie exporting the shape as `B21_LibraryPreview`.
fn preview_movie(shape: &ShapeDef, size: u32) -> Result<Vec<u8>, String> {
    let mut shape = shape.clone();
    shape.shape_id = 1;
    let code = *SHAPE_TAG_FOR_VERSION.get(shape.shape_version as usize).filter(|&&c| c != 0).ok_or("unsupported shape version")?;
    let mut w = BitWriter::new();
    let twips = i64::from(size) * 20;
    Rect { xmin: 0, xmax: twips, ymin: 0, ymax: twips }.write(&mut w);
    w.align();
    w.write_ui16(24 << 8);
    w.write_ui16(1);
    let mut body = w.into_bytes();
    let tags = [
        (code, DefineShapeTag { shape, tag_id: code }.to_bytes()?),
        (76, symbol_class_bytes(&[(1, PREVIEW_SYMBOL.to_string())])),
        (1, Vec::new()),
        (0, Vec::new()),
    ];
    for (code, payload) in tags {
        body.extend_from_slice(&MovieTag::new(code, &payload)?.encoded);
    }
    assemble(Signature::Uncompressed, 10, &body)
}

fn render_tile(shape: &ShapeDef, size: u32) -> Result<RgbaImage, String> {
    let w = ((shape.bounds[2] - shape.bounds[0]) as f64 / 20.0).max(1.0);
    let h = ((shape.bounds[3] - shape.bounds[1]) as f64 / 20.0).max(1.0);
    let inner = f64::from(size.saturating_sub(8).max(1));
    let png = swf_native::render_symbol_png(&preview_movie(shape, size)?, PREVIEW_SYMBOL, 1, (inner / w).min(inner / h) as f32)?;
    let mut image = image::load_from_memory_with_format(&png, image::ImageFormat::Png).map_err(|e| e.to_string())?.to_rgba8();
    let limit = size.saturating_sub(8).max(1);
    if image.width() > limit || image.height() > limit {
        let scale = (f64::from(limit) / f64::from(image.width())).min(f64::from(limit) / f64::from(image.height()));
        let (tw, th) = (((f64::from(image.width()) * scale).round() as u32).max(1), ((f64::from(image.height()) * scale).round() as u32).max(1));
        image = imageops::resize(&image, tw, th, imageops::FilterType::Lanczos3);
    }
    let mut tile = RgbaImage::new(size, size);
    imageops::overlay(&mut tile, &image, i64::from((size - image.width()) / 2), i64::from((size - image.height()) / 2));
    Ok(tile)
}

/// RGBA tile pixels, warning, and whether the PNG disk cache supplied them.
pub fn preview(asset: &Asset, size: u32, cache_dir: &Path) -> Result<(Vec<u8>, String, bool), String> {
    let (shape, _, mut warning, digest) = canonical_asset(asset)?;
    let path = cache_dir.join(format!("{}.png", sha256_hex(format!("{digest}:{size}").as_bytes())));
    if path.is_file() {
        let cached = std::fs::read(&path)
            .ok()
            .and_then(|b| image::load_from_memory_with_format(&b, image::ImageFormat::Png).ok())
            .filter(|i| i.width() == size && i.height() == size && i.color() == image::ColorType::Rgba8);
        match cached {
            Some(image) => return Ok((image.into_rgba8().into_raw(), warning, true)),
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    let tile = render_tile(&shape, size)?;
    let mut png = Vec::new();
    let saved = tile
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())
        .and_then(|_| std::fs::create_dir_all(cache_dir).map_err(|e| e.to_string()))
        .and_then(|_| atomic_write(&path, &png).map_err(|e| e.to_string()));
    if saved.is_err() {
        warning = format!("{warning} Preview disk cache is unavailable.").trim().to_string();
    }
    Ok((tile.into_raw(), warning, false))
}

const FLAT_SVG: &str = "SVG library import supports flat filled paths/rectangles/circles/ellipses. Expand transforms, strokes, CSS, text and paints to filled paths first.";

fn check_flat_svg(svg: &str) -> Result<(), String> {
    let document = roxmltree::Document::parse(svg).map_err(|e| e.to_string())?;
    for element in document.descendants().filter(|n| n.is_element()) {
        let kind = element.tag_name().name();
        let attr = |a: &str| element.attribute(a).filter(|v| !v.is_empty());
        let fill = element.attribute("fill").unwrap_or("white");
        let unsupported = !["svg", "g", "path", "rect", "circle", "ellipse", "title", "desc"].contains(&kind)
            || ["transform", "style", "class", "clip-path", "mask", "filter"].iter().any(|a| attr(a).is_some())
            || element.attribute("stroke").unwrap_or("none") != "none"
            || (!["none", "white", "black"].contains(&fill) && !fill.starts_with('#'))
            || (kind == "g" && ["fill", "opacity", "fill-opacity"].iter().any(|a| attr(a).is_some()));
        if unsupported {
            return Err(FLAT_SVG.into());
        }
    }
    Ok(())
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Copied library entries from an SVG, raster or SWF file, plus per-definition errors.
pub fn import_file(path: &Path, threshold: u8) -> Result<(Vec<Entry>, Vec<String>), String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > IMPORT_LIMIT {
        return Err("Library import supports files up to 64 MB".into());
    }
    let (mut entries, mut errors, mut total_bytes) = (Vec::new(), Vec::new(), 0usize);
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if extension == "swf" {
        let too_big = || "Copied vector geometry exceeds the 64 MB import limit".to_string();
        for tag in Movie::new(&std::fs::read(path).map_err(|e| e.to_string())?)?.tags {
            if ![2, 22, 32, 83].contains(&tag.code) {
                continue;
            }
            let result = (|| -> Result<(), String> {
                let shape = DefineShapeTag::parse(&tag.payload, tag.code)?.shape;
                validate_geometry(&shape)?;
                let geometry = encoded_geometry(&shape)?.to_json().into_bytes();
                total_bytes += geometry.len();
                if total_bytes as u64 > IMPORT_LIMIT {
                    return Err(too_big());
                }
                entries.push((format!("{} #{}", stem(path), shape.shape_id), geometry, name(path), "Imported".into()));
                Ok(())
            })();
            if let Err(e) = result {
                errors.push(format!("Character {}: {e}", tag.character_id().map_or("None".into(), |c| c.to_string())));
            }
            if total_bytes as u64 > IMPORT_LIMIT {
                return Err(too_big());
            }
            if entries.len() > 4096 {
                return Err("Import supports up to 4096 vector definitions per file".into());
            }
        }
    } else {
        let shapes = if extension == "svg" {
            let svg = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let svg = svg.trim_start_matches('\u{feff}');
            check_flat_svg(svg)?;
            svg_to_shapes(svg)?
        } else {
            trace_image_file(path, &TraceSettings { threshold, ..TraceSettings::default() })?
        };
        if !shapes.is_empty() {
            let shape = merge_shapes(&shapes, 1);
            validate_geometry(&shape)?;
            entries.push((stem(path), encoded_geometry(&shape)?.to_json().into_bytes(), name(path), "Imported".into()));
        }
    }
    if entries.is_empty() {
        let first: Vec<&str> = errors.iter().take(3).map(String::as_str).collect();
        return Err(format!("No supported vector geometry found. {}", first.join("; ")));
    }
    Ok((entries, errors))
}
