//! CPU particle preview: fixed 60 Hz steps, seeded RNG, one state per supported system, draw
//! batches for `renderer::particles`. Runs are deterministic per seed, which is what callers rely on.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::Arc;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use renderer::particles::ParticleDrawBatch;
use renderer::texture::Texture2d;

use super::model::{ParticleSupportLevel, ParticleSystemModel};

pub const PARTICLE_PREVIEW_SEQUENCE: &str = "[Particle Preview]";
const MAX_PREVIEW_PARTICLES: i64 = 4096;
const FIXED_STEP: f64 = 1.0 / 60.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ParticlePreviewOverrides {
    pub spawn_rate: Option<f64>,
    pub speed: Option<f64>,
    pub lifetime: Option<f64>,
    pub color_tint: Option<[f64; 4]>,
    pub time_scale: Option<f64>,
}

/// The renderer batch plus what the app needs to place and identify it.
pub struct RuntimeBatch {
    pub batch: ParticleDrawBatch,
    pub velocities: Vec<[f32; 3]>,
    pub shader_property_block_id: Option<usize>,
    pub alpha_property_block_id: Option<usize>,
    pub emitter_object_block_id: Option<usize>,
}

#[derive(Default)]
struct Particle {
    position: [f32; 3],
    velocity: [f32; 3],
    age: f32,
    lifetime: f32,
    color: [f32; 4],
    size: f32,
    rotation: f32,
    atlas_index: i32,
}

#[derive(Default)]
struct State {
    particles: Vec<Particle>,
    spawn_carry: f64,
}

pub struct ParticleRuntime {
    pub models: Vec<ParticleSystemModel>,
    pub seed: u64,
    pub overrides: HashMap<usize, ParticlePreviewOverrides>,
    textures: HashMap<usize, Arc<Texture2d>>,
    greyscale_textures: HashMap<usize, Arc<Texture2d>>,
    states: HashMap<usize, State>,
    rng: StdRng,
    playing: bool,
    paused: bool,
    sequence_name: Option<String>,
    time: f64,
    carry: f64,
    warnings: Vec<String>,
}

impl ParticleRuntime {
    pub fn new(models: Vec<ParticleSystemModel>, seed: u64) -> Self {
        let mut runtime = Self {
            models,
            seed,
            overrides: HashMap::new(),
            textures: HashMap::new(),
            greyscale_textures: HashMap::new(),
            states: HashMap::new(),
            rng: StdRng::seed_from_u64(seed),
            playing: false,
            paused: false,
            sequence_name: None,
            time: 0.0,
            carry: 0.0,
            warnings: Vec::new(),
        };
        runtime.reset_states();
        runtime
    }

    pub fn with_textures(mut self, textures: HashMap<usize, Arc<Texture2d>>, greyscale: HashMap<usize, Arc<Texture2d>>) -> Self {
        self.textures = textures;
        self.greyscale_textures = greyscale;
        self
    }

