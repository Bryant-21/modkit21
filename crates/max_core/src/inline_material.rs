//! FO4 materials that live in the NIF: a BSLightingShaderProperty/BSEffectShaderProperty that names
//! no readable `.bgsm`/`.bgem`. The shader block, its texture set and the alpha property are kept
//! verbatim as leaf lines (`Block\tpath\tvalue`) so export can write them back, and are mapped onto
//! the BGSM/BGEM field list the Max material edits.

use nif_core_native::model::{NifBlock, NifFile, NifValue};
use serde_json::{Value, json};

use crate::material::{Material, schema};

#[derive(Clone, Debug, PartialEq)]
pub struct Inline {
    /// (block type, dotted field path, encoded leaf), in block order.
    pub leaves: Vec<(String, String, String)>,
}

fn encode(value: &NifValue) -> Option<String> {
    let list = |v: &[f32]| v.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",");
    Some(match value {
        NifValue::Bool(b) => format!("b:{}", u8::from(*b)),
        NifValue::Int(i) => format!("i:{i}"),
        NifValue::UInt(u) => format!("u:{u}"),
        NifValue::Float(f) => format!("f:{f}"),
        NifValue::FloatNan(bits) => format!("n:{bits}"),
        NifValue::String(s) => format!("s:{s}"),
        NifValue::Color3(c) | NifValue::Vec3(c) => format!("3:{}", list(c)),
        NifValue::Color4(c) | NifValue::Vec4(c) => format!("4:{}", list(c)),
        _ => return None,
    })
}

pub(crate) fn decode(text: &str) -> Option<NifValue> {
    let (kind, value) = text.split_once(':')?;
    let floats = || value.split(',').map(|c| c.parse::<f32>().unwrap_or(0.0)).collect::<Vec<_>>();
    Some(match kind {
        "b" => NifValue::Bool(value == "1"),
        "i" => NifValue::Int(value.parse().ok()?),
        "u" => NifValue::UInt(value.parse().ok()?),
        "f" => NifValue::Float(value.parse().ok()?),
        "n" => NifValue::FloatNan(value.parse().ok()?),
        "s" => NifValue::String(value.to_string()),
        "3" => NifValue::Color3(floats().try_into().ok()?),
        "4" => NifValue::Color4(floats().try_into().ok()?),
        _ => return None,
    })
}

fn flatten(value: &NifValue, path: String, out: &mut Vec<(String, String)>) {
    match value {
        NifValue::Struct(members) => {
            for (key, member) in members {
                flatten(member, format!("{path}.{key}"), out);
            }
        }
        NifValue::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                flatten(item, format!("{path}[{i}]"), out);
            }
        }
        leaf => {
            if let Some(text) = encode(leaf) {
                out.push((path, text));
            }
        }
    }
}

pub fn read(nif: &NifFile, shader_id: usize, alpha_id: Option<usize>) -> Option<Inline> {
    let shader = nif.get_block(shader_id)?;
    let mut blocks = vec![shader];
    blocks.extend(crate::nif_import::link(shader.get_field("Texture Set")).and_then(|t| nif.get_block(t)));
    blocks.extend(alpha_id.and_then(|a| nif.get_block(a)));
    let mut leaves = Vec::new();
    for block in blocks {
        for (key, value) in &block.fields {
            let mut out = Vec::new();
            flatten(value, key.clone(), &mut out);
            leaves.extend(out.into_iter().map(|(path, value)| (block.type_name.clone(), path, value)));
        }
    }
    Some(Inline { leaves })
}

impl Inline {
    pub fn to_text(&self) -> String {
        self.leaves.iter().map(|(block, path, value)| format!("{block}\t{path}\t{}\n", value.replace(['\r', '\n'], " "))).collect()
    }

