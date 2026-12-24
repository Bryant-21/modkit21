use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimConfig {
    pub substeps: i32,
    pub constraint_iters: i32,
    pub gravity_z: f32,
    pub wind: [f32; 3],
    pub damping: f32,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            substeps: 2,
            constraint_iters: 12,
            gravity_z: -686.7,
            wind: [0.0; 3],
            damping: 0.999,
        }
    }
}

impl SimConfig {
    pub fn to_json(&self) -> String {
        json!({
            "substeps": self.substeps,
            "constraint_iterations": self.constraint_iters,
            "gravity": [0.0, 0.0, self.gravity_z],
            "wind": self.wind,
            "damping": self.damping,
        })
        .to_string()
    }
}

/// `(blob, positions_json, prev_positions_json, config_json) -> {"positions", "prev_positions"}`.
pub type StepFn<'a> = dyn FnMut(&[u8], &str, &str, &str) -> anyhow::Result<String> + 'a;

#[derive(Debug, Clone, PartialEq)]
pub struct NativeSimState {
    pub blob: Vec<u8>,
    pub num_particles: usize,
    pub fixed_count: usize,
    pub positions: Vec<[f32; 3]>,
    pub prev_positions: Vec<[f32; 3]>,
    pub velocities: Vec<[f32; 3]>,
    /// Particles that did not move between T=0 and T=1.
    pub fixed_mask: Vec<bool>,
    pub frame_count: u32,
    pub initial_positions: Vec<[f32; 3]>,
}

fn positions(v: &Value, key: &str) -> anyhow::Result<Vec<[f32; 3]>> {
    let arr = v[key]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing {key}"))?;
    Ok(arr
        .iter()
        .map(|p| {
            let at = |i: usize| p[i].as_f64().unwrap_or(0.0) as f32;
            [at(0), at(1), at(2)]
        })
        .collect())
}

impl NativeSimState {
    pub fn new(blob: Vec<u8>, initial: Vec<[f32; 3]>, fixed_count: usize, fixed_mask: Vec<bool>) -> Self {
        Self {
            blob,
            num_particles: initial.len(),
            fixed_count,
            prev_positions: initial.clone(),
            velocities: vec![[0.0; 3]; initial.len()],
            positions: initial.clone(),
            fixed_mask,
            frame_count: 0,
            initial_positions: initial,
        }
    }

    /// T=0 positions from the blob; the fixed mask is estimated from which particles stay put at T=1.
    pub fn from_blob(blob: Vec<u8>) -> anyhow::Result<Self> {
        let r0: Value = serde_json::from_str(&havok::api::cloth_simulate_from_blob(&blob, 0, None)?)?;
        let initial = positions(&r0, "positions")?;
        let r1: Value = serde_json::from_str(&havok::api::cloth_simulate_from_blob(&blob, 1, None)?)?;
        let pos1 = positions(&r1, "positions")?;
        let fixed_mask = initial
            .iter()
            .zip(&pos1)
            .map(|(a, b)| {
                let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() < 0.01
            })
            .collect();
        let mut state = Self::new(blob, initial, r0["fixed_count"].as_u64().unwrap_or(0) as usize, fixed_mask);
        state.num_particles = r0["n_particles"].as_u64().map_or(state.num_particles, |n| n as usize);
        Ok(state)
    }

    pub fn step(&mut self, config: &SimConfig) -> anyhow::Result<()> {
        self.step_with(config, &mut |blob, p, pp, c| {
            Ok(havok::api::cloth_step_from_blob_state(blob, p, pp, Some(c))?)
        })
    }

    /// Leaves the state untouched when the step fails.
    pub fn step_with(&mut self, config: &SimConfig, step: &mut StepFn<'_>) -> anyhow::Result<()> {
        let next = self.frame_count + 1;
        let result = step(
            &self.blob,
            &serde_json::to_string(&self.positions)?,
            &serde_json::to_string(&self.prev_positions)?,
            &config.to_json(),
        )
        .and_then(|text| {
            let v: Value = serde_json::from_str(&text)?;
            Ok((positions(&v, "positions")?, positions(&v, "prev_positions")?))
        });
        let (new_positions, new_prev) = match result {
            Ok(r) => r,
            Err(err) => {
                log::warn!("cloth simulation failed at frame {next}: {err}");
                return Err(err);
            }
        };
        self.velocities = new_positions
            .iter()
            .zip(&new_prev)
            .map(|(p, q)| [p[0] - q[0], p[1] - q[1], p[2] - q[2]])
            .collect();
        self.prev_positions = new_prev;
        self.positions = new_positions;
        self.frame_count = next;
        Ok(())
    }

    pub fn reset(&mut self) {
        self.frame_count = 0;
        self.positions = self.initial_positions.clone();
        self.prev_positions = self.initial_positions.clone();
        self.velocities = vec![[0.0; 3]; self.positions.len()];
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub solver: Option<NativeSimState>,
    pub playing: bool,
    pub frame_count: u32,
    pub step_ms: f64,
    /// At most 60.
    pub fps_samples: Vec<f64>,
    pub config: SimConfig,
    pub show_velocities: bool,
    pub velocity_scale: f32,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            solver: None,
            playing: false,
            frame_count: 0,
            step_ms: 0.0,
            fps_samples: Vec::new(),
            config: SimConfig::default(),
            show_velocities: false,
            velocity_scale: 0.05,
        }
    }
}

impl Preview {
    /// Builds the solver from the scene's current cloth blob (template cloth is not on disk until exported).
    pub fn ensure_solver(&mut self, scene: &crate::scene::ClothScene) -> bool {
        if self.solver.is_some() {
            return true;
        }
        if !scene.loaded() {
            return false;
        }
        let built = scene
            .blob
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no cloth blob"))
            .and_then(NativeSimState::from_blob);
        match built {
            Ok(state) => {
                log::info!(
                    "Built native sim state: {} particles ({} fixed)",
                    state.num_particles,
                    state.fixed_count
                );
                self.solver = Some(state);
                true
            }
            Err(err) => {
                log::error!("Failed to build native sim state: {err}");
                false
            }
        }
    }

    pub fn invalidate(&mut self) {
        self.solver = None;
        self.playing = false;
    }
}
