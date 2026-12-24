//! Skyrim, FO3/FNV and FO76 NIFs mapped onto the FO4 `Scene` form: geometry through nif_core's shared
//! extractors, NiSkinData skins, each game's shader blocks as an FO4-shaped inline material, and bhk
//! collision as proxies.

use std::collections::HashMap;

use havok_native::geometry::preview::{capsule_from_endpoints, convex_hull_simplices};
use nif_core_native::collision_overlay::legacy_shapes_with;
use nif_core_native::model::{NifBlock, NifFile, NifValue};
use nif_core_native::operations::collision::HAVOK_SCALE;
use nif_core_native::operations::shape_geometry::{extract_legacy_shape_with, extract_modern_shape_with, triangle_list, triangles_from_strips, uses_legacy_shape_data};

use crate::inline_material::Inline;
use crate::nif_collision::{HALF_LENGTH_PROP, Proxy, RADIUS_PROP, SHAPE_PROP, capsule_frame, flat_normals, layer_name};
use crate::nif_import::{MeshData, Skin, array, link, member, number, point, text, tm_of};
use crate::xform::{self, Tm};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Game {
    Fo4,
    Fo76,
    SkyrimSe,
    Skyrim,
    Fo3Fnv,
}

impl Game {
    pub fn of(nif: &NifFile) -> Self {
        match nif.header.bs_version {
            155 => Self::Fo76,
            100 => Self::SkyrimSe,
            83 => Self::Skyrim,
            0..=82 => Self::Fo3Fnv,
            _ => Self::Fo4,
        }
    }

    /// The `nif_game` root prop; FO4 needs none. FO3 and FNV share one header, so one value.
    pub fn id(self) -> Option<&'static str> {
        match self {
            Self::Fo4 => None,
            Self::Fo76 => Some("fo76"),
            Self::SkyrimSe => Some("skyrimse"),
            Self::Skyrim => Some("skyrim"),
            Self::Fo3Fnv => Some("fo3_fnv"),
        }
    }

    /// FO4 and FO76 keep vertices (and a BSSkin::Instance) on the shape.
    pub fn has_fo4_layout(self) -> bool {
        matches!(self, Self::Fo4 | Self::Fo76)
    }

    fn havok_scale(self) -> f64 {
        if self == Self::Fo3Fnv { HAVOK_SCALE / 10.0 } else { HAVOK_SCALE }
    }
}

pub fn mesh_data(nif: &NifFile, block: &NifBlock) -> Option<MeshData> {
    let shape = if uses_legacy_shape_data(block) { extract_legacy_shape_with(nif, block, false)? } else { extract_modern_shape_with(nif, block, false)? };
    let count = shape.verts.len() as u32;
    let triangles: Vec<[u32; 3]> = shape.tris.into_iter().filter(|t| t.iter().all(|&i| i < count)).collect();
    if triangles.is_empty() {
        return None;
    }
    // The extractors report "no vertex colours" as all white.
    let colors = shape.colors.filter(|c| c.iter().any(|v| *v != [1.0; 4])).unwrap_or_default();
    Some(MeshData {
        vertices: shape.verts,
        normals: shape.normals,
        uvs: shape.uvs.into_iter().map(|[u, v]| [u, 1.0 - v]).collect(),
        colors,
        triangles,
        skin: None,
        triangle_parts: Vec::new(),
    })
}

fn properties<'a>(nif: &'a NifFile, shape: &NifBlock) -> Vec<&'a NifBlock> {
    array(shape.get_field("Properties")).iter().filter_map(|p| nif.get_block(link(Some(p))?)).collect()
}

/// Skyrim names its shader and alpha directly; FO3/FNV list them in Properties. The block that
/// stands for the material in FO3/FNV: its shader, else the texturing or material property.
pub fn shape_properties(nif: &NifFile, shape: &NifBlock) -> (Option<usize>, Option<usize>) {
    if let Some(shader) = link(shape.get_field("Shader Property")) {
        return (Some(shader), link(shape.get_field("Alpha Property")));
    }
    let list = properties(nif, shape);
    let first = |pred: &dyn Fn(&NifBlock) -> bool| list.iter().find(|p| pred(p)).map(|p| p.block_id);
    let shader = first(&|p| p.type_name.contains("Shader")).or_else(|| first(&|p| p.type_name == "NiTexturingProperty")).or_else(|| first(&|p| p.type_name == "NiMaterialProperty"));
    (shader, first(&|p| p.type_name == "NiAlphaProperty"))
}

fn skin_instance<'a>(nif: &'a NifFile, shape: &NifBlock) -> Option<&'a NifBlock> {
    nif.get_block(link(shape.get_field("Skin Instance")).or_else(|| link(shape.get_field("Skin")))?)
}

pub fn has_skin(shape: &NifBlock) -> bool {
    link(shape.get_field("Skin Instance")).or_else(|| link(shape.get_field("Skin"))).is_some()
}

pub fn skin_overall(nif: &NifFile, shape: &NifBlock) -> Option<Tm> {
    let data = nif.get_block(link(skin_instance(nif, shape)?.get_field("Data"))?)?;
    let overall = data.get_field("Skin Transform")?;
    Some(tm_of(|f| member(overall, f)))
}

