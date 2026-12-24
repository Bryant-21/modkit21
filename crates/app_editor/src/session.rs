//! Per-NIF editor state carried in `mesh_workspace::NifSession::extra`.

use mesh_workspace::{NifRegistry, NifSession};

use crate::anim::manager::AnimationManager;
use crate::particles::model::{ParticleSystemModel, build_particle_models};
use crate::particles::runtime::ParticleRuntime;

pub struct EditorSessionState {
    pub anim_manager: AnimationManager,
    pub particle_runtime: Option<ParticleRuntime>,
    /// Kept apart from the runtime because the particle builder swaps the runtime for its preview.
    pub particle_models: Vec<ParticleSystemModel>,
}

impl Default for EditorSessionState {
    fn default() -> Self {
        Self { anim_manager: AnimationManager::new(), particle_runtime: None, particle_models: Vec::new() }
    }
}

impl EditorSessionState {
    pub fn particles_mut(&mut self) -> Option<&mut ParticleRuntime> {
        self.particle_runtime.as_mut().filter(|r| r.has_particles())
    }

    pub fn particles(&self) -> Option<&ParticleRuntime> {
        self.particle_runtime.as_ref().filter(|r| r.has_particles())
    }
}

pub type EditorSession = NifSession<EditorSessionState>;

/// The app calls it on load and on every scene rebuild.
pub fn refresh_particle_models(session: &mut EditorSession) {
    session.extra.particle_models = build_particle_models(&session.nif, &session.nif_id);
}
pub type EditorRegistry = NifRegistry<EditorSessionState>;
