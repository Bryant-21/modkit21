//! `.bgsm`/`.bgem` as a flat field list for the native Max material classes. The fields are the
//! materials crate's registry (header + BGSM or BGEM table) plus any struct field the registry
//! leaves out, so a load -> save at the same version is lossless.

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use materials_native::bgem::{self, BGEM_SIGNATURE, BgemData};
use materials_native::bgsm::{self, BGSM_SIGNATURE, BgsmData};
use materials_native::field_registry::{EFFECT_FIELDS, FieldDef, GENERAL_FIELDS, Gate, Kind, MATERIAL_FIELDS, Source};
use serde_json::{Map, Value, json};

pub struct SchemaField {
    pub attr: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub gate: Gate,
    pub header: bool,
    pub default: Value,
    attr_c: CString,
    label_c: CString,
}

/// New-material values (the rest take the registry's kind defaults).
const DEFAULTS: &[(&str, f64)] = &[
    ("tile_u", 1.0),
    ("tile_v", 1.0),
    ("u_scale", 1.0),
    ("v_scale", 1.0),
    ("alpha", 1.0),
    ("alpha_blend_mode1", 6.0),
    ("alpha_blend_mode2", 7.0),
    ("alpha_test_ref", 128.0),
    ("zbuffer_write", 1.0),
    ("zbuffer_test", 1.0),
    ("SpecularMult", 1.0),
    ("FresnelPower", 5.0),
    ("ReceiveShadows", 1.0),
    ("CastShadows", 1.0),
    ("GrayscaleToPaletteScale", 1.0),
    ("BaseColorScale", 1.0),
    ("mask_writes", 63.0),
];

fn default_value(attr: &str, kind: Kind) -> Value {
    match DEFAULTS.iter().find(|(a, _)| *a == attr) {
        Some((_, v)) if kind == Kind::Bool => json!(*v != 0.0),
        Some((_, v)) if kind == Kind::Float => json!(*v),
        Some((_, v)) => json!(*v as u64),
        None => kind.default_value(),
    }
}

fn schema_field(def: &FieldDef, header: bool) -> SchemaField {
    SchemaField {
        attr: def.attr,
        label: def.name,
        kind: def.kind,
        gate: def.gate,
        header,
        default: default_value(def.attr, def.kind),
        attr_c: CString::new(def.attr).unwrap_or_default(),
        label_c: CString::new(def.name).unwrap_or_default(),
    }
}

fn header_object(effect: bool) -> Map<String, Value> {
    let value = if effect { serde_json::to_value(BgemData::default()) } else { serde_json::to_value(BgsmData::default()) };
    value.ok().and_then(|v| v.get("header").and_then(|h| h.as_object().cloned())).unwrap_or_default()
}

fn build_schema(effect: bool) -> Vec<SchemaField> {
    let table = if effect { EFFECT_FIELDS } else { MATERIAL_FIELDS };
    let mut fields: Vec<SchemaField> = GENERAL_FIELDS.iter().map(|d| schema_field(d, true)).collect();
    // Header fields the registry has no row for (the blend factors): hidden but kept.
    for (key, value) in header_object(effect) {
        if key == "signature" || key == "version" || GENERAL_FIELDS.iter().any(|d| d.attr == key) {
            continue;
        }
        let attr: &'static str = Box::leak(key.into_boxed_str());
        let kind = if value.is_boolean() { Kind::Bool } else { Kind::Int };
        let def = FieldDef { name: attr, attr, kind, source: Source::Header, gate: Gate::Always, depends_on: None, dropdown_items: &[] };
        let mut field = schema_field(&def, true);
        field.label = "";
        field.label_c = CString::default();
        fields.push(field);
    }
    fields.extend(table.iter().map(|d| schema_field(d, false)));
    fields
}