/// Bones the hierarchy doesn't reach (they get scene nodes under the root).
pub fn skin_bone_blocks(nif: &NifFile, shape: &NifBlock) -> Vec<usize> {
    skin_instance(nif, shape).map_or_else(Vec::new, |s| array(s.get_field("Bones")).iter().filter_map(|b| link(Some(b))).collect())
}

fn top_four(mut influences: Vec<(u32, f32)>) -> ([u32; 4], [f32; 4]) {
    influences.sort_by(|a, b| b.1.total_cmp(&a.1));
    let total: f32 = influences.iter().take(4).map(|i| i.1).sum();
    let mut slots = ([0; 4], [0.0; 4]);
    for (k, (bone, weight)) in influences.into_iter().take(4).enumerate() {
        slots.0[k] = bone;
        slots.1[k] = if total > 0.0 { weight / total } else { 0.0 };
    }
    slots
}

fn partition_influences(partition: &NifBlock, count: usize) -> Vec<Vec<(u32, f32)>> {
    let mut per_vertex = vec![Vec::new(); count];
    for part in array(partition.get_field("Partitions")) {
        let palette = array(member(part, "Bones"));
        let (weights, indices) = (array(member(part, "Vertex Weights")), array(member(part, "Bone Indices")));
        for (i, global) in array(member(part, "Vertex Map")).iter().enumerate() {
            let Some(out) = per_vertex.get_mut(number(Some(global), -1.0) as usize) else { continue };
            if !out.is_empty() {
                continue;
            }
            let (w, b) = (weights.get(i).map_or(&[][..], |v| array(Some(v))), indices.get(i).map_or(&[][..], |v| array(Some(v))));
            for k in 0..w.len().min(b.len()) {
                let weight = number(w.get(k), 0.0) as f32;
                let bone = palette.get(number(b.get(k), 0.0) as usize).map_or(0, |p| number(Some(p), 0.0) as u32);
                if weight > 0.0 {
                    out.push((bone, weight));
                }
            }
        }
    }
    per_vertex
}

fn partition_triangles(part: &NifValue) -> Vec<[u32; 3]> {
    let copy = triangle_list(array(member(part, "Triangles Copy")));
    if !copy.is_empty() {
        return copy;
    }
    let map: Vec<u32> = array(member(part, "Vertex Map")).iter().map(|v| number(Some(v), 0.0) as u32).collect();
    let lengths: Vec<i64> = array(member(part, "Strip Lengths")).iter().map(NifValue::as_i64).collect();
    let local = if lengths.is_empty() { triangle_list(array(member(part, "Triangles"))) } else { triangles_from_strips(&lengths, array(member(part, "Strips"))) };
    local.into_iter().filter_map(|t| Some([*map.get(t[0] as usize)?, *map.get(t[1] as usize)?, *map.get(t[2] as usize)?])).collect()
}

fn sorted(mut t: [u32; 3]) -> [u32; 3] {
    t.sort_unstable();
    t
}

/// BSDismemberSkinInstance partitions as the `segment_parts` form (user index = body part, no bone)
/// and each triangle's part; None when some triangle is in no partition.
fn dismember_parts(instance: &NifBlock, partition: &NifBlock, triangles: &[[u32; 3]]) -> Option<(String, Vec<u32>)> {
    let parts = array(instance.get_field("Partitions"));
    let skin_parts = array(partition.get_field("Partitions"));
    if parts.is_empty() || parts.len() != skin_parts.len() {
        return None;
    }
    let mut owner = HashMap::new();
    for (i, part) in skin_parts.iter().enumerate() {
        for t in partition_triangles(part) {
            owner.entry(sorted(t)).or_insert(i as u32);
        }
    }
    let triangle_parts = triangles.iter().map(|t| owner.get(&sorted(*t)).copied()).collect::<Option<Vec<u32>>>()?;
    let text: Vec<String> = parts.iter().map(|p| format!("{},{}", number(member(p, "Body Part"), 0.0) as u64, u32::MAX)).collect();
    Some((text.join(";"), triangle_parts))
}

