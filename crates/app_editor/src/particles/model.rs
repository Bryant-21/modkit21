//! Read-only view of every NiParticleSystem in a NIF: linked blocks, modifier tree, emitter settings and support level.

use std::collections::BTreeSet;

use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{ref_id, ref_list};
use nif_core::schema::SCHEMA;

const SUPPORTED_EMITTERS: [&str; 4] = ["NiPSysBoxEmitter", "NiPSysCylinderEmitter", "NiPSysMeshEmitter", "NiPSysSphereEmitter"];
const HELPER_REF_FIELDS: [&str; 5] = ["Emitter", "Emitter Object", "Gravity Object", "Drag Object", "Field Object"];
const GREYSCALE_COLOR_BIT: u32 = 4;
const GREYSCALE_ALPHA_BIT: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleSupportLevel {
    Supported,
    Approximate,
    DiagnosticOnly,
    #[default]
    Unsupported,
}

impl ParticleSupportLevel {
    pub fn value(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Approximate => "approximate",
            Self::DiagnosticOnly => "diagnostic-only",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleWarning {
    pub block_id: usize,
    pub message: String,
    pub severity: &'static str,
}

impl ParticleWarning {
    fn new(block_id: usize, message: impl Into<String>) -> Self {
        Self { block_id, message: message.into(), severity: "warning" }
    }
}

pub type Rgba = [f64; 4];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParticleSystemModel {
    pub nif_id: String,
    pub system_block_id: usize,
    pub name: String,
    pub data_block_id: Option<usize>,
    pub shader_property_block_id: Option<usize>,
    pub alpha_property_block_id: Option<usize>,
    pub controller_block_id: Option<usize>,
    pub emitter_block_id: Option<usize>,
    pub emitter_type: Option<String>,
    pub modifier_block_ids: Vec<usize>,
    pub modifier_types: Vec<String>,
    pub modifier_parent_block_ids: Vec<Option<usize>>,
    pub modifier_depths: Vec<usize>,
    pub helper_node_block_ids: Vec<usize>,
    pub emitter_mesh_block_ids: Vec<usize>,
    pub world_space: bool,
    pub max_particles: Option<i64>,
    /// `(u_min, u_max, v_min, v_max)` per atlas cell.
    pub atlas_offsets: Vec<[f64; 4]>,
    pub source_texture: Option<String>,
    pub greyscale_texture: Option<String>,
    pub greyscale_color: bool,
    pub greyscale_alpha: bool,
    pub base_color: Option<Rgba>,
    pub emitter_initial_color: Option<Rgba>,
    pub emitter_speed: Option<f64>,
    pub emitter_speed_variation: Option<f64>,
    pub emitter_declination: Option<f64>,
    pub emitter_declination_variation: Option<f64>,
    pub emitter_planar_angle: Option<f64>,
    pub emitter_planar_angle_variation: Option<f64>,
    pub emitter_lifetime: Option<f64>,
    pub emitter_lifetime_variation: Option<f64>,
    pub emitter_initial_radius: Option<f64>,
    pub emitter_radius_variation: Option<f64>,
    pub emitter_radius: Option<f64>,
    pub emitter_object_block_id: Option<usize>,
    pub support_level: ParticleSupportLevel,
    pub warnings: Vec<ParticleWarning>,
}

impl ParticleSystemModel {
    pub fn block_ids(&self) -> BTreeSet<usize> {
        [self.data_block_id, self.shader_property_block_id, self.alpha_property_block_id, self.controller_block_id, self.emitter_block_id]
            .into_iter()
            .flatten()
            .chain([self.system_block_id])
            .chain(self.modifier_block_ids.iter().copied())
            .chain(self.helper_node_block_ids.iter().copied())
            .chain(self.emitter_mesh_block_ids.iter().copied())
            .collect()
    }

    pub fn warning_text(&self) -> String {
        self.warnings.iter().map(|w| w.message.as_str()).collect::<Vec<_>>().join("; ")
    }
}

fn as_block_id(value: Option<&NifValue>) -> Option<usize> {
    let id = ref_id(value?);
    (id >= 0).then_some(id as usize)
}

fn as_block_ids(value: Option<&NifValue>) -> Vec<usize> {
    let ids = match value {
        Some(NifValue::Array(_)) => ref_list(value),
        Some(v) => vec![ref_id(v)],
        None => Vec::new(),
    };
    ids.into_iter().filter(|&r| r >= 0).map(|r| r as usize).collect()
}

fn ordered_unique(ids: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut out = Vec::new();
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn float_field(block: Option<&NifBlock>, name: &str) -> Option<f64> {
    match block?.get_field(name)? {
        NifValue::Float(f) => Some(*f),
        NifValue::Int(i) => Some(*i as f64),
        NifValue::UInt(u) => Some(*u as f64),
        _ => None,
    }
}

/// Colour or vector as 4 floats; struct members are `r g b a` or `x y z w` (missing = 1.0).
fn vec4_value(value: &NifValue) -> Option<[f64; 4]> {
    match value {
        NifValue::Color4(c) | NifValue::Vec4(c) | NifValue::Quaternion(c) => Some(c.map(f64::from)),
        NifValue::Color3(c) => Some([c[0] as f64, c[1] as f64, c[2] as f64, 1.0]),
        NifValue::Struct(fields) => {
            let get = |a: &str, b: &str| fields.get(a).or_else(|| fields.get(b)).and_then(|v| match v {
                NifValue::Float(f) => Some(*f),
                NifValue::Int(i) => Some(*i as f64),
                NifValue::UInt(u) => Some(*u as f64),
                _ => None,
            });
            Some([get("r", "x").unwrap_or(1.0), get("g", "y").unwrap_or(1.0), get("b", "z").unwrap_or(1.0), get("a", "w").unwrap_or(1.0)])
        }
        _ => None,
    }
}

fn color_field(block: Option<&NifBlock>, name: &str) -> Option<Rgba> {
    vec4_value(block?.get_field(name)?)
}

fn string_field(block: Option<&NifBlock>, name: &str) -> Option<String> {
    let text = match block?.get_field(name)? {
        NifValue::String(s) | NifValue::Char(s) => s.clone(),
        NifValue::Array(parts) => parts
            .iter()
            .map(|p| match p {
                NifValue::String(s) | NifValue::Char(s) => s.clone(),
                other => format!("{other:?}"),
            })
            .collect(),
        _ => return None,
    };
    let text = text.trim().trim_end_matches('\0').to_owned();
    (!text.is_empty()).then_some(text)
}

fn shader_flag(block: Option<&NifBlock>, bit: u32) -> bool {
    block.and_then(|b| b.get_field("Shader Flags 1")).is_some_and(|f| (f.as_i64() >> bit) & 1 == 1)
}

fn atlas_offsets(data: Option<&NifBlock>) -> Vec<[f64; 4]> {
    let Some(data) = data else { return Vec::new() };
    if data.get_field("Has Texture Indices").is_none_or(|v| v.as_i64() == 0) {
        return Vec::new();
    }
    let Some(NifValue::Array(offsets)) = data.get_field("Subtexture Offsets") else { return Vec::new() };
    let count = data.get_field("Num Subtexture Offsets").map_or(offsets.len(), |n| n.as_usize());
    offsets
        .iter()
        .take(count)
        .filter_map(vec4_value)
        .map(|[u, w, v, h]| [u, u + w, v, v + h])
        .collect()
}

fn is_modifier_block(type_name: &str) -> bool {
    SCHEMA.is_subtype_of(type_name, "NiPSysModifier") || SCHEMA.is_subtype_of(type_name, "NiPSysEmitter")
}

struct ModifierEntry {
    block_id: usize,
    parent: Option<usize>,
    depth: usize,
}

fn collect_modifier_entries(nif: &NifFile, roots: &[usize]) -> Vec<ModifierEntry> {
    fn visit(nif: &NifFile, id: usize, parent: Option<usize>, depth: usize, direct: bool, seen: &mut BTreeSet<usize>, out: &mut Vec<ModifierEntry>) {
        if seen.contains(&id) {
            return;
        }
        let Some(block) = nif.get_block(id) else { return };
        if !direct && !is_modifier_block(&block.type_name) {
            return;
        }
        seen.insert(id);
        out.push(ModifierEntry { block_id: id, parent, depth });
        let children = ordered_unique(
            block
                .get_all_ref_fields(&SCHEMA)
                .into_iter()
                .filter(|(name, _)| name != "Target")
                .flat_map(|(_, refs)| refs)
                .filter(|&r| r >= 0 && r as usize != id)
                .map(|r| r as usize)
                .filter(|&r| nif.get_block(r).is_some_and(|b| is_modifier_block(&b.type_name))),
        );
        for child in children {
            visit(nif, child, Some(id), depth + 1, false, seen, out);
        }
    }
    let (mut seen, mut out) = (BTreeSet::new(), Vec::new());
    for &root in roots {
        visit(nif, root, None, 0, true, &mut seen, &mut out);
    }
    out
}

fn classify(system: &NifBlock, data: Option<&NifBlock>, emitter: Option<&NifBlock>) -> (Vec<ParticleWarning>, ParticleSupportLevel) {
    let mut warnings = Vec::new();
    if data.is_none() {
        warnings.push(ParticleWarning::new(system.block_id, "missing NiPSysData"));
    }
    let Some(emitter) = emitter else {
        warnings.push(ParticleWarning::new(system.block_id, "missing emitter"));
        return (warnings, ParticleSupportLevel::Unsupported);
    };
    if !warnings.is_empty() {
        return (warnings, ParticleSupportLevel::Unsupported);
    }
    if !SUPPORTED_EMITTERS.contains(&emitter.type_name.as_str()) {
        warnings.push(ParticleWarning::new(emitter.block_id, format!("unsupported emitter {}", emitter.type_name)));
        return (warnings, ParticleSupportLevel::DiagnosticOnly);
    }
    (warnings, ParticleSupportLevel::Supported)
}

pub fn build_particle_models(nif: &NifFile, nif_id: &str) -> Vec<ParticleSystemModel> {
    let block = |id: Option<usize>| id.and_then(|i| nif.get_block(i));
    nif.blocks
        .iter()
        .filter(|b| SCHEMA.is_subtype_of(&b.type_name, "NiParticleSystem"))
        .map(|system| {
            let data_block_id = as_block_id(system.get_field("Data"));
            let data = block(data_block_id);
            let shader_property_block_id = as_block_id(system.get_field("Shader Property"));
            let shader = block(shader_property_block_id);
            let entries = collect_modifier_entries(nif, &as_block_ids(system.get_field("Modifiers")));
            let modifiers: Vec<&NifBlock> = entries.iter().map(|e| &nif.blocks[e.block_id]).collect();
            let emitter = modifiers.iter().copied().find(|m| SCHEMA.is_subtype_of(&m.type_name, "NiPSysEmitter"));
            let helper_node_block_ids = ordered_unique(
                modifiers.iter().flat_map(|m| HELPER_REF_FIELDS.iter().flat_map(|f| as_block_ids(m.get_field(f)))),
            );
            let (warnings, support_level) = classify(system, data, emitter);
            ParticleSystemModel {
                nif_id: nif_id.to_owned(),
                system_block_id: system.block_id,
                name: string_field(Some(system), "Name").unwrap_or_else(|| format!("{} {}", system.type_name, system.block_id)),
                data_block_id,
                shader_property_block_id,
                alpha_property_block_id: as_block_id(system.get_field("Alpha Property")),
                controller_block_id: as_block_id(system.get_field("Controller")),
                emitter_block_id: emitter.map(|e| e.block_id),
                emitter_type: emitter.map(|e| e.type_name.clone()),
                modifier_block_ids: entries.iter().map(|e| e.block_id).collect(),
                modifier_types: modifiers.iter().map(|m| m.type_name.clone()).collect(),
                modifier_parent_block_ids: entries.iter().map(|e| e.parent).collect(),
                modifier_depths: entries.iter().map(|e| e.depth).collect(),
                helper_node_block_ids,
                emitter_mesh_block_ids: emitter.map(|e| as_block_ids(e.get_field("Emitter Meshes"))).unwrap_or_default(),
                world_space: system.get_field("World Space").is_some_and(|v| v.as_i64() != 0),
                max_particles: data.and_then(|d| d.get_field("BS Max Vertices")).map(NifValue::as_i64),
                atlas_offsets: atlas_offsets(data),
                source_texture: string_field(shader, "Source Texture"),
                greyscale_texture: string_field(shader, "Greyscale Texture"),
                greyscale_color: shader_flag(shader, GREYSCALE_COLOR_BIT),
                greyscale_alpha: shader_flag(shader, GREYSCALE_ALPHA_BIT),
                base_color: color_field(shader, "Base Color"),
                emitter_initial_color: color_field(emitter, "Initial Color"),
                emitter_speed: float_field(emitter, "Speed"),
                emitter_speed_variation: float_field(emitter, "Speed Variation"),
                emitter_declination: float_field(emitter, "Declination"),
                emitter_declination_variation: float_field(emitter, "Declination Variation"),
                emitter_planar_angle: float_field(emitter, "Planar Angle"),
                emitter_planar_angle_variation: float_field(emitter, "Planar Angle Variation"),
                emitter_lifetime: float_field(emitter, "Life Span"),
                emitter_lifetime_variation: float_field(emitter, "Life Span Variation"),
                emitter_initial_radius: float_field(emitter, "Initial Radius"),
                emitter_radius_variation: float_field(emitter, "Radius Variation"),
                emitter_radius: float_field(emitter, "Radius"),
                emitter_object_block_id: emitter
                    .and_then(|e| as_block_id(e.get_field("Emitter Object")).or_else(|| as_block_id(e.get_field("Emitter")))),
                support_level,
                warnings,
            }
        })
        .collect()
}

pub fn owner_system_for_block(models: &[ParticleSystemModel], block_id: usize) -> Option<&ParticleSystemModel> {
    models.iter().find(|m| m.block_ids().contains(&block_id))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::*;

    pub(crate) fn nif_of(blocks: Vec<(&str, Vec<(&str, NifValue)>)>) -> NifFile {
        let mut nif = NifFile::new("fo4");
        nif.blocks.clear();
        for (type_name, fields) in blocks {
            let id = nif.add_block(type_name, None);
            for (k, v) in fields {
                nif.blocks[id].set_field(k, v);
            }
        }
        nif.rebuild_header();
        nif
    }

    fn r(id: i32) -> NifValue {
        NifValue::Ref(id)
    }

    fn refs(ids: &[i32]) -> NifValue {
        NifValue::Array(ids.iter().map(|&i| NifValue::Ref(i)).collect())
    }

    fn f(v: f64) -> NifValue {
        NifValue::Float(v)
    }

    #[test]
    fn extracts_core_links() {
        let nif = nif_of(vec![
            ("NiNode", vec![("Name", NifValue::String("Root".into()))]),
            (
                "NiPSysData",
                vec![
                    ("BS Max Vertices", NifValue::UInt(64)),
                    ("Has Texture Indices", NifValue::Bool(true)),
                    ("Num Subtexture Offsets", NifValue::UInt(2)),
                    ("Subtexture Offsets", NifValue::Array(vec![NifValue::Vec4([0.0, 0.5, 0.0, 1.0]), NifValue::Vec4([0.5, 0.5, 0.0, 1.0])])),
                ],
            ),
            (
                "BSEffectShaderProperty",
                vec![
                    ("Shader Flags 1", NifValue::UInt((1 << 4) | (1 << 5))),
                    ("Source Texture", NifValue::String(r"textures\effects\smoke.dds".into())),
                    ("Greyscale Texture", NifValue::String(r"textures\effects\gradients\smokegrad.dds".into())),
                    ("Base Color", NifValue::Color4([0.25, 0.5, 0.75, 1.25])),
                ],
            ),
            ("NiAlphaProperty", vec![]),
            (
                "NiPSysBoxEmitter",
                vec![
                    ("Name", NifValue::String("Emitter".into())),
                    ("Target", r(5)),
                    ("Speed", f(10.0)),
                    ("Speed Variation", f(1.5)),
                    ("Declination", f(0.5)),
                    ("Planar Angle", f(1.5)),
                    ("Life Span", f(2.0)),
                    ("Life Span Variation", f(0.25)),
                    ("Initial Radius", f(1.0)),
                    ("Radius Variation", f(0.2)),
                    ("Initial Color", NifValue::Color4([0.5, 0.25, 0.75, 0.5])),
                    ("Emitter Object", r(0)),
                    ("Radius", f(3.0)),
                ],
            ),
            (
                "NiParticleSystem",
                vec![
                    ("Name", NifValue::String("Smoke".into())),
                    ("Data", r(1)),
                    ("Shader Property", r(2)),
                    ("Alpha Property", r(3)),
                    ("World Space", NifValue::Bool(true)),
                    ("Modifiers", refs(&[4])),
                    ("Controller", r(-1)),
                ],
            ),
        ]);
        let [m] = build_particle_models(&nif, "main").try_into().unwrap();
        assert_eq!((m.system_block_id, m.name.as_str()), (5, "Smoke"));
        assert_eq!((m.data_block_id, m.shader_property_block_id, m.alpha_property_block_id), (Some(1), Some(2), Some(3)));
        assert_eq!(m.controller_block_id, None);
        assert_eq!((m.emitter_block_id, m.emitter_type.as_deref()), (Some(4), Some("NiPSysBoxEmitter")));
        assert_eq!(m.modifier_block_ids, [4]);
        assert!(m.world_space);
        assert_eq!(m.max_particles, Some(64));
        assert_eq!(m.support_level, ParticleSupportLevel::Supported);
        assert_eq!(m.atlas_offsets, [[0.0, 0.5, 0.0, 1.0], [0.5, 1.0, 0.0, 1.0]]);
        assert_eq!(m.source_texture.as_deref(), Some(r"textures\effects\smoke.dds"));
        assert!(m.greyscale_color && m.greyscale_alpha);
        assert_eq!(m.base_color, Some([0.25, 0.5, 0.75, 1.25]));
        assert_eq!(m.emitter_initial_color, Some([0.5, 0.25, 0.75, 0.5]));
        assert_eq!((m.emitter_speed, m.emitter_lifetime, m.emitter_radius), (Some(10.0), Some(2.0), Some(3.0)));
        assert_eq!(m.emitter_object_block_id, Some(0));
    }

    #[test]
    fn missing_links_are_unsupported() {
        let nif = nif_of(vec![("NiParticleSystem", vec![("Name", NifValue::String("Broken".into())), ("Data", r(-1)), ("Modifiers", refs(&[]))])]);
        let [m] = build_particle_models(&nif, "main").try_into().unwrap();
        assert_eq!(m.support_level, ParticleSupportLevel::Unsupported);
        assert_eq!(m.warning_text(), "missing NiPSysData; missing emitter");
    }

    #[test]
    fn nested_modifiers_keep_hierarchy_and_ownership() {
        let nif = nif_of(vec![
            ("NiPSysData", vec![]),
            ("NiPSysSphereEmitter", vec![]),
            ("NiPSysAgeDeathModifier", vec![("Target", r(4)), ("Spawn Modifier", r(3))]),
            ("NiPSysSpawnModifier", vec![("Target", r(4))]),
            ("NiParticleSystem", vec![("Data", r(0)), ("Modifiers", refs(&[1, 2]))]),
        ]);
        let models = build_particle_models(&nif, "main");
        let m = &models[0];
        assert_eq!(m.modifier_block_ids, [1, 2, 3]);
        assert_eq!(m.modifier_parent_block_ids, [None, None, Some(2)]);
        assert_eq!(m.modifier_depths, [0, 0, 1]);
        assert!(owner_system_for_block(&models, 3).is_some());
        assert!(owner_system_for_block(&models, 999).is_none());
    }

    #[test]
    fn block_ids_cover_helpers_and_meshes() {
        let nif = nif_of(vec![
            ("NiPSysData", vec![]),
            ("BSEffectShaderProperty", vec![]),
            ("NiAlphaProperty", vec![]),
            ("NiPSysUpdateCtlr", vec![]),
            ("NiNode", vec![]),
            ("NiNode", vec![]),
            ("NiNode", vec![]),
            ("NiNode", vec![]),
            ("NiTriShape", vec![]),
            ("NiPSysBoxEmitter", vec![("Emitter Object", r(7))]),
            ("NiPSysGravityModifier", vec![("Gravity Object", r(4))]),
            ("NiPSysDragModifier", vec![("Drag Object", r(5))]),
            ("NiPSysFieldModifier", vec![("Field Object", r(6))]),
            (
                "NiParticleSystem",
                vec![("Data", r(0)), ("Shader Property", r(1)), ("Alpha Property", r(2)), ("Controller", r(3)), ("Modifiers", refs(&[9, 10, 11, 12, -1]))],
            ),
        ]);
        let models = build_particle_models(&nif, "main");
        assert_eq!(models[0].helper_node_block_ids, [7, 4, 5, 6]);
        assert_eq!(models[0].block_ids(), (0..14).filter(|&i| i != 8).collect());
    }

    fn fixture(rel: &str) -> Option<PathBuf> {
        let roots = std::env::var_os("FO4_EXTRACTED_DIR").map(PathBuf::from).into_iter();
        roots.map(|r| r.join(rel)).find(|p| p.exists())
    }

    #[test]
    fn mps_plasma_trail_fields() {
        let Some(path) = fixture("Meshes/Effects/MPSPlasmaTrail.nif") else { return };
        let nif = NifFile::load(&path).unwrap();
        let models = build_particle_models(&nif, "fx");
        let p = models.iter().find(|m| m.name == "PlasmaTrail001").unwrap();
        assert_eq!(p.source_texture.as_deref(), Some(r"textures\Effects\PlasmaProjectileAtlas_d.dds"));
        assert_eq!(p.base_color.unwrap()[1], 1.0);
        assert_eq!(p.emitter_speed, Some(90.0));
        assert_eq!(p.emitter_declination, Some(1.5707963705062866));
        assert_eq!(p.emitter_planar_angle, Some(1.5707963705062866));
        assert_eq!(p.emitter_lifetime, Some(0.800000011920929));
        assert_eq!(p.emitter_initial_radius, Some(16.0));
        assert_eq!(p.emitter_radius, Some(0.20000000298023224));
        let i = p.modifier_block_ids.iter().position(|&b| b == 19).unwrap();
        assert_eq!(p.modifier_parent_block_ids[i], Some(16));
        assert_eq!(p.modifier_depths[i], 1);
        assert_eq!(p.atlas_offsets.len(), 16);
        assert_eq!(p.atlas_offsets[1], [0.25, 0.5, 0.0, 0.25]);
    }
}
