use std::f64::consts::PI;

pub fn delay(audio: &mut [f32], sr: f64, delay_seconds: f64, feedback: f64, mix: f64) {
    let d = (delay_seconds * sr).max(0.0) as usize;
    if d == 0 {
        return;
    }
    let mut line = vec![0.0f64; d];
    let mut pos = 0;
    for s in audio.iter_mut() {
        let x = f64::from(*s);
        let wet = line[pos];
        line[pos] = x + feedback * wet;
        pos = (pos + 1) % d;
        *s = (x * (1.0 - mix) + wet * mix) as f32;
    }
}

/// Sine LFO whose output for phase p is `sin(p - pi)`; the phase advances after each sample.
struct Lfo {
    phase: f64,
    step: f64,
}

impl Lfo {
    fn new(rate_hz: f64, sr: f64) -> Self {
        Self { phase: 0.0, step: 2.0 * PI * rate_hz / sr }
    }

    fn next(&mut self) -> f64 {
        let out = (self.phase - PI).sin();
        self.phase += self.step;
        if self.phase >= 2.0 * PI {
            self.phase -= 2.0 * PI;
        }
        out
    }
}

/// Circular history read back with a fractional delay (0 = the sample just pushed).
struct DelayLine {
    buf: Vec<f64>,
    write: usize,
}

impl DelayLine {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len], write: 0 }
    }

    fn push(&mut self, x: f64) {
        self.write = (self.write + 1) % self.buf.len();
        self.buf[self.write] = x;
    }

    fn read(&self, delay: f64) -> f64 {
        let len = self.buf.len();
        let di = delay as usize;
        let frac = delay - di as f64;
        let a = self.buf[(self.write + len - di % len) % len];
        let b = self.buf[(self.write + 2 * len - (di + 1) % len) % len];
        a + frac * (b - a)
    }
}

pub fn chorus(audio: &mut [f32], sr: f64, rate_hz: f64, depth: f64, centre_delay_ms: f64, feedback: f64, mix: f64) {
    let centre = centre_delay_ms.clamp(1.0, 100.0);
    let volume = depth.clamp(0.0, 1.0) * 0.5;
    let feedback = feedback.clamp(-1.0, 1.0);
    let mut lfo = Lfo::new(rate_hz, sr);
    let mut line = DelayLine::new((0.13 * sr) as usize + 4);
    let mut last = 0.0f64;
    for s in audio.iter_mut() {
        let x = f64::from(*s);
        let delay_ms = (20.0 * lfo.next() * volume + centre).max(1.0);
        line.push(x - last);
        let wet = line.read(delay_ms * sr / 1000.0);
        last = wet * feedback;
        *s = (x * (1.0 - mix) + wet * mix) as f32;
    }
}

struct AllPass {
    g: f64,
    s: f64,
}

impl AllPass {
    fn set_cutoff(&mut self, sr: f64, hz: f64) {
        let g = (PI * hz / sr).tan();
        self.g = g / (1.0 + g);
    }

    fn next(&mut self, x: f64) -> f64 {
        let v = self.g * (x - self.s);
        let y = v + self.s;
        self.s = y + v;
        2.0 * y - x
    }
}

pub fn phaser(audio: &mut [f32], sr: f64, rate_hz: f64, depth: f64, centre_hz: f64, feedback: f64, mix: f64) {
    const UPDATE: usize = 4;
    let top = 20000f64.min(0.49 * sr);
    let (lo_log, hi_log) = (20f64.log10(), top.log10());
    let norm_centre = (centre_hz.log10() - lo_log) / (hi_log - lo_log);
    let volume = depth.clamp(0.0, 1.0) * 0.5;
    let feedback = feedback.clamp(-1.0, 1.0);
    // The cutoff LFO runs at a quarter of the sample rate: one new cutoff every four samples.
    let mut lfo = Lfo::new(rate_hz, sr / UPDATE as f64);
    let mut stages: Vec<AllPass> = (0..6).map(|_| AllPass { g: 0.0, s: 0.0 }).collect();
    stages.iter_mut().for_each(|f| f.set_cutoff(sr, 1000.0));
    let mut last = 0.0f64;
    for (i, s) in audio.iter_mut().enumerate() {
        if i % UPDATE == 0 {
            let v = (lfo.next() * volume + norm_centre).clamp(0.0, 1.0);
            let hz = 10f64.powf(v * (hi_log - lo_log) + lo_log);
            stages.iter_mut().for_each(|f| f.set_cutoff(sr, hz));
        }
        let x = f64::from(*s);
        let mut out = x - last;
        for f in stages.iter_mut() {
            out = f.next(out);
        }
        last = out * feedback;
        *s = (x * (1.0 - mix) + out * mix) as f32;
    }
}