pub fn schema(effect: bool) -> &'static [SchemaField] {
    static BGSM: OnceLock<Vec<SchemaField>> = OnceLock::new();
    static BGEM: OnceLock<Vec<SchemaField>> = OnceLock::new();
    if effect { BGEM.get_or_init(|| build_schema(true)) } else { BGSM.get_or_init(|| build_schema(false)) }
}

/// One value per schema field; `Null` = the material's version has no such field.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub effect: bool,
    pub version: u32,
    pub values: Vec<Value>,
}

impl Material {
    pub fn new(effect: bool, version: u32) -> Self {
        Self { effect, version, values: schema(effect).iter().map(|f| f.default.clone()).collect() }
    }

    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let signature = bytes.get(..4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
        let (effect, value) = match signature {
            Some(BGSM_SIGNATURE) => (false, serde_json::to_value(bgsm::parse(bytes).map_err(|e| e.to_string())?)),
            Some(BGEM_SIGNATURE) => (true, serde_json::to_value(bgem::parse(bytes).map_err(|e| e.to_string())?)),
            _ => return Err("not a BGSM or BGEM file".into()),
        };
        let value = value.map_err(|e| e.to_string())?;
        let header = &value["header"];
        let version = header["version"].as_u64().unwrap_or(0) as u32;
        let values = schema(effect).iter().map(|f| if f.header { &header[f.attr] } else { &value[f.attr] }.clone()).collect();
        Ok(Self { effect, version, values })
    }

    /// Bytes at `version`; fields that version has but this material lacks take the writer's defaults.
    pub fn write(&self, version: u32) -> Result<Vec<u8>, String> {
        let mut root = if self.effect { serde_json::to_value(BgemData::default()) } else { serde_json::to_value(BgsmData::default()) }
            .map_err(|e| e.to_string())?;
        for (field, value) in schema(self.effect).iter().zip(&self.values) {
            let target = if field.header { &mut root["header"] } else { &mut root };
            target[field.attr] = value.clone();
        }
        root["header"]["signature"] = json!(if self.effect { BGEM_SIGNATURE } else { BGSM_SIGNATURE });
        root["header"]["version"] = json!(version);
        // The header's env-map pair and depth bias swap at v10; keep whichever exists.
        Ok(if self.effect {
            bgem::write(&serde_json::from_value(root).map_err(|e| e.to_string())?)
        } else {
            bgsm::write(&serde_json::from_value(root).map_err(|e| e.to_string())?)
        })
    }

    /// `values` (3 numbers) and `text` in the C ABI's form; false when the field is absent.
    pub fn get(&self, index: usize, values: &mut [f64; 3]) -> Option<String> {
        let value = self.values.get(index)?;
        match value {
            Value::Null => return None,
            Value::Bool(b) => values[0] = f64::from(u8::from(*b)),
            Value::Number(n) => values[0] = n.as_f64().unwrap_or(0.0),
            Value::Array(items) => items.iter().take(3).enumerate().for_each(|(i, v)| values[i] = v.as_f64().unwrap_or(0.0)),
            Value::String(_) | Value::Object(_) => {}
        }
        Some(value.as_str().map(|s| s.trim_end_matches('\0').to_string()).unwrap_or_default())
    }

    pub fn set(&mut self, index: usize, values: [f64; 3], text: &str) {
        let Some(field) = schema(self.effect).get(index) else { return };
        self.values[index] = match field.kind {
            Kind::Bool => json!(values[0] != 0.0),
            Kind::Float => json!(values[0] as f32),
            Kind::Int | Kind::Dropdown => json!(values[0] as u32),
            Kind::Color3 => json!(values.map(|v| v as f32)),
            Kind::Str | Kind::TexturePath | Kind::MaterialPath => json!(text),
        };
    }