    pub fn has_particles(&self) -> bool {
        !self.models.is_empty()
    }
    pub fn is_playing(&self) -> bool {
        self.playing
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    pub fn current_time(&self) -> f64 {
        self.time
    }
    pub fn sequence_name(&self) -> &str {
        self.sequence_name.as_deref().unwrap_or(PARTICLE_PREVIEW_SEQUENCE)
    }
    pub fn warning_text(&self) -> String {
        self.warnings.join("; ")
    }

    pub fn set_overrides(&mut self, system_block_id: usize, overrides: ParticlePreviewOverrides) {
        self.overrides.insert(system_block_id, overrides);
    }

    /// Keeps overrides, play state, time and pause across a rebuild after an edit.
    pub fn restore_playback_from(&mut self, previous: &ParticleRuntime) {
        self.overrides = previous.overrides.clone();
        if !previous.playing {
            return;
        }
        self.play(previous.sequence_name());
        if previous.time > 0.0 {
            self.set_time(previous.time);
        }
        if previous.paused {
            self.pause();
        }
    }

    pub fn play(&mut self, sequence_name: &str) {
        self.sequence_name = (sequence_name != PARTICLE_PREVIEW_SEQUENCE).then(|| sequence_name.to_owned());
        self.playing = true;
        self.paused = false;
        self.time = 0.0;
        self.reset_states();
    }

    pub fn pause(&mut self) {
        if self.playing {
            self.paused = true;
        }
    }

    pub fn resume(&mut self) {
        if self.playing {
            self.paused = false;
        }
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.paused = false;
        self.time = 0.0;
        self.reset_states();
    }

    pub fn set_time(&mut self, seconds: f64) {
        let target = seconds.max(0.0);
        let (was_playing, was_paused) = (self.playing, self.paused);
        self.playing = true;
        self.paused = false;
        self.time = 0.0;
        self.reset_states();
        self.update(target);
        self.playing = was_playing;
        self.paused = was_paused;
        if !was_playing {
            self.time = target;
        }
    }

    pub fn update(&mut self, dt: f64) {
        if !self.playing || self.paused || dt <= 0.0 {
            return;
        }
        self.time += dt;
        self.carry += dt;
        while self.carry >= FIXED_STEP {
            self.step(FIXED_STEP);
            self.carry -= FIXED_STEP;
        }
    }

    fn step(&mut self, step: f64) {
        for i in 0..self.models.len() {
            if !matches!(self.models[i].support_level, ParticleSupportLevel::Supported | ParticleSupportLevel::Approximate) {
                continue;
            }
            let id = self.models[i].system_block_id;
            let scaled = step * self.override_of(id).time_scale.map_or(1.0, |t| t.max(0.0));
            let mut state = self.states.remove(&id).unwrap_or_default();
            advance(&mut state, scaled as f32);
            self.spawn(i, &mut state, scaled);
            self.states.insert(id, state);
        }
    }

    pub fn build_draw_batches(&self) -> Vec<RuntimeBatch> {
        self.models
            .iter()
            .filter_map(|m| {
                let state = self.states.get(&m.system_block_id)?;
                if state.particles.is_empty() {
                    return None;
                }
                let p = &state.particles;
                let atlas = if m.atlas_offsets.is_empty() { vec![[0.0, 1.0, 0.0, 1.0]] } else { m.atlas_offsets.iter().map(|o| o.map(|v| v as f32)).collect() };
                Some(RuntimeBatch {
                    batch: ParticleDrawBatch {
                        nif_id: m.nif_id.clone(),
                        system_block_id: m.system_block_id as i32,
                        positions: p.iter().map(|x| x.position).collect(),
                        colors: p.iter().map(|x| x.color).collect(),
                        sizes: p.iter().map(|x| x.size).collect(),
                        rotations: p.iter().map(|x| x.rotation).collect(),
                        atlas_indices: p.iter().map(|x| x.atlas_index).collect(),
                        atlas_offsets: atlas,
                        texture: self.textures.get(&m.system_block_id).cloned(),
                        greyscale_texture: self.greyscale_textures.get(&m.system_block_id).cloned(),
                        greyscale_color: m.greyscale_color,
                        greyscale_alpha: m.greyscale_alpha,
                    },
                    velocities: p.iter().map(|x| x.velocity).collect(),
                    shader_property_block_id: m.shader_property_block_id,
                    alpha_property_block_id: m.alpha_property_block_id,
                    emitter_object_block_id: m.emitter_object_block_id,
                })
            })
            .collect()
    }

    /// Positions rounded to 6 decimals, for comparing runs.
    pub fn snapshot_positions(&self, system_block_id: usize) -> Vec<[f64; 3]> {
        self.states.get(&system_block_id).map_or_else(Vec::new, |s| {
            s.particles.iter().map(|p| p.position.map(|v| (v as f64 * 1e6).round() / 1e6)).collect()
        })
    }

    fn reset_states(&mut self) {
        self.rng = StdRng::seed_from_u64(self.seed);
        self.states = self.models.iter().map(|m| (m.system_block_id, State::default())).collect();
        self.carry = 0.0;
        self.warnings = self.models.iter().map(ParticleSystemModel::warning_text).filter(|t| !t.is_empty()).collect();
    }

    fn override_of(&self, id: usize) -> ParticlePreviewOverrides {
        self.overrides.get(&id).copied().unwrap_or_default()
    }

    fn spawn(&mut self, model_index: usize, state: &mut State, dt: f64) {
        let m = &self.models[model_index];
        let o = self.override_of(m.system_block_id);
        let limit = m.max_particles.unwrap_or(256).clamp(0, MAX_PREVIEW_PARTICLES) as usize;
        let available = limit.saturating_sub(state.particles.len());
        if available == 0 {
            return;
        }
        let rate = o.spawn_rate.map_or_else(|| (limit as f64).clamp(8.0, 32.0), |r| r.max(0.0));
        state.spawn_carry += rate * dt;
        let count = (state.spawn_carry as usize).min(available);
        if count == 0 {
            return;
        }
        state.spawn_carry -= count as f64;

        let radius = m.emitter_radius.map_or(0.25, |r| r.max(0.001)) as f32;
        let speed = o.speed.or(m.emitter_speed).map_or(0.75, |s| s.max(0.0)) as f32;
        let speed_var = m.emitter_speed_variation.unwrap_or(0.0).max(0.0) as f32;
        let lifetime = o.lifetime.or(m.emitter_lifetime).map_or(2.5, |l| l.max(0.01)) as f32;
        let lifetime_var = m.emitter_lifetime_variation.unwrap_or(0.0).max(0.0) as f32;
        let color = o.color_tint.or(m.base_color).or(m.emitter_initial_color).unwrap_or([1.0; 4]).map(|c| c.clamp(0.0, 1.0) as f32);
        let atlas_count = m.atlas_offsets.len().max(1) as i32;
        let (emitter_type, decl, planar) = (m.emitter_type.clone(), m.emitter_declination, m.emitter_planar_angle);
        let (decl_var, planar_var) = (m.emitter_declination_variation.unwrap_or(0.0) as f32, m.emitter_planar_angle_variation.unwrap_or(0.0) as f32);
        let (initial_radius, radius_var) = (m.emitter_initial_radius, m.emitter_radius_variation.unwrap_or(0.0).max(0.0) as f32);
        let rng = &mut self.rng;

        let positions: Vec<[f32; 3]> = (0..count)
            .map(|_| match emitter_type.as_deref() {
                Some("NiPSysSphereEmitter") => {
                    let u = unit_vector(rng);
                    let r = rng.gen_range(0.0..radius);
                    u.map(|c| c * r)
                }
                Some("NiPSysCylinderEmitter") => {
                    let (a, r, h) = (rng.gen_range(0.0..TAU), rng.gen_range(0.0..radius), rng.gen_range(-radius..radius));
                    [a.cos() * r, a.sin() * r, h]
                }
                _ => std::array::from_fn(|_| rng.gen_range(-radius..radius)),
            })
            .collect();
        let speeds: Vec<f32> =
            (0..count).map(|_| if speed_var > 0.0 { rng.gen_range((speed - speed_var).max(0.0)..speed + speed_var) } else { speed }).collect();
        let directions: Vec<[f32; 3]> = if decl.is_none() && planar.is_none() {
            (0..count).map(|_| unit_vector(rng)).collect()
        } else {
            let angle = |rng: &mut StdRng, v: f32, var: f32| if var <= 0.0 { v } else { rng.gen_range(v - var..v + var) };
            let d: Vec<f32> = (0..count).map(|_| angle(rng, decl.unwrap_or(0.0) as f32, decl_var)).collect();
            let p: Vec<f32> = (0..count).map(|_| angle(rng, planar.unwrap_or(0.0) as f32, planar_var)).collect();
            d.iter().zip(&p).map(|(d, p)| [d.sin() * p.cos(), d.sin() * p.sin(), d.cos()]).collect()
        };
        let lifetimes: Vec<f32> = (0..count)
            .map(|_| if lifetime_var > 0.0 { rng.gen_range((lifetime - lifetime_var).max(0.01)..(lifetime + lifetime_var).max(0.01)) } else { lifetime })
            .collect();
        let sizes: Vec<f32> = (0..count)
            .map(|_| match initial_radius {
                None => rng.gen_range(0.08..0.18),
                Some(r) => {
                    let r = r.max(0.001) as f32;
                    if radius_var > 0.0 { rng.gen_range((r - radius_var).max(0.001)..(r + radius_var).max(0.001)) } else { r }
                }
            })
            .collect();
        let rotations: Vec<f32> = (0..count).map(|_| rng.gen_range(0.0..TAU)).collect();
        let atlas: Vec<i32> = (0..count).map(|_| rng.gen_range(0..atlas_count)).collect();
        for i in 0..count {
            state.particles.push(Particle {
                position: positions[i],
                velocity: directions[i].map(|c| c * speeds[i]),
                age: 0.0,
                lifetime: lifetimes[i],
                color,
                size: sizes[i],
                rotation: rotations[i],
                atlas_index: atlas[i],
            });
        }
    }
}

fn advance(state: &mut State, dt: f32) {
    for p in &mut state.particles {
        p.age += dt;
    }
    state.particles.retain(|p| p.age < p.lifetime);
    for p in &mut state.particles {
        for k in 0..3 {
            p.position[k] += p.velocity[k] * dt;
        }
    }
}

/// Normalised Gaussian vector (Box–Muller).
fn unit_vector(rng: &mut StdRng) -> [f32; 3] {
    let mut normal = || {
        let (u1, u2): (f64, f64) = (rng.gen_range(f64::EPSILON..1.0), rng.gen_range(0.0..1.0));
        ((-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()) as f32
    };
    let v = [normal(), normal(), normal()];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(0.0001);
    v.map(|c| c / len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(max: i64) -> ParticleSystemModel {
        ParticleSystemModel {
            nif_id: "main".into(),
            system_block_id: 10,
            name: "Smoke".into(),
            data_block_id: Some(11),
            emitter_block_id: Some(12),
            emitter_type: Some("NiPSysBoxEmitter".into()),
            modifier_block_ids: vec![12],
            modifier_types: vec!["NiPSysBoxEmitter".into()],
            max_particles: Some(max),
            atlas_offsets: vec![[0.0, 1.0, 0.0, 1.0]],
            support_level: ParticleSupportLevel::Supported,
            ..Default::default()
        }
    }

    fn fast() -> ParticlePreviewOverrides {
        ParticlePreviewOverrides { spawn_rate: Some(1000.0), ..Default::default() }
    }

    fn norm(v: [f32; 3]) -> f32 {
        (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
    }

    #[test]
    fn lifecycle_is_deterministic() {
        let mut r = ParticleRuntime::new(vec![model(8)], 1234);
        r.play(PARTICLE_PREVIEW_SEQUENCE);
        r.update(0.25);
        let first = r.snapshot_positions(10);
        assert!(!first.is_empty());
        r.stop();
        r.play(PARTICLE_PREVIEW_SEQUENCE);
        r.update(0.25);
        assert_eq!(r.snapshot_positions(10), first);
        r.stop();
        assert!(!r.is_playing() && r.snapshot_positions(10).is_empty());
        assert!(!ParticleRuntime::new(vec![], 2).has_particles());
    }

    #[test]
    fn pause_freezes_and_unsupported_or_zero_do_not_spawn() {
        let mut r = ParticleRuntime::new(vec![model(8)], 5);
        r.play(PARTICLE_PREVIEW_SEQUENCE);
        r.update(0.25);
        let before = r.snapshot_positions(10);
        r.pause();
        r.update(1.0);
        assert_eq!(r.snapshot_positions(10), before);
        assert!(r.is_paused());

        let mut zero = ParticleRuntime::new(vec![model(0)], 3);
        zero.play(PARTICLE_PREVIEW_SEQUENCE);
        zero.update(1.0);
        assert!(zero.build_draw_batches().is_empty());

        let diag = ParticleSystemModel { system_block_id: 20, support_level: ParticleSupportLevel::DiagnosticOnly, ..model(8) };
        let unsup = ParticleSystemModel { system_block_id: 30, support_level: ParticleSupportLevel::Unsupported, ..model(8) };
        let mut r = ParticleRuntime::new(vec![diag, unsup], 4);
        r.play(PARTICLE_PREVIEW_SEQUENCE);
        r.update(1.0);
        assert!(r.build_draw_batches().is_empty());
    }

    #[test]
    fn rebuilt_runtime_restores_playback() {
        let mut old = ParticleRuntime::new(vec![model(16)], 23);
        old.set_overrides(10, fast());
        old.play(PARTICLE_PREVIEW_SEQUENCE);
        old.update(0.10);
        let edited = ParticleSystemModel { emitter_speed: Some(9.0), emitter_speed_variation: Some(0.0), ..model(16) };
        let mut new = ParticleRuntime::new(vec![edited], 23);
        new.restore_playback_from(&old);
        assert!(new.is_playing());
        assert_eq!(new.current_time(), old.current_time());
        assert_eq!(new.overrides, old.overrides);
        let [b] = new.build_draw_batches().try_into().ok().unwrap();
        assert!(b.velocities.iter().all(|v| (norm(*v) - 9.0).abs() < 1e-4));
    }

    #[test]
    fn seeking_matches_playback() {
        let mut r = ParticleRuntime::new(vec![model(16)], 9);
        r.play(PARTICLE_PREVIEW_SEQUENCE);
        r.update(0.5);
        let played = r.snapshot_positions(10);
        r.set_time(0.5);
        assert_eq!(r.snapshot_positions(10), played);

        let mut a = ParticleRuntime::new(vec![model(16)], 11);
        a.play(PARTICLE_PREVIEW_SEQUENCE);
        a.update(0.25);
        a.update(0.25);
        let mut b = ParticleRuntime::new(vec![model(16)], 11);
        b.play(PARTICLE_PREVIEW_SEQUENCE);
        b.set_time(0.5);
        assert_eq!(b.snapshot_positions(10), a.snapshot_positions(10));

        let mut one = ParticleRuntime::new(vec![model(64)], 12);
        one.set_overrides(10, fast());
        one.play(PARTICLE_PREVIEW_SEQUENCE);
        one.update(0.02);
        let mut split = ParticleRuntime::new(vec![model(64)], 12);
        split.set_overrides(10, fast());
        split.play(PARTICLE_PREVIEW_SEQUENCE);
        split.update(0.01);
        split.update(0.01);
        assert_eq!(split.snapshot_positions(10), one.snapshot_positions(10));
    }

    #[test]
    fn uses_model_emitter_and_material_fields() {
        let m = ParticleSystemModel {
            emitter_type: Some("NiPSysSphereEmitter".into()),
            base_color: Some([0.2, 0.4, 0.8, 0.5]),
            emitter_speed: Some(6.0),
            emitter_lifetime: Some(1.25),
            emitter_initial_radius: Some(2.0),
            emitter_radius: Some(10.0),
            greyscale_color: true,
            ..model(8)
        };
        let mut r = ParticleRuntime::new(vec![m], 13);
        r.set_overrides(10, fast());
        r.play(PARTICLE_PREVIEW_SEQUENCE);
        r.update(0.02);
        let [b] = r.build_draw_batches().try_into().ok().unwrap();
        assert_eq!((b.batch.nif_id.as_str(), b.batch.system_block_id), ("main", 10));
        assert!(b.velocities.iter().all(|v| (norm(*v) - 6.0).abs() < 1e-4));
        assert!(b.batch.colors.iter().all(|c| *c == [0.2, 0.4, 0.8, 0.5]));
        assert!(b.batch.sizes.iter().all(|s| *s == 2.0));
        assert!(b.batch.positions.iter().map(|p| norm(*p)).fold(0.0, f32::max) > 1.0);
        assert!(r.states[&10].particles.iter().all(|p| p.lifetime == 1.25));
        assert!(b.batch.greyscale_color && !b.batch.greyscale_alpha);
    }

    #[test]
    fn uses_emitter_direction_angles() {
        let m = ParticleSystemModel {
            emitter_speed: Some(4.0),
            emitter_declination: Some(std::f64::consts::FRAC_PI_2),
            emitter_planar_angle: Some(0.0),
            ..model(4)
        };
        let mut r = ParticleRuntime::new(vec![m], 19);
        r.set_overrides(10, fast());
        r.play(PARTICLE_PREVIEW_SEQUENCE);
        r.update(0.02);
        let [b] = r.build_draw_batches().try_into().ok().unwrap();
        assert!(b.velocities.iter().all(|v| (v[0] - 4.0).abs() < 1e-5 && v[1].abs() < 1e-5 && v[2].abs() < 1e-5));
    }
}
