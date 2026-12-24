//! FO4 BSWaterShaderProperty / BSSkyShaderProperty. Import keeps every field as inline leaves
//! (`inline_material::read`); export writes the block back from them, with the alpha property
//! verbatim. `PARAMS` names the fields for the Max "FO4 Water" / "FO4 Sky" materials, which edit
//! the leaves through `mc_shader_get` / `mc_shader_set`.

use std::ffi::{CStr, CString, c_char};

use nif_core_native::model::{NifFile, NifValue};

use crate::inline_material::{Inline, bare_path, decode, set_path};
use crate::nif_import::SceneMaterial;

pub const WATER: &str = "BSWaterShaderProperty";
pub const SKY: &str = "BSSkyShaderProperty";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Int,
    Float,
    Text,
}

/// (shaders it belongs to, Max param name, NIF field path, kind).
const PARAMS: &[(&[&str], &str, &str, Kind)] = &[
    (&[WATER, SKY], "shader_flags1", "Shader Flags 1", Kind::Int),
    (&[WATER, SKY], "shader_flags2", "Shader Flags 2", Kind::Int),
    (&[WATER, SKY], "u_offset", "UV Offset.u", Kind::Float),
    (&[WATER, SKY], "v_offset", "UV Offset.v", Kind::Float),
    (&[WATER, SKY], "u_scale", "UV Scale.u", Kind::Float),
    (&[WATER, SKY], "v_scale", "UV Scale.v", Kind::Float),
    (&[WATER], "water_flags", "Water Shader Flags", Kind::Int),
    (&[SKY], "source_texture", "Source Texture", Kind::Text),
    (&[SKY], "sky_object_type", "Sky Object Type", Kind::Int),
];

pub fn is_water_or_sky(shader_type: &str) -> bool {
    shader_type == WATER || shader_type == SKY
}

fn param(shader_type: &str, name: &str) -> Option<(&'static str, Kind)> {
    PARAMS.iter().find(|(shaders, n, _, _)| shaders.contains(&shader_type) && *n == name).map(|(_, _, path, kind)| (*path, *kind))
}

pub enum Value {
    Number(f64),
    Text(String),
}

pub fn get(inline: &Inline, name: &str) -> Option<Value> {
    let shader = inline.shader_type();
    let (path, kind) = param(shader, name)?;
    match (inline.get(shader, path)?, kind) {
        (NifValue::String(s), Kind::Text) => Some(Value::Text(s)),
        (NifValue::Float(f), _) => Some(Value::Number(f)),
        (NifValue::UInt(u), _) => Some(Value::Number(u as f64)),
        (NifValue::Int(i), _) => Some(Value::Number(i as f64)),
        _ => None,
    }
}

pub fn set(inline: &mut Inline, name: &str, value: Value) -> bool {
    let shader = inline.shader_type().to_string();
    let Some((path, kind)) = param(&shader, name) else { return false };
    let encoded = match (kind, value) {
        (Kind::Text, Value::Text(s)) => format!("s:{}", s.replace(['\r', '\n'], " ")),
        (Kind::Int, Value::Number(n)) => format!("u:{}", n.max(0.0) as u64),
        (Kind::Float, Value::Number(n)) => format!("f:{}", n as f32),
        _ => return false,
    };
    match inline.leaves.iter_mut().find(|(b, p, _)| *b == shader && bare_path(p) == path) {
        Some(leaf) => leaf.2 = encoded,
        None => inline.leaves.push((shader, path.to_string(), encoded)),
    }
    true
}

/// The water/sky shader block (and its alpha property) from the material's leaves; None for any
/// other material. The vertex-colour bit follows the shape, as for lighting shaders.
pub fn write(nif: &mut NifFile, material: &SceneMaterial, has_colors: bool) -> Option<(usize, Option<usize>)> {
    let inline = material.inline.as_ref().filter(|i| is_water_or_sky(i.shader_type()))?;
    let shader_type = inline.shader_type();
    let shader = nif.add_block(shader_type, None);
    // Fresh blocks default the UV scale to 0.
    nif.blocks[shader].set_field("UV Scale", NifValue::Struct([("u", 1.0), ("v", 1.0)].map(|(k, v)| (k.to_string(), NifValue::Float(v))).into_iter().collect()));
    // An empty vanilla name is a null string, which leaves no leaf.
    if !inline.leaves.iter().any(|(b, p, _)| b == shader_type && p == "Name") {
        nif.blocks[shader].set_field("Name", NifValue::Null);
    }
    let alpha = inline.leaves.iter().any(|(b, _, _)| b == "NiAlphaProperty").then(|| nif.add_block("NiAlphaProperty", None));
    for (block, path, value) in &inline.leaves {
        let target = if block == shader_type { Some(shader) } else if block == "NiAlphaProperty" { alpha } else { None };
        if let (Some(target), Some(leaf)) = (target, decode(value)) {
            set_path(&mut nif.blocks[target], path, leaf);
        }
    }
    let b = &mut nif.blocks[shader];
    let flags2 = crate::nif_import::number(b.get_field("Shader Flags 2"), 0.0) as u64;
    b.set_field("Shader Flags 2", NifValue::UInt(if has_colors { flags2 | 0x20 } else { flags2 & !0x20 }));
    Some((shader, alpha))
}

