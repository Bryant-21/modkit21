//! `Robotize` keeps the speech's formants (cepstral lifter) and replaces the excitation with a band-limited sawtooth
//! at a fixed or quantized pitch, like Fallout 4's robot voices: flat harmonic lines at ~60-110 Hz under moving formants.

use std::f64::consts::PI;

use rustfft::FftPlanner;
use rustfft::num_complex::Complex64;

use super::custom::{hanning, interp_bins, irfft, istft, log_envelope, stft};

const FRAME: usize = 2048;
const HOP: usize = 256;

#[derive(Debug, Clone, Copy)]
pub struct RobotizeParams {
    /// Carrier pitch; with `intonation` > 0 it is the pitch of the speaker's median.
    pub pitch_hz: f64,
    /// 0 = monotone, 1 = follow the speaker's intonation around `pitch_hz`.
    pub intonation: f64,
    /// Snap the carrier to steps of this many semitones (0 = off).
    pub quantize_st: f64,
    /// White noise in the carrier relative to the sawtooth; keeps consonants intelligible.
    pub noise: f64,
    /// Formant envelope warp (<1 = bigger body).
    pub formant_ratio: f64,
    pub mix: f64,
}

pub fn robotize(audio: &mut [f32], sr: f64, p: &RobotizeParams) {
    let mix = p.mix.clamp(0.0, 1.0);
    if mix == 0.0 || audio.is_empty() || p.pitch_hz <= 0.0 {
        return;
    }
    let mut planner = FftPlanner::new();
    let win = hanning(FRAME);
    let lifter = ((sr * 0.0014) as usize).clamp(8, FRAME / 2 - 1);
    let x: Vec<f64> = audio.iter().map(|&v| f64::from(v)).collect();
    let spec = stft(&mut planner, &x, FRAME, HOP, &win);
    let bins = FRAME / 2 + 1;
    let envelopes: Vec<Vec<f64>> = spec
        .iter()
        .map(|frame| {
            let env = log_envelope(&mut planner, frame, FRAME, lifter);
            if p.formant_ratio == 1.0 || p.formant_ratio <= 0.0 {
                return env;
            }
            (0..bins).map(|k| interp_bins((k as f64 / p.formant_ratio).clamp(0.0, (bins - 1) as f64), &env)).collect()
        })
        .collect();

    let frame_f0 = carrier_pitch(&mut planner, &spec, sr, p);
    let carrier = carrier(&frame_f0, audio.len(), sr, p.noise.max(0.0));
    let carrier_spec = stft(&mut planner, &carrier, FRAME, HOP, &win);

    let out_spec: Vec<Vec<Complex64>> = spec
        .iter()
        .zip(&envelopes)
        .zip(&carrier_spec)
        .map(|((speech, env), c)| {
            let cenv = log_envelope(&mut planner, c, FRAME, lifter);
            let mut y: Vec<Complex64> = c.iter().zip(env).zip(&cenv).map(|((c, e), ce)| c * (e - ce).exp()).collect();
            // Each frame keeps the speech's energy so dynamics, pauses and the noise floor survive.
            let ex: f64 = speech.iter().map(Complex64::norm_sqr).sum();
            let ey: f64 = y.iter().map(Complex64::norm_sqr).sum();
            let g = if ey > 1e-20 { (ex / ey).sqrt() } else { 0.0 };
            y.iter_mut().for_each(|v| *v *= g);
            y
        })
        .collect();
    let wet = istft(&mut planner, &out_spec, audio.len(), FRAME, HOP, &win);
    for (s, w) in audio.iter_mut().zip(wet) {
        *s = (f64::from(*s) * (1.0 - mix) + w * mix) as f32;
    }
}

