use serde_json::{Map, Value, json};

use super::builder_model::{
    BlendPreset, EmissionShape, ModifierKind, ParticleModifierDraft, ParticleSystemDraft, ParticleSystemKind,
};

pub struct CatalogEntry<K> {
    pub kind: K,
    pub friendly_name: &'static str,
    pub description: &'static str,
}

pub fn system_kind_entry(kind: ParticleSystemKind) -> CatalogEntry<ParticleSystemKind> {
    use ParticleSystemKind::*;
    let (friendly_name, description) = match kind {
        Emitter => ("Emitter", "General sprite particles emitted from a simple shape."),
        Bomb => ("Bomb", "A short burst that expands quickly from a center point."),
        Ribbon => ("Ribbon", "A connected trail or beam that follows a path."),
        MeshParticles => ("Mesh Particles", "Particles emitted from small mesh instances instead of flat sprites."),
        Legacy => ("Legacy", "Compatibility draft for older particle systems with raw overrides."),
    };
    CatalogEntry { kind, friendly_name, description }
}

pub fn emission_shape_entry(kind: EmissionShape) -> CatalogEntry<EmissionShape> {
    use EmissionShape::*;
    let (friendly_name, description) = match kind {
        Point => ("Point", "Emit from a single origin."),
        Sphere => ("Sphere", "Emit from a rounded volume."),
        Box => ("Box", "Emit from a rectangular volume."),
        Cone => ("Cone", "Emit outward through a cone angle."),
        Cylinder => ("Cylinder", "Emit from a cylindrical volume."),
        Disc => ("Disc", "Emit across a flat circular area."),
    };
    CatalogEntry { kind, friendly_name, description }
}

pub fn blend_preset_entry(kind: BlendPreset) -> CatalogEntry<BlendPreset> {
    use BlendPreset::*;
    let (friendly_name, description) = match kind {
        Additive => ("Additive", "Bright particles that add light."),
        Alpha => ("Alpha", "Standard transparent particles."),
        SoftAdditive => ("Soft Additive", "Additive particles with softer edges."),
        Multiply => ("Multiply", "Darkening particles such as soot or shadow."),
    };
    CatalogEntry { kind, friendly_name, description }
}

pub fn modifier_entry(kind: ModifierKind) -> CatalogEntry<ModifierKind> {
    use ModifierKind::*;
    let (friendly_name, description) = match kind {
        Gravity => ("Gravity", "Pull particles in a direction over time."),
        Drag => ("Drag", "Slow particles as they travel."),
        Wind => ("Wind", "Push particles sideways with a steady force."),
        Rotation => ("Rotation", "Spin particles during their lifetime."),
        SizeOverLife => ("Size Over Life", "Scale particles along a lifetime curve."),
        ColorOverLife => ("Color Over Life", "Tint particles along a lifetime gradient."),
        AlphaOverLife => ("Alpha Over Life", "Fade particles in or out over time."),
        Collision => ("Collision", "Bounce or stop particles when they hit nearby geometry."),
        SpawnRate => ("Spawn Rate", "Change emission rate while the effect plays."),
    };
    CatalogEntry { kind, friendly_name, description }
}

pub fn modifier_default_settings(kind: ModifierKind) -> Map<String, Value> {
    use ModifierKind::*;
    let value = match kind {
        Gravity => json!({"strength": 1.0, "direction": [0.0, 0.0, -1.0]}),
        Drag => json!({"amount": 0.2}),
        Wind => json!({"strength": 0.5, "direction": [1.0, 0.0, 0.0]}),
        Rotation => json!({"degrees_per_second": 90.0}),
        SizeOverLife => json!({"curve": [1.0, 0.75, 0.0]}),
        ColorOverLife => json!({"start_color": [1.0, 1.0, 1.0, 1.0], "end_color": [1.0, 1.0, 1.0, 0.0]}),
        AlphaOverLife => json!({"curve": [0.0, 1.0, 0.0]}),
        Collision => json!({"bounce": 0.25}),
        SpawnRate => json!({"curve": [1.0, 1.0]}),
    };
    let Value::Object(map) = value else { unreachable!() };
    map
}

