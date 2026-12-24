use std::f64::consts::PI;

use rand::Rng;
use rustfft::FftPlanner;
use rustfft::num_complex::Complex64;

/// `y[i] = x[i] + decay * x[i-d] + feedback * y[i-d]`; negative decay notches multiples of 1/delay (Mr. Handy's metallic tube).
pub fn comb_filter(audio: &mut [f32], sr: f64, delay_seconds: f64, decay: f64, feedback: f64) {
    let delay = (delay_seconds * sr) as i64;
    let feedback = feedback.clamp(-0.95, 0.95);
    if delay <= 0 || (decay == 0.0 && feedback == 0.0) || delay as usize >= audio.len() {
        return;
    }
    let delay = delay as usize;
    let dry = audio.to_vec();
    for i in delay..audio.len() {
        audio[i] += (decay as f32) * dry[i - delay] + (feedback as f32) * audio[i - delay];
    }
}

pub fn tremolo(audio: &mut [f32], sr: f64, frequency_hz: f64, wet_level: f64) {
    if wet_level == 0.0 {
        return;
    }
    for (i, s) in audio.iter_mut().enumerate() {
        let t = (i as f32 / sr as f32) as f64;
        let modulator = 1.0 - wet_level + wet_level * (0.5 + 0.5 * (2.0 * PI * frequency_hz * t).sin());
        *s = (f64::from(*s) * modulator) as f32;
    }
}

