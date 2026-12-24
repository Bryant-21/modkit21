//! Patterns: centre lines over the unrolled cage, in cage UV. u is unwrapped (it keeps growing past the seam),
//! so a line never jumps; the cage lookup takes u modulo 1.

use super::WrapParams;
use super::cage::Cage;

pub struct Strand {
    pub uv: Vec<[f64; 2]>,
    /// Trip number of each point (spiral: 0 on the way up, 1 on the way back, ...).
    pub pass: Vec<u32>,
    /// Net: which way the cord turns (+1 or -1); other patterns 0.
    pub hand: i32,
}

pub fn strands(p: &WrapParams, cage: &Cage) -> Vec<Strand> {
    let span = cage.v_max - cage.v_min;
    let world = (cage.lv * span).max(1e-6);
    let inset = (p.width.max(0.0) as f64 * 0.5 / world).clamp(0.0, 0.45);
    let usable = 1.0 - 2.0 * inset;
    let to_v = |t: f64| cage.v_min + (inset + t * usable) * span;
    let wander = p.noise_strength as f64 / (world * usable.max(1e-6));
    let noise = |x: f64, seed: i32| wander * fbm(x * p.noise_frequency as f64, p.noise_roughness as f64, p.noise_distortion as f64, seed);
    let mut out = match p.pattern {
        1 => rings(p),
        2 => net(p),
        _ => spiral(p),
    };
    for (k, strand) in out.iter_mut().enumerate() {
        let seed = p.seed.wrapping_add(k as i32 * 7919);
        let turns_per_x = if p.pattern == 1 { 1.0 } else { (p.turns as f64).abs().max(1.0) };
        let count = strand.uv.len().max(2) - 1;
        for (i, uv) in strand.uv.iter_mut().enumerate() {
            let x = i as f64 / count as f64 * turns_per_x * strand_length(p);
            uv[1] = to_v((uv[1] + noise(x, seed)).clamp(-0.5, 1.5));
        }
    }
    out
}

fn strand_length(p: &WrapParams) -> f64 {
    if p.pattern == 0 { p.length.max(0.01) as f64 } else { 1.0 }
}

/// `t` in 0..1 eases in with zero slope and leaves with slope 1.
fn ease(t: f64) -> f64 {
    t * t * (2.0 - t)
}

fn spiral(p: &WrapParams) -> Vec<Strand> {
    let len = p.length.max(0.01) as f64;
    let turns = p.turns as f64;
    let start = (p.trim_start as f64 / 100.0).clamp(0.0, 0.99) * len;
    let n = ((len - start) * (turns.abs() + 1.0) * 96.0).ceil().max(16.0) as usize;
    // The first and last turn of each trip run round instead of up: over one turn's rise, v eases off the end.
    let zone = if turns.abs() > 1e-6 { (1.0 / turns.abs()).min(0.5) } else { 0.5 };
    let last_pass = (len.ceil() as u32).max(1) - 1;
    let mut s = Strand { uv: Vec::with_capacity(n + 1), pass: Vec::with_capacity(n + 1), hand: 0 };
    for i in 0..=n {
        let x = start + (len - start) * i as f64 / n as f64;
        let m = x.rem_euclid(2.0);
        let mut v = if m <= 1.0 { m } else { 2.0 - m };
        let b = x.round();
        let d = (x - b).abs();
        if p.ease_borders != 0 && b <= len + 1e-9 && d < zone {
            let (end, dir) = if (b as i64) % 2 == 0 { (0.0, 1.0) } else { (1.0, -1.0) };
            v = end + dir * zone * ease(d / zone);
        }
        s.uv.push([turns * x, v]);
        s.pass.push((x.floor() as u32).min(last_pass));
    }
    vec![s]
}

fn rings(p: &WrapParams) -> Vec<Strand> {
    let count = p.rings.max(1) as usize;
    let sweep = 1.0 + (p.ring_overlap as f64).clamp(0.0, 1.0);
    let n = (sweep * 96.0).ceil() as usize;
    let dir = if p.turns < 0.0 { -1.0 } else { 1.0 };
    (0..count)
        .map(|j| {
            let v = if count == 1 { 0.5 } else { j as f64 / (count - 1) as f64 };
            let phase = j as f64 * 0.37;
            Strand { uv: (0..=n).map(|i| [phase + dir * sweep * i as f64 / n as f64, v]).collect(), pass: vec![0; n + 1], hand: 0 }
        })
        .collect()
}

fn net(p: &WrapParams) -> Vec<Strand> {
    let count = p.strands.max(1) as usize;
    let turns = p.turns as f64;
    let n = ((turns.abs() + 1.0) * 96.0).ceil() as usize;
    let mut out = Vec::new();
    for hand in [1i32, -1] {
        for j in 0..count {
            let phase = j as f64 / count as f64;
            let uv = (0..=n)
                .map(|i| {
                    let x = i as f64 / n as f64;
                    [phase + hand as f64 * turns * x, x]
                })
                .collect();
            out.push(Strand { uv, pass: vec![0; n + 1], hand });
        }
    }
    out
}

fn hash(i: i64, seed: i32) -> f64 {
    let mut h = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (seed as u32 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

fn noise(x: f64, seed: i32) -> f64 {
    let i = x.floor();
    let f = x - i;
    let (g0, g1) = (hash(i as i64, seed), hash(i as i64 + 1, seed));
    let t = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    2.0 * (g0 * f + (g1 * (f - 1.0) - g0 * f) * t)
}

/// Two octaves, `roughness` = weight of the second; `distortion` warps the input by a third noise.
fn fbm(x: f64, roughness: f64, distortion: f64, seed: i32) -> f64 {
    let x = x + distortion * 0.25 * noise(x * 0.5 + 17.3, seed ^ 0x5bd1);
    let r = roughness.clamp(0.0, 1.0);
    (noise(x, seed) + r * noise(x * 2.0 + 3.1, seed ^ 0x27d4)) / (1.0 + r)
}

pub fn pick(i: i64, seed: i32, n: u32) -> u32 {
    (((hash(i, seed) + 1.0) * 0.5 * n as f64) as u32).min(n.saturating_sub(1))
}