/// NiSkinInstance / BSDismemberSkinInstance + NiSkinData (weights there, else in the partition).
/// Returns the skin and the dismember parts, if any.
pub fn read_skin(nif: &NifFile, shape: &NifBlock, mesh: &MeshData, node_of_block: &HashMap<usize, usize>) -> Result<(Skin, Option<(String, Vec<u32>)>), String> {
    let instance = skin_instance(nif, shape).ok_or("missing skin block")?;
    let bones = array(instance.get_field("Bones"))
        .iter()
        .map(|b| link(Some(b)).and_then(|b| node_of_block.get(&b).copied()))
        .collect::<Option<Vec<usize>>>()
        .ok_or("a bone is not a node in this file")?;
    let data = link(instance.get_field("Data")).and_then(|d| nif.get_block(d)).ok_or("missing NiSkinData")?;
    let entries = array(data.get_field("Bone List"));
    if entries.len() != bones.len() {
        return Err(format!("{} bones but {} bone-data entries", bones.len(), entries.len()));
    }
    let count = mesh.vertices.len();
    let mut per_vertex: Vec<Vec<(u32, f32)>> = vec![Vec::new(); count];
    for (bone, entry) in entries.iter().enumerate() {
        for w in array(member(entry, "Vertex Weights")) {
            let weight = number(member(w, "Weight"), 0.0) as f32;
            if let Some(out) = per_vertex.get_mut(number(member(w, "Index"), -1.0) as usize).filter(|_| weight > 0.0) {
                out.push((bone as u32, weight));
            }
        }
    }
    let partition = link(instance.get_field("Skin Partition")).and_then(|p| nif.get_block(p));
    if per_vertex.iter().all(Vec::is_empty) {
        let partition = partition.ok_or("no weights in NiSkinData and no NiSkinPartition")?;
        per_vertex = partition_influences(partition, count);
    }
    let (indices, weights) = per_vertex.into_iter().map(top_four).unzip();
    let bind = entries.iter().map(|e| xform::inverse(&tm_of(|f| member(e, "Skin Transform").and_then(|s| member(s, f))))).collect();
    let parts = partition.filter(|_| instance.type_name == "BSDismemberSkinInstance").and_then(|p| dismember_parts(instance, p, &mesh.triangles));
    Ok((Skin { bones, bind, indices, weights }, parts))
}

fn leaf(block: &str, path: &str, value: String) -> (String, String, String) {
    (block.to_string(), path.to_string(), value)
}

fn float_leaf(block: &str, path: &str, value: f64) -> (String, String, String) {
    leaf(block, path, format!("f:{value}"))
}

fn rgb_leaf(block: &str, path: &str, value: Option<&NifValue>) -> Option<(String, String, String)> {
    value?;
    let [r, g, b] = ["r", "g", "b"].map(|k| number(value.and_then(|v| member(v, k)), 0.0));
    Some(leaf(block, path, format!("3:{r},{g},{b}")))
}

const LIGHTING: &str = "BSLightingShaderProperty";
const TEXTURE_SET: &str = "BSShaderTextureSet";
const ALPHA: &str = "NiAlphaProperty";

fn smoothness(glossiness: f64) -> f64 {
    f64::from(materials_native::texture_convert::legacy_specular_exponent_to_fo4_material_smoothness(glossiness as f32))
}

fn texture_leaf(slot: usize, path: &str) -> (String, String, String) {
    leaf(TEXTURE_SET, &format!("Textures[{slot}]"), format!("s:{path}"))
}

/// Skyrim's BSLightingShaderProperty has FO4's field names and flag bits, but other texture slots
/// and a specular exponent instead of smoothness.
fn fix_skyrim_inline(inline: &mut Inline) {
    if inline.shader_type() != LIGHTING {
        return;
    }
    let flags = |name: &str| match inline.get(LIGHTING, name) {
        Some(NifValue::UInt(u)) => u,
        Some(NifValue::Int(i)) => i as u64,
        _ => 0,
    };
    let (flags1, flags2) = (flags("Shader Flags 1"), flags("Shader Flags 2"));
    let texture = |slot: usize| match inline.get(TEXTURE_SET, &format!("Textures[{slot}]")) {
        Some(NifValue::String(s)) => s,
        _ => String::new(),
    };
    let glow = flags2 >> 6 & 1 != 0 || flags1 >> 22 & 1 != 0;
    let greyscale = flags1 & 0x30 != 0;
    let moved = [(0, Some(0)), (1, Some(1)), (2, if glow { Some(5) } else if greyscale { Some(3) } else { None }), (4, Some(4)), (6, Some(6)), (7, Some(7))];
    let textures: Vec<(usize, String)> = moved.iter().filter_map(|(from, to)| Some((to.as_ref().copied()?, texture(*from)))).filter(|(_, t)| !t.is_empty()).collect();
    let glossiness = match inline.get(LIGHTING, "Glossiness") {
        Some(NifValue::Float(g)) => g,
        _ => 80.0,
    };
    // A Skyrim shader type number means something else on an FO4 block.
    inline.leaves.retain(|(block, path, _)| block != TEXTURE_SET && !path.starts_with("Shader Type"));
    inline.leaves.push(float_leaf(LIGHTING, "Smoothness", smoothness(glossiness)));
    inline.leaves.extend(textures.iter().map(|(slot, path)| texture_leaf(*slot, path)));
}

