//! Synthetic particle models for previewing an unsaved builder draft.

use super::authoring::emitter_type_for;
use super::builder_model::{ModifierKind, ParticleEffectDraft, ParticleSystemDraft};
use super::model::{ParticleSupportLevel, ParticleSystemModel, ParticleWarning};
use super::runtime::ParticleRuntime;

const SYNTHETIC_BLOCK_BASE: usize = 1_000_000;
const SYNTHETIC_BLOCK_STRIDE: usize = 100;

fn preview_modifier_type(kind: ModifierKind) -> &'static str {
    use ModifierKind::*;
    match kind {
        Gravity => "NiPSysGravityModifier",
        Drag => "NiPSysDragModifier",
        Wind => "BSWindModifier",
        Rotation => "NiPSysRotationModifier",
        SizeOverLife => "BSPSysScaleModifier",
        ColorOverLife | AlphaOverLife => "BSPSysSimpleColorModifier",
        Collision => "NiPSysColliderManager",
        SpawnRate => "NiPSysSpawnModifier",
    }
}

fn atlas_offset(s: &ParticleSystemDraft) -> [f64; 4] {
    let (rows, cols) = (s.atlas_rows.max(1), s.atlas_columns.max(1));
    let index = s.subtexture_index.min(rows * cols - 1);
    let (w, h) = (1.0 / cols as f64, 1.0 / rows as f64);
    let (u, v) = ((index % cols) as f64 * w, (index / cols) as f64 * h);
    [u, u + w, v, v + h]
}

fn preview_model(s: &ParticleSystemDraft, index: usize, nif_id: &str) -> ParticleSystemModel {
    let base = SYNTHETIC_BLOCK_BASE + index * SYNTHETIC_BLOCK_STRIDE;
    let emitter_type = emitter_type_for(s.emission_shape);
    let enabled: Vec<(usize, _)> = s.modifiers.iter().enumerate().filter(|(_, m)| m.enabled).collect();
    let color = [s.color_rgba[0], s.color_rgba[1], s.color_rgba[2], s.alpha];
    let spread = s.spread_degrees.to_radians();
    ParticleSystemModel {
        nif_id: nif_id.into(),
        system_block_id: base,
        name: s.display_name.clone(),
        data_block_id: Some(base + 1),
        shader_property_block_id: Some(base + 2),
        alpha_property_block_id: Some(base + 3),
        controller_block_id: Some(base + 4),
        emitter_block_id: Some(base + 5),
        emitter_type: Some(emitter_type.into()),
        modifier_block_ids: std::iter::once(base + 5).chain(enabled.iter().map(|(i, _)| base + 10 + i)).collect(),
        modifier_types: std::iter::once(emitter_type.to_owned()).chain(enabled.iter().map(|(_, m)| preview_modifier_type(m.kind).to_owned())).collect(),
        world_space: true,
        max_particles: Some(64f64.max((s.emission_rate * s.lifetime.max(0.01)).ceil()) as i64),
        atlas_offsets: vec![atlas_offset(s)],
        source_texture: s.texture_path.clone(),
        base_color: Some(color),
        emitter_initial_color: Some(color),
        emitter_speed: Some(s.speed),
        emitter_declination: Some(0.0),
        emitter_declination_variation: Some(spread),
        emitter_planar_angle: Some(0.0),
        emitter_planar_angle_variation: Some(spread),
        emitter_lifetime: Some(s.lifetime),
        emitter_initial_radius: Some(s.particle_size),
        emitter_radius: Some(s.particle_size),
        support_level: ParticleSupportLevel::Supported,
        warnings: enabled
            .iter()
            .map(|(i, m)| ParticleWarning {
                block_id: base + 10 + i,
                message: format!("{} preview is approximate; saved modifier behavior is not simulated.", m.display_name),
                severity: "warning",
            })
            .collect(),
        ..Default::default()
    }
}

pub fn build_preview_models_for_draft(draft: &ParticleEffectDraft, nif_id: &str) -> Vec<ParticleSystemModel> {
    draft.systems.iter().enumerate().map(|(i, s)| preview_model(s, i, nif_id)).collect()
}

pub fn build_preview_runtime_for_draft(draft: &ParticleEffectDraft, seed: u64) -> ParticleRuntime {
    ParticleRuntime::new(build_preview_models_for_draft(draft, "draft"), seed)
}

#[cfg(test)]
mod tests {
    use super::super::builder_model::{EmissionShape, ParticleModifierDraft};
    use super::super::catalog::build_preset;
    use super::*;

    #[test]
    fn smoke_preset_builds_supported_preview_model() {
        let system = ParticleSystemDraft { atlas_rows: 2, atlas_columns: 4, subtexture_index: 6, ..build_preset("smoke_puff").unwrap() };
        let draft = ParticleEffectDraft::new("Smoke", vec![system], None).unwrap();
        let [m] = build_preview_models_for_draft(&draft, "draft-nif").try_into().unwrap();
        assert_eq!((m.nif_id.as_str(), m.system_block_id), ("draft-nif", 1_000_000));
        assert_eq!((m.data_block_id, m.emitter_block_id), (Some(1_000_001), Some(1_000_005)));
        assert_eq!(m.base_color, Some([0.55, 0.55, 0.55, 0.75]));
        assert_eq!((m.max_particles, m.emitter_type.as_deref()), (Some(64), Some("NiPSysSphereEmitter")));
        assert_eq!(m.emitter_declination_variation, Some(35f64.to_radians()));
        assert_eq!(m.atlas_offsets, [[0.5, 0.75, 0.5, 1.0]]);
        assert_eq!(m.modifier_types, ["NiPSysSphereEmitter", "NiPSysDragModifier", "BSPSysScaleModifier", "BSPSysSimpleColorModifier"]);
        let text = m.warning_text();
        assert!(text.contains("Drag") && text.contains("Size Over Life") && text.contains("preview is approximate"));
    }

    #[test]
    fn shapes_and_disabled_modifiers() {
        let systems = [EmissionShape::Point, EmissionShape::Sphere, EmissionShape::Disc]
            .map(|shape| ParticleSystemDraft { emission_shape: shape, ..Default::default() })
            .into();
        let draft = ParticleEffectDraft::new("x", systems, None).unwrap();
        let types: Vec<_> = build_preview_models_for_draft(&draft, "draft").into_iter().map(|m| m.emitter_type.unwrap()).collect();
        assert_eq!(types, ["NiPSysBoxEmitter", "NiPSysSphereEmitter", "NiPSysCylinderEmitter"]);
        let mut gravity = ParticleModifierDraft::new(ModifierKind::Gravity, "Gravity");
        gravity.enabled = false;
        let s = ParticleSystemDraft { modifiers: vec![gravity, ParticleModifierDraft::new(ModifierKind::Wind, "Wind")], ..Default::default() };
        let m = build_preview_models_for_draft(&ParticleEffectDraft::new("x", vec![s], None).unwrap(), "draft").remove(0);
        assert!(!m.modifier_types.contains(&"NiPSysGravityModifier".into()) && !m.warning_text().contains("Gravity"));
        assert!(m.modifier_types.contains(&"BSWindModifier".into()) && m.warning_text().contains("Wind"));
        assert_eq!(m.modifier_block_ids, [1_000_005, 1_000_011]);
    }
}
