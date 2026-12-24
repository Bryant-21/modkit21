use std::f64::consts::PI;

use super::db_to_gain;

/// One-pole attack/release follower on |x| (peak) or x² (RMS).
struct Ballistics {
    attack: f64,
    release: f64,
    rms: bool,
    y: f64,
}

impl Ballistics {
    fn new(sr: f64, attack_ms: f64, release_ms: f64, rms: bool) -> Self {
        let cte = |ms: f64| if ms < 1e-3 { 0.0 } else { (-2.0 * PI * 1000.0 / (sr * ms)).exp() };
        Self { attack: cte(attack_ms), release: cte(release_ms), rms, y: 0.0 }
    }

    fn next(&mut self, x: f64) -> f64 {
        let x = if self.rms { x * x } else { x.abs() };
        let cte = if x > self.y { self.attack } else { self.release };
        self.y = x + cte * (self.y - x);
        if self.rms { self.y.sqrt() } else { self.y }
    }
}

struct Compressor {
    env: Ballistics,
    threshold: f64,
    ratio_inverse: f64,
}

impl Compressor {
    fn new(sr: f64, threshold_db: f64, ratio: f64, attack_ms: f64, release_ms: f64) -> Self {
        Self {
            env: Ballistics::new(sr, attack_ms, release_ms, false),
            threshold: db_to_gain(threshold_db.max(-200.0)),
            ratio_inverse: 1.0 / ratio.max(1.0),
        }
    }

    fn next(&mut self, x: f64) -> f64 {
        let env = self.env.next(x);
        let gain = if env < self.threshold { 1.0 } else { (env / self.threshold).powf(self.ratio_inverse - 1.0) };
        gain * x
    }
}

pub fn compressor(audio: &mut [f32], sr: f64, threshold_db: f64, ratio: f64, attack_ms: f64, release_ms: f64) {
    let mut c = Compressor::new(sr, threshold_db, ratio, attack_ms, release_ms);
    audio.iter_mut().for_each(|s| *s = c.next(f64::from(*s)) as f32);
}

/// Two compression stages, fixed makeup gain, then a hard clip at 0 dBFS.
pub fn limiter(audio: &mut [f32], sr: f64, threshold_db: f64, release_ms: f64) {
    let mut first = Compressor::new(sr, -10.0, 4.0, 2.0, 200.0);
    let mut second = Compressor::new(sr, threshold_db, 1000.0, 0.001, release_ms);
    let makeup = 10f64.powf(10.0 * (1.0 - 0.25) / 40.0) * db_to_gain((-threshold_db).max(-120.0));
    audio.iter_mut().for_each(|s| *s = (second.next(first.next(f64::from(*s))) * makeup).clamp(-1.0, 1.0) as f32);
}

pub fn noise_gate(audio: &mut [f32], sr: f64, threshold_db: f64, ratio: f64, attack_ms: f64, release_ms: f64) {
    let mut rms = Ballistics::new(sr, 0.0, 50.0, true);
    let mut env = Ballistics::new(sr, attack_ms, release_ms, false);
    let threshold = db_to_gain(threshold_db.max(-200.0));
    audio.iter_mut().for_each(|s| {
        let x = f64::from(*s);
        let e = env.next(rms.next(x));
        let gain = if e > threshold { 1.0 } else { (e / threshold).powf(ratio - 1.0) };
        *s = (gain * x) as f32;
    });
}