fn c_text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

/// Max param `param` of a water/sky inline shader text: numbers into `value` (returns NULL), text
/// returned (free with `mc_string_free`). NULL and `value` untouched when the leaves lack it.
///
/// # Safety
/// Strings NUL-terminated; `value` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_shader_get(inline_text: *const c_char, param: *const c_char, value: *mut f64) -> *mut c_char {
    match get(&Inline::from_text(&c_text(inline_text)), &c_text(param)) {
        Some(Value::Number(n)) => {
            unsafe { *value = n };
            std::ptr::null_mut()
        }
        Some(Value::Text(s)) => CString::new(s).unwrap_or_default().into_raw(),
        None => std::ptr::null_mut(),
    }
}

const WATER_FLAG_NAMES: [&str; 13] =
    ["Displacement", "LOD", "Depth", "Actor_In_Water", "Actor_In_Water_Is_Moving", "Underwater", "Reflections", "Refractions", "Vertex_UV", "Vertex_Alpha_Depth", "Procedural", "Fog", "Update_Constants"];

/// (bit, name) of a flag param, for its per-bit checkboxes; empty for other params.
fn flag_bits(param: &str) -> Vec<(u32, &'static str)> {
    use materials_native::field_registry::{F4_SHADER_FLAGS_1, F4_SHADER_FLAGS_2};
    match param {
        "shader_flags1" => F4_SHADER_FLAGS_1.iter().map(|&(name, bit)| (bit, name)).collect(),
        "shader_flags2" => F4_SHADER_FLAGS_2.iter().map(|&(name, bit)| (bit, name)).collect(),
        "water_flags" => (0u32..).zip(WATER_FLAG_NAMES).collect(),
        _ => Vec::new(),
    }
}

/// `bit\tname` lines of a flag param ("" for other params); free with `mc_string_free`.
///
/// # Safety
/// `param` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_shader_flag_names(param: *const c_char) -> *mut c_char {
    let lines: Vec<String> = flag_bits(&c_text(param)).iter().map(|(bit, name)| format!("{bit}\t{name}")).collect();
    CString::new(lines.join("\n")).unwrap_or_default().into_raw()
}

/// The inline shader text with `param` set (`text` for string params, else `value`); free with
/// `mc_string_free`.
///
/// # Safety
/// Strings NUL-terminated (`text` may be null for numbers).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_shader_set(inline_text: *const c_char, param: *const c_char, value: f64, text: *const c_char) -> *mut c_char {
    let mut inline = Inline::from_text(&c_text(inline_text));
    let value = if text.is_null() { Value::Number(value) } else { Value::Text(c_text(text)) };
    set(&mut inline, &c_text(param), value);
    CString::new(inline.to_text()).unwrap_or_default().into_raw()
}

