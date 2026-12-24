//! First-order HP/LP (bilinear), RBJ peak/shelf biquads and the LPF12 ladder filter, parameterised like pedalboard.

use std::f64::consts::PI;

use super::db_to_gain;

pub fn first_order(audio: &mut [f32], sr: f64, cutoff: f64, highpass: bool) {
    let n = (PI * cutoff / sr).tan();
    let (b0, b1) = if highpass { (1.0 / (1.0 + n), -1.0 / (1.0 + n)) } else { (n / (1.0 + n), n / (1.0 + n)) };
    let a1 = (n - 1.0) / (n + 1.0);
    let (mut x1, mut y1) = (0.0f64, 0.0f64);
    for s in audio.iter_mut() {
        let x = f64::from(*s);
        let y = b0 * x + b1 * x1 - a1 * y1;
        (x1, y1) = (x, y);
        *s = y as f32;
    }
}

pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    fn normalized(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self { b: [b0 / a0, b1 / a0, b2 / a0], a: [a1 / a0, a2 / a0] }
    }

    pub fn peak(sr: f64, freq: f64, q: f64, gain_db: f64) -> Self {
        let a = db_to_gain(gain_db).sqrt();
        let omega = 2.0 * PI * freq.max(2.0) / sr;
        let alpha = omega.sin() / (2.0 * q);
        let c2 = -2.0 * omega.cos();
        Self::normalized(1.0 + alpha * a, c2, 1.0 - alpha * a, 1.0 + alpha / a, c2, 1.0 - alpha / a)
    }

    pub fn low_shelf(sr: f64, freq: f64, q: f64, gain_db: f64) -> Self {
        let a = db_to_gain(gain_db).sqrt();
        let (am1, ap1) = (a - 1.0, a + 1.0);
        let omega = 2.0 * PI * freq.max(2.0) / sr;
        let coso = omega.cos();
        let beta = omega.sin() * a.sqrt() / q;
        Self::normalized(
            a * (ap1 - am1 * coso + beta),
            a * 2.0 * (am1 - ap1 * coso),
            a * (ap1 - am1 * coso - beta),
            ap1 + am1 * coso + beta,
            -2.0 * (am1 + ap1 * coso),
            ap1 + am1 * coso - beta,
        )
    }

    pub fn high_shelf(sr: f64, freq: f64, q: f64, gain_db: f64) -> Self {
        let a = db_to_gain(gain_db).sqrt();
        let (am1, ap1) = (a - 1.0, a + 1.0);
        let omega = 2.0 * PI * freq.max(2.0) / sr;
        let coso = omega.cos();
        let beta = omega.sin() * a.sqrt() / q;
        Self::normalized(
            a * (ap1 + am1 * coso + beta),
            a * -2.0 * (am1 + ap1 * coso),
            a * (ap1 + am1 * coso - beta),
            ap1 - am1 * coso + beta,
            2.0 * (am1 - ap1 * coso),
            ap1 - am1 * coso - beta,
        )
    }

    pub fn magnitude_db(&self, sr: f64, freq: f64) -> f64 {
        let w = 2.0 * PI * freq / sr;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let num = (self.b[0] + self.b[1] * c1 + self.b[2] * c2).hypot(self.b[1] * s1 + self.b[2] * s2);
        let den = (1.0 + self.a[0] * c1 + self.a[1] * c2).hypot(self.a[0] * s1 + self.a[1] * s2);
        20.0 * (num / den).log10()
    }

    /// Transposed direct form II.
    pub fn run(&self, audio: &mut [f32]) {
        let (mut s1, mut s2) = (0.0f64, 0.0f64);
        for s in audio.iter_mut() {
            let x = f64::from(*s);
            let y = self.b[0] * x + s1;
            s1 = self.b[1] * x - self.a[0] * y + s2;
            s2 = self.b[2] * x - self.a[1] * y;
            *s = y as f32;
        }
    }
}

/// tanh through a 128-point linear lookup table over [-5, 5], like the ladder's saturation table.
struct TanhTable {
    data: Vec<f64>,
}

impl TanhTable {
    const POINTS: usize = 128;

    fn new() -> Self {
        let mut data: Vec<f64> = (0..Self::POINTS).map(|i| (-5.0 + 10.0 * i as f64 / (Self::POINTS - 1) as f64).tanh()).collect();
        data.push(data[Self::POINTS - 1]);
        Self { data }
    }

    fn get(&self, x: f64) -> f64 {
        let scaler = (Self::POINTS - 1) as f64 / 10.0;
        let index = scaler * x.clamp(-5.0, 5.0) + 5.0 * scaler;
        let i = index as usize;
        let f = index - i as f64;
        self.data[i] + f * (self.data[i + 1] - self.data[i])
    }
}

/// Moog-style ladder in LPF12 mode (pedalboard's default mode).
pub fn ladder_lpf12(audio: &mut [f32], sr: f64, cutoff_hz: f64, resonance: f64, drive: f64) {
    let table = TanhTable::new();
    let a1 = (cutoff_hz * -2.0 * PI / sr).exp();
    let res = 0.1 + resonance.clamp(0.0, 1.0) * 0.9;
    let gain = drive.powf(-2.642) * 0.6103 + 0.3903;
    let drive2 = drive * 0.04 + 0.96;
    let gain2 = drive2.powf(-2.642) * 0.6103 + 0.3903;
    let comp = 0.5;
    let g = 1.0 - a1;
    let (b0, b1) = (g * 0.769_230_769_23, g * 0.230_769_230_76);
    let mut s = [0.0f64; 5];
    for v in audio.iter_mut() {
        let dx = gain * table.get(drive * f64::from(*v));
        let a = dx + res * -4.0 * (gain2 * table.get(drive2 * s[4]) - dx * comp);
        let b = b1 * s[0] + a1 * s[1] + b0 * a;
        let c = b1 * s[1] + a1 * s[2] + b0 * b;
        let d = b1 * s[2] + a1 * s[3] + b0 * c;
        let e = b1 * s[3] + a1 * s[4] + b0 * d;
        s = [a, b, c, d, e];
        *v = (c * 1.2) as f32;
    }
}
