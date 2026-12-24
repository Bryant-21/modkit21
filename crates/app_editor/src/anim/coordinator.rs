//! Cross-NIF playback: a sequence name plays on every session
//! that has it, and every session's particle runtime follows along.

use std::collections::BTreeMap;

use super::manager::SoundEvent;
use crate::particles::runtime::PARTICLE_PREVIEW_SEQUENCE;
use crate::session::{EditorRegistry, EditorSession};

#[derive(Default)]
pub struct AnimationCoordinator {
    pub current_sequence_name: Option<String>,
}

fn for_each_session(registry: &mut EditorRegistry, mut f: impl FnMut(&mut EditorSession)) {
    let ids: Vec<String> = registry.all_sessions().iter().map(|s| s.nif_id.clone()).collect();
    for id in ids {
        if let Some(session) = registry.get_session_mut(&id) {
            f(session);
        }
    }
}

impl AnimationCoordinator {
    pub fn play(&mut self, registry: &mut EditorRegistry, name: &str) {
        self.current_sequence_name = Some(name.to_owned());
        for_each_session(registry, |s| {
            if name != PARTICLE_PREVIEW_SEQUENCE && s.extra.anim_manager.has_sequence(name) {
                s.extra.anim_manager.play(name, Some(&mut s.scene_root));
            }
            if let Some(r) = s.extra.particles_mut() {
                r.play(name);
            }
        });
    }

    /// Selects without starting playback.
    pub fn select(&mut self, registry: &mut EditorRegistry, name: &str) {
        self.current_sequence_name = Some(name.to_owned());
        for_each_session(registry, |s| {
            if name == PARTICLE_PREVIEW_SEQUENCE || s.extra.anim_manager.has_sequence(name) {
                s.extra.anim_manager.select_sequence(name);
            }
        });
    }

    pub fn pause(&mut self, registry: &mut EditorRegistry) {
        for_each_session(registry, |s| {
            s.extra.anim_manager.pause();
            if let Some(r) = s.extra.particles_mut() {
                r.pause();
            }
        });
    }

    pub fn resume(&mut self, registry: &mut EditorRegistry) {
        for_each_session(registry, |s| {
            s.extra.anim_manager.resume();
            if let Some(r) = s.extra.particles_mut() {
                r.resume();
            }
        });
    }

    pub fn stop(&mut self, registry: &mut EditorRegistry) {
        self.current_sequence_name = None;
        for_each_session(registry, |s| {
            s.extra.anim_manager.stop(Some(&mut s.scene_root));
            if let Some(r) = s.extra.particles_mut() {
                r.stop();
            }
        });
    }

    pub fn set_time(&mut self, registry: &mut EditorRegistry, t: f64) {
        for_each_session(registry, |s| {
            s.extra.anim_manager.set_time(t, Some(&mut s.scene_root));
            if let Some(r) = s.extra.particles_mut() {
                r.set_time(t);
            }
        });
    }

    /// Advances every session; returns the sound events fired, tagged with their NIF id.
    pub fn update(&mut self, registry: &mut EditorRegistry, dt: f64) -> Vec<(String, SoundEvent)> {
        let mut fired = Vec::new();
        for_each_session(registry, |s| {
            let events = s.extra.anim_manager.update(dt, Some(&mut s.scene_root));
            fired.extend(events.into_iter().map(|e| (s.nif_id.clone(), e)));
            if let Some(r) = s.extra.particles_mut() {
                r.update(dt);
            }
        });
        fired
    }