pub fn white_noise_mix(audio: &mut [f32], amplitude: f64, rng: &mut impl Rng) {
    if amplitude == 0.0 {
        return;
    }
    for s in audio.iter_mut() {
        // Box-Muller; only the distribution matters.
        let (u1, u2): (f64, f64) = (rng.r#gen::<f64>().max(f64::MIN_POSITIVE), rng.r#gen());
        let n = (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos();
        *s += (n * amplitude) as f32;
    }
}

pub(crate) fn rfft(planner: &mut FftPlanner<f64>, x: &[f64]) -> Vec<Complex64> {
    let mut buf: Vec<Complex64> = x.iter().map(|&v| Complex64::new(v, 0.0)).collect();
    planner.plan_fft_forward(buf.len()).process(&mut buf);
    buf.truncate(x.len() / 2 + 1);
    buf
}

/// Inverse of `rfft`: Hermitian extension of the first `n/2 + 1` bins.
pub(crate) fn irfft(planner: &mut FftPlanner<f64>, spec: &[Complex64], n: usize) -> Vec<f64> {
    let half = n / 2 + 1;
    let mut full = vec![Complex64::new(0.0, 0.0); n];
    let m = half.min(spec.len());
    full[..m].copy_from_slice(&spec[..m]);
    full[0].im = 0.0;
    if n.is_multiple_of(2) && half <= spec.len() {
        full[n / 2].im = 0.0;
    }
    for k in 1..n.div_ceil(2) {
        full[n - k] = full[k].conj();
    }
    planner.plan_fft_inverse(n).process(&mut full);
    full.iter().map(|c| c.re / n as f64).collect()
}

fn fft_lowpass(planner: &mut FftPlanner<f64>, audio: &[f64], sr: f64, cutoff_hz: f64) -> Vec<f64> {
    let n = audio.len();
    let mut spec = rfft(planner, audio);
    let skirt = (cutoff_hz * 0.25).max(20.0);
    for (k, c) in spec.iter_mut().enumerate() {
        let freq = k as f64 * sr / n as f64;
        let gain = ((cutoff_hz + skirt - freq) / (2.0 * skirt)).clamp(0.0, 1.0);
        *c *= 0.5 - 0.5 * (PI * gain).cos();
    }
    irfft(planner, &spec, n)
}

/// Symmetric Hann window.
pub(crate) fn hanning(n: usize) -> Vec<f64> {
    (0..n).map(|k| 0.5 - 0.5 * (2.0 * PI * k as f64 / (n - 1) as f64).cos()).collect()
}

pub(crate) fn stft(planner: &mut FftPlanner<f64>, audio: &[f64], n: usize, hop: usize, win: &[f64]) -> Vec<Vec<Complex64>> {
    let mut padded = vec![0.0; n];
    padded.extend_from_slice(audio);
    padded.extend(std::iter::repeat_n(0.0, 2 * n));
    let count = 1 + (padded.len() - n) / hop;
    (0..count)
        .map(|i| {
            let frame: Vec<f64> = padded[i * hop..i * hop + n].iter().zip(win).map(|(x, w)| x * w).collect();
            rfft(planner, &frame)
        })
        .collect()
}

pub(crate) fn istft(planner: &mut FftPlanner<f64>, spec: &[Vec<Complex64>], length: usize, n: usize, hop: usize, win: &[f64]) -> Vec<f64> {
    let total = (spec.len() - 1) * hop + n;
    let mut out = vec![0.0; total];
    let mut norm = vec![0.0; total];
    for (i, frame_spec) in spec.iter().enumerate() {
        let frame = irfft(planner, frame_spec, n);
        for j in 0..n {
            out[i * hop + j] += frame[j] * win[j];
            norm[i * hop + j] += win[j] * win[j];
        }
    }
    (n..n + length).map(|i| out[i] / norm[i].max(1e-8)).collect()
}

/// Linear interpolation of `ys` at bin `x`, which must lie inside the range.
pub(crate) fn interp_bins(x: f64, ys: &[f64]) -> f64 {
    let last = ys.len() - 1;
    let i = (x.floor() as usize).min(last);
    if i == last {
        return ys[last];
    }
    ys[i] + (x - i as f64) * (ys[i + 1] - ys[i])
}

/// Cepstrally smoothed log magnitude of one `n`-point frame (quefrencies below `lifter` kept).
pub(crate) fn log_envelope(planner: &mut FftPlanner<f64>, frame: &[Complex64], n: usize, lifter: usize) -> Vec<f64> {
    let log_mag: Vec<Complex64> = frame.iter().map(|c| Complex64::new((c.norm() + 1e-10).ln(), 0.0)).collect();
    let mut cep = irfft(planner, &log_mag, n);
    for v in &mut cep[lifter..n - lifter] {
        *v = 0.0;
    }
    rfft(planner, &cep).iter().map(|c| c.re).collect()
}

pub fn formant_shift(audio: &mut [f32], formant_ratio: f64) {
    if formant_ratio == 1.0 || audio.len() < 2048 {
        return;
    }
    let (n, hop, lifter) = (1024usize, 256usize, 30usize);
    let mut planner = FftPlanner::new();
    let win = hanning(n);
    let x: Vec<f64> = audio.iter().map(|&v| f64::from(v)).collect();
    let mut spec = stft(&mut planner, &x, n, hop, &win);
    let bins = n / 2 + 1;
    for frame in spec.iter_mut() {
        let env = log_envelope(&mut planner, frame, n, lifter);
        for (k, c) in frame.iter_mut().enumerate() {
            let src = (k as f64 / formant_ratio).clamp(0.0, (bins - 1) as f64);
            let warped = interp_bins(src, &env);
            *c *= (warped - env[k]).exp().clamp(0.1, 10.0);
        }
    }
    let out = istft(&mut planner, &spec, audio.len(), n, hop, &win);
    for (s, v) in audio.iter_mut().zip(out) {
        *s = v as f32;
    }
}

pub fn subharmonic(audio: &mut [f32], sr: f64, mix: f64, cutoff_hz: f64) {
    if mix <= 0.0 || audio.len() < 1024 {
        return;
    }
    let mut planner = FftPlanner::new();
    let x: Vec<f64> = audio.iter().map(|&v| f64::from(v)).collect();
    let low = fft_lowpass(&mut planner, &x, sr, cutoff_hz);
    let negative: Vec<bool> = low.iter().map(|v| v.is_sign_negative()).collect();
    let rising: Vec<usize> = (0..low.len() - 1).filter(|&i| !negative[i + 1] && negative[i]).map(|i| i + 1).collect();
    if rising.len() < 4 {
        return;
    }
    let abs: Vec<f64> = x.iter().map(|v| v.abs()).collect();
    let envelope = fft_lowpass(&mut planner, &abs, sr, 30.0);
    let mut segment = 0usize;
    let shaped: Vec<f64> = (0..x.len())
        .map(|j| {
            while segment < rising.len() && rising[segment] <= j {
                segment += 1;
            }
            let square = if segment.is_multiple_of(2) { 1.0 } else { -1.0 };
            square * envelope[j].max(0.0)
        })
        .collect();
    let sub = fft_lowpass(&mut planner, &shaped, sr, cutoff_hz);
    let rms = |v: &[f64]| (v.iter().map(|s| s * s).sum::<f64>() / v.len() as f64).sqrt();
    let (sub_rms, low_rms) = (rms(&sub), rms(&low));
    if sub_rms < 1e-9 {
        return;
    }
    for (s, b) in audio.iter_mut().zip(sub) {
        *s = (f64::from(*s) + mix * b * (low_rms / sub_rms)) as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irfft_inverts_rfft() {
        let mut p = FftPlanner::new();
        let x: Vec<f64> = (0..10).map(|i| (i as f64 * 0.7).sin()).collect();
        let spec = rfft(&mut p, &x);
        let back = irfft(&mut p, &spec, 10);
        for (a, b) in x.iter().zip(back) {
            assert!((a - b).abs() < 1e-12);
        }
    }
}