/// An unnamed FO76 shader nests its fields in `Shader Property Data`, flags as arrays of CRCs: both
/// brought to FO4's shape so the rest of the inline path needs no change.
fn fix_fo76_inline(nif: &NifFile, shader_id: usize, inline: &mut Inline) {
    let Some(shader) = nif.get_block(shader_id) else { return };
    let Some(data) = shader.get_field("Shader Property Data") else { return };
    let (mut words, shader_type) = ([0u64; 2], shader.type_name.clone());
    for name in ["SF1", "SF2"] {
        for crc in array(member(data, name)) {
            if let Some((word, bit)) = nif_core_native::convert_file::fo76_crc_to_fo4_flag(number(Some(crc), 0.0) as u64) {
                words[usize::from(word - 1)] |= 1 << bit;
            }
        }
    }
    const NESTED: &str = "Shader Property Data.";
    inline.leaves.retain(|(_, path, _)| !path.strip_prefix(NESTED).is_some_and(|p| p.starts_with("SF") || p.starts_with("Num SF") || p.starts_with("Shader Type")));
    for (_, path, _) in &mut inline.leaves {
        if let Some(flat) = path.strip_prefix(NESTED) {
            *path = flat.to_string();
        }
    }
    if let Some(set) = link(member(data, "Texture Set")).and_then(|t| nif.get_block(t)) {
        for (slot, t) in array(set.get_field("Textures")).iter().enumerate() {
            if let NifValue::String(path) = t {
                inline.leaves.push(texture_leaf(slot, path));
            }
        }
    }
    inline.leaves.push(leaf(&shader_type, "Shader Flags 1:FO4", format!("u:{}", words[0])));
    inline.leaves.push(leaf(&shader_type, "Shader Flags 2:FO4", format!("u:{}", words[1])));
}

fn source_texture_path(nif: &NifFile, texture: Option<&NifValue>) -> String {
    let file = texture.and_then(|t| link(member(t, "Source"))).and_then(|s| nif.get_block(s));
    file.map_or(String::new(), |f| text(f, "File Name").to_string())
}

fn fo3_inline(nif: &NifFile, shape: &NifBlock) -> Option<Inline> {
    let props = properties(nif, shape);
    let find = |name: &str| props.iter().copied().find(|p| p.type_name == name);
    let shader = props.iter().copied().find(|p| p.type_name.contains("Shader"));
    let texturing = find("NiTexturingProperty");
    let material = find("NiMaterialProperty");
    if shader.is_none() && texturing.is_none() && material.is_none() {
        return None;
    }
    let mut textures: [String; 6] = Default::default();
    if let Some(s) = shader {
        if let Some(set) = link(s.get_field("Texture Set")).and_then(|t| nif.get_block(t)) {
            let list = array(set.get_field("Textures"));
            // FO3: diffuse, normal, glow, parallax, env, env mask.
            for (from, to) in [(0, 0), (1, 1), (2, 5), (4, 4)] {
                if let Some(NifValue::String(path)) = list.get(from) {
                    textures[to] = path.clone();
                }
            }
        }
        textures[0] = if textures[0].is_empty() { text(s, "File Name").to_string() } else { std::mem::take(&mut textures[0]) };
    }
    if let Some(t) = texturing {
        for (slot, field) in [(0, "Base Texture"), (1, "Normal Texture"), (5, "Glow Texture")] {
            if textures[slot].is_empty() {
                textures[slot] = source_texture_path(nif, t.get_field(field));
            }
        }
    }
    let flag_word = |name: &str| shader.map(|s| number(s.get_field(name), 0.0) as u64);
    let (sf1, sf2) = (flag_word("Shader Flags").unwrap_or(0x8000_0000), flag_word("Shader Flags 2").unwrap_or(1));
    let two_sided = find("NiStencilProperty").is_some_and(|s| number(s.get_field("Draw Mode"), 0.0) as u64 == 3 || number(s.get_field("Flags"), 0.0) as u64 >> 10 & 3 == 3);
    // FO3 shares FO4's bits for specular, decal and ZBuffer test/write; it has no cast-shadow flag.
    let word1 = sf1 & (1 | 1 << 26 | 1 << 31) | 1 << 9;
    let word2 = sf2 & 1 | u64::from(two_sided) << 4;
    let mut leaves = vec![leaf(LIGHTING, "Shader Flags 1:FO4", format!("u:{word1}")), leaf(LIGHTING, "Shader Flags 2:FO4", format!("u:{word2}"))];
    if let Some(m) = material {
        leaves.extend(rgb_leaf(LIGHTING, "Specular Color", m.get_field("Specular Color")));
        leaves.extend(rgb_leaf(LIGHTING, "Emissive Color", m.get_field("Emissive Color")));
        leaves.push(float_leaf(LIGHTING, "Emissive Multiple", number(m.get_field("Emissive Mult"), 1.0)));
        leaves.push(float_leaf(LIGHTING, "Alpha", number(m.get_field("Alpha"), 1.0)));
        leaves.push(float_leaf(LIGHTING, "Smoothness", smoothness(number(m.get_field("Glossiness"), 10.0))));
    }
    leaves.extend(textures.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(slot, t)| texture_leaf(slot, t)));
    if let Some(alpha) = find(ALPHA) {
        leaves.push(leaf(ALPHA, "Flags", format!("u:{}", number(alpha.get_field("Flags"), 0.0) as u64)));
        leaves.push(leaf(ALPHA, "Threshold", format!("u:{}", number(alpha.get_field("Threshold"), 0.0) as u64)));
    }
    Some(Inline { leaves })
}