/// Sets `node`'s material to a water/sky shader written from `inline_text` (shared by `name`).
///
/// # Safety
/// `export` live, `node` from `mc_export_node`; strings NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_shader(export: *mut crate::McExport, node: i32, name: *const c_char, inline_text: *const c_char) {
    let export = unsafe { &mut *export };
    let name = c_text(name);
    let index = match export.scene.materials.iter().position(|m| m.name == name) {
        Some(index) => index,
        None => {
            let inline = Inline::from_text(&c_text(inline_text));
            let mut material = SceneMaterial::named(name);
            // Alpha flags for the writer's checks; the alpha block itself comes from the leaves.
            material.fields = Some(crate::inline_material::to_material(&inline));
            material.inline = Some(inline);
            material.fill_from_fields();
            export.scene.materials.push(material);
            export.scene.materials.len() - 1
        }
    };
    export.scene.nodes[node as usize].material = Some(index);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shader_blocks(nif: &NifFile) -> Vec<&nif_core_native::model::NifBlock> {
        nif.blocks.iter().filter(|b| is_water_or_sky(&b.type_name)).collect()
    }

    /// Every vanilla water/sky NIF: import -> export writes the same shader blocks, field for field
    /// (alpha properties too), and the Max params read the source values.
    #[test]
    fn vanilla_water_and_sky_shaders_round_trip_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let mut files = Vec::new();
        for dir in ["Water", "Sky"] {
            for entry in std::fs::read_dir(std::path::Path::new(&root).join("Meshes").join(dir)).into_iter().flatten().flatten() {
                files.push(entry.path());
            }
        }
        let (mut checked, mut water, mut sky) = (0, 0, 0);
        for path in files.iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif"))) {
            let bytes = std::fs::read(path).unwrap();
            let source = NifFile::from_bytes(&bytes, None).unwrap();
            let before = shader_blocks(&source);
            if before.is_empty() {
                continue;
            }
            let scene = crate::nif_import::read_scene(&bytes, "").unwrap();
            let (written, _) = crate::nif_export::write_scene(&scene).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let out = NifFile::from_bytes(&written, None).unwrap();
            let after = shader_blocks(&out);
            assert_eq!(before.len(), after.len(), "{}", path.display());
            for (a, b) in before.iter().zip(&after) {
                assert_eq!(a.type_name, b.type_name);
                assert_eq!(a.fields, b.fields, "{}: {}", path.display(), a.type_name);
                if a.type_name == WATER { water += 1 } else { sky += 1 }
            }
            let alphas = |n: &NifFile| n.blocks.iter().filter(|b| b.type_name == "NiAlphaProperty").map(|b| b.fields.clone()).collect::<Vec<_>>();
            assert_eq!(alphas(&source), alphas(&out), "{}: alpha", path.display());
            let inline = scene.materials.iter().find_map(|m| m.inline.as_ref().filter(|i| is_water_or_sky(i.shader_type()))).unwrap();
            let flags = crate::nif_import::number(before[0].get_field("Shader Flags 1"), 0.0);
            assert!(matches!(get(inline, "shader_flags1"), Some(Value::Number(f)) if f == flags));
            checked += 1;
        }
        eprintln!("{checked} files: {water} water, {sky} sky shaders");
        assert!(water >= 12 && sky >= 4, "{water} water, {sky} sky");
    }

    #[test]
    fn max_params_edit_the_leaves_and_export_writes_them() {
        let mut inline = Inline::from_text("BSSkyShaderProperty\tName\ts:\n");
        for (name, value) in [("sky_object_type", 3.0), ("u_scale", 2.0), ("v_scale", 1.0), ("shader_flags1", 2147483656.0)] {
            assert!(set(&mut inline, name, Value::Number(value)));
        }
        assert!(set(&mut inline, "source_texture", Value::Text("textures\\sky\\clouds.dds".into())));
        assert!(!set(&mut inline, "water_flags", Value::Number(1.0)), "sky has no water flags");
        assert!(matches!(get(&inline, "sky_object_type"), Some(Value::Number(n)) if n == 3.0));
        let text = inline.to_text();
        let back = Inline::from_text(&text);
        assert!(matches!(get(&back, "source_texture"), Some(Value::Text(t)) if t == "textures\\sky\\clouds.dds"));
        let mut material = SceneMaterial::named("Clouds".into());
        material.inline = Some(back);
        let mut nif = NifFile::new("fo4");
        let (shader, alpha) = write(&mut nif, &material, true).unwrap();
        assert!(alpha.is_none());
        let b = &nif.blocks[shader];
        assert_eq!(b.type_name, SKY);
        assert_eq!(b.get_field("Sky Object Type"), Some(&NifValue::UInt(3)));
        assert_eq!(b.get_field("Source Texture"), Some(&NifValue::String("textures\\sky\\clouds.dds".into())));
        assert_eq!(crate::nif_import::member(b.get_field("UV Scale").unwrap(), "u"), Some(&NifValue::Float(2.0)));
        assert_eq!(b.get_field("Shader Flags 1"), Some(&NifValue::UInt(2147483656)));
        assert_eq!(b.get_field("Shader Flags 2"), Some(&NifValue::UInt(0x20)), "vertex colours follow the shape");
        material.inline = Some(Inline::from_text("BSLightingShaderProperty\tName\ts:\n"));
        assert!(write(&mut nif, &material, false).is_none());
    }
}