    /// BGSM v2 -> v22 through the material upgrade itself (one-material plan + execute, same naming and bakes as the
    /// tool): `_r`/`_l` (and envmap-metal `_metal_d`) textures are copied under `out_data_dir`. Inputs resolve through
    /// `data_dir` (`;`-joined, loose then BA2). Returns the fields and the files written.
    pub fn convert_to_v22(&self, material_path: &str, data_dir: &str, out_data_dir: &Path) -> Result<(Self, Vec<PathBuf>), String> {
        use material_upgrade_native::{classify::MaterialClass, options::UpgradeOptions};
        if self.effect {
            return Err("only BGSM materials upgrade to v22".into());
        }
        let key = material_relative(material_path).unwrap_or_else(|| "materials/converted.bgsm".into());
        let bytes = self.write(self.version)?;
        let data = bgsm::parse(&bytes).map_err(|e| e.to_string())?;
        let stage = tempfile::tempdir().map_err(|e| e.to_string())?;
        let (src, out) = (stage.path().join("src"), stage.path().join("out"));
        let place = |relative: &str, bytes: &[u8]| -> Result<(), String> {
            let path = src.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))
        };
        place(&key, &bytes)?;
        let envmap = data.EnvmapTexture.clone().unwrap_or_default();
        for texture in [&data.DiffuseTexture, &data.NormalTexture, &data.SmoothSpecTexture, &envmap] {
            let relative = texture_relative(texture);
            if let Some(bytes) = (!relative.is_empty()).then(|| crate::read_game_file(data_dir, &relative).ok()).flatten() {
                place(&relative, &bytes)?;
            }
        }
        let opts = UpgradeOptions {
            sources: vec![src],
            output: out.clone(),
            // An explicit convert upgrades skin/grass too.
            classes: MaterialClass::ALL.to_vec(),
            workers: 2,
            ..UpgradeOptions::default()
        };
        // The plan's own par_iters run on this pool, never on every core of the host.
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().map_err(|e| e.to_string())?;
        pool.install(|| {
            let sources = material_upgrade_native::sources::AssetSources::open(&opts.sources)?;
            let plan = material_upgrade_native::plan::build_plan(&opts, &sources)?;
            let unit = plan.units.iter().find(|u| u.key == key).ok_or("the material upgrade planned nothing")?;
            if !unit.is_upgrade() {
                return Err(format!("not upgraded: {}", unit.reason.clone().unwrap_or_default()));
            }
            let result = material_upgrade_native::execute::execute(&plan, &opts, &sources, &mut |_, _, _| true);
            if let Some((what, err)) = result.errors.first() {
                return Err(format!("{what}: {err}"));
            }
            let mut written = Vec::new();
            for relative in result.written.iter().filter(|k| k.starts_with("textures/")) {
                let target = out_data_dir.join(relative);
                std::fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
                std::fs::copy(out.join(relative), &target).map_err(|e| format!("{}: {e}", target.display()))?;
                written.push(target);
            }
            let upgraded = Self::read(&std::fs::read(out.join(&key)).map_err(|e| format!("{key}: {e}"))?)?;
            Ok((upgraded, written))
        })
    }
}

/// `Materials/...` key of a NIF shader name or Data path; None when it names no material file.
pub fn material_relative(name: &str) -> Option<String> {
    let lower = name.trim_end_matches('\0').to_lowercase().replace('\\', "/");
    if !lower.ends_with(".bgsm") && !lower.ends_with(".bgem") {
        return None;
    }
    Some(match lower.find("materials/") {
        Some(at) if at == 0 || lower[..at].ends_with('/') => lower[at..].to_string(),
        _ => format!("materials/{lower}"),
    })
}

/// `textures/...` key of a material's texture string ("" stays "").
pub fn texture_relative(texture: &str) -> String {
    let lower = texture.trim_end_matches('\0').to_lowercase().replace('\\', "/");
    if lower.is_empty() || lower.starts_with("textures/") { lower } else { format!("textures/{lower}") }
}

fn text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

fn gate_code(gate: Gate) -> (i32, i32) {
    match gate {
        Gate::Always => (0, 0),
        Gate::Lt(n) => (1, n),
        Gate::Le(n) => (2, n),
        Gate::Gt(n) => (3, n),
        Gate::Ge(n) => (4, n),
        Gate::Eq(n) => (5, n),
    }
}

