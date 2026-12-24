//! Friendly, value-typed particle effect drafts edited by the builder.
//! Every edit returns a new draft; index errors are `Err`.

use serde_json::{Map, Value};

macro_rules! value_enum {
    ($name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn value(self) -> &'static str {
                match self { $($name::$variant => $value),+ }
            }

            /// Accepts the value or the enum name (`SIZE_OVER_LIFE`); every name kebab-cased is its value.
            pub fn parse(text: &str) -> Option<Self> {
                let normalized = text.to_lowercase().replace('_', "-");
                Self::ALL.iter().copied().find(|v| v.value() == normalized)
            }
        }
    };
}

value_enum!(ParticleSystemKind { Emitter => "emitter", Bomb => "bomb", Ribbon => "ribbon", MeshParticles => "mesh-particles", Legacy => "legacy" });
value_enum!(EmissionShape { Point => "point", Sphere => "sphere", Box => "box", Cone => "cone", Cylinder => "cylinder", Disc => "disc" });
value_enum!(BlendPreset { Additive => "additive", Alpha => "alpha", SoftAdditive => "soft-additive", Multiply => "multiply" });
value_enum!(ModifierKind {
    Gravity => "gravity",
    Drag => "drag",
    Wind => "wind",
    Rotation => "rotation",
    SizeOverLife => "size-over-life",
    ColorOverLife => "color-over-life",
    AlphaOverLife => "alpha-over-life",
    Collision => "collision",
    SpawnRate => "spawn-rate",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexError(pub String);

fn require_index(index: usize, count: usize, label: &str) -> Result<(), IndexError> {
    if index < count { Ok(()) } else { Err(IndexError(format!("{label} index {index} is out of range."))) }
}

fn require_insert_index(index: usize, count: usize, label: &str) -> Result<(), IndexError> {
    if index <= count { Ok(()) } else { Err(IndexError(format!("{label} index {index} is out of range."))) }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleModifierDraft {
    pub kind: ModifierKind,
    pub display_name: String,
    pub enabled: bool,
    pub settings: Map<String, Value>,
}

impl ParticleModifierDraft {
    pub fn new(kind: ModifierKind, display_name: impl Into<String>) -> Self {
        Self { kind, display_name: display_name.into(), enabled: true, settings: Map::new() }
    }

    pub fn with_settings(mut self, settings: Map<String, Value>) -> Self {
        self.settings = settings;
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleSystemDraft {
    pub kind: ParticleSystemKind,
    pub display_name: String,
    pub emission_shape: EmissionShape,
    pub texture_path: Option<String>,
    pub atlas_rows: u32,
    pub atlas_columns: u32,
    pub subtexture_index: u32,
    pub lifetime: f64,
    pub emission_rate: f64,
    pub speed: f64,
    pub spread_degrees: f64,
    pub particle_size: f64,
    pub color_rgba: [f64; 4],
    pub alpha: f64,
    pub blend: BlendPreset,
    pub modifiers: Vec<ParticleModifierDraft>,
    pub raw_overrides: Map<String, Value>,
}

impl Default for ParticleSystemDraft {
    fn default() -> Self {
        Self {
            kind: ParticleSystemKind::Emitter,
            display_name: "Particle System".into(),
            emission_shape: EmissionShape::Point,
            texture_path: None,
            atlas_rows: 1,
            atlas_columns: 1,
            subtexture_index: 0,
            lifetime: 1.0,
            emission_rate: 10.0,
            speed: 1.0,
            spread_degrees: 0.0,
            particle_size: 1.0,
            color_rgba: [1.0; 4],
            alpha: 1.0,
            blend: BlendPreset::Additive,
            modifiers: Vec::new(),
            raw_overrides: Map::new(),
        }
    }
}

impl ParticleSystemDraft {
    pub fn named(display_name: impl Into<String>) -> Self {
        Self { display_name: display_name.into(), ..Self::default() }
    }

    pub fn add_modifier(mut self, modifier: ParticleModifierDraft, index: Option<usize>) -> Result<Self, IndexError> {
        let index = index.unwrap_or(self.modifiers.len());
        require_insert_index(index, self.modifiers.len(), "modifier")?;
        self.modifiers.insert(index, modifier);
        Ok(self)
    }

    pub fn remove_modifier(mut self, index: usize) -> Result<Self, IndexError> {
        require_index(index, self.modifiers.len(), "modifier")?;
        self.modifiers.remove(index);
        Ok(self)
    }

    pub fn reorder_modifier(mut self, old_index: usize, new_index: usize) -> Result<Self, IndexError> {
        require_index(old_index, self.modifiers.len(), "modifier")?;
        require_insert_index(new_index, self.modifiers.len(), "modifier")?;
        let modifier = self.modifiers.remove(old_index);
        self.modifiers.insert(new_index.min(self.modifiers.len()), modifier);
        Ok(self)
    }

    pub fn update_modifier(mut self, index: usize, update: impl FnOnce(&mut ParticleModifierDraft)) -> Result<Self, IndexError> {
        require_index(index, self.modifiers.len(), "modifier")?;
        update(&mut self.modifiers[index]);
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleEffectDraft {
    pub effect_name: String,
    pub systems: Vec<ParticleSystemDraft>,
    pub active_system_index: Option<usize>,
    pub loop_preview: bool,
    pub preview_time_scale: f64,
}

impl Default for ParticleEffectDraft {
    fn default() -> Self {
        Self { effect_name: "Particle Effect".into(), systems: Vec::new(), active_system_index: None, loop_preview: true, preview_time_scale: 1.0 }
    }
}

impl ParticleEffectDraft {
    /// The active system defaults to the first one.
    pub fn new(effect_name: impl Into<String>, systems: Vec<ParticleSystemDraft>, active: Option<usize>) -> Result<Self, IndexError> {
        let active = active.or((!systems.is_empty()).then_some(0));
        if let Some(a) = active {
            require_index(a, systems.len(), "system")?;
        }
        Ok(Self { effect_name: effect_name.into(), systems, active_system_index: active, ..Self::default() })
    }

    pub fn active_system(&self) -> Option<&ParticleSystemDraft> {
        self.systems.get(self.active_system_index?)
    }

    pub fn add_system(mut self, system: ParticleSystemDraft, index: Option<usize>, select: bool) -> Result<Self, IndexError> {
        let index = index.unwrap_or(self.systems.len());
        require_insert_index(index, self.systems.len(), "system")?;
        self.systems.insert(index, system);
        self.active_system_index = if select {
            Some(index)
        } else {
            Some(self.active_system_index.map_or(0, |a| if index <= a { a + 1 } else { a }))
        };
        Ok(self)
    }

    pub fn remove_system(mut self, index: usize) -> Result<Self, IndexError> {
        require_index(index, self.systems.len(), "system")?;
        self.systems.remove(index);
        let count = self.systems.len();
        self.active_system_index = match self.active_system_index {
            _ if count == 0 => None,
            None => None,
            Some(a) if a == index => Some(index.min(count - 1)),
            Some(a) if a > index => Some(a - 1),
            a => a,
        };
        Ok(self)
    }

    pub fn update_system(mut self, index: usize, update: impl FnOnce(&mut ParticleSystemDraft)) -> Result<Self, IndexError> {
        require_index(index, self.systems.len(), "system")?;
        update(&mut self.systems[index]);
        Ok(self)
    }

    pub fn select_system(mut self, index: usize) -> Result<Self, IndexError> {
        require_index(index, self.systems.len(), "system")?;
        self.active_system_index = Some(index);
        Ok(self)
    }

    pub fn reorder_system(mut self, old_index: usize, new_index: usize) -> Result<Self, IndexError> {
        require_index(old_index, self.systems.len(), "system")?;
        require_insert_index(new_index, self.systems.len(), "system")?;
        let system = self.systems.remove(old_index);
        let final_index = new_index.min(self.systems.len());
        self.systems.insert(final_index, system);
        self.active_system_index = self.active_system_index.map(|a| {
            if a == old_index {
                final_index
            } else if old_index < a && a <= final_index {
                a - 1
            } else if final_index <= a && a < old_index {
                a + 1
            } else {
                a
            }
        });
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn system_edits_return_new_effects() {
        let (smoke, sparks, glow) = (ParticleSystemDraft::named("Smoke"), ParticleSystemDraft::named("Sparks"), ParticleSystemDraft::named("Glow"));
        let effect = ParticleEffectDraft::new("Fire", vec![], None).unwrap().add_system(smoke.clone(), None, true).unwrap();
        let with_sparks = effect.clone().add_system(sparks.clone(), None, true).unwrap();
        let reordered = with_sparks.clone().add_system(glow.clone(), None, true).unwrap().reorder_system(2, 0).unwrap().select_system(1).unwrap();
        let updated = reordered
            .clone()
            .update_system(1, |s| {
                s.display_name = "Smoke Updated".into();
                s.emission_rate = 20.0;
            })
            .unwrap();
        let removed = updated.clone().remove_system(0).unwrap();
        assert_eq!(effect.systems, [smoke.clone()]);
        assert_eq!(with_sparks.systems, [smoke.clone(), sparks.clone()]);
        assert_eq!(reordered.systems, [glow, smoke, sparks]);
        assert_eq!(reordered.active_system_index, Some(1));
        assert_eq!(updated.systems[1].display_name, "Smoke Updated");
        assert_eq!(removed.systems, updated.systems[1..]);
        assert_eq!(removed.active_system_index, Some(0));
    }

    #[test]
    fn modifier_edits_and_bad_indexes() {
        let gravity = ParticleModifierDraft::new(ModifierKind::Gravity, "Gravity").with_settings(json!({"strength": 1.0}).as_object().unwrap().clone());
        let drag = ParticleModifierDraft::new(ModifierKind::Drag, "Drag");
        let wind = ParticleModifierDraft::new(ModifierKind::Wind, "Wind");
        let system = ParticleSystemDraft::named("Smoke").add_modifier(gravity.clone(), None).unwrap().add_modifier(drag.clone(), None).unwrap();
        let with_wind = system.clone().add_modifier(wind.clone(), Some(1)).unwrap();
        let reordered = with_wind.clone().reorder_modifier(2, 0).unwrap();
        let updated = reordered
            .clone()
            .update_modifier(1, |m| {
                m.enabled = false;
                m.settings.insert("strength".into(), json!(0.5));
            })
            .unwrap();
        assert_eq!(with_wind.modifiers, [gravity.clone(), wind.clone(), drag.clone()]);
        assert_eq!(reordered.modifiers, [drag, gravity, wind]);
        assert!(!updated.modifiers[1].enabled);
        assert_eq!(updated.modifiers[1].settings["strength"], 0.5);
        assert_eq!(updated.clone().remove_modifier(0).unwrap().modifiers, updated.modifiers[1..]);
        let m = ParticleModifierDraft::new(ModifierKind::Gravity, "Gravity");
        assert!(ParticleSystemDraft::named("x").add_modifier(m, Some(1)).is_err());
    }
}