    pub fn from_text(text: &str) -> Self {
        let leaves = text
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                Some((parts.next()?.to_string(), parts.next()?.to_string(), parts.next()?.to_string()))
            })
            .collect();
        Self { leaves }
    }

    pub fn shader_type(&self) -> &str {
        self.leaves.first().map_or("", |l| l.0.as_str())
    }

    pub fn is_effect(&self) -> bool {
        self.shader_type() == "BSEffectShaderProperty"
    }

    /// The leaf of `block` whose path, with `:FO4`-style suffixes dropped, is `path`.
    pub(crate) fn get(&self, block: &str, path: &str) -> Option<NifValue> {
        self.leaves.iter().find(|(b, p, _)| b == block && bare_path(p) == path).and_then(|(_, _, v)| decode(v))
    }
}

pub(crate) fn bare_path(path: &str) -> String {
    path.split('.').map(|segment| segment.split(':').next().unwrap_or(segment)).collect::<Vec<_>>().join(".")
}

fn as_f64(value: &NifValue) -> Option<f64> {
    match value {
        NifValue::Float(f) => Some(*f),
        NifValue::Int(i) => Some(*i as f64),
        NifValue::UInt(u) => Some(*u as f64),
        NifValue::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

fn as_rgb(value: &NifValue) -> Option<[f32; 3]> {
    match value {
        NifValue::Color3(c) | NifValue::Vec3(c) => Some(*c),
        NifValue::Color4(c) | NifValue::Vec4(c) => Some([c[0], c[1], c[2]]),
        _ => None,
    }
}

/// FO4 BSShaderTextureSet slots.
const TEXTURE_SLOTS: &[&str] = &["DiffuseTexture", "NormalTexture", "SmoothSpecTexture", "GreyscaleTexture", "EnvmapTexture", "GlowTexture", "InnerLayerTexture", "SpecularTexture"];

/// (shader field path, material field).
const LIGHTING_MAP: &[(&str, &str)] = &[
    ("UV Offset.u", "u_offset"),
    ("UV Offset.v", "v_offset"),
    ("UV Scale.u", "u_scale"),
    ("UV Scale.v", "v_scale"),
    ("Alpha", "alpha"),
    ("Emissive Color", "EmittanceColor"),
    ("Emissive Multiple", "EmittanceMult"),
    ("Specular Color", "SpecularColor"),
    ("Specular Strength", "SpecularMult"),
    ("Smoothness", "Smoothness"),
    ("Fresnel Power", "FresnelPower"),
    ("Root Material", "RootMaterialPath"),
];

const EFFECT_MAP: &[(&str, &str)] = &[
    ("UV Offset.u", "u_offset"),
    ("UV Offset.v", "v_offset"),
    ("UV Scale.u", "u_scale"),
    ("UV Scale.v", "v_scale"),
    ("Source Texture", "BaseTexture"),
    ("Greyscale Texture", "GrayscaleTexture"),
    ("Env Map Texture", "EnvmapTexture"),
    ("Normal Texture", "NormalTexture"),
    ("Env Mask Texture", "EnvmapMaskTexture"),
    ("Base Color", "BaseColor"),
    ("Base Color Scale", "BaseColorScale"),
    ("Falloff Start Angle", "FalloffStartAngle"),
    ("Falloff Stop Angle", "FalloffStopAngle"),
    ("Falloff Start Opacity", "FalloffStartOpacity"),
    ("Falloff Stop Opacity", "FalloffStopOpacity"),
    ("Lighting Influence", "LightingInfluence"),
    ("Env Map Min LOD", "EnvmapMinLOD"),
    ("Soft Falloff Depth", "SoftDepth"),
    ("Environment Map Scale", "EnvironmentMappingMaskScale"),
];

/// FO4 Shader Flags 1/2 bits -> boolean fields.
const FLAG_BITS: &[(usize, u32, &str)] = &[
    (0, 0, "SpecularEnabled"),
    (0, 9, "CastShadows"),
    (0, 12, "ModelSpaceNormals"),
    (0, 22, "EmitEnabled"),
    (0, 26, "decal"),
    (0, 31, "zbuffer_test"),
    (1, 0, "zbuffer_write"),
    (1, 4, "two_sided"),
];

fn index_of(effect: bool, attr: &str) -> Option<usize> {
    schema(effect).iter().position(|f| f.attr == attr)
}

/// The BGSM (lighting) or BGEM (effect) v2 field list this inline material maps to.
pub fn to_material(inline: &Inline) -> Material {
    let effect = inline.is_effect();
    let mut material = Material::new(effect, 2);
    let mut set = |attr: &str, value: Value| {
        if let Some(i) = index_of(effect, attr) {
            material.values[i] = value;
        }
    };
    let shader = inline.shader_type().to_string();
    if !effect {
        for (slot, attr) in TEXTURE_SLOTS.iter().enumerate() {
            if let Some(NifValue::String(s)) = inline.get("BSShaderTextureSet", &format!("Textures[{slot}]")) {
                set(attr, json!(s));
            }
        }
    }
    for (path, attr) in if effect { EFFECT_MAP } else { LIGHTING_MAP } {
        match inline.get(&shader, path) {
            Some(NifValue::String(s)) => set(attr, json!(s)),
            Some(v) if as_rgb(&v).is_some() => set(attr, json!(as_rgb(&v))),
            Some(v) => {
                if let Some(f) = as_f64(&v) {
                    set(attr, if *attr == "EnvmapMinLOD" { json!(f as u32) } else { json!(f as f32) });
                }
            }
            None => {}
        }
    }
    // Fresh blocks hold every game's variant of the flag words; the FO4 one wins.
    let words = ["Shader Flags 1", "Shader Flags 2"].map(|name| {
        let fo4 = format!("{name}:FO4");
        let exact = inline.leaves.iter().find(|(b, p, _)| *b == shader && *p == fo4).and_then(|(_, _, v)| decode(v));
        exact.or_else(|| inline.get(&shader, name)).as_ref().and_then(as_f64).map(|f| f as u64)
    });
    for (word, bit, attr) in FLAG_BITS {
        if let Some(flags) = words[*word] {
            set(attr, json!(flags >> bit & 1 != 0));
        }
    }
    if let Some(flags) = inline.get("NiAlphaProperty", "Flags").as_ref().and_then(as_f64) {
        let flags = flags as u64;
        set("alpha_blend_mode0", json!(flags & 1));
        set("alpha_test", json!(flags & 0x200 != 0));
    }
    if let Some(threshold) = inline.get("NiAlphaProperty", "Threshold").as_ref().and_then(as_f64) {
        set("alpha_test_ref", json!(threshold as u32));
    }
    material
}

fn split_index(segment: &str) -> (&str, Option<usize>) {
    match segment.strip_suffix(']').and_then(|s| s.split_once('[')) {
        Some((key, i)) => (key, i.parse().ok()),
        None => (segment, None),
    }
}

/// Sets an existing leaf (same value kind, or any number) at a dotted path; missing paths are skipped.
pub(crate) fn set_path(block: &mut NifBlock, path: &str, leaf: NifValue) {
    let mut slot: Option<&mut NifValue> = None;
    for (n, segment) in path.split('.').enumerate() {
        let (key, index) = split_index(segment);
        let next = if n == 0 {
            block.fields.get_mut(key)
        } else {
            match slot {
                Some(NifValue::Struct(members)) => members.get_mut(key),
                _ => None,
            }
        };
        slot = match (next, index) {
            (Some(NifValue::Array(items)), Some(i)) => items.get_mut(i),
            (next, None) => next,
            _ => None,
        };
    }
    if let Some(slot) = slot {
        let numeric = |v: &NifValue| matches!(v, NifValue::Float(_) | NifValue::UInt(_) | NifValue::Int(_));
        if std::mem::discriminant(slot) == std::mem::discriminant(&leaf) || (numeric(slot) && numeric(&leaf)) {
            *slot = leaf;
        }
    }
}

/// The source's leaves on the fresh `shader` (and `texture_set`) block, then the edited fields.
pub fn write_fo4(nif: &mut NifFile, shader: usize, texture_set: Option<usize>, inline: &Inline, material: &Material) {
    let shader_type = nif.blocks[shader].type_name.clone();
    for (block, path, value) in &inline.leaves {
        let target = if *block == shader_type { Some(shader) } else if block == "BSShaderTextureSet" { texture_set } else { None };
        if let (Some(target), Some(leaf)) = (target, decode(value)) {
            set_path(&mut nif.blocks[target], path, leaf);
        }
    }
    let effect = material.effect;
    let value = |attr: &str| index_of(effect, attr).map(|i| &material.values[i]);
    if let Some(set) = texture_set {
        for (slot, attr) in TEXTURE_SLOTS.iter().enumerate() {
            if let Some(Value::String(t)) = value(attr) {
                set_path(&mut nif.blocks[set], &format!("Textures[{slot}]"), NifValue::String(t.trim_end_matches('\0').to_string()));
            }
        }
    }
    let block = &mut nif.blocks[shader];
    for (path, attr) in if effect { EFFECT_MAP } else { LIGHTING_MAP } {
        let (head, rest) = path.split_once('.').map_or((*path, String::new()), |(h, r)| (h, format!(".{r}")));
        let Some(key) = block.fields.keys().find(|k| bare_path(k) == head).cloned() else { continue };
        let leaf = match value(attr) {
            Some(Value::String(s)) => NifValue::String(s.trim_end_matches('\0').to_string()),
            Some(Value::Array(c)) => {
                let rgb = [0, 1, 2].map(|k| c.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32);
                match block.fields.get(&key) {
                    Some(NifValue::Color4(old)) => NifValue::Color4([rgb[0], rgb[1], rgb[2], old[3]]),
                    _ => NifValue::Color3(rgb),
                }
            }
            Some(v) => match v.as_f64() {
                Some(f) if *attr == "EnvmapMinLOD" => NifValue::UInt(f as u64),
                Some(f) => NifValue::Float(f64::from(f as f32)),
                None => continue,
            },
            None => continue,
        };
        set_path(block, &format!("{key}{rest}"), leaf);
    }
    for (w, name) in [(0usize, "Shader Flags 1:FO4"), (1, "Shader Flags 2:FO4")] {
        let Some(mut word) = block.fields.get(name).and_then(as_f64).map(|f| f as u64) else { continue };
        for (_, bit, attr) in FLAG_BITS.iter().filter(|(i, _, _)| *i == w) {
            if let Some(on) = value(attr).and_then(Value::as_bool) {
                word = if on { word | 1 << bit } else { word & !(1u64 << bit) };
            }
        }
        block.fields.insert(name.to_string(), NifValue::UInt(word));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(material: &Material, attr: &str) -> Value {
        index_of(material.effect, attr).map(|i| material.values[i].clone()).unwrap_or(Value::Null)
    }

    fn nifs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                nifs(&path, out);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif")) {
                out.push(path);
            }
        }
    }

    /// FO4 shapes without a readable material file: the text form round-trips, and the mapped
    /// fields equal the values read straight from the source blocks.
    #[test]
    fn fo4_inline_materials_match_source_blocks_when_extracted() {
        let Some(root) = std::env::var_os("FO4_EXTRACTED_DIR") else { return };
        let mut files = Vec::new();
        nifs(&std::path::Path::new(&root).join("Meshes"), &mut files);
        files.sort();
        let mut checked = 0;
        for path in files.iter().step_by(20) {
            let Ok(nif) = NifFile::from_bytes(&std::fs::read(path).unwrap(), None) else { continue };
            for shape in &nif.blocks {
                let Some(id) = crate::nif_import::link(shape.get_field("Shader Property")) else { continue };
                let block = &nif.blocks[id];
                let name = crate::nif_import::text(block, "Name");
                if crate::material::material_relative(name).is_some() {
                    continue;
                }
                let alpha_id = crate::nif_import::link(shape.get_field("Alpha Property"));
                let inline = read(&nif, id, alpha_id).unwrap();
                assert_eq!(Inline::from_text(&inline.to_text()), inline, "{}", path.display());
                let material = to_material(&inline);
                let at = path.display();
                if let Some(set) = crate::nif_import::link(block.get_field("Texture Set")).and_then(|t| nif.get_block(t)) {
                    for (slot, texture) in crate::nif_import::array(set.get_field("Textures")).iter().take(TEXTURE_SLOTS.len()).enumerate() {
                        if let NifValue::String(t) = texture {
                            assert_eq!(get(&material, TEXTURE_SLOTS[slot]), json!(t), "{at}");
                        }
                    }
                }
                if let Some(NifValue::String(s)) = block.get_field("Source Texture") {
                    assert_eq!(get(&material, "BaseTexture"), json!(s), "{at}");
                }
                if let Some(NifValue::Struct(uv)) = block.get_field("UV Scale") {
                    assert_eq!(get(&material, "u_scale"), json!(as_f64(&uv["u"]).unwrap() as f32), "{at}");
                }
                if let Some(flags) = block.get_field("Shader Flags 2").and_then(as_f64) {
                    assert_eq!(get(&material, "two_sided"), json!(flags as u64 & 0x10 != 0), "{at}");
                }
                if let Some(alpha) = alpha_id.and_then(|a| nif.get_block(a)) {
                    let flags = as_f64(alpha.get_field("Flags").unwrap()).unwrap() as u64;
                    assert_eq!(get(&material, "alpha_test"), json!(flags & 0x200 != 0), "{at}");
                    assert_eq!(get(&material, "alpha_blend_mode0"), json!(flags & 1), "{at}");
                }
                // Written back onto fresh FO4 blocks, the same fields come back (alpha has its own block).
                let mut out = NifFile::new("fo4");
                let shader = out.add_block(inline.shader_type(), None);
                let set = (!inline.is_effect()).then(|| out.add_block("BSShaderTextureSet", None));
                if let Some(set) = set {
                    // As nif_export builds it: 10 slots.
                    out.blocks[set].set_field("Textures", NifValue::Array(vec![NifValue::String(String::new()); 10]));
                    out.blocks[shader].set_field("Texture Set", NifValue::Ref(set as i32));
                }
                write_fo4(&mut out, shader, set, &inline, &material);
                let back = to_material(&read(&out, shader, None).unwrap());
                for (i, field) in schema(material.effect).iter().enumerate() {
                    if !field.attr.starts_with("alpha_") && field.attr != "alpha_test" {
                        assert_eq!(back.values[i], material.values[i], "{at}: {} after export", field.attr);
                    }
                }
                checked += 1;
            }
        }
        eprintln!("{checked} FO4 inline shaders checked");
        assert!(checked > 0);
    }

    #[test]
    fn fo4_export_writes_edited_inline_fields() {
        let mut nif = NifFile::new("fo4");
        let shader = nif.add_block("BSLightingShaderProperty", None);
        let set = nif.add_block("BSShaderTextureSet", None);
        nif.blocks[set].set_field("Textures", NifValue::Array(vec![NifValue::String(String::new()); 10]));
        let inline = Inline {
            leaves: vec![
                ("BSLightingShaderProperty".into(), "Shader Flags 2:FO4".into(), "u:17".into()),
                ("BSShaderTextureSet".into(), "Textures[0]".into(), "s:textures/a_d.dds".into()),
            ],
        };
        let mut material = to_material(&inline);
        assert_eq!(get(&material, "two_sided"), json!(true));
        assert_eq!(get(&material, "DiffuseTexture"), json!("textures/a_d.dds"));
        material.values[index_of(false, "Smoothness").unwrap()] = json!(0.5);
        material.values[index_of(false, "NormalTexture").unwrap()] = json!("textures/a_n.dds");
        write_fo4(&mut nif, shader, Some(set), &inline, &material);
        let textures = crate::nif_import::array(nif.blocks[set].get_field("Textures"));
        assert_eq!(textures[0], NifValue::String("textures/a_d.dds".into()));
        assert_eq!(textures[1], NifValue::String("textures/a_n.dds".into()));
        assert_eq!(nif.blocks[shader].get_field("Smoothness").and_then(as_f64), Some(0.5));
        assert_eq!(as_f64(&nif.blocks[shader].fields["Shader Flags 2:FO4"]).unwrap() as u64 & 0x11, 0x11);
    }
}