fn kind_code(kind: Kind) -> i32 {
    match kind {
        Kind::Bool => 0,
        Kind::Float => 1,
        Kind::Int | Kind::Dropdown => 2,
        Kind::Color3 => 3,
        Kind::Str => 4,
        Kind::TexturePath => 5,
        Kind::MaterialPath => 6,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn mc_material_schema_count(effect: i32) -> i32 {
    schema(effect != 0).len() as i32
}

/// # Safety
/// Out pointers writable (`def` 3 doubles); `index` in range.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_schema_field(effect: i32, index: i32, kind: *mut i32, gate_op: *mut i32, gate_version: *mut i32, def: *mut f64, label: *mut *const c_char) -> *const c_char {
    let Some(field) = schema(effect != 0).get(index as usize) else { return std::ptr::null() };
    let (op, version) = gate_code(field.gate);
    let mut values = [0.0; 3];
    Material { effect: effect != 0, version: 0, values: vec![field.default.clone()] }.get(0, &mut values);
    unsafe {
        *kind = kind_code(field.kind);
        *gate_op = op;
        *gate_version = version;
        std::ptr::copy_nonoverlapping(values.as_ptr(), def, 3);
        *label = field.label_c.as_ptr();
    }
    field.attr_c.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn mc_material_field_visible(effect: i32, index: i32, version: i32) -> i32 {
    schema(effect != 0).get(index as usize).is_some_and(|f| !f.label.is_empty() && f.gate.visible(version)) as i32
}

/// # Safety
/// Strings NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_load(data_dir: *const c_char, path: *const c_char) -> *mut Material {
    let (data_dir, path) = (text(data_dir), text(path));
    let bytes = if std::path::Path::new(&path).is_absolute() {
        std::fs::read(&path).map_err(|e| format!("{path}: {e}"))
    } else {
        material_relative(&path).ok_or_else(|| format!("{path}: not a .bgsm/.bgem")).and_then(|r| crate::read_game_file(&data_dir, &r))
    };
    match bytes.and_then(|b| Material::read(&b).map_err(|e| format!("{path}: {e}"))) {
        Ok(material) => Box::into_raw(Box::new(material)),
        Err(message) => {
            crate::set_error(message);
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn mc_material_new(effect: i32, version: i32) -> *mut Material {
    Box::into_raw(Box::new(Material::new(effect != 0, version as u32)))
}

/// # Safety
/// `material` from `mc_material_load`/`mc_material_new` (or null), not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_free(material: *mut Material) {
    if !material.is_null() {
        drop(unsafe { Box::from_raw(material) });
    }
}

/// # Safety
/// `material` live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_is_effect(material: *const Material) -> i32 {
    unsafe { &*material }.effect as i32
}

/// # Safety
/// `material` live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_version(material: *const Material) -> i32 {
    unsafe { &*material }.version as i32
}

/// # Safety
/// `material` live, `values` 3 writable doubles; returned text lives until `mc_string_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_get(material: *const Material, index: i32, values: *mut f64) -> *mut c_char {
    let mut out = [0.0; 3];
    let Some(text) = unsafe { &*material }.get(index as usize, &mut out) else { return std::ptr::null_mut() };
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), values, 3) };
    CString::new(text).unwrap_or_default().into_raw()
}

/// # Safety
/// `material` live, `values` 3 doubles, `text` NUL-terminated (or null for non-strings).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_set(material: *mut Material, index: i32, values: *const f64, text_value: *const c_char) {
    let mut v = [0.0; 3];
    unsafe { std::ptr::copy_nonoverlapping(values, v.as_mut_ptr(), 3) };
    unsafe { &mut *material }.set(index as usize, v, &text(text_value));
}

