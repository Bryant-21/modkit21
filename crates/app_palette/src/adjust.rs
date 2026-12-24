//! Port of `PaletteApp._adjust_palette_row_hsv`: float32 arrays with float64 `colorsys` per pixel.
use ndarray::Array3;

pub const OVERLAY_MODES: [&str; 6] = ["Normal", "Color", "Overlay", "Multiply", "Screen", "Soft Light"];

#[derive(Debug, Clone, PartialEq)]
pub struct AdjustParams {
    pub hue_shift: f32,
    pub sat_scale: f32,
    pub vibrance: f32,
    pub val_scale: f32,
    pub temperature: f32,
    pub tint: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub luminosity: f32,
    pub exposure: f32,
    pub gamma: f32,
    pub input_black: i32,
    pub input_white: i32,
    pub output_black: i32,
    pub output_white: i32,
    pub overlay_strength: f32,
    pub overlay_color: [f32; 3],
    pub overlay_mode: usize,
}

impl Default for AdjustParams {
    fn default() -> Self {
        Self {
            hue_shift: 0.0,
            sat_scale: 1.0,
            vibrance: 0.0,
            val_scale: 1.0,
            temperature: 0.0,
            tint: 0.0,
            brightness: 0.0,
            contrast: 1.0,
            luminosity: 0.0,
            exposure: 0.0,
            gamma: 1.0,
            input_black: 0,
            input_white: 255,
            output_black: 0,
            output_white: 255,
            overlay_strength: 0.0,
            overlay_color: [255.0; 3],
            overlay_mode: 0,
        }
    }
}

/// Adjusts every column but the first (column 0 is the palette's reserved slot) of an `(H, W, 4)` row.
pub fn adjust_row(rgba: &Array3<u8>, p: &AdjustParams) -> Array3<u8> {
    let mut adjusted = rgba.clone();
    let (h, w, _) = rgba.dim();
    let hue_delta = f64::from(p.hue_shift) / 360.0;
    for y in 0..h {
        for x in 1..w {
            let mut c = [0f32; 3];
            for (i, v) in c.iter_mut().enumerate() {
                *v = f32::from(rgba[[y, x, i]]) / 255.0;
            }
            let (hh, s, v) = rgb_to_hsv(c.map(f64::from));
            let hh = (hh + hue_delta).rem_euclid(1.0);
            let mut s = (s * f64::from(p.sat_scale)).clamp(0.0, 1.0);
            let vib = f64::from(p.vibrance);
            s = if p.vibrance >= 0.0 { s + (1.0 - s) * vib } else { s * (1.0 + vib) };
            let v = (v * f64::from(p.val_scale)).clamp(0.0, 1.0);
            let mut c = hsv_to_rgb(hh, s, v).map(|x| x as f32);
            c = temperature_tint(c, p);
            c = luminosity(c, p);
            let exposure = 2f64.powf(f64::from(p.exposure)) as f32;
            c = c.map(|x| (x * exposure).clamp(0.0, 1.0));
            let brightness = (f64::from(p.brightness) / 255.0) as f32;
            c = c.map(|x| (x + brightness).clamp(0.0, 1.0));
            c = c.map(|x| ((x - 0.5) * p.contrast + 0.5).clamp(0.0, 1.0));
            let inv_gamma = (1.0 / f64::from(p.gamma).max(0.1)) as f32;
            c = c.map(|x| x.clamp(0.0, 1.0).powf(inv_gamma));
            c = levels(c, p);
            c = overlay(c, p);
            for (i, v) in c.iter().enumerate() {
                adjusted[[y, x, i]] = (v * 255.0).round_ties_even().clamp(0.0, 255.0) as u8;
            }
        }
    }
    adjusted
}

fn temperature_tint(c: [f32; 3], p: &AdjustParams) -> [f32; 3] {
    if p.temperature.abs() < 0.001 && p.tint.abs() < 0.001 {
        return c;
    }
    let temp = f64::from(p.temperature) / 100.0 * 0.18;
    let tint = f64::from(p.tint) / 100.0 * 0.18;
    let shift = [(temp + tint) as f32, (-tint) as f32, (-temp + tint) as f32];
    [0, 1, 2].map(|i| (c[i] + shift[i]).clamp(0.0, 1.0))
}