pub fn inline(nif: &NifFile, game: Game, shape: &NifBlock, shader_id: usize, alpha_id: Option<usize>) -> Option<Inline> {
    match game {
        Game::Fo3Fnv => fo3_inline(nif, shape),
        _ => {
            let mut inline = crate::inline_material::read(nif, shader_id, alpha_id)?;
            match game {
                Game::Skyrim | Game::SkyrimSe => fix_skyrim_inline(&mut inline),
                Game::Fo76 => fix_fo76_inline(nif, shader_id, &mut inline),
                _ => {}
            }
            Some(inline)
        }
    }
}

type Mesh = (Vec<[f64; 3]>, Vec<[usize; 3]>);

/// What the shared collision walker doesn't decode: compressed meshes and NiTriStrips-backed shapes.
fn extra_shape(nif: &NifFile, block: &NifBlock, scale: f64) -> Option<Mesh> {
    let axis_scale = |v: [f64; 3]| {
        let s = block.get_field("Scale").map_or([1.0; 3], |s| point(Some(s)));
        std::array::from_fn(|i| v[i] * if s[i] != 0.0 { s[i] } else { 1.0 } * scale)
    };
    match block.type_name.as_str() {
        "bhkCompressedMeshShape" => {
            let data = nif.get_block(link(block.get_field("Data"))?)?;
            let (vertices, triangles) = nif_core_native::decode_compressed_mesh_data(data).ok()?;
            Some((vertices.iter().map(|v| axis_scale(v.map(f64::from))).collect(), triangles.iter().map(|t| t.map(|i| i as usize)).collect()))
        }
        "bhkNiTriStripsShape" => {
            let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
            for data in array(block.get_field("Strips Data")).iter().filter_map(|d| nif.get_block(link(Some(d))?)) {
                let base = vertices.len();
                let points = array(data.get_field("Vertices"));
                // NiTriStripsData is render geometry, already in game units.
                vertices.extend(points.iter().map(|p| axis_scale(point(Some(p)).map(|c| c / scale))));
                let lengths: Vec<i64> = array(data.get_field("Strip Lengths")).iter().map(NifValue::as_i64).collect();
                triangles.extend(triangles_from_strips(&lengths, array(data.get_field("Points"))).iter().map(|t| t.map(|i| i as usize + base)));
            }
            (!triangles.is_empty()).then_some((vertices, triangles))
        }
        // Merged into one mesh proxy: the walker hands back a single mesh per block.
        "bhkConvexListShape" => {
            let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
            for sub in array(block.get_field("Sub Shapes")).iter().filter_map(|s| nif.get_block(link(Some(s))?)) {
                let points: Vec<[f64; 3]> = array(sub.get_field("Vertices")).iter().map(|p| point(Some(p)).map(|c| c * scale)).collect();
                let hull = convex_hull_simplices(&points).ok()?;
                let base = vertices.len();
                vertices.extend(points);
                triangles.extend(hull.iter().map(|t| t.map(|i| i + base)));
            }
            (!triangles.is_empty()).then_some((vertices, triangles))
        }
        // The capsule preview stands in for a cylinder; radius and end points are the block's.
        "bhkCylinderShape" => {
            let mesh = capsule_from_endpoints(point(block.get_field("Vertex A")), point(block.get_field("Vertex B")), number(block.get_field("Cylinder Radius"), 0.0), scale, 12, 4).ok()?;
            Some((mesh.vertices, mesh.triangles))
        }
        _ => None,
    }
}

fn primitive(nif: &NifFile, source: usize, transform: &[[f64; 4]; 4], scale: f64) -> Option<(&'static str, Tm, Vec<(String, String)>)> {
    let block = nif.get_block(source)?;
    let size = |r: f64| ((r * 1e4).round() / 1e4).to_string();
    let apply = |p: [f64; 3]| std::array::from_fn(|r| (0..3).map(|c| transform[c][r] * p[c]).sum::<f64>() + transform[3][r]);
    match block.type_name.as_str() {
        "bhkSphereShape" => {
            let mut local = xform::IDENTITY;
            local[3] = apply([0.0; 3]);
            Some(("sphere", local, vec![(RADIUS_PROP.into(), size(number(block.get_field("Radius"), 0.0) * scale))]))
        }
        "bhkCapsuleShape" => {
            let radius = block.get_field("Radius").or_else(|| block.get_field("Radius 1"));
            let [a, b]: [[f64; 3]; 2] = ["First Point", "Second Point"].map(|f| apply(point(block.get_field(f)).map(|c| c * scale)));
            let (frame, half) = capsule_frame(a, b)?;
            Some(("capsule", frame, vec![(RADIUS_PROP.into(), size(number(radius, 0.0) * scale)), (HALF_LENGTH_PROP.into(), size(half))]))
        }
        _ => None,
    }
}

fn motion_of(motion_system: u64, mass: f64) -> &'static str {
    match motion_system {
        6 => "keyframed",
        7 => "static",
        _ if mass > 0.0 => "dynamic",
        _ => "static",
    }
}