/// Writes the material at `version` to `path`; 1 on success.
///
/// # Safety
/// `material` live; `path` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_save(material: *const Material, version: i32, path: *const c_char) -> i32 {
    let path = text(path);
    match unsafe { &*material }.write(version as u32).and_then(|b| std::fs::write(&path, b).map_err(|e| format!("{path}: {e}"))) {
        Ok(()) => 1,
        Err(message) => {
            crate::set_error(message);
            0
        }
    }
}

/// BGSM v2 -> v22 through the material upgrade: textures baked under `out_data_dir`, `*written` =
/// the files, `\n`-joined (free with `mc_string_free`). Null with `mc_last_error`.
///
/// # Safety
/// `material` live; strings NUL-terminated; `written` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_convert_v22(
    material: *const Material,
    material_path: *const c_char,
    data_dir: *const c_char,
    out_data_dir: *const c_char,
    written: *mut *mut c_char,
) -> *mut Material {
    unsafe { *written = std::ptr::null_mut() };
    match unsafe { &*material }.convert_to_v22(&text(material_path), &text(data_dir), Path::new(&text(out_data_dir))) {
        Ok((upgraded, files)) => {
            let list = files.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n");
            unsafe { *written = CString::new(list).unwrap_or_default().into_raw() };
            Box::into_raw(Box::new(upgraded))
        }
        Err(message) => {
            crate::set_error(message);
            std::ptr::null_mut()
        }
    }
}

fn collision_material_names() -> &'static [CString] {
    static NAMES: OnceLock<Vec<CString>> = OnceLock::new();
    NAMES.get_or_init(|| {
        nif_core_native::operations::collision_materials::get_collision_material_options(None)
            .into_iter()
            .map(|o| CString::new(if o.name == "<None>" { "NullMaterial".to_string() } else { o.name }).unwrap_or_default())
            .collect()
    })
}

/// Number of Fallout4HavokMaterial names (NullMaterial and Generic first, then by label).
#[unsafe(no_mangle)]
pub extern "C" fn mc_collision_material_count() -> i32 {
    collision_material_names().len() as i32
}

/// Havok material `index`'s enum token (`MaterialWeaponPistol`), the form `collision_material` props
/// hold; null when out of range. Static.
#[unsafe(no_mangle)]
pub extern "C" fn mc_collision_material_name(index: i32) -> *const c_char {
    usize::try_from(index).ok().and_then(|i| collision_material_names().get(i)).map_or(std::ptr::null(), |n| n.as_ptr())
}

/// A material texture string as a file on disk (loose or extracted from the BA2s); "" when not found.
/// Free with `mc_string_free`.
///
/// # Safety
/// Strings NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_material_texture_file(data_dir: *const c_char, texture: *const c_char) -> *mut c_char {
    let relative = texture_relative(&text(texture));
    let path = if relative.is_empty() {
        String::new()
    } else {
        crate::game_file_on_disk(&text(data_dir), &relative).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    };
    CString::new(path).unwrap_or_default().into_raw()
}

/// The field list of scene material `index` (read from its file, or mapped from the inline
/// shader); null when it has none. Valid until `mc_scene_free`.
///
/// # Safety
/// `scene` live, `index` in range.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_material_fields(scene: *const crate::McScene, index: i32) -> *const Material {
    unsafe { &*scene }.scene.materials[index as usize].fields.as_ref().map_or(std::ptr::null(), |m| m as *const Material)
}

/// The inline shader text of scene material `index` ("" when it names a material file).
///
/// # Safety
/// `scene` live, `index` in range.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_material_inline(scene: *const crate::McScene, index: i32) -> *const c_char {
    unsafe { &*scene }.material_inline[index as usize].as_ptr()
}