fn luminosity(c: [f32; 3], p: &AdjustParams) -> [f32; 3] {
    if p.luminosity.abs() < 0.001 {
        return c;
    }
    let (h, l, s) = rgb_to_hls(c.map(f64::from));
    let l = (l + f64::from(p.luminosity) / 100.0).clamp(0.0, 1.0);
    hls_to_rgb(h, l, s).map(|x| x as f32)
}

fn levels(c: [f32; 3], p: &AdjustParams) -> [f32; 3] {
    let in_black = f64::from(p.input_black) / 255.0;
    let in_white = f64::from(p.input_white) / 255.0;
    let out_black = f64::from(p.output_black) / 255.0;
    let out_white = f64::from(p.output_white) / 255.0;
    let span = 0.001f64.max(in_white - in_black) as f32;
    let out_span = (out_white - out_black) as f32;
    c.map(|x| out_black as f32 + ((x - in_black as f32) / span).clamp(0.0, 1.0) * out_span)
}

fn overlay(c: [f32; 3], p: &AdjustParams) -> [f32; 3] {
    let strength = p.overlay_strength;
    if strength <= 0.001 {
        return c;
    }
    let o = p.overlay_color.map(|v| v.clamp(0.0, 255.0) / 255.0);
    let blended = match p.overlay_mode {
        1 => {
            let (oh, _, os) = rgb_to_hls(o.map(f64::from));
            let (_, base_l, _) = rgb_to_hls(c.map(f64::from));
            hls_to_rgb(oh, base_l, os).map(|x| x as f32)
        }
        2 => [0, 1, 2].map(|i| {
            if c[i] < 0.5 { 2.0 * c[i] * o[i] } else { 1.0 - 2.0 * (1.0 - c[i]) * (1.0 - o[i]) }
        }),
        3 => [0, 1, 2].map(|i| c[i] * o[i]),
        4 => [0, 1, 2].map(|i| 1.0 - (1.0 - c[i]) * (1.0 - o[i])),
        5 => [0, 1, 2].map(|i| {
            if o[i] < 0.5 {
                c[i] - (1.0 - 2.0 * o[i]) * c[i] * (1.0 - c[i])
            } else {
                c[i] + (2.0 * o[i] - 1.0) * (c[i].clamp(0.0, 1.0).sqrt() - c[i])
            }
        }),
        _ => o,
    };
    let keep = 1.0 - strength;
    [0, 1, 2].map(|i| (c[i] * keep + blended[i] * strength).clamp(0.0, 1.0))
}

// Python's colorsys, float64.
fn hue_of(max: f64, rangec: f64, [r, g, b]: [f64; 3]) -> f64 {
    let (rc, gc, bc) = ((max - r) / rangec, (max - g) / rangec, (max - b) / rangec);
    let h = if r == max {
        bc - gc
    } else if g == max {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    (h / 6.0).rem_euclid(1.0)
}

pub fn rgb_to_hsv(c: [f64; 3]) -> (f64, f64, f64) {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    if min == max {
        return (0.0, 0.0, max);
    }
    let rangec = max - min;
    (hue_of(max, rangec, c), rangec / max, max)
}

pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [f64; 3] {
    if s == 0.0 {
        return [v; 3];
    }
    let i = (h * 6.0).trunc();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match (i as i64).rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

pub fn rgb_to_hls(c: [f64; 3]) -> (f64, f64, f64) {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let sumc = max + min;
    let l = sumc / 2.0;
    if min == max {
        return (0.0, l, 0.0);
    }
    let rangec = max - min;
    let s = if l <= 0.5 { rangec / sumc } else { rangec / (2.0 - max - min) };
    (hue_of(max, rangec, c), l, s)
}

pub fn hls_to_rgb(h: f64, l: f64, s: f64) -> [f64; 3] {
    if s == 0.0 {
        return [l; 3];
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    [hls_v(m1, m2, h + 1.0 / 3.0), hls_v(m1, m2, h), hls_v(m1, m2, h - 1.0 / 3.0)]
}

fn hls_v(m1: f64, m2: f64, hue: f64) -> f64 {
    let hue = hue.rem_euclid(1.0);
    if hue < 1.0 / 6.0 {
        m1 + (m2 - m1) * hue * 6.0
    } else if hue < 0.5 {
        m2
    } else if hue < 2.0 / 3.0 {
        m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
    } else {
        m1
    }
}