/// The struct or number stored under one of a field's version variants (`Name`, `Name:SK`, ...).
fn variant<'a>(fields: impl Iterator<Item = (&'a String, &'a NifValue)>, name: &str) -> Option<&'a NifValue> {
    let mut found = None;
    for (key, value) in fields {
        if key.split(':').next() == Some(name) && !matches!(value, NifValue::Null) {
            found = Some(value);
            break;
        }
    }
    found
}

pub fn read_proxies(nif: &NifFile, object: &NifBlock, game: Game) -> Result<Vec<Proxy>, String> {
    let scale = game.havok_scale();
    let mut shapes = legacy_shapes_with(nif, object, scale, &extra_shape);
    for shape in &mut shapes {
        shape.triangles.retain(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]);
    }
    shapes.retain(|s| !s.triangles.is_empty());
    if shapes.is_empty() {
        return Err("no decodable shapes".into());
    }
    let body = link(object.get_field("Body")).and_then(|b| nif.get_block(b));
    let info = body.and_then(|b| variant(b.fields.iter(), "Rigid Body Info"));
    let filter = body.and_then(|b| variant(b.fields.iter(), "Havok Filter"));
    let members = |value: Option<&'_ NifValue>, name: &str| -> Option<f64> {
        let NifValue::Struct(fields) = value? else { return None };
        variant(fields.iter(), name).map(|v| number(Some(v), 0.0))
    };
    let layer = members(filter, "Layer").unwrap_or(1.0) as u8;
    let mass = members(info, "Mass").unwrap_or(0.0);
    let motion = motion_of(members(info, "Motion System").unwrap_or(7.0) as u64, mass);
    Ok(shapes
        .into_iter()
        .map(|mut shape| {
            let source = nif.get_block(shape.source_block_id).map_or("", |b| b.type_name.as_str());
            let primitive = primitive(nif, shape.source_block_id, &shape.transform, scale);
            let kind = match (&primitive, source) {
                (Some((kind, _, _)), _) => kind,
                (None, "bhkCompressedMeshShape" | "bhkPackedNiTriStripsShape" | "bhkNiTriStripsShape" | "bhkConvexListShape") => "compressed_mesh",
                _ => "polytope",
            };
            let local = primitive.as_ref().map_or(xform::IDENTITY, |p| p.1);
            if primitive.is_some() {
                let to_local = xform::inverse(&local);
                for v in &mut shape.vertices {
                    let q = v.map(f64::from);
                    *v = std::array::from_fn(|c| (q[0] * to_local[0][c] + q[1] * to_local[1][c] + q[2] * to_local[2][c] + to_local[3][c]) as f32);
                }
            }
            let mut props = vec![(SHAPE_PROP.to_string(), kind.to_string()), ("collision_layer".into(), layer_name(layer)), ("collision_motion".into(), motion.into())];
            if let Some((_, _, size)) = primitive {
                props.extend(size);
            }
            if mass > 0.0 && motion == "dynamic" {
                props.push(("collision_mass".into(), format!("{}", (mass * 1000.0).round() / 1000.0)));
            }
            Proxy {
                mesh: MeshData {
                    normals: flat_normals(&shape.vertices, &shape.triangles),
                    uvs: vec![[0.0, 0.0]; shape.vertices.len()],
                    colors: Vec::new(),
                    vertices: shape.vertices,
                    triangles: shape.triangles,
                    skin: None,
                    triangle_parts: Vec::new(),
                },
                props,
                local,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::{Scene, SceneNode, read_scene};
    use std::path::{Path, PathBuf};

    fn extracted(game: &str) -> Option<PathBuf> {
        let root = std::env::var("EXTRACTED_ROOT").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted").into());
        let dir = Path::new(&root).join(game).join("meshes");
        dir.is_dir().then_some(dir)
    }

    fn scene_of(game: &str, file: &str) -> Option<Scene> {
        let path = extracted(game)?.join(file);
        Some(read_scene(&std::fs::read(path).unwrap(), "").unwrap())
    }

    fn named<'a>(scene: &'a Scene, name: &str) -> &'a SceneNode {
        scene.nodes.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("no node {name}"))
    }

    fn prop<'a>(node: &'a SceneNode, key: &str) -> Option<&'a str> {
        node.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn world(scene: &Scene, node: &SceneNode) -> Tm {
        let mut tm = node.local;
        let mut at = node.parent;
        while let Some(i) = at {
            tm = xform::mul(&tm, &scene.nodes[i].local);
            at = scene.nodes[i].parent;
        }
        tm
    }

    fn near(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() < tol, "{a} vs {b}");
    }

    #[test]
    fn skyrim_se_armor_reads_partition_geometry_skin_and_parts_when_extracted() {
        let Some(scene) = scene_of("skyrimse", "armor/iron/f/1stpersoncuirassheavy_0.nif") else { return };
        assert_eq!(prop(&scene.nodes[0], "nif_game"), Some("skyrimse"));
        let pauldron = named(&scene, "Pauldron_1");
        let mesh = pauldron.mesh.as_ref().expect("partition geometry");
        near(f64::from(mesh.vertices[0][0]), -17.362577, 1e-3);
        assert!(mesh.triangles.iter().flatten().all(|&i| (i as usize) < mesh.vertices.len()));
        let skin = mesh.skin.as_ref().expect("skin");
        assert_eq!(skin.bones.len(), 7);
        assert_eq!(scene.nodes[skin.bones[0]].name, "NPC Spine2 [Spn2]");
        let to_bone = xform::inverse(&skin.bind[0]);
        near(to_bone[3][1], 18.070_736, 1e-3);
        near(to_bone[3][2], -89.638_084, 1e-3);
        assert!(skin.weights.iter().all(|w| (w.iter().sum::<f32>() - 1.0).abs() < 1e-4));
        assert_eq!(prop(pauldron, "segment_parts"), Some("32,4294967295"));
        assert_eq!(mesh.triangle_parts.len(), mesh.triangles.len());
        let material = &scene.materials[pauldron.material.unwrap()];
        assert!(material.diffuse.starts_with("textures/"), "{}", material.diffuse);
        assert!(material.normal.ends_with("_n.dds"), "{}", material.normal);
    }

    #[test]
    fn skyrim_se_barrel_collision_is_a_compressed_mesh_at_havok_scale_when_extracted() {
        let Some(scene) = scene_of("skyrimse", "clutter/barrel01.nif") else { return };
        let proxy = scene.nodes.iter().find(|n| prop(n, "collision_shape") == Some("compressed_mesh")).expect("proxy");
        let extent = |m: &MeshData| (0..m.vertices.len()).map(|i| f64::from(m.vertices[i][2])).fold((f64::MAX, f64::MIN), |(lo, hi), z| (lo.min(z), hi.max(z)));
        let (lo, hi) = extent(proxy.mesh.as_ref().unwrap());
        let (mesh_lo, mesh_hi) = extent(named(&scene, "Barrel01:0").mesh.as_ref().unwrap());
        assert!(((hi - lo) - (mesh_hi - mesh_lo)).abs() < (mesh_hi - mesh_lo) * 0.2, "collision {lo}..{hi}, mesh {mesh_lo}..{mesh_hi}");
        assert_eq!(prop(proxy, "collision_motion"), Some("static"));
    }

    #[test]
    fn fo3_backstop_strips_collision_matches_its_mesh_when_extracted() {
        let Some(scene) = scene_of("fo3", "clutter/baseballfield/backstop.nif") else { return };
        let proxy = scene.nodes.iter().find(|n| prop(n, "collision_shape") == Some("compressed_mesh")).expect("proxy");
        let extent = |m: &MeshData| (0..m.vertices.len()).map(|i| f64::from(m.vertices[i][2])).fold((f64::MAX, f64::MIN), |(lo, hi), z| (lo.min(z), hi.max(z)));
        let (lo, hi) = extent(proxy.mesh.as_ref().unwrap());
        let (mesh_lo, mesh_hi) = extent(named(&scene, "Backstop:0").mesh.as_ref().unwrap());
        assert!(((hi - lo) - (mesh_hi - mesh_lo)).abs() < (mesh_hi - mesh_lo) * 0.05, "collision {lo}..{hi}, mesh {mesh_lo}..{mesh_hi}");
    }

    #[test]
    fn skyrim_se_sequence_reads_when_extracted() {
        let Some(scene) = scene_of("skyrimse", "_resourcepack/architecture/solitude/swellfreestanding01coverload.nif") else { return };
        assert!(scene.sequences.iter().any(|s| s.name == "Open" && !s.tracks.is_empty()));
    }

    #[test]
    fn fo3_outfit_reads_with_world_position_skin_parts_and_material_when_extracted() {
        let Some(scene) = scene_of("fo3", "armor/1950stylecasual01/m/outfit.nif") else { return };
        assert_eq!(prop(&scene.nodes[0], "nif_game"), Some("fo3_fnv"));
        let arms = named(&scene, "Arms");
        let mesh = arms.mesh.as_ref().unwrap();
        assert_eq!(mesh.vertices.len(), 242);
        let tm = world(&scene, arms);
        near(f64::from(mesh.vertices[0][0]) + tm[3][0], 6.432_592 + 7.637_174, 1e-3);
        near(f64::from(mesh.vertices[0][2]) + tm[3][2], 91.463_425 + 6.026_878, 1e-3);
        let skin = mesh.skin.as_ref().unwrap();
        assert_eq!(skin.bones.len(), 12);
        assert_eq!(scene.nodes[skin.bones[0]].name, "Bip01 Spine1");
        assert!(prop(arms, "segment_parts").unwrap().starts_with("5000,4294967295;5,4294967295"));
        assert!(mesh.triangle_parts.iter().all(|&p| p < 4));
        let material = &scene.materials[arms.material.unwrap()];
        assert_eq!(material.diffuse, "textures/armor/1950stylecasual01/outfit01m.dds");
        assert_eq!(material.normal, "textures/armor/1950stylecasual01/outfit01m_n.dds");
    }

    #[test]
    fn fnv_barrel_reads_strips_material_collision_and_warns_on_export_when_extracted() {
        let Some(root) = extracted("fnv") else { return };
        let path = root.join("clutter/barrel01.nif");
        let bytes = std::fs::read(path).unwrap();
        let scene = read_scene(&bytes, "").unwrap();
        let shape = named(&scene, "Barrel01:0");
        let mesh = shape.mesh.as_ref().unwrap();
        assert_eq!(mesh.vertices.len(), 185);
        near(f64::from(mesh.vertices[0][0]), 28.994_219, 1e-3);
        assert_eq!(scene.materials[shape.material.unwrap()].diffuse, "textures/clutter/barrel01.dds");
        // FO3/FNV Havok is 7 game units to the unit, not FO4's 70.
        let nif = NifFile::from_bytes(&bytes, None).unwrap();
        let v0 = point(array(nif.blocks[3].get_field("Vertices")).first());
        let proxy = scene.nodes.iter().find(|n| prop(n, "collision_shape") == Some("polytope")).expect("proxy");
        near(f64::from(proxy.mesh.as_ref().unwrap().vertices[0][0]), v0[0] * HAVOK_SCALE / 10.0, 1e-3);
        assert_eq!(prop(proxy, "collision_layer"), Some(layer_name(4).as_str()));
        let (written, warnings) = crate::nif_export::write_scene(&scene).unwrap();
        assert!(!written.is_empty());
        assert!(warnings.iter().any(|w| w.contains("FO4 format")), "{warnings:?}");
    }

    #[test]
    fn fo76_armor_reads_like_fo4_when_extracted() {
        let Some(scene) = scene_of("fo76", "armor/wood/m/m_rightarm.nif") else { return };
        assert_eq!(prop(&scene.nodes[0], "nif_game"), Some("fo76"));
        let shape = named(&scene, "M_RightArm:0");
        let mesh = shape.mesh.as_ref().unwrap();
        assert!(!mesh.vertices.is_empty());
        let skin = mesh.skin.as_ref().expect("BSSkin::Instance");
        assert!(skin.bones.iter().any(|b| scene.nodes[*b].name == "RArm_UpperTwist1_skin"));
        assert!(scene.materials[shape.material.unwrap()].name.to_lowercase().ends_with("armorm.bgsm"));
    }

    #[test]
    fn fo76_unnamed_shader_flags_and_nested_fields_become_fo4_shaped() {
        let mut nif = NifFile::new("fo4");
        let id = nif.add_block("BSLightingShaderProperty", None);
        // A fresh block already holds FO4's flag words; the test shader is FO76's shape only.
        nif.blocks[id].fields.clear();
        let list = |values: &[u64]| NifValue::Array(values.iter().map(|v| NifValue::UInt(*v)).collect());
        let data: indexmap::IndexMap<String, NifValue> = [("SF1".to_string(), list(&[1_563_274_220, 1_740_048_692])), ("SF2".to_string(), list(&[759_557_230])), ("Smoothness".to_string(), NifValue::Float(0.25))].into_iter().collect();
        nif.blocks[id].set_field("Shader Property Data", NifValue::Struct(data));
        let mut inline = crate::inline_material::read(&nif, id, None).unwrap();
        fix_fo76_inline(&nif, id, &mut inline);
        let material = crate::inline_material::to_material(&inline);
        let get = |attr: &str| material.values[crate::material::schema(false).iter().position(|f| f.attr == attr).unwrap()].clone();
        assert_eq!(get("CastShadows"), serde_json::json!(true));
        assert_eq!(get("zbuffer_test"), serde_json::json!(true));
        assert_eq!(get("two_sided"), serde_json::json!(true));
        assert_eq!(get("Smoothness"), serde_json::json!(0.25));
    }

    #[test]
    fn dismember_parts_cover_each_triangle_or_are_dropped() {
        let part = |tris: &[[u64; 3]]| -> NifValue {
            let t: Vec<NifValue> = tris.iter().map(|t| NifValue::Struct(["v1", "v2", "v3"].iter().zip(t).map(|(k, v)| (k.to_string(), NifValue::UInt(*v))).collect())).collect();
            NifValue::Struct([("Triangles Copy".to_string(), NifValue::Array(t))].into_iter().collect())
        };
        let mut nif = NifFile::new("fo4");
        let instance = nif.add_block("BSDismemberSkinInstance", None);
        let body = |b: u64| NifValue::Struct([("Body Part".to_string(), NifValue::UInt(b))].into_iter().collect());
        nif.blocks[instance].set_field("Partitions", NifValue::Array(vec![body(32), body(38)]));
        let partition = nif.add_block("NiSkinPartition", None);
        nif.blocks[partition].set_field("Partitions", NifValue::Array(vec![part(&[[0, 1, 2]]), part(&[[2, 1, 3]])]));
        let (text, parts) = dismember_parts(&nif.blocks[instance], &nif.blocks[partition], &[[1, 2, 0], [1, 3, 2]]).unwrap();
        assert_eq!(text, "32,4294967295;38,4294967295");
        assert_eq!(parts, [0, 1]);
        assert!(dismember_parts(&nif.blocks[instance], &nif.blocks[partition], &[[4, 5, 6]]).is_none());
    }
}