/// Sets `node`'s material from a native Max material: its field list is authoritative (no re-read
/// of the file `name` points at). `inline_text` non-empty = written back as an inline shader.
///
/// # Safety
/// `export` live, `fields` live, strings NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_material_fields(export: *mut crate::McExport, node: i32, name: *const c_char, fields: *const Material, inline_text: *const c_char) {
    let export = unsafe { &mut *export };
    let name = text(name);
    let inline = text(inline_text);
    let index = match export.scene.materials.iter().position(|m| m.name == name) {
        Some(index) => index,
        None => {
            let mut material = crate::nif_import::SceneMaterial::named(name);
            material.fields = Some(unsafe { &*fields }.clone());
            material.inline = (!inline.is_empty()).then(|| crate::inline_material::Inline::from_text(&inline));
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

    fn materials_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = entry.path();
                let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                if p.is_dir() {
                    stack.push(p);
                } else if ext == "bgsm" || ext == "bgem" {
                    out.push(p);
                }
            }
        }
        out.sort();
        out
    }

    /// As the Max material does it: every value out as (3 doubles, text) into a fresh material
    /// (fields the version lacks keep their defaults), saved at the same version.
    fn round_trip(bytes: &[u8]) -> Result<Vec<u8>, String> {
        let loaded = Material::read(bytes)?;
        let mut copy = Material::new(loaded.effect, loaded.version);
        for i in 0..loaded.values.len() {
            let mut values = [0.0; 3];
            if let Some(text) = loaded.get(i, &mut values) {
                copy.set(i, values, &text);
            }
        }
        copy.write(loaded.version)
    }

    fn check_corpus(root: &std::path::Path, step: usize) -> (usize, Vec<String>) {
        let files = materials_under(root);
        let mut checked = 0;
        let mut failures = Vec::new();
        for path in files.iter().step_by(step.max(1)) {
            let bytes = std::fs::read(path).unwrap();
            // A few interface .bgem files are JSON, not binary materials.
            if bytes.first() == Some(&b'{') {
                continue;
            }
            // This CC template stores a bool as 0x50; the parser (like the game) reads it as true.
            if path.ends_with("gcafo4023/template/customarmortemplatesynth_wet.bgsm") {
                continue;
            }
            checked += 1;
            match round_trip(&bytes) {
                Ok(out) if out == bytes => {}
                Ok(out) => {
                    let at = out.iter().zip(&bytes).position(|(a, b)| a != b).unwrap_or(out.len().min(bytes.len()));
                    failures.push(format!("{}: differs at byte {at} ({} vs {} bytes)", path.display(), out.len(), bytes.len()));
                }
                Err(e) => failures.push(format!("{}: {e}", path.display())),
            }
        }
        (checked, failures)
    }

    fn extracted(game: &str) -> Option<std::path::PathBuf> {
        let fo4 = std::path::PathBuf::from(std::env::var_os("FO4_EXTRACTED_DIR")?);
        let dir = fo4.parent()?.join(game).join("Materials");
        dir.is_dir().then_some(dir)
    }

    #[test]
    fn vanilla_materials_round_trip_byte_identical_when_extracted() {
        for (game, step) in [("fo4", 1), ("fo76", 10)] {
            let Some(dir) = extracted(game) else { continue };
            let (checked, failures) = check_corpus(&dir, step);
            eprintln!("{game}: {checked} materials, {} not identical", failures.len());
            for f in failures.iter().take(20) {
                eprintln!("  {f}");
            }
            assert!(checked >= 2000, "{game}: only {checked} materials");
            assert!(failures.is_empty(), "{game}: {} materials not byte-identical", failures.len());
        }
    }

    fn shared_fields_survive(bytes: &[u8]) {
        let v2 = Material::read(bytes).unwrap();
        assert_eq!(v2.version, 2);
        let v22 = Material::read(&v2.write(22).unwrap()).unwrap();
        assert_eq!(v22.version, 22);
        for (i, field) in schema(v2.effect).iter().enumerate() {
            if !v2.values[i].is_null() && !v22.values[i].is_null() {
                assert_eq!(v2.values[i], v22.values[i], "{} changed", field.attr);
            }
        }
        let back = Material::read(&v22.write(2).unwrap()).unwrap();
        for (i, field) in schema(v2.effect).iter().enumerate() {
            if !v2.values[i].is_null() && !v22.values[i].is_null() {
                assert_eq!(v2.values[i], back.values[i], "{} lost going back to v2", field.attr);
            }
        }
    }

    #[test]
    fn v2_saved_as_v22_keeps_shared_fields() {
        let mut material = Material::new(false, 2);
        let set = |m: &mut Material, attr: &str, v: Value| {
            let i = schema(false).iter().position(|f| f.attr == attr).unwrap();
            m.values[i] = v;
        };
        // v2-only and v22-only fields are absent until a file of that version is read.
        set(&mut material, "DiffuseTexture", json!("Weapons/Foo/Foo_d.dds\0"));
        set(&mut material, "Smoothness", json!(0.25));
        set(&mut material, "two_sided", json!(true));
        set(&mut material, "EmitEnabled", json!(true));
        set(&mut material, "EmittanceColor", json!([0.5, 0.25, 1.0]));
        shared_fields_survive(&material.write(2).unwrap());
        if let Some(dir) = extracted("fo4") {
            for path in materials_under(&dir).iter().filter(|p| p.extension().is_some_and(|e| e == "bgsm")).step_by(50) {
                shared_fields_survive(&std::fs::read(path).unwrap());
            }
        }
    }

    #[test]
    fn convert_bakes_the_upgrade_textures_into_the_output_data() {
        let tmp = tempfile::tempdir().unwrap();
        let (data, out) = (tmp.path().join("Data"), tmp.path().join("Mod"));
        let textures = data.join("Textures/Props");
        std::fs::create_dir_all(&textures).unwrap();
        let spec: Vec<u8> = (0..64u32 * 64).flat_map(|i| [200u8, (i * 255 / 4096) as u8, 0, 255]).collect();
        directxtex_native::write_dds_rgba_image(&textures.join("Can_s.dds"), 64, 64, &spec, "BC5_UNORM", true).unwrap();
        let field = |attr: &str| schema(false).iter().position(|f| f.attr == attr).unwrap();
        let mut material = Material::new(false, 2);
        material.values[field("DiffuseTexture")] = json!("Props/Can_d.dds");
        material.values[field("SmoothSpecTexture")] = json!("Props/Can_s.dds");
        let (up, written) = material.convert_to_v22("Materials\\Props\\Can.bgsm", data.to_str().unwrap(), &out).unwrap();
        assert_eq!(up.version, 22);
        let mut v = [0.0; 3];
        assert_eq!(up.get(field("LightingTexture"), &mut v).unwrap(), "props/can_l.dds");
        assert_eq!(up.get(field("SpecularTexture"), &mut v).unwrap(), "materialupgrade/dielectric_r.dds");
        let lighting = out.join("textures/props/can_l.dds");
        assert!(written.contains(&lighting) && written.contains(&out.join("textures/materialupgrade/dielectric_r.dds")), "{written:?}");
        let image = directxtex_native::read_dds_rgba_image(&lighting).unwrap();
        assert_eq!((image.width, image.height), (64, 64));
        assert!(!data.join("textures/props/can_l.dds").exists(), "nothing lands in the source Data");
    }

    #[test]
    fn relative_keys() {
        assert_eq!(material_relative("Materials\\Weapons\\44\\44.BGSM").unwrap(), "materials/weapons/44/44.bgsm");
        assert_eq!(material_relative("weapons/44/44.bgsm").unwrap(), "materials/weapons/44/44.bgsm");
        assert_eq!(material_relative("D:/Data/Materials/x.bgem").unwrap(), "materials/x.bgem");
        assert!(material_relative("BSLightingShaderProperty").is_none());
        assert_eq!(texture_relative("Weapons\\44\\44_d.dds\0"), "textures/weapons/44/44_d.dds");
    }
}
