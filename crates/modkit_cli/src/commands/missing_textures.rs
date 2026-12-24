//! `modkit archive missing-textures`: the textures and materials a mod names that neither it nor Fallout 4 ships.

use crate::error::CliError;
use crate::output::{Ctx, output};
use bsarchive_native::archive_api::MountedArchive;
use nif_core_native::model::{NifBlock, NifFile, NifValue};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

const EXTENSIONS: [&str; 3] = [".dds", ".bgsm", ".bgem"];

struct Use {
    path: String,
    slot: String,
    user: String,
}

enum Source<'a> {
    Packed(&'a MountedArchive, u32),
    Loose(PathBuf),
}

pub fn run(mod_dir: &Path, game_data: &Path, all: bool, ctx: &Ctx) -> Result<(), CliError> {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(8).build().map_err(|e| CliError::failed(e.to_string()))?;
    let missing = pool.install(|| find(mod_dir, game_data)).map_err(CliError::failed)?;
    let mut by_path = BTreeMap::<String, Vec<Use>>::new();
    for found in missing {
        by_path.entry(found.path.clone()).or_default().push(found);
    }
    let mut rows = Vec::new();
    for (path, uses) in by_path {
        let magenta = uses.iter().any(|found| draws_magenta(&found.slot));
        if !magenta && !all {
            continue;
        }
        let mut slots: Vec<&str> = uses.iter().map(|found| found.slot.as_str()).collect();
        slots.sort_unstable();
        slots.dedup();
        let users: Vec<&str> = uses.iter().map(|found| found.user.as_str()).collect();
        rows.push(json!({"path": path, "magenta": magenta, "uses": users.len(), "slots": slots, "users": users}));
    }
    output(Value::Array(rows), ctx, None, false, &[])
}

/// The game draws a color texture it cannot load in magenta and any other missing map as a flat default.
fn draws_magenta(slot: &str) -> bool {
    !["Normal", "SmoothSpec", "Specular", "Envmap", "EnvmapMask", "Wrinkles", "Displacement", "Flow", "Env Map", "Env Mask", "TX01", "TX02", "TX07"]
        .iter()
        .any(|map| slot.contains(map))
}

fn find(mod_dir: &Path, game_data: &Path) -> Result<Vec<Use>, String> {
    let mut shipped = HashSet::new();
    for archive in files_with(game_data, &["ba2"])? {
        let name = file_name(&archive);
        if name.starts_with("fallout4 - ") || (name.starts_with("dlc") && name.contains(" - ")) {
            shipped.extend(MountedArchive::open(&archive)?.1.into_iter().map(|(member, _)| normalize(&member)));
        }
    }
    let archives = files_with(mod_dir, &["ba2"])?.par_iter().map(|path| MountedArchive::open(path)).collect::<Result<Vec<_>, _>>()?;
    let mut readable = Vec::new();
    for (archive, members) in &archives {
        for (index, (member, _)) in members.iter().enumerate() {
            let member = normalize(member);
            if names_textures(&member) {
                readable.push((member.clone(), Source::Packed(archive, index as u32)));
            }
            shipped.insert(member);
        }
    }
    let mut folders = ["textures", "materials", "meshes"].map(|folder| mod_dir.join(folder)).to_vec();
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let member = normalize(&path.strip_prefix(mod_dir).unwrap_or(&path).to_string_lossy());
            if names_textures(&member) {
                readable.push((member.clone(), Source::Loose(path)));
            }
            shipped.insert(member);
        }
    }

    let mut missing = readable
        .par_iter()
        .map(|(member, source)| {
            let bytes = match source {
                Source::Packed(archive, index) => archive.read(*index, member, None),
                Source::Loose(path) => std::fs::read(path).map_err(|e| e.to_string()),
            }
            .map_err(|e| format!("{member}: {e}"))?;
            if !named_paths(&bytes).iter().any(|path| !shipped.contains(path)) {
                return Ok(Vec::new());
            }
            let mut uses = uses_in(member, &bytes)?;
            uses.retain(|found| !shipped.contains(&found.path));
            Ok(uses)
        })
        .collect::<Result<Vec<_>, String>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    for plugin in files_with(mod_dir, &["esm", "esp", "esl"])? {
        let label = file_name(&plugin);
        for named in esp_authoring_core::plugin_runtime::named_texture_paths(&plugin).map_err(|e| e.to_string())? {
            let path = rooted(&named.path);
            if !shipped.contains(&path) {
                missing.push(Use {
                    path,
                    slot: format!("{} {}", named.signature, named.field),
                    user: format!("{label}:{:08X}", named.form_id),
                });
            }
        }
    }
    Ok(missing)
}

fn names_textures(member: &str) -> bool {
    [".nif", ".btr", ".bto", ".bgsm", ".bgem"].iter().any(|extension| member.ends_with(extension))
}