/// Carrier pitch per STFT frame: `pitch_hz` times (speaker pitch / median) ^ `intonation`, optionally
/// quantized; unvoiced frames hold the last pitch.
fn carrier_pitch(planner: &mut FftPlanner<f64>, spec: &[Vec<Complex64>], sr: f64, p: &RobotizeParams) -> Vec<f64> {
    let mut out = vec![p.pitch_hz; spec.len()];
    if p.intonation <= 0.0 {
        return out;
    }
    let (lo, hi) = ((sr / 400.0) as usize, ((sr / 60.0) as usize).min(FRAME / 2));
    let acfs: Vec<Vec<f64>> = spec
        .iter()
        .map(|f| irfft(planner, &f.iter().map(|c| Complex64::new(c.norm_sqr(), 0.0)).collect::<Vec<_>>(), FRAME))
        .collect();
    let peak_energy = acfs.iter().map(|r| r[0]).fold(0.0, f64::max);
    let detected: Vec<Option<f64>> = acfs
        .iter()
        .map(|r| {
            if r[0] < peak_energy * 1e-4 || lo >= hi {
                return None;
            }
            let k = (lo..hi).max_by(|&a, &b| r[a].total_cmp(&r[b]))?;
            (r[k] / r[0] > 0.4).then(|| sr / k as f64)
        })
        .collect();
    let mut voiced: Vec<f64> = detected.iter().flatten().copied().collect();
    if voiced.is_empty() {
        return out;
    }
    voiced.sort_by(f64::total_cmp);
    let median = voiced[voiced.len() / 2];
    let mut last = median;
    for (o, d) in out.iter_mut().zip(&detected) {
        if let Some(f) = d {
            last = *f;
        }
        let mut st = 12.0 * (last / median).log2() * p.intonation.min(1.0);
        if p.quantize_st > 0.0 {
            st = (st / p.quantize_st).round() * p.quantize_st;
        }
        *o = p.pitch_hz * 2f64.powf(st / 12.0);
    }
    out
}

/// PolyBLEP sawtooth following the per-frame pitch (linearly interpolated between frame centres), plus seeded white noise.
fn carrier(frame_f0: &[f64], len: usize, sr: f64, noise: f64) -> Vec<f64> {
    // stft pads FRAME samples in front, so frame i is centred on sample i*HOP - FRAME/2.
    let centre = |i: usize| i as f64 * HOP as f64 - (FRAME / 2) as f64;
    let mut rng = 0x9E37_79B9u32;
    let mut phase = 0.0f64;
    let mut frame = 0usize;
    (0..len)
        .map(|t| {
            let t = t as f64;
            while frame + 1 < frame_f0.len() && centre(frame + 1) <= t {
                frame += 1;
            }
            let f0 = if frame + 1 < frame_f0.len() && t >= centre(frame) {
                let a = (t - centre(frame)) / HOP as f64;
                frame_f0[frame] + a * (frame_f0[frame + 1] - frame_f0[frame])
            } else {
                frame_f0[frame]
            };
            let dt = (f0 / sr).clamp(1e-6, 0.5);
            let mut v = 2.0 * phase - 1.0;
            if phase < dt {
                let x = phase / dt;
                v -= x + x - x * x - 1.0;
            } else if phase > 1.0 - dt {
                let x = (phase - 1.0) / dt;
                v -= x * x + x + x + 1.0;
            }
            phase += dt;
            if phase >= 1.0 {
                phase -= 1.0;
            }
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            v + noise * (f64::from(rng) / 2f64.powi(31) - 1.0)
        })
        .collect()
}

pub fn ring_modulator(audio: &mut [f32], sr: f64, carrier_hz: f64, mix: f64) {
    let mix = mix.clamp(0.0, 1.0);
    let step = 2.0 * PI * carrier_hz / sr;
    let mut phase = 0.0f64;
    for s in audio.iter_mut() {
        let x = f64::from(*s);
        *s = (x * (1.0 - mix) + mix * x * phase.sin()) as f32;
        phase = (phase + step) % (2.0 * PI);
    }
}

