use std::path::Path;

use image::{DynamicImage, GrayImage, RgbaImage, imageops::FilterType};
use ndarray::{Array2, Array3};

/// `creation_lib.dds.load_image(path) or Image.open(path)`, converted to RGBA.
pub fn load_rgba(path: &Path) -> anyhow::Result<Array3<u8>> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dds")) {
        let img = directxtex_native::read_dds_rgba_image(path).map_err(anyhow::Error::msg)?;
        return Ok(Array3::from_shape_vec((img.height as usize, img.width as usize, 4), img.rgba)?);
    }
    Ok(from_rgba_image(image::open(path)?.to_rgba8()))
}

/// `Image.open(path).convert("L")`: Pillow's integer ITU-R 601 luma, alpha ignored.
pub fn load_luma(path: &Path) -> anyhow::Result<Array2<u8>> {
    let img = image::open(path)?;
    if let DynamicImage::ImageLuma8(grey) = img {
        let (w, h) = grey.dimensions();
        return Ok(Array2::from_shape_vec((h as usize, w as usize), grey.into_raw())?);
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let luma = rgba
        .pixels()
        .map(|p| ((u32::from(p[0]) * 19595 + u32::from(p[1]) * 38470 + u32::from(p[2]) * 7471 + 0x8000) >> 16) as u8)
        .collect();
    Ok(Array2::from_shape_vec((h as usize, w as usize), luma)?)
}

pub fn from_rgba_image(img: RgbaImage) -> Array3<u8> {
    let (w, h) = img.dimensions();
    Array3::from_shape_vec((h as usize, w as usize, 4), img.into_raw()).expect("RGBA buffer matches its size")
}

pub fn to_rgba_image(arr: &Array3<u8>) -> RgbaImage {
    let (h, w, _) = arr.dim();
    RgbaImage::from_raw(w as u32, h as u32, arr.iter().copied().collect()).expect("(H, W, 4) array")
}

pub fn grey_to_rgba(remap: &Array2<u8>) -> RgbaImage {
    let (h, w) = remap.dim();
    RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let v = remap[[y as usize, x as usize]];
        image::Rgba([v, v, v, 255])
    })
}

pub fn to_gray_image(remap: &Array2<u8>) -> GrayImage {
    let (h, w) = remap.dim();
    GrayImage::from_raw(w as u32, h as u32, remap.iter().copied().collect()).expect("(H, W) array")
}

pub fn resize_grey_nearest(remap: &Array2<u8>, width: u32, height: u32) -> Array2<u8> {
    let img = image::imageops::resize(&to_gray_image(remap), width, height, FilterType::Nearest);
    Array2::from_shape_vec((height as usize, width as usize), img.into_raw()).expect("resized grey")
}

/// Pillow `thumbnail(size)`: shrink to fit, keeping the aspect ratio; never enlarges.
pub fn thumbnail_size(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let scale = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h));
    (((f64::from(w) * scale).round() as u32).max(1), ((f64::from(h) * scale).round() as u32).max(1))
}

/// Integer nearest upscale so the image reaches at least `min_w` x `min_h` (`_upload_scaled_texture`).
pub fn scaled_up(rgba: &Array3<u8>, min_w: usize, min_h: usize) -> RgbaImage {
    let (h, w, _) = rgba.dim();
    let scale = (min_w / w.max(1)).max(1).max((min_h / h.max(1)).max(1)) as u32;
    let img = to_rgba_image(rgba);
    image::imageops::resize(&img, w as u32 * scale, h as u32 * scale, FilterType::Nearest)
}

/// Scales a strip up `max(1, 128 // width)` times (gradient previews).
pub fn scaled_strip(rgba: &Array3<u8>) -> RgbaImage {
    let (h, w, _) = rgba.dim();
    let scale = (128 / w.max(1)).max(1) as u32;
    image::imageops::resize(&to_rgba_image(rgba), w as u32 * scale, h as u32 * scale, FilterType::Nearest)
}

/// Looks up each remap value in one gradient row: column `round(v / 255 * max_col)`.
pub fn apply_row(gradient: &Array3<u8>, row: usize, remap: &Array2<u8>) -> RgbaImage {
    let max_col = gradient.dim().1 - 1;
    let (h, w) = remap.dim();
    RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let v = f32::from(remap[[y as usize, x as usize]]) / 255.0 * max_col as f32;
        let col = (v.round_ties_even() as usize).min(max_col);
        image::Rgba([0, 1, 2, 3].map(|c| gradient[[row, col, c]]))
    })
}

/// Drops the first matching suffix (`_save`'s naming rule).
pub fn strip_suffix<'a>(name: &'a str, suffixes: &[&str]) -> &'a str {
    suffixes.iter().find_map(|s| name.strip_suffix(s)).unwrap_or(name)
}

pub fn file_stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