fn files_with(folder: &Path, extensions: &[&str]) -> Result<Vec<PathBuf>, String> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .map_err(|e| format!("{}: {e}", folder.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|have| extensions.iter().any(|want| have.eq_ignore_ascii_case(want))))
        .collect();
    found.sort();
    Ok(found)
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn normalize(path: &str) -> String {
    path.to_lowercase().split(['/', '\\']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("/")
}

/// The Data-relative path the game opens for a texture or material name.
fn rooted(raw: &str) -> String {
    let path = normalize(raw.trim_matches(['\0', ' ']));
    let root = if path.ends_with(".dds") { "textures/" } else { "materials/" };
    // Bethesda's exporters left absolute paths; the engine cuts everything before the root folder.
    match path.rfind(&format!("/{root}")) {
        Some(cut) => path[cut + 1..].to_string(),
        None if path.starts_with(root) => path,
        None => format!("{root}{path}"),
    }
}

/// Every texture or material path in the raw bytes. Over-reports, but costs a fraction of parsing the file.
fn named_paths(bytes: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    for (dot, _) in bytes.iter().enumerate().filter(|(_, byte)| **byte == b'.') {
        let rest = &bytes[dot..];
        let Some(extension) = EXTENSIONS.iter().find(|known| rest.len() >= known.len() && rest[..known.len()].eq_ignore_ascii_case(known.as_bytes())) else {
            continue;
        };
        let start = bytes[..dot].iter().rposition(|byte| !(b' '..=b'~').contains(byte)).map_or(0, |at| at + 1);
        found.push(rooted(&String::from_utf8_lossy(&bytes[start..dot + extension.len()])));
    }
    found
}

fn uses_in(member: &str, bytes: &[u8]) -> Result<Vec<Use>, String> {
    let mut uses = Vec::new();
    let mut add = |slot: &str, raw: &str| {
        let raw = raw.trim_matches(['\0', ' ']);
        if EXTENSIONS.iter().any(|extension| raw.to_ascii_lowercase().ends_with(extension)) {
            uses.push(Use { path: rooted(raw), slot: slot.to_string(), user: member.to_string() });
        }
    };
    let fail = |e: String| format!("{member}: {e}");
    let material = if member.ends_with(".bgsm") {
        serde_json::to_value(materials_native::bgsm::parse(bytes).map_err(|e| fail(e.to_string()))?)
    } else if member.ends_with(".bgem") {
        serde_json::to_value(materials_native::bgem::parse(bytes).map_err(|e| fail(e.to_string()))?)
    } else {
        let nif = NifFile::from_bytes(bytes, None).map_err(|e| fail(e.to_string()))?;
        for block in &nif.blocks {
            nif_uses(&nif, block, &mut add);
        }
        return Ok(uses);
    };
    for (slot, value) in material.map_err(|e| fail(e.to_string()))?.as_object().into_iter().flatten() {
        add(slot, value.as_str().unwrap_or_default());
    }
    Ok(uses)
}

fn nif_uses(nif: &NifFile, block: &NifBlock, add: &mut impl FnMut(&str, &str)) {
    match block.type_name.as_str() {
        // Read through the shader that uses it: the game ignores the set of a shader with a material file.
        "BSShaderTextureSet" => {}
        "BSLightingShaderProperty" | "BSEffectShaderProperty" => {
            if let Some(NifValue::String(name)) = block.get_field("Name")
                && EXTENSIONS[1..].iter().any(|extension| name.trim_matches('\0').to_ascii_lowercase().ends_with(extension))
            {
                return add("material", name);
            }
            if let Some(NifValue::Ref(set)) = block.get_field("Texture Set")
                && let Some(NifValue::Array(textures)) = usize::try_from(*set).ok().and_then(|set| nif.blocks.get(set)).and_then(|set| set.get_field("Textures"))
            {
                for (index, texture) in textures.iter().enumerate() {
                    if let NifValue::String(path) = texture {
                        add(["Diffuse", "Normal", "Glow", "Greyscale", "Envmap", "EnvmapMask", "Specular", "SmoothSpec"].get(index).unwrap_or(&"Wrinkles"), path);
                    }
                }
            }
            strings(block, add);
        }
        _ => strings(block, add),
    }
}

fn strings(block: &NifBlock, add: &mut impl FnMut(&str, &str)) {
    for (field, value) in &block.fields {
        if let NifValue::String(text) = value {
            add(&format!("{} {field}", block.type_name), text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_color_textures_are_listed_and_missing_normal_maps_are_not_magenta() {
        let dir = tempfile::tempdir().unwrap();
        let (game, data) = (dir.path().join("game"), dir.path().join("mod"));
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(data.join("materials")).unwrap();
        std::fs::create_dir_all(data.join("textures")).unwrap();
        std::fs::write(data.join("textures/Here.dds"), b"").unwrap();
        let material = |diffuse: &str, normal: &str| {
            let mut material = materials_native::bgsm::BgsmData { DiffuseTexture: diffuse.into(), NormalTexture: normal.into(), ..Default::default() };
            material.header.signature = materials_native::bgsm::BGSM_SIGNATURE;
            materials_native::bgsm::write(&material)
        };
        std::fs::write(data.join("materials/good.bgsm"), material("here.dds", "")).unwrap();
        std::fs::write(data.join("materials/bad.bgsm"), material("Gone.dds", "gone_n.dds")).unwrap();
        let missing = find(&data, &game).unwrap();
        let rows: Vec<_> = missing.iter().map(|found| (found.path.as_str(), draws_magenta(&found.slot))).collect();
        assert_eq!(rows, [("textures/gone.dds", true), ("textures/gone_n.dds", false)]);
    }

    #[test]
    fn exporter_leftovers_resolve_like_the_game_does() {
        assert_eq!(rooted(r"C:\Projects\Build\Data\Textures\Sky\A.dds"), "textures/sky/a.dds");
        assert_eq!(rooted(r"data\textures\water\b.DDS"), "textures/water/b.dds");
        assert_eq!(rooted("Clutter/c.BGSM\0"), "materials/clutter/c.bgsm");
    }
}