/// Sample-and-hold to `target_rate_hz` (no anti-alias filter: the aliasing is the effect).
pub fn downsample(audio: &mut [f32], sr: f64, target_rate_hz: f64) {
    if target_rate_hz <= 0.0 || target_rate_hz >= sr {
        return;
    }
    let step = sr / target_rate_hz;
    let mut held = 0.0f32;
    let mut next = 0.0f64;
    for (i, s) in audio.iter_mut().enumerate() {
        if i as f64 >= next {
            held = *s;
            next += step;
        }
        *s = held;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 44100.0;

    fn sine(f: f64, secs: f64, amp: f64) -> Vec<f32> {
        (0..(SR * secs) as usize).map(|i| (amp * (2.0 * PI * f * i as f64 / SR).sin()) as f32).collect()
    }

    fn params(pitch_hz: f64) -> RobotizeParams {
        RobotizeParams { pitch_hz, intonation: 0.0, quantize_st: 0.0, noise: 0.0, formant_ratio: 1.0, mix: 1.0 }
    }

    fn pitch_of(x: &[f32]) -> f64 {
        let seg = &x[x.len() / 4..x.len() / 4 + 4096];
        let r = |lag: usize| seg[..4096 - lag].iter().zip(&seg[lag..]).map(|(a, b)| f64::from(a * b)).sum::<f64>();
        let lag = ((SR / 400.0) as usize..(SR / 60.0) as usize).max_by(|&a, &b| r(a).total_cmp(&r(b))).unwrap();
        SR / lag as f64
    }

    /// A vowel-ish test signal: 150 Hz harmonics under a formant at 700 Hz.
    fn vowel(secs: f64) -> Vec<f32> {
        (0..(SR * secs) as usize)
            .map(|i| {
                let t = i as f64 / SR;
                (1..40).map(|h| {
                    let f = 150.0 * h as f64;
                    (-((f - 700.0) / 400.0).powi(2)).exp() * (2.0 * PI * f * t).sin()
                }).sum::<f64>() as f32 * 0.2
            })
            .collect()
    }

    #[test]
    fn robotize_imposes_the_carrier_pitch() {
        let mut a = vowel(1.0);
        robotize(&mut a, SR, &params(100.0));
        let p = pitch_of(&a);
        assert!((p - 100.0).abs() < 3.0, "pitch {p}");
    }

    #[test]
    fn robotize_keeps_length_level_and_silence() {
        let input = vowel(0.8);
        let mut a = input.clone();
        robotize(&mut a, SR, &params(65.0));
        assert_eq!(a.len(), input.len());
        assert!(a.iter().all(|v| v.is_finite()));
        let rms = |x: &[f32]| (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt();
        let ratio = rms(&a) / rms(&input);
        assert!((0.5..2.0).contains(&ratio), "rms ratio {ratio}");
        let mut silent = vec![0.0f32; 20000];
        robotize(&mut silent, SR, &RobotizeParams { noise: 0.3, ..params(65.0) });
        assert!(silent.iter().all(|v| v.abs() < 1e-6));
    }

    #[test]
    fn intonation_follows_the_speaker() {
        // Speaker an octave up for the second half; full intonation moves the carrier up an octave.
        let mut a = vowel(1.0);
        let up: Vec<f32> = (0..44100).map(|i| {
            let t = i as f64 / SR;
            (1..20).map(|h| (2.0 * PI * 300.0 * h as f64 * t).sin() / h as f64).sum::<f64>() as f32 * 0.2
        }).collect();
        a.extend(up);
        robotize(&mut a, SR, &RobotizeParams { intonation: 1.0, ..params(100.0) });
        let second = pitch_of(&a[60000..]);
        assert!(second > 150.0, "carrier did not follow: {second}");
    }

    #[test]
    fn ring_modulator_moves_a_sine_to_sidebands() {
        let mut a = sine(1000.0, 1.0, 0.5);
        ring_modulator(&mut a, SR, 100.0, 1.0);
        // sin(a)sin(b) = (cos(a-b) - cos(a+b))/2: no energy left at 1000 Hz.
        let at = |f: f64| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, s) in a.iter().enumerate() {
                let w = 2.0 * PI * f * i as f64 / SR;
                re += f64::from(*s) * w.cos();
                im += f64::from(*s) * w.sin();
            }
            (re * re + im * im).sqrt() / a.len() as f64
        };
        assert!(at(1000.0) < 1e-3 && at(900.0) > 0.1 && at(1100.0) > 0.1);
        assert!(a.iter().all(|v| v.abs() <= 0.5));
    }

    #[test]
    fn downsample_holds_samples() {
        let mut a: Vec<f32> = (0..8).map(|i| i as f32).collect();
        downsample(&mut a, 8.0, 2.0);
        assert_eq!(a, vec![0.0, 0.0, 0.0, 0.0, 4.0, 4.0, 4.0, 4.0]);
        let mut b = sine(440.0, 0.1, 0.9);
        downsample(&mut b, SR, 8000.0);
        assert!(b.iter().all(|v| v.abs() <= 0.9));
    }
}