    /// `{sequence name: [nif ids that have it]}`, plus the particle preview when any session has particles.
    pub fn get_all_sequences(&self, registry: &EditorRegistry) -> BTreeMap<String, Vec<String>> {
        let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut particle_sessions = Vec::new();
        for s in registry.all_sessions() {
            for name in s.extra.anim_manager.sequence_names() {
                result.entry(name).or_default().push(s.nif_id.clone());
            }
            if s.extra.particles().is_some() {
                particle_sessions.push(s.nif_id.clone());
            }
        }
        if !particle_sessions.is_empty() {
            result.entry(PARTICLE_PREVIEW_SEQUENCE.into()).or_insert(particle_sessions);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use nif_core::model::{NifFile, NifValue};
    use renderer::SceneNode;

    use super::*;
    use crate::anim::manager::AnimationManager;
    use crate::particles::builder_model::{ParticleEffectDraft, ParticleSystemDraft};
    use crate::particles::preview::build_preview_runtime_for_draft;

    fn nif_with(sequences: &[&str]) -> NifFile {
        let mut nif = NifFile::new("fo4");
        for name in sequences {
            let id = nif.add_block("NiControllerSequence", None);
            nif.blocks[id].set_field("Name", NifValue::String((*name).into()));
            nif.blocks[id].set_field("Stop Time", NifValue::Float(1.0));
        }
        nif
    }

    fn registry(main: &[&str], child: &[&str], particles: bool) -> EditorRegistry {
        let mut reg = EditorRegistry::default();
        for (id, seqs) in [("main", main), ("child_0", child)] {
            let mut session = EditorSession::new(id, nif_with(seqs), format!("{id}.nif"), SceneNode::new("root", None, id));
            session.extra.anim_manager.scan(Some(&session.nif));
            if particles && id == "child_0" {
                let draft = ParticleEffectDraft::new("x", vec![ParticleSystemDraft::default()], None).unwrap();
                session.extra.particle_runtime = Some(build_preview_runtime_for_draft(&draft, 7));
            }
            if id != "main" {
                session.parent_nif_id = Some("main".into());
            }
            reg.add_session(session);
        }
        reg
    }

    fn mgr<'a>(reg: &'a EditorRegistry, id: &str) -> &'a AnimationManager {
        &reg.get_session(id).unwrap().extra.anim_manager
    }

    #[test]
    fn play_select_stop_fan_out_by_sequence_name() {
        let mut reg = registry(&["idle", "fire"], &["idle"], false);
        let mut coord = AnimationCoordinator::default();
        coord.play(&mut reg, "fire");
        assert!(mgr(&reg, "main").is_playing() && !mgr(&reg, "child_0").is_playing());
        coord.play(&mut reg, "idle");
        assert!(mgr(&reg, "main").is_playing() && mgr(&reg, "child_0").is_playing());
        coord.stop(&mut reg);
        assert!(!mgr(&reg, "main").is_playing() && coord.current_sequence_name.is_none());
        coord.select(&mut reg, "idle");
        assert!(mgr(&reg, "child_0").is_paused() && !mgr(&reg, "child_0").is_playing());
        coord.resume(&mut reg);
        coord.update(&mut reg, 0.25);
        assert!((mgr(&reg, "child_0").current_time() - 0.25).abs() < 1e-9);
    }

    #[test]
    fn get_all_sequences_and_particle_fan_out() {
        let mut reg = registry(&["idle", "fire"], &["idle", "zoom"], true);
        let mut coord = AnimationCoordinator::default();
        let seqs = coord.get_all_sequences(&reg);
        assert_eq!(seqs["idle"], ["main", "child_0"]);
        assert_eq!(seqs["fire"], ["main"]);
        assert_eq!(seqs["zoom"], ["child_0"]);
        assert_eq!(seqs[PARTICLE_PREVIEW_SEQUENCE], ["child_0"]);

        coord.play(&mut reg, PARTICLE_PREVIEW_SEQUENCE);
        assert!(!mgr(&reg, "child_0").is_playing(), "the preview sequence never reaches the animation manager");
        let runtime_playing = |reg: &EditorRegistry| reg.get_session("child_0").unwrap().extra.particles().unwrap().is_playing();
        assert!(runtime_playing(&reg));
        coord.update(&mut reg, 0.1);
        let runtime_paused = |reg: &EditorRegistry| reg.get_session("child_0").unwrap().extra.particles().unwrap().is_paused();
        coord.pause(&mut reg);
        assert!(runtime_paused(&reg));
        coord.resume(&mut reg);
        assert!(runtime_playing(&reg) && !runtime_paused(&reg));
        coord.stop(&mut reg);
        assert!(!runtime_playing(&reg));
    }
}