pub fn modifier_draft(kind: ModifierKind) -> ParticleModifierDraft {
    ParticleModifierDraft::new(kind, modifier_entry(kind).friendly_name).with_settings(modifier_default_settings(kind))
}

pub const PRESET_KEYS: [&str; 5] = ["smoke_puff", "spark_burst", "magic_glow", "falling_embers", "beam_ribbon"];

pub fn build_preset(key: &str) -> Option<ParticleSystemDraft> {
    use ModifierKind::*;
    #[allow(clippy::type_complexity)]
    let (kind, name, shape, texture, lifetime, rate, speed, spread, size, color, alpha, blend, modifiers): (
        ParticleSystemKind,
        &str,
        EmissionShape,
        &str,
        f64,
        f64,
        f64,
        f64,
        f64,
        [f64; 4],
        f64,
        BlendPreset,
        &[ModifierKind],
    ) = match key {
        "smoke_puff" => (ParticleSystemKind::Emitter, "Smoke Puff", EmissionShape::Sphere, r"textures\effects\smoke.dds", 2.5, 18.0, 0.35, 35.0, 1.4, [0.55, 0.55, 0.55, 0.75], 0.75, BlendPreset::Alpha, &[Drag, SizeOverLife, AlphaOverLife]),
        "spark_burst" => (ParticleSystemKind::Bomb, "Spark Burst", EmissionShape::Point, r"textures\effects\spark.dds", 0.6, 80.0, 5.0, 65.0, 0.08, [1.0, 0.75, 0.25, 1.0], 1.0, BlendPreset::Additive, &[Gravity, Collision]),
        "magic_glow" => (ParticleSystemKind::Emitter, "Magic Glow", EmissionShape::Disc, r"textures\effects\magicglow.dds", 1.8, 24.0, 0.15, 20.0, 0.8, [0.35, 0.65, 1.0, 0.85], 0.85, BlendPreset::SoftAdditive, &[Rotation, ColorOverLife, AlphaOverLife]),
        "falling_embers" => (ParticleSystemKind::Emitter, "Falling Embers", EmissionShape::Box, r"textures\effects\embers.dds", 3.0, 12.0, 0.45, 15.0, 0.12, [1.0, 0.35, 0.08, 0.9], 0.9, BlendPreset::Additive, &[Gravity, Wind, AlphaOverLife]),
        "beam_ribbon" => (ParticleSystemKind::Ribbon, "Beam Ribbon", EmissionShape::Cone, r"textures\effects\beam.dds", 0.9, 36.0, 2.0, 5.0, 0.3, [0.6, 0.9, 1.0, 0.95], 0.95, BlendPreset::SoftAdditive, &[SizeOverLife, AlphaOverLife]),
        _ => return None,
    };
    Some(ParticleSystemDraft {
        kind,
        display_name: name.into(),
        emission_shape: shape,
        texture_path: Some(texture.into()),
        lifetime,
        emission_rate: rate,
        speed,
        spread_degrees: spread,
        particle_size: size,
        color_rgba: color,
        alpha,
        blend,
        modifiers: modifiers.iter().map(|&m| modifier_draft(m)).collect(),
        ..ParticleSystemDraft::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_covers_every_kind_and_presets_are_valid() {
        for &k in ModifierKind::ALL {
            assert_eq!(modifier_draft(k).kind, k);
            assert!(!modifier_default_settings(k).is_empty());
        }
        for key in PRESET_KEYS {
            let d = build_preset(key).unwrap();
            assert!(!d.display_name.is_empty() && d.lifetime > 0.0 && (0.0..=1.0).contains(&d.alpha));
        }
        assert!(build_preset("nope").is_none());
        assert_eq!(build_preset("spark_burst").unwrap().alpha, 1.0);
        assert_eq!(build_preset("smoke_puff").unwrap().modifiers[1].settings["curve"], json!([1.0, 0.75, 0.0]));
    }
}
