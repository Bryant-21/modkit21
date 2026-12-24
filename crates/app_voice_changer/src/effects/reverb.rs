//! Freeverb (8 damped combs + 4 all-passes), mono path, with pedalboard's level scaling.

pub struct ReverbParams {
    pub room_size: f32,
    pub damping: f32,
    pub wet_level: f32,
    pub dry_level: f32,
    pub width: f32,
    pub freeze_mode: f32,
}

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    last: f32,
}

impl Comb {
    fn next(&mut self, input: f32, damp: f32, feedback: f32) -> f32 {
        let out = self.buf[self.idx];
        self.last = out * (1.0 - damp) + self.last * damp;
        self.buf[self.idx] = input + self.last * feedback;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
}

struct AllPass {
    buf: Vec<f32>,
    idx: usize,
}

impl AllPass {
    fn next(&mut self, input: f32) -> f32 {
        let buffered = self.buf[self.idx];
        self.buf[self.idx] = input + buffered * 0.5;
        self.idx = (self.idx + 1) % self.buf.len();
        buffered - input
    }
}

pub fn reverb(audio: &mut [f32], sample_rate: u32, p: ReverbParams) {
    const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
    const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
    let size = |tuning: usize| (sample_rate as usize * tuning / 44100).max(1);
    let mut combs: Vec<Comb> = COMBS.iter().map(|&t| Comb { buf: vec![0.0; size(t)], idx: 0, last: 0.0 }).collect();
    let mut allpasses: Vec<AllPass> = ALLPASSES.iter().map(|&t| AllPass { buf: vec![0.0; size(t)], idx: 0 }).collect();

    let frozen = p.freeze_mode >= 0.5;
    let input_gain = if frozen { 0.0 } else { 0.015 };
    let (damp, feedback) = if frozen { (0.0, 1.0) } else { (p.damping * 0.4, p.room_size * 0.28 + 0.7) };
    let dry = p.dry_level * 2.0;
    let wet1 = 0.5 * p.wet_level * 3.0 * (1.0 + p.width);
    for s in audio.iter_mut() {
        let input = *s * input_gain;
        let mut out = 0.0f32;
        for c in combs.iter_mut() {
            out += c.next(input, damp, feedback);
        }
        for a in allpasses.iter_mut() {
            out = a.next(out);
        }
        *s = out * wet1 + *s * dry;
    }
}
