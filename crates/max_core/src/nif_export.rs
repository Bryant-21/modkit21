//! Flat scene (the `Scene` the importer produces) -> FO4 NIF, written straight to NIF blocks.

use indexmap::IndexMap;
use nif_core_native::model::{NifFile, NifValue};
use nif_core_native::skin::bone_remap::VertexInfluences;
use nif_core_native::skin::pack::{pack_skinned_vertex_data, pack_static_vertex_data, recompute_tangents_lengyel};

use crate::nif_import::{MeshData, SEGMENT_PARTS, SEGMENT_SSF, Scene, SceneMaterial};
use crate::xform::{self, Tm};

const NODE_TYPES: [&str; 4] = ["NiNode", "BSFadeNode", "BSLeafAnimNode", "BSTreeNode"];
const CONNECT_PARENTS: &str = "BSConnectPoint::Parents";
/// BSX Animated | Addon: dropped unless something exported backs them (sequences keep Animated,
/// BSValueNodes both).
const BSX_UNBACKED: u64 = 0x1 | 0x10;
/// BSX Ragdoll: set only on skeletons with a `bhkRagdollSystem` (vanilla constrained clutter has Articulated 0x80 instead).
const BSX_RAGDOLL: u64 = 0x4;

fn st<const N: usize>(entries: [(&str, NifValue); N]) -> NifValue {
    NifValue::Struct(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<IndexMap<_, _>>())
}

fn float(v: f64) -> NifValue {
    NifValue::Float(v)
}

fn string(s: &str) -> NifValue {
    NifValue::String(s.to_string())
}

fn xyz(v: [f64; 3]) -> NifValue {
    st([("x", float(v[0])), ("y", float(v[1])), ("z", float(v[2]))])
}

fn refs(ids: &[usize]) -> NifValue {
    NifValue::Array(ids.iter().map(|&i| NifValue::Ref(i as i32)).collect())
}

/// `kept`, unless the flags need another type: FO4 picks the material subclass from Shader Type, and
/// an Environment_Mapping flag on type 0 reads a member that subclass lacks (CTD on cell load).
fn lighting_shader_type(kept: u64, flags1: u64, flags2: u64) -> u64 {
    const EYE_ENVMAP: u64 = 16;
    let needed = nif_core_native::convert_file::FO4_TYPE_GATED_SHADER_FLAGS.iter().filter(|(field, flag, _, _)| (if *field == "Shader Flags 1" { flags1 } else { flags2 }) & flag != 0);
    let mut first = None;
    for (_, _, required, label) in needed {
        if kept == *required || (*label == "Environment_Mapping" && kept == EYE_ENVMAP) {
            return kept;
        }
        first = first.or(Some(*required));
    }
    first.unwrap_or(kept)
}

fn prop<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Inverse of `nif_import::local_tm`.
fn trs(tm: &Tm) -> [(&'static str, NifValue); 3] {
    let scale = (tm[0][0].powi(2) + tm[0][1].powi(2) + tm[0][2].powi(2)).sqrt();
    let scale = if scale > 1e-9 { scale } else { 1.0 };
    let mut rotation = IndexMap::new();
    for r in 0..3 {
        for c in 0..3 {
            rotation.insert(format!("m{}{}", r + 1, c + 1), float(tm[r][c] / scale));
        }
    }
    [("Translation", xyz(tm[3])), ("Rotation", NifValue::Struct(rotation)), ("Scale", float(scale))]
}

fn set_transform(nif: &mut NifFile, block: usize, tm: &Tm) {
    for (field, value) in trs(tm) {
        nif.blocks[block].set_field(field, value);
    }
}

fn apply(tm: &Tm, v: &[f32; 3]) -> [f64; 3] {
    let q = v.map(f64::from);
    std::array::from_fn(|c| q[0] * tm[0][c] + q[1] * tm[1][c] + q[2] * tm[2][c] + tm[3][c])
}

/// Box-centred sphere around `points` (zero when there are none).
fn bounding_sphere(points: &[[f64; 3]]) -> NifValue {
    let (min, max) = points.iter().fold(([f64::MAX; 3], [f64::MIN; 3]), |(lo, hi), v| {
        (std::array::from_fn(|i| lo[i].min(v[i])), std::array::from_fn(|i| hi[i].max(v[i])))
    });
    let center: [f64; 3] = if points.is_empty() { [0.0; 3] } else { std::array::from_fn(|i| (min[i] + max[i]) * 0.5) };
    let radius = points.iter().map(|v| (0..3).map(|i| (v[i] - center[i]).powi(2)).sum::<f64>().sqrt()).fold(0.0, f64::max);
    st([("Center", xyz(center)), ("Radius", float(radius))])
}

/// `D:\...\Data\Textures\Weapons\44\44_d.dds` (or already relative) -> `Textures\Weapons\44\44_d.dds`
/// for `folder` "textures"; case is kept (vanilla material names are mixed case).
fn data_relative(path: &str, folder: &str) -> String {
    let path = path.replace('/', "\\");
    let lower = path.to_lowercase();
    let needle = format!("\\{folder}\\");
    match lower.rfind(&needle) {
        Some(at) => path[at + 1..].to_string(),
        None => path,
    }
}

const HALF_MAX: f32 = 65504.0;

/// BSVertexDesc (dword stride/offsets + attribute bits << 44): position (+ bitangent X) as half
/// floats (2 dwords) or floats (4, attribute 0x400), then UV, normal, tangent, colour, and skin
/// (4 half weights + 4 byte indices = 3 dwords, attribute 0x40).
fn vertex_desc(colors: bool, full_precision: bool, skinned: bool) -> i64 {
    let position: i64 = if full_precision { 4 } else { 2 };
    let skin_offset = position + 3 + i64::from(colors);
    let stride = skin_offset + if skinned { 3 } else { 0 };
    let attributes = 0x1 | 0x2 | 0x8 | 0x10 | if colors { 0x20 } else { 0 } | if skinned { 0x40 } else { 0 } | if full_precision { 0x400 } else { 0 };
    let color_offset = if colors { position + 3 } else { 0 };
    let skin_offset = if skinned { skin_offset } else { 0 };
    stride | position << 8 | (position + 1) << 16 | (position + 2) << 20 | color_offset << 24 | skin_offset << 28 | attributes << 44
}

struct SegmentPart {
    sub: bool,
    user: u64,
    bone: u64,
    cuts: Vec<f64>,
}

fn segment_parts(node: &crate::nif_import::SceneNode, mesh: &MeshData) -> Result<Vec<SegmentPart>, String> {
    let text = prop(&node.props, SEGMENT_PARTS).ok_or("faces have segment parts but the node has no segment_parts prop")?;
    let parts = text
        .split(';')
        .map(|entry| {
            let (sub, entry) = entry.strip_prefix('>').map_or((false, entry), |rest| (true, rest));
            let mut fields = entry.split(',').map(str::trim);
            let mut int = |what: &str| fields.next().and_then(|f| f.parse::<u64>().ok()).ok_or(format!("'{entry}': bad {what}"));
            let (user, bone) = (int("user index")?, int("bone id")?);
            let cuts = fields.map(|f| f.parse::<f64>().map_err(|_| format!("'{entry}': bad cut offset"))).collect::<Result<Vec<_>, _>>()?;
            if cuts.len() > 8 {
                return Err(format!("'{entry}': more than 8 cut offsets"));
            }
            Ok(SegmentPart { sub, user, bone, cuts })
        })
        .collect::<Result<Vec<_>, String>>()?;
    if parts.first().is_some_and(|p| p.sub) {
        return Err("the first part must be a segment, not a sub-segment (>)".into());
    }
    if mesh.triangle_parts.len() != mesh.triangles.len() {
        return Err("faces carry no segment parts".into());
    }
    if let Some(bad) = mesh.triangle_parts.iter().find(|&&p| p as usize >= parts.len()) {
        return Err(format!("a face is in part {bad}, but segment_parts lists {}", parts.len()));
    }
    Ok(parts)
}

struct Writer<'a> {
    scene: &'a Scene,
    nif: NifFile,
    warnings: Vec<String>,
    /// NIF block of each scene node (None for connect points and collision proxies).
    blocks: Vec<Option<usize>>,
    has_collision: bool,
    has_ragdoll: bool,
    /// (shape block, scene node) whose skin is written once every bone has a block.
    skins: Vec<(usize, usize)>,
    controllers: Option<crate::nif_anim::Controllers>,
}

fn is_collision_proxy(node: &crate::nif_import::SceneNode) -> bool {
    prop(&node.props, crate::nif_collision::SHAPE_PROP).is_some() && (node.mesh.is_some() || crate::nif_collision::is_raw(&node.props))
}

fn is_constraint(node: &crate::nif_import::SceneNode) -> bool {
    prop(&node.props, crate::nif_collision::CONSTRAINT_PROP).is_some()
}

impl Writer<'_> {
    fn extra_data(&mut self, node: usize) -> Vec<usize> {
        let mut ids = Vec::new();
        let scene = self.scene;
        let mut wrote_parents = false;
        for (key, value) in &scene.nodes[node].props {
            let Some(rest) = key.strip_prefix("extra:") else { continue };
            let (kind, name) = rest.rsplit_once(':').unwrap_or((rest, ""));
            let id = match kind {
                "BSXFlags" => {
                    // Animated (0x1), Addon (0x10), Havok (0x2) and Ragdoll (0x4) follow whether controllers,
                    // BSValueNodes, collision and a ragdoll system are written.
                    let animated = if scene.sequences.is_empty() && !crate::nif_controllers::any(scene) { 0 } else { 1 } | crate::nif_nodes::bsx_addon_bits(scene);
                    let flags: u64 = value.parse::<u64>().unwrap_or(0) | animated | if self.has_ragdoll { BSX_RAGDOLL } else { 0 };
                    let dropped = BSX_UNBACKED & !animated | if self.has_collision { 0 } else { 2 } | if self.has_ragdoll { 0 } else { BSX_RAGDOLL };
                    if flags & dropped != 0 {
                        self.warnings.push(format!("BSX {flags} -> {}: bits {:#x} cleared (nothing exported needs them)", flags & !dropped, flags & dropped));
                    }
                    if flags & !dropped == 0 {
                        continue;
                    }
                    let id = self.nif.add_block(kind, None);
                    self.nif.blocks[id].set_field("Integer Data", NifValue::UInt(flags & !dropped));
                    id
                }
                "NiIntegerExtraData" => {
                    let id = self.nif.add_block(kind, None);
                    self.nif.blocks[id].set_field("Integer Data", NifValue::UInt(value.parse().unwrap_or(0)));
                    id
                }
                "NiStringExtraData" => {
                    let id = self.nif.add_block(kind, None);
                    self.nif.blocks[id].set_field("String Data", string(value));
                    id
                }
                "NiFloatExtraData" => {
                    let id = self.nif.add_block(kind, None);
                    self.nif.blocks[id].set_field("Float Data", float(value.parse().unwrap_or(0.0)));
                    id
                }
                "BSBehaviorGraphExtraData" => {
                    let (file, controls) = value.rsplit_once(';').unwrap_or((value, "0"));
                    let id = self.nif.add_block(kind, None);
                    self.nif.blocks[id].set_field("Behaviour Graph File", string(file));
                    self.nif.blocks[id].set_field("Controls Base Skeleton", NifValue::UInt(controls.parse().unwrap_or(0)));
                    id
                }
                "BSConnectPoint::Children" => {
                    let (names, skinned) = value.split_once(";skinned=").unwrap_or((value, "0"));
                    let names: Vec<NifValue> = names.split(',').filter(|n| !n.is_empty()).map(string).collect();
                    let id = self.nif.add_block(kind, None);
                    let b = &mut self.nif.blocks[id];
                    b.set_field("Skinned", NifValue::UInt(skinned.parse().unwrap_or(0)));
                    b.set_field("Num Points", NifValue::UInt(names.len() as u64));
                    b.set_field("Point Name", NifValue::Array(names));
                    id
                }
                CONNECT_PARENTS if node == 0 => {
                    wrote_parents = true;
                    match self.connect_parents(name) {
                        Some(id) => id,
                        None => continue,
                    }
                }
                // Rebuilt from its position helpers by `nif_nodes::write`.
                "BSFurnitureMarkerNode" => continue,
                other => {
                    let value = crate::nif_cloth::export_value(scene, key, value, &mut self.warnings);
                    if let Some(fields) = crate::nif_extra::decode(&value) {
                        let id = self.nif.add_block(other, Some(fields));
                        self.nif.blocks[id].set_field("Name", string(name));
                        ids.push(id);
                        continue;
                    }
                    self.warnings.push(format!("{}: {other} extra data '{name}' not exported yet", scene.nodes[node].name));
                    continue;
                }
            };
            self.nif.blocks[id].set_field("Name", string(name));
            ids.push(id);
        }
        // Vanilla armor parts animate bones with no BSX at all; validation wants Animated whenever controllers exist.
        if node == 0 && !scene.nodes.iter().any(|n| n.props.iter().any(|(k, _)| k.starts_with("extra:BSXFlags"))) && crate::nif_controllers::any(scene) {
            let id = self.nif.add_block("BSXFlags", None);
            self.nif.blocks[id].set_field("Integer Data", NifValue::UInt(1));
            self.nif.blocks[id].set_field("Name", string("BSX"));
            ids.push(id);
        }
        // `P-*` helpers made in Max (no CPA prop yet) still become the root's connect points.
        if node == 0 && !wrote_parents && let Some(id) = self.connect_parents("CPA") {
            self.nif.blocks[id].set_field("Name", string("CPA"));
            ids.push(id);
        }
        ids
    }

    fn connect_parents(&mut self, _name: &str) -> Option<usize> {
        let nodes = &self.scene.nodes;
        let points: Vec<NifValue> = nodes
            .iter()
            .filter(|n| prop(&n.props, "nif_type") == Some(CONNECT_PARENTS))
            .map(|n| {
                let pose = xform::to_pose(&n.local);
                let [x, y, z, w] = pose.q.map(f64::from);
                st([
                    ("Parent", string(n.parent.map_or("", |p| nodes[p].name.as_str()))),
                    ("Name", string(&n.name)),
                    ("Rotation", st([("w", float(w)), ("x", float(x)), ("y", float(y)), ("z", float(z))])),
                    ("Translation", xyz(pose.t.map(f64::from))),
                    ("Scale", float(f64::from(pose.s[0]))),
                ])
            })
            .collect();
        if points.is_empty() {
            return None;
        }
        let id = self.nif.add_block(CONNECT_PARENTS, None);
        self.nif.blocks[id].set_field("Num Connect Points", NifValue::UInt(points.len() as u64));
        self.nif.blocks[id].set_field("Connect Points", NifValue::Array(points));
        Some(id)
    }

    /// `flags` = the imported shader's (Shader Flags 1, 2), else vanilla defaults; the skinned and
    /// vertex-colour bits always follow the shape.
    fn shader(&mut self, material: &SceneMaterial, has_colors: bool, skinned: bool, flags: Option<(u64, u64)>, shader_type: Option<u64>) -> (usize, Option<usize>) {
        if let Some(blocks) = crate::nif_shaders::write(&mut self.nif, material, has_colors) {
            return blocks;
        }
        let lower = material.name.to_lowercase();
        let effect = lower.ends_with(".bgem");
        // Defaults: specular | ZBuffer test, ZBuffer write.
        let (flags1, flags2) = flags.unwrap_or((0x8040_0201, 0x1));
        let flags1 = if skinned { flags1 | 0x2 } else { flags1 & !0x2 };
        let flags2 = if has_colors { flags2 | 0x20 } else { flags2 & !0x20 };
        // Vertex_Alpha without colours reads nothing (vanilla has both forms; nif_core's sanitizer clears it too).
        let flags1 = if has_colors { flags1 } else { flags1 & !0x8 };
        let inline = material.inline.as_ref().zip(material.fields.as_ref()).filter(|_| crate::material::material_relative(&material.name).is_none());
        let effect = effect || inline.is_some_and(|(_, fields)| fields.effect);
        let mut texture_set = None;
        let shader = if effect {
            let id = self.nif.add_block("BSEffectShaderProperty", None);
            self.nif.blocks[id].set_field("Source Texture", string(&data_relative(&material.diffuse, "textures")));
            id
        } else {
            let id = self.nif.add_block("BSLightingShaderProperty", None);
            // add_block can't read these schema defaults (FLT_MAX, vector and enum-name tokens) and
            // leaves 0: no UV tiling, clamped textures, black specular, rim lighting on.
            let block = &mut self.nif.blocks[id];
            block.set_field("UV Scale", NifValue::Struct([("u", 1.0), ("v", 1.0)].map(|(k, v)| (k.to_string(), NifValue::Float(v))).into_iter().collect()));
            block.set_field("Texture Clamp Mode", NifValue::UInt(3));
            block.set_field("Specular Color", NifValue::Color3([1.0; 3]));
            block.set_field("Rimlight Power", NifValue::Float(f32::MAX as f64));
            let textures = self.nif.add_block("BSShaderTextureSet", None);
            let mut slots = vec![String::new(); 10];
            slots[0] = data_relative(&material.diffuse, "textures");
            slots[1] = data_relative(&material.normal, "textures");
            self.nif.blocks[textures].set_field("Num Textures", NifValue::UInt(10));
            self.nif.blocks[textures].set_field("Textures", NifValue::Array(slots.iter().map(|s| string(s)).collect()));
            self.nif.blocks[id].set_field("Texture Set", NifValue::Ref(textures as i32));
            texture_set = Some(textures);
            id
        };
        // A shader type as the name is the importer's stand-in for an unnamed shader (particles, effects).
        let name = if ["BSEffectShaderProperty", "BSLightingShaderProperty"].contains(&material.name.as_str()) { "" } else { material.name.as_str() };
        self.nif.blocks[shader].set_field("Name", string(&data_relative(name, "materials")));
        if !effect || flags.is_some() {
            self.nif.blocks[shader].set_field("Shader Flags 1:FO4", NifValue::UInt(flags1));
            self.nif.blocks[shader].set_field("Shader Flags 2:FO4", NifValue::UInt(flags2));
        }
        if let Some((inline, fields)) = inline {
            crate::inline_material::write_fo4(&mut self.nif, shader, texture_set, inline, fields);
            // The source leaves bring the source Vertex_Alpha back.
            let written = crate::nif_import::number(self.nif.blocks[shader].get_field("Shader Flags 1:FO4"), -1.0);
            if !has_colors && written >= 0.0 {
                self.nif.blocks[shader].set_field("Shader Flags 1:FO4", NifValue::UInt(written as u64 & !0x8));
            }
        }
        if !effect {
            let block = &mut self.nif.blocks[shader];
            let kept = shader_type.or_else(|| block.get_field("Shader Type").map(|t| crate::nif_import::number(Some(t), 0.0) as u64)).unwrap_or(0);
            let written = ["Shader Flags 1:FO4", "Shader Flags 2:FO4"].map(|f| block.get_field(f).map_or(0, |v| crate::nif_import::number(Some(v), 0.0) as u64));
            block.set_field("Shader Type", NifValue::UInt(lighting_shader_type(kept, written[0], written[1])));
        }
        let alpha = (material.alpha_blend || material.alpha_test).then(|| {
            let id = self.nif.add_block("NiAlphaProperty", None);
            // src SRC_ALPHA, dst INV_SRC_ALPHA; test GREATER 128, as vanilla.
            let flags = 0xEC | u64::from(material.alpha_blend) | if material.alpha_test { 0x1200 } else { 0 };
            self.nif.blocks[id].set_field("Flags", NifValue::UInt(flags));
            self.nif.blocks[id].set_field("Threshold", NifValue::UInt(128));
            id
        });
        (shader, alpha)
    }

    fn mesh(&mut self, block: usize, mesh: &MeshData, full_precision: bool) {
        // Half floats top out at 65504; beyond that they'd be written as inf.
        let uvs: Vec<[f32; 2]> = mesh.uvs.iter().map(|uv| [uv[0], 1.0 - uv[1]].map(|c| c.clamp(-HALF_MAX, HALF_MAX))).collect();
        // Bethesda names dP/dv "Tangent" and dP/du "Bitangent"; Lengyel returns (dP/du, dP/dv).
        let (along_u, along_v) = recompute_tangents_lengyel(&mesh.vertices, &mesh.normals, &uvs, &mesh.triangles);
        let colors = (!mesh.colors.is_empty()).then_some(mesh.colors.as_slice());
        let vertex_data = match &mesh.skin {
            Some(skin) => {
                let influences: Vec<VertexInfluences> = skin
                    .indices
                    .iter()
                    .zip(&skin.weights)
                    .map(|(i, w)| {
                        let total: f32 = w.iter().sum();
                        let scale = if total > 0.0 { 1.0 / total } else { 0.0 };
                        VertexInfluences { slots: (0..4).map(|k| (i[k] as usize, w[k] * scale)).collect() }
                    })
                    .collect();
                pack_skinned_vertex_data(&mesh.vertices, &mesh.normals, &along_v, &along_u, &uvs, colors, &influences)
            }
            None => pack_static_vertex_data(&mesh.vertices, &mesh.normals, &along_v, &along_u, &uvs, colors),
        };
        let desc = vertex_desc(colors.is_some(), full_precision, mesh.skin.is_some());
        let points: Vec<[f64; 3]> = mesh.vertices.iter().map(|v| v.map(f64::from)).collect();
        let b = &mut self.nif.blocks[block];
        b.set_field("Bounding Sphere", bounding_sphere(&points));
        b.set_field("Vertex Desc", NifValue::Int(desc));
        b.set_field("Num Vertices", NifValue::UInt(vertex_data.len() as u64));
        b.set_field("Num Triangles", NifValue::UInt(mesh.triangles.len() as u64));
        b.set_field("Data Size", NifValue::UInt(((desc & 0xF) as usize * 4 * vertex_data.len() + 6 * mesh.triangles.len()) as u64));
        b.set_field("Vertex Data", NifValue::Array(vertex_data));
        b.set_field(
            "Triangles",
            NifValue::Array(mesh.triangles.iter().map(|t| st([("v1", NifValue::UInt(t[0].into())), ("v2", NifValue::UInt(t[1].into())), ("v3", NifValue::UInt(t[2].into()))])).collect()),
        );
    }

    /// BSSubIndexTriShape segment ranges and shared data; `triangle_parts` is sorted (each segment's
    /// own triangles, then each of its sub-segments', as Per Segment Data lists them).
    fn segments(&mut self, block: usize, parts: &[SegmentPart], triangle_parts: &[u32], ssf: &str) {
        let mut count = vec![0u64; parts.len()];
        for &p in triangle_parts {
            count[p as usize] += 1;
        }
        let uint = |v: u64| NifValue::UInt(v);
        let (mut segments, mut starts, mut offset, mut p) = (Vec::new(), Vec::new(), 0u64, 0usize);
        while p < parts.len() {
            let (segment, start) = (p, offset);
            offset += count[segment];
            p += 1;
            let mut subs = Vec::new();
            while p < parts.len() && parts[p].sub {
                subs.push(st([("Start Index", uint(offset * 3)), ("Num Primitives", uint(count[p])), ("Parent Array Index", uint(segment as u64)), ("Unused", uint(0))]));
                offset += count[p];
                p += 1;
            }
            segments.push(st([
                ("Start Index", uint(start * 3)),
                ("Num Primitives", uint(offset - start)),
                ("Parent Array Index", uint(u64::from(u32::MAX))),
                ("Num Sub Segments", uint(subs.len() as u64)),
                ("Sub Segment", NifValue::Array(subs)),
            ]));
            starts.push(uint(segment as u64));
        }
        let per = parts
            .iter()
            .map(|part| {
                st([
                    ("User Index", uint(part.user)),
                    ("Bone ID", uint(part.bone)),
                    ("Num Cut Offsets", uint(part.cuts.len() as u64)),
                    ("Cut Offsets", NifValue::Array(part.cuts.iter().map(|&c| float(c)).collect())),
                ])
            })
            .collect();
        let b = &mut self.nif.blocks[block];
        b.set_field("Num Primitives", uint(triangle_parts.len() as u64));
        b.set_field("Num Segments", uint(segments.len() as u64));
        b.set_field("Total Segments", uint(parts.len() as u64));
        // Written only when sub-segments exist (Num Segments < Total Segments), as the schema says.
        b.set_field(
            "Segment Data",
            st([
                ("Num Segments", uint(segments.len() as u64)),
                ("Total Segments", uint(parts.len() as u64)),
                ("Segment Starts", NifValue::Array(starts)),
                ("Per Segment Data", NifValue::Array(per)),
                ("SSF File", string(ssf)),
            ]),
        );
        b.set_field("Segment", NifValue::Array(segments));
    }

    /// LOD shapes keep their type while their LOD triangle counts still add up.
    fn shape_type(&mut self, node: &crate::nif_import::SceneNode, mesh: &MeshData) -> &'static str {
        if prop(&node.props, SEGMENT_PARTS).is_some() || !mesh.triangle_parts.is_empty() {
            match segment_parts(node, mesh) {
                Ok(_) => return "BSSubIndexTriShape",
                Err(e) => self.warnings.push(format!("{}: segments not exported: {e}", node.name)),
            }
        }
        let original = prop(&node.props, "nif_type").unwrap_or("BSTriShape");
        let lod_total: Option<usize> = prop(&node.props, "lod_sizes").map(|s| s.split(',').filter_map(|n| n.parse::<usize>().ok()).sum());
        match original {
            "BSMeshLODTriShape" | "BSLODTriShape" if lod_total == Some(mesh.triangles.len()) => {
                if original == "BSMeshLODTriShape" { "BSMeshLODTriShape" } else { "BSLODTriShape" }
            }
            "BSTriShape" => "BSTriShape",
            "BSSubIndexTriShape" if crate::nif_extra::has_raw_segments(&node.props) => "BSSubIndexTriShape",
            other => {
                self.warnings.push(format!("{}: written as BSTriShape ({other} data not exported yet)", node.name));
                "BSTriShape"
            }
        }
    }

    fn write_node(&mut self, index: usize, block: usize) {
        let scene = self.scene;
        let node = &scene.nodes[index];
        let flags: u64 = prop(&node.props, "nif_flags").and_then(|f| f.parse().ok()).unwrap_or(14);
        self.blocks[index] = Some(block);
        self.nif.blocks[block].set_field("Name", string(&node.name));
        self.nif.blocks[block].set_field("Flags", NifValue::UInt(flags & !1 | u64::from(node.hidden)));
        set_transform(&mut self.nif, block, &node.local);
        self.warnings.extend(crate::mesh_tools::scale_warning(&node.name, &node.local));
        if prop(&node.props, "collision").is_some() {
            self.warnings.push(format!("{}: collision that could not be imported is not exported", node.name));
        }
        if prop(&node.props, "constraints").is_some() {
            self.warnings.push(format!("{}: constraints that could not be imported are not exported", node.name));
        }
        let extra = self.extra_data(index);
        self.nif.blocks[block].set_field("Num Extra Data List", NifValue::UInt(extra.len() as u64));
        self.nif.blocks[block].set_field("Extra Data List", refs(&extra));
        crate::nif_nodes::write(&mut self.nif, block, scene, index, &mut self.warnings);
        if crate::nif_extra::write_empty_shape(&mut self.nif, block, &node.props) {
            if let Some(material) = node.material {
                let flags = prop(&node.props, "shader_flags").and_then(|f| f.split_once(',')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
                let (shader, alpha) = self.shader(&scene.materials[material], false, false, flags, prop(&node.props, "shader_type").and_then(|t| t.parse().ok()));
                self.nif.blocks[block].set_field("Shader Property", NifValue::Ref(shader as i32));
                self.nif.blocks[block].set_field("Alpha Property", NifValue::Ref(alpha.map_or(-1, |a| a as i32)));
            }
            return;
        }
        if index == 0 {
            self.controllers = crate::nif_anim::write(&mut self.nif, scene);
        }
        if let Some(material) = node.material.filter(|_| node.mesh.is_none()) {
            // Particle systems: no vertices of their own, but a shader (vertex colours as imported).
            let flags = prop(&node.props, "shader_flags").and_then(|f| f.split_once(',')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse::<u64>().ok()?)));
            let (shader, alpha) = self.shader(&scene.materials[material], flags.is_some_and(|(_, f2)| f2 & 0x20 != 0), false, flags, prop(&node.props, "shader_type").and_then(|t| t.parse().ok()));
            self.nif.blocks[block].set_field("Shader Property", NifValue::Ref(shader as i32));
            self.nif.blocks[block].set_field("Alpha Property", NifValue::Ref(alpha.map_or(-1, |a| a as i32)));
        }
        if let Some(mesh) = &node.mesh {
            // One shader block per shape, as vanilla (its flags follow the shape's vertex colours).
            if let Some(material) = node.material {
                let flags = prop(&node.props, "shader_flags").and_then(|f| f.split_once(',')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
                let (shader, alpha) = self.shader(&scene.materials[material], !mesh.colors.is_empty(), mesh.skin.is_some(), flags, prop(&node.props, "shader_type").and_then(|t| t.parse().ok()));
                self.nif.blocks[block].set_field("Shader Property", NifValue::Ref(shader as i32));
                self.nif.blocks[block].set_field("Alpha Property", NifValue::Ref(alpha.map_or(-1, |a| a as i32)));
            }
            let full_precision = prop(&node.props, "full_precision") == Some("1");
            match segment_parts(node, mesh).ok().filter(|_| self.nif.blocks[block].type_name == "BSSubIndexTriShape") {
                Some(parts) => {
                    // Each part's triangles must be one run, in part order.
                    let mut order: Vec<usize> = (0..mesh.triangles.len()).collect();
                    order.sort_by_key(|&t| mesh.triangle_parts[t]);
                    let sorted = MeshData {
                        triangles: order.iter().map(|&t| mesh.triangles[t]).collect(),
                        triangle_parts: order.iter().map(|&t| mesh.triangle_parts[t]).collect(),
                        ..mesh.clone()
                    };
                    self.mesh(block, &sorted, full_precision);
                    self.segments(block, &parts, &sorted.triangle_parts, prop(&node.props, SEGMENT_SSF).unwrap_or(""));
                }
                None => {
                    self.mesh(block, mesh, full_precision);
                    crate::nif_extra::write_raw_segments(&mut self.nif, block, &node.props);
                }
            }
            crate::nif_extra::write_nan_uvs(&mut self.nif, block, &node.props);
            if mesh.skin.is_some() {
                self.skins.push((block, index));
            }
            if let Some(sizes) = prop(&node.props, "lod_sizes").filter(|_| self.nif.blocks[block].type_name != "BSTriShape") {
                for (field, size) in ["LOD0 Size", "LOD1 Size", "LOD2 Size"].iter().zip(sizes.split(',')) {
                    self.nif.blocks[block].set_field(field, NifValue::UInt(size.parse().unwrap_or(0)));
                }
            }
            return;
        }
        let mut children = Vec::new();
        for (child_index, child) in scene.nodes.iter().enumerate() {
            if child.parent != Some(index) || prop(&child.props, "nif_type") == Some(CONNECT_PARENTS) || is_collision_proxy(child) || is_constraint(child) || crate::nif_nodes::is_helper(child) || crate::nif_cloth::is_cloth_node(child) {
                continue;
            }
            let kind = if let Some(mesh) = &child.mesh {
                self.shape_type(child, mesh)
            } else {
                match prop(&child.props, "nif_type") {
                    Some(t) if NODE_TYPES.contains(&t) || crate::nif_nodes::NODE_TYPES.contains(&t) || crate::nif_particles::NODE_TYPES.contains(&t) => t,
                    _ if crate::nif_extra::is_empty_shape(&child.props) => "BSTriShape",
                    _ => "NiNode",
                }
            };
            let id = self.nif.add_block(kind, None);
            children.push(id);
            self.write_node(child_index, id);
        }
        self.nif.blocks[block].set_field("Num Children", NifValue::UInt(children.len() as u64));
        self.nif.blocks[block].set_field("Children", refs(&children));
    }
}

/// BSSkin::Instance + BoneData per skinned shape: bones by block, each bone's skin-to-bone transform
/// and the bounding sphere (in bone space) of the vertices it moves.
fn write_skins(writer: &mut Writer) -> Result<(), String> {
    let scene = writer.scene;
    for (block, index) in std::mem::take(&mut writer.skins) {
        let node = &scene.nodes[index];
        let Some(mesh) = &node.mesh else { continue };
        let Some(skin) = &mesh.skin else { continue };
        if skin.bones.len() > 256 {
            return Err(format!("{}: {} bones; FO4 skins take at most 256", node.name, skin.bones.len()));
        }
        if skin.bind.len() != skin.bones.len() || skin.weights.len() != mesh.vertices.len() || skin.indices.iter().zip(&skin.weights).any(|(i, w)| (0..4).any(|k| w[k] > 0.0 && i[k] as usize >= skin.bones.len())) {
            return Err(format!("{}: skin weights don't match its bones or vertices", node.name));
        }
        let bones = skin
            .bones
            .iter()
            .map(|&b| writer.blocks.get(b).copied().flatten().ok_or_else(|| format!("{}: bone '{}' is not exported", node.name, scene.nodes.get(b).map_or("?", |n| n.name.as_str()))))
            .collect::<Result<Vec<usize>, String>>()?;
        let entries = skin
            .bind
            .iter()
            .enumerate()
            .map(|(slot, bind)| {
                let to_bone = xform::inverse(bind);
                let moved: Vec<[f64; 3]> = mesh
                    .vertices
                    .iter()
                    .zip(skin.indices.iter().zip(&skin.weights))
                    .filter(|(_, (i, w))| (0..4).any(|k| w[k] > 0.0 && i[k] as usize == slot))
                    .map(|(v, _)| apply(&to_bone, v))
                    .collect();
                let [t, r, s] = trs(&to_bone);
                st([("Bounding Sphere", bounding_sphere(&moved)), r, t, s])
            })
            .collect();
        let data = writer.nif.add_block("BSSkin::BoneData", None);
        writer.nif.blocks[data].set_field("Num Bones", NifValue::UInt(bones.len() as u64));
        writer.nif.blocks[data].set_field("Bone List", NifValue::Array(entries));
        let instance = writer.nif.add_block("BSSkin::Instance", None);
        let b = &mut writer.nif.blocks[instance];
        b.set_field("Skeleton Root", NifValue::Ref(0));
        b.set_field("Data", NifValue::Ref(data as i32));
        b.set_field("Num Bones", NifValue::UInt(bones.len() as u64));
        b.set_field("Bones", refs(&bones));
        b.set_field("Num Scales", NifValue::UInt(0));
        b.set_field("Scales", NifValue::Array(Vec::new()));
        writer.nif.blocks[block].set_field("Skin", NifValue::Ref(instance as i32));
    }
    Ok(())
}

/// Each node's collision proxies (moved into node space) become that node's body.
fn write_collision(writer: &mut Writer) -> Result<(), String> {
    let scene = writer.scene;
    let mut world: Vec<Tm> = Vec::with_capacity(scene.nodes.len());
    for node in &scene.nodes {
        let tm = match node.parent {
            Some(p) => xform::mul(&node.local, &world[p]),
            None => node.local,
        };
        world.push(tm);
    }
    let mut bodies = Vec::new();
    for (index, node) in scene.nodes.iter().enumerate() {
        let all_raw = scene.nodes.iter().filter(|p| p.parent == Some(index) && is_collision_proxy(p)).all(|p| crate::nif_collision::is_raw(&p.props));
        let proxies: Vec<_> = scene
            .nodes
            .iter()
            .filter(|p| p.parent == Some(index) && is_collision_proxy(p) && (all_raw || !crate::nif_collision::is_raw(&p.props)))
            .map(|p| {
                let mut mesh = p.mesh.clone().unwrap_or_default();
                let l = &p.local;
                for v in &mut mesh.vertices {
                    let q = v.map(f64::from);
                    *v = std::array::from_fn(|c| (q[0] * l[0][c] + q[1] * l[1][c] + q[2] * l[2][c] + l[3][c]) as f32);
                }
                (mesh, p.props.as_slice(), p.local)
            })
            .collect();
        if proxies.is_empty() {
            continue;
        }
        let Some(node_block) = writer.blocks[index] else {
            writer.warnings.push(format!("{}: collision under a node that isn't exported is skipped", node.name));
            continue;
        };
        if node.mesh.is_some() {
            writer.warnings.push(format!("{}: collision on a shape; FO4 puts it on a node", node.name));
        }
        bodies.push(crate::nif_collision::ExportBody { node_block, node_name: &node.name, world: world[index], proxies });
    }
    let mut constraints = Vec::new();
    for helper in scene.nodes.iter().filter(|n| is_constraint(n)) {
        match helper.parent.and_then(|p| bodies.iter().find(|b| Some(b.node_block) == writer.blocks[p])) {
            Some(body) => constraints.push(crate::nif_collision::ExportConstraint { name: &helper.name, body_a_block: body.node_block, local: helper.local, props: &helper.props }),
            None => writer.warnings.push(format!("{}: a constraint must sit under a node with collision, skipped", helper.name)),
        }
    }
    crate::nif_collision::write_collision(&mut writer.nif, &bodies, &constraints, &mut writer.warnings)
}

/// Serializes `scene` (node 0 is the root; every other node has a parent) as a FO4 NIF.
pub fn write_scene(scene: &Scene) -> Result<(Vec<u8>, Vec<String>), String> {
    let Some(root) = scene.nodes.first() else { return Err("nothing to export".into()) };
    if let Some(orphan) = scene.nodes.iter().skip(1).find(|n| n.parent.is_none()) {
        return Err(format!("{}: every node but the root needs a parent", orphan.name));
    }
    // A shape indexes its vertices with 16 bits; more would wrap into garbage triangles.
    if let Some(node) = scene.nodes.iter().find(|n| !is_collision_proxy(n) && n.mesh.as_ref().is_some_and(|m| m.vertices.len() > 65535)) {
        return Err(format!("{}: more than 65535 vertices after splitting UV/normal seams; split the mesh", node.name));
    }
    let mut nif = NifFile::new("fo4");
    if let Some(t) = prop(&root.props, "nif_type").filter(|t| NODE_TYPES.contains(t) || crate::nif_nodes::NODE_TYPES.contains(t) || crate::nif_particles::NODE_TYPES.contains(t)) {
        nif.blocks[0].type_name = t.to_string();
        nif.rebuild_header();
    }
    let has_collision = scene.nodes.iter().any(is_collision_proxy);
    let has_ragdoll = scene.nodes.iter().any(|n| is_collision_proxy(n) && prop(&n.props, "collision_system") == Some("ragdoll"));
    let mut writer = Writer { scene, nif, warnings: Vec::new(), blocks: vec![None; scene.nodes.len()], has_collision, has_ragdoll, skins: Vec::new(), controllers: None };
    if root.mesh.is_some() {
        return Err(format!("{}: the root must be a node, not a mesh", root.name));
    }
    if let Some(game) = prop(&root.props, crate::nif_import::GAME_PROP) {
        writer.warnings.push(format!("imported from a {game} NIF; the output is FO4 format"));
    }
    writer.write_node(0, 0);
    crate::nif_extra::finish_tree_nodes(&mut writer.nif, scene, &writer.blocks);
    if let Some(controllers) = &writer.controllers {
        crate::nif_anim::finish(&mut writer.nif, scene, controllers, &writer.blocks);
    }
    crate::nif_controllers::write(&mut writer.nif, scene, &writer.blocks, &mut writer.warnings);
    write_skins(&mut writer)?;
    if has_collision {
        write_collision(&mut writer)?;
    }
    // FaceGen keeps texture paths without `textures\`; the game adds it, so the validator's form is safe.
    nif_core_native::validation::normalize_asset_paths(&mut writer.nif, &mut Default::default());
    crate::presets::finish(&mut writer.nif, scene);
    let bytes = writer.nif.to_bytes().map_err(|e| e.to_string())?;
    // Audit what was written: in memory, `add_block` also holds other games' variants of some fields.
    let written = NifFile::from_bytes(&bytes, None).map_err(|e| format!("written NIF does not read back: {e}"))?;
    for finding in nif_core_native::validation::audit_nif(&written) {
        writer.warnings.push(format!("{} {}: {}", finding.severity, finding.rule, finding.message));
    }
    Ok((bytes, writer.warnings))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::nif_import::read_scene;

    #[test]
    fn shader_type_follows_the_flags_that_need_it() {
        const ENV: u64 = 1 << 7;
        assert_eq!(lighting_shader_type(0, ENV, 0), 1, "an env flag on type 0 is the cell-load CTD");
        assert_eq!(lighting_shader_type(0, 1 << 21, 0), 5, "skin tint");
        assert_eq!(lighting_shader_type(16, ENV, 0), 16, "the eye material also holds the env texture");
        assert_eq!(lighting_shader_type(1, ENV, 0), 1);
        assert_eq!(lighting_shader_type(6, 0, 0), 6, "no gated flag keeps the imported type");
    }

    /// A shader that names a material file gets the vanilla defaults. add_block's zeros left Rimlight Power 0 with a
    /// Backlight Power after it, which the game does not read, so the texture set loaded from the wrong offset.
    #[test]
    fn file_material_shader_gets_the_vanilla_defaults() {
        let node = |name: &str, parent| crate::nif_import::SceneNode { name: name.into(), parent, local: xform::IDENTITY, hidden: false, mesh: None, material: None, props: Vec::new() };
        let mut shape = node("Shape", Some(0));
        shape.mesh = Some(MeshData { vertices: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]], normals: vec![[0.0, 0.0, 1.0]; 3], uvs: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]], triangles: vec![[0, 1, 2]], ..Default::default() });
        shape.material = Some(0);
        let scene = Scene { nodes: vec![node("Root", None), shape], materials: vec![SceneMaterial::named("Materials\\x.BGSM".into())], warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
        let (bytes, _) = write_scene(&scene).unwrap();
        let nif = NifFile::from_bytes(&bytes, None).unwrap();
        let shader = nif.blocks.iter().find(|b| b.type_name == "BSLightingShaderProperty").unwrap();
        let number = |field: &str| crate::nif_import::number(shader.get_field(field), -1.0);
        assert_eq!(number("Rimlight Power"), f32::MAX as f64);
        assert_eq!(number("Texture Clamp Mode"), 3.0);
        assert_eq!(["r", "g", "b"].map(|c| crate::nif_import::number(shader.get_field("Specular Color").and_then(|v| crate::nif_import::member(v, c)), 0.0)), [1.0; 3]);
        let Some(NifValue::Struct(scale)) = shader.get_field("UV Scale") else { panic!("UV Scale") };
        assert_eq!([crate::nif_import::number(scale.get("u"), 0.0), crate::nif_import::number(scale.get("v"), 0.0)], [1.0, 1.0]);
        let textures = nif.blocks.iter().find(|b| b.type_name == "BSShaderTextureSet").unwrap();
        assert_eq!(crate::nif_import::number(textures.get_field("Num Textures"), 0.0), 10.0);
    }

    /// A weapon made in Max with vanilla's animated receiver BSX (203) gets the transform controller vanilla puts on
    /// each part node. BSX 202 adds none, and an imported vanilla weapon keeps exactly its own.
    #[test]
    fn weapon_parts_made_in_max_get_vanillas_part_controllers() {
        let node = |name: &str, parent| crate::nif_import::SceneNode { name: name.into(), parent, local: xform::IDENTITY, hidden: false, mesh: None, material: None, props: Vec::new() };
        let weapon = |bsx: &str| {
            let mut root = node("B21_Rifle", None);
            root.props.push(("extra:NiStringExtraData:Prn".into(), "WEAPON".into()));
            root.props.push(("extra:BSXFlags:BSX".into(), bsx.into()));
            let scene = Scene { nodes: vec![root, node("WeaponBolt", Some(0)), node("Frame", Some(0))], materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
            NifFile::from_bytes(&write_scene(&scene).unwrap().0, None).unwrap()
        };
        assert!(!weapon("202").blocks.iter().any(|b| b.type_name == "NiTransformController"));
        let nif = weapon("203");
        let controlled: Vec<&str> = nif
            .blocks
            .iter()
            .filter(|b| b.type_name == "NiTransformController")
            .map(|c| {
                assert_eq!(crate::nif_import::number(c.get_field("Flags"), 0.0), 76.0);
                let interpolator = nif.get_block(crate::nif_import::link(c.get_field("Interpolator")).unwrap()).unwrap();
                assert_eq!(crate::nif_import::link(interpolator.get_field("Data")), None);
                crate::nif_import::text(nif.get_block(crate::nif_import::link(c.get_field("Target")).unwrap()).unwrap(), "Name")
            })
            .collect();
        assert_eq!(controlled, ["B21_Rifle", "WeaponBolt"]);
        let bsx = nif.blocks.iter().find(|b| b.type_name == "BSXFlags").unwrap();
        assert_eq!(crate::nif_import::number(bsx.get_field("Integer Data"), 0.0), 201.0, "Animated kept, Havok cleared (no collision here)");

        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let vanilla = std::fs::read(format!("{root}/Meshes/Weapons/combatshotgun/combatrifle.nif")).unwrap();
        let count = |bytes: &[u8]| NifFile::from_bytes(bytes, None).unwrap().blocks.iter().filter(|b| b.type_name == "NiTransformController").count();
        let (written, _) = write_scene(&read_scene(&vanilla, "").unwrap()).unwrap();
        assert_eq!(count(&written), count(&vanilla));
    }

    pub(crate) fn compare(path: &std::path::Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let before = read_scene(&bytes, "")?;
        let (written, warnings) = write_scene(&before)?;
        if let Some(error) = warnings.iter().find(|w| w.starts_with("error ")) {
            return Err(format!("validator: {error}"));
        }
        let after = read_scene(&written, "")?;
        let names = |s: &Scene| s.nodes.iter().map(|n| (n.name.clone(), n.parent.map(|p| s.nodes[p].name.clone()))).collect::<Vec<_>>();
        if names(&before) != names(&after) {
            return Err(format!("hierarchy {:?}\n vs {:?}", names(&before), names(&after)));
        }
        if before.sequences.len() != after.sequences.len() {
            return Err(format!("{} sequences vs {}", before.sequences.len(), after.sequences.len()));
        }
        for (a, b) in before.sequences.iter().zip(&after.sequences) {
            let keys = |s: &crate::nif_anim::Sequence| s.text_keys.iter().map(|(t, v)| (t - s.start, v.clone())).collect::<Vec<_>>();
            let (ka, kb) = (keys(a), keys(b));
            let keys_match = ka.len() == kb.len() && ka.iter().zip(&kb).all(|(x, y)| (x.0 - y.0).abs() < 1e-4 && x.1 == y.1);
            if a.name != b.name || a.cycle != b.cycle || ((a.stop - a.start) - (b.stop - b.start)).abs() > 1e-4 || !keys_match {
                return Err(format!("sequence {} ({}, {}..{}, {ka:?}) vs {} ({}, {}..{}, {kb:?})", a.name, a.cycle, a.start, a.stop, b.name, b.cycle, b.start, b.stop));
            }
            fn sorted(q: &crate::nif_anim::Sequence) -> Vec<&crate::nif_anim::Track> {
                let mut tracks: Vec<_> = q.tracks.iter().collect();
                tracks.sort_by_key(|t| t.node);
                tracks
            }
            let (sa, sb) = (sorted(a), sorted(b));
            let names = |s: &Scene, tracks: &[&crate::nif_anim::Track]| tracks.iter().map(|t| s.nodes[t.node].name.clone()).collect::<Vec<_>>();
            if names(&before, &sa) != names(&after, &sb) {
                return Err(format!("{}: tracks {:?} vs {:?}", a.name, names(&before, &sa), names(&after, &sb)));
            }
            for (ta, tb) in sa.iter().zip(&sb) {
                let worst = ta.frames.iter().zip(&tb.frames).flat_map(|(p, q)| (0..4).flat_map(move |r| (0..3).map(move |c| (p[r][c] - q[r][c]).abs() / (1.0 + p[r][c].abs())))).fold(0.0, f64::max);
                if ta.frames.len() != tb.frames.len() || worst > 1e-3 {
                    return Err(format!("{}: {} keys drift {worst} ({} vs {} frames)", a.name, before.nodes[ta.node].name, ta.frames.len(), tb.frames.len()));
                }
            }
        }
        for (a, b) in before.nodes.iter().zip(&after.nodes) {
            // f32 rounding of a far-out translation alone is a few 1e-4 units.
            let worst = (0..4).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| (a.local[r][c] - b.local[r][c]).abs() - 2e-6 * a.local[r][c].abs()).fold(0.0, f64::max);
            if worst > 1e-4 {
                return Err(format!("{}: transform {:?} vs {:?}", a.name, a.local, b.local));
            }
            let extras = |n: &crate::nif_import::SceneNode| {
                n.props
                    .iter()
                    .filter(|(k, _)| k.starts_with("extra:") || k.starts_with("segment_") || k == "nif_type" || k == "full_precision" || crate::nif_nodes::is_node_prop(k) || crate::nif_controllers::is_block_prop(k) || crate::nif_anim::is_kept_prop(k))
                    .filter_map(|(k, v)| match (k.starts_with("extra:BSXFlags"), v.parse::<u64>()) {
                        (true, Ok(flags)) => {
                            let kept = flags & !(BSX_UNBACKED | BSX_RAGDOLL | 2);
                            (kept != 0).then(|| (k.clone(), kept.to_string()))
                        }
                        _ => Some((k.clone(), v.clone())),
                    })
                    .collect::<Vec<_>>()
            };
            let (ea, eb) = (extras(a), extras(b));
            let known = |e: &[(String, String)]| e.iter().filter(|(_, v)| !v.starts_with('<')).cloned().collect::<Vec<_>>();
            if known(&ea) != known(&eb) {
                let (ka, kb) = (known(&ea), known(&eb));
                let shown = |p: &(String, String)| if crate::nif_anim::is_kept_prop(&p.0) { format!("{}={}", p.0, crate::nif_anim::shown_kept(&p.1)) } else { format!("{}={}", p.0, p.1) };
                let first = ka.iter().zip(&kb).find(|(x, y)| x != y).map(|(x, y)| {
                    let (x, y) = (shown(x), shown(y));
                    let at = x.bytes().zip(y.bytes()).position(|(p, q)| p != q).unwrap_or(0).saturating_sub(40);
                    format!("[{}, at {at}/{}/{}] {} vs {}", x.split('=').next().unwrap_or(""), x.len(), y.len(), x.get(at..at + 220).unwrap_or(&x), y.get(at..at + 220).unwrap_or(&y))
                });
                return Err(format!("{}: props ({} vs {}) first diff {first:?}", a.name, ka.len(), kb.len()));
            }
            if is_constraint(a) {
                let same = a.props.len() == b.props.len()
                    && a.props.iter().zip(&b.props).all(|((ka, va), (kb, vb))| {
                        let numbers = |v: &str| v.split(',').map(|x| x.parse::<f64>()).collect::<Result<Vec<_>, _>>();
                        ka == kb
                            && match (numbers(va), numbers(vb)) {
                                (Ok(x), Ok(y)) => x.len() == y.len() && x.iter().zip(&y).all(|(p, q)| (p - q).abs() <= 1e-3 * p.abs().max(1.0)),
                                _ => va == vb,
                            }
                    });
                if !same {
                    return Err(format!("{}: constraint {:?} vs {:?}", a.name, a.props, b.props));
                }
                continue;
            }
            if is_collision_proxy(a) {
                let settings = |n: &crate::nif_import::SceneNode| n.props.iter().filter(|(k, _)| k.starts_with("collision_") && k != crate::nif_collision::RAW_PROP).cloned().collect::<Vec<_>>();
                let bounds = |m: &MeshData| {
                    m.vertices.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), v| (std::array::from_fn(|i| lo[i].min(v[i])), std::array::from_fn(|i| hi[i].max(v[i]))))
                };
                if a.mesh.is_some() != b.mesh.is_some() {
                    return Err(format!("{}: collision proxy lost", a.name));
                }
                let ((la, ha), (lb, hb)) = (bounds(&a.mesh.clone().unwrap_or_default()), bounds(&b.mesh.clone().unwrap_or_default()));
                let drift = (0..3).map(|i| (la[i] - lb[i]).abs().max((ha[i] - hb[i]).abs())).fold(0.0, f32::max);
                if settings(a) != settings(b) || drift > 0.05 {
                    return Err(format!("{}: collision {:?} vs {:?}, bounds drift {drift}", a.name, settings(a), settings(b)));
                }
                continue;
            }
            match (&a.mesh, &b.mesh) {
                (None, None) => {}
                (Some(ma), Some(mb)) => {
                    if ma.triangles != mb.triangles || ma.triangle_parts != mb.triangle_parts || ma.vertices.len() != mb.vertices.len() {
                        return Err(format!("{}: topology changed", a.name));
                    }
                    let pos = ma.vertices.iter().zip(&mb.vertices).flat_map(|(p, q)| (0..3).map(move |i| (p[i] - q[i]).abs())).fold(0.0, f32::max);
                    let nif_uv = |uv: &[f32; 2]| [uv[0], 1.0 - uv[1]].map(|c| c.clamp(-HALF_MAX, HALF_MAX));
                    let uv = ma.uvs.iter().zip(&mb.uvs).flat_map(|(p, q)| { let (p, q) = (nif_uv(p), nif_uv(q)); (0..2).map(move |i| (p[i] - q[i]).abs()) }).fold(0.0, f32::max);
                    let nrm = ma.normals.iter().zip(&mb.normals).flat_map(|(p, q)| (0..3).map(move |i| (p[i] - q[i]).abs())).fold(0.0, f32::max);
                    if pos > 1e-3 * (1.0 + ma.vertices.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()))) || uv > 1e-3 || nrm > 0.01 || ma.colors.len() != mb.colors.len() {
                        return Err(format!("{}: vertex drift pos={pos} uv={uv} normal={nrm}", a.name));
                    }
                    match (&ma.skin, &mb.skin) {
                        (None, None) => {}
                        (Some(sa), Some(sb)) => {
                            let bone_names = |s: &Scene, k: &crate::nif_import::Skin| k.bones.iter().map(|&b| s.nodes[b].name.clone()).collect::<Vec<_>>();
                            if bone_names(&before, sa) != bone_names(&after, sb) {
                                return Err(format!("{}: skin bones changed", a.name));
                            }
                            let bind = sa.bind.iter().zip(&sb.bind).flat_map(|(p, q)| (0..4).flat_map(move |r| (0..3).map(move |c| (p[r][c] - q[r][c]).abs()))).fold(0.0, f64::max);
                            let mut weight = 0.0f32;
                            for v in 0..sa.weights.len() {
                                let (wa, wb) = (sa.weights[v], sb.weights[v]);
                                let total: f32 = wa.iter().sum();
                                for k in 0..4 {
                                    let expected = if total > 0.0 { wa[k] / total } else { 0.0 };
                                    weight = weight.max((expected - wb[k]).abs());
                                    if wa[k] > 0.0 && sa.indices[v][k] != sb.indices[v][k] {
                                        return Err(format!("{}: vertex {v} slot {k} bone changed", a.name));
                                    }
                                }
                            }
                            if bind > 1e-3 || weight > 2e-3 {
                                return Err(format!("{}: skin drift bind={bind} weight={weight}", a.name));
                            }
                        }
                        _ => return Err(format!("{}: skin presence changed", a.name)),
                    }
                }
                _ => return Err(format!("{}: mesh presence changed", a.name)),
            }
            let material = |s: &Scene, m: Option<usize>| m.map(|i| data_relative(&s.materials[i].name, "materials"));
            if material(&before, a.material) != material(&after, b.material) {
                return Err(format!("{}: material changed", a.name));
            }
        }
        Ok(())
    }

    fn round_trip_corpus(dirs: &[&str], per_dir: usize) {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let root = std::path::Path::new(&root).join("Meshes");
        let mut files = Vec::new();
        for dir in dirs {
            let mut found: Vec<_> = std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif"))).collect();
            found.sort();
            files.extend(found.into_iter().take(per_dir));
        }
        assert!(files.len() > 20, "corpus missing under {}", root.display());
        let failures: Vec<String> = files.iter().filter_map(|f| compare(f).err().map(|e| format!("{}: {e}", f.display()))).collect();
        assert!(failures.is_empty(), "{} of {} failed:\n{}", failures.len(), files.len(), failures.join("\n"));
    }

    /// One vanilla file per fidelity fix: each failed the round trip before.
    #[test]
    fn vanilla_fidelity_cases_round_trip() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let meshes = std::path::Path::new(&root).join("Meshes");
        let cases = [
            // BSPositionData on a BSTriShape without vertex data (particle mesh emitter).
            "actors/feralghoul/glowingoneresurrectexplosion.nif",
            // Vertex_Alpha without vertex colours; segments covering 2 of 128 triangles.
            "actors/character/characterassets/faceparts/basemaleheadbrows.nif",
            // The same on an inline shader (no readable .bgsm).
            "actors/character/characterassets/faceparts/malebrows.nif",
            // Vertex-less BSTriShapes carrying an effect shader.
            "actors/createabot/characterassets/assaultron_head_explosion.nif",
            // NaN half UVs.
            "architecture/buildings/decokit/decomainc1x1doorsingle01.nif",
            // FaceGen: texture paths without `textures\`, External_Emittance and no BSX.
            "actors/character/facegendata/facegeom/ccbgsfo4046-tescan.esl/00000838.nif",
            // External_Emittance shaders under BSX 2 (CK SCOL).
            "scol/dlccoast.esm/cm000044c5.nif",
            // Verbatim extra data: BSEyeCenterExtraData, BSClothExtraData, BSBound + BSBoneLODExtraData,
            // NiStringsExtraData, NiBinaryExtraData.
            "actors/character/characterassets/faceparts/maleeyes.nif",
            "actors/character/characterassets/hair/female/femalehair05.nif",
            "actors/alien/characterassets/skeleton.nif",
            "actors/bloatfly/characterassets/bloatflyexplodearm1.nif",
            "actors/character/characterassets/beards/bigbeard01_facebones.nif",
            // Skin binds that move other skinned shapes (settled on import).
            "actors/libertyprime/libertyprimeheadshoot01.nif",
            "effects/quest/charactergen/cgnuketreegroupmain.nif",
            // Tracks kept as blocks: nodes the part lacks, path interpolators, one name animated twice in a sequence.
            "actors/dlc01/robot/parts/sentrybot/dlc01_headhumanoidsentry.nif",
            "actors/dlc01/robot/parts/protectron/dlc01_torsoprotectron.nif",
            "ammo/largemortar/artillerystrike01.nif",
            "interiors/prydwen/prydwendestruction.nif",
            // Dangling controllers, empty node names, repeated sequence names.
            "actors/eyebot/characterassets/eyebotnobackdest.nif",
            "effects/laserltblueprojectile.nif",
            "animobjects/animobjectperkcannibalfeedblood_rhand.nif",
            // Validator rules vanilla overrules: EditorMarker with no BSX, Vertex_Colors off, water Vertex_Alpha, `hAddOnNode`.
            "markers/markerpushups.nif",
            "dlc04/effects/dlc04cameraattachweatherdustheavy.nif",
            "water/rivertranstraight01_w.nif",
            "setdressing/quest/teleporteremitter01.nif",
        ];
        let failures: Vec<String> = cases.iter().filter_map(|f| compare(&meshes.join(f)).err().map(|e| format!("{f}: {e}"))).collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn tree_node_keeps_type_and_bones_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let bytes = std::fs::read(std::path::Path::new(&root).join("Meshes/landscape/trees/treemapleforest01_skinned.nif")).unwrap();
        let before = read_scene(&bytes, "").unwrap();
        let after = read_scene(&write_scene(&before).unwrap().0, "").unwrap();
        let tree = |s: &Scene| ["nif_type", "tree_bones1", "tree_bones2"].map(|k| prop(&s.nodes[0].props, k).map(str::to_string));
        assert_eq!(tree(&before)[0].as_deref(), Some("BSTreeNode"));
        assert!(tree(&before)[2].as_deref().is_some_and(|b| b.split(',').count() == 2), "{:?}", tree(&before));
        assert_eq!(tree(&before), tree(&after));
    }

    #[test]
    fn vanilla_static_nifs_round_trip() {
        // SCOL/: CK-built combined statics, the main users of full-precision positions.
        round_trip_corpus(&["Weapons/44", "Weapons/10mmPistol", "Weapons/AssaultRifle", "SetDressing/Signs", "Furniture", "Clutter", "Architecture/Buildings", "SCOL/Fallout4.esm"], 25);
    }

    #[test]
    fn vanilla_animated_nifs_round_trip() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let meshes = std::path::Path::new(&root).join("Meshes");
        let dirs = [
            "Architecture/shacks",
            "Architecture/warehouse",
            "Architecture/ussconstitution",
            "Architecture/diamondcity/shackrv_ext",
            "Architecture/buildings/residential",
            "Architecture/buildings/doors",
            "Architecture/capsules/doors",
            "SetDressing/doors",
            "SetDressing/playerhouse",
            "Interiors/industrial/doors",
            "Interiors/utility/doors",
            "Interiors/building/woodp/doors",
            "Interiors/vault/doors",
        ];
        let mut files = Vec::new();
        for dir in dirs {
            let mut found: Vec<_> = std::fs::read_dir(meshes.join(dir))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif")) && std::fs::read(p).is_ok_and(|b| b.windows(20).any(|w| w == b"NiControllerSequence")))
                .collect();
            found.sort();
            files.extend(found.into_iter().take(8));
        }
        assert!(files.len() > 40, "corpus missing under {}", meshes.display());
        let mut sequences = 0;
        let failures: Vec<String> = files
            .iter()
            .filter_map(|f| {
                sequences += read_scene(&std::fs::read(f).unwrap(), "").map_or(0, |s| s.sequences.len());
                compare(f).err().map(|e| format!("{}: {e}", f.display()))
            })
            .collect();
        eprintln!("{} animated NIFs, {sequences} sequences", files.len());
        assert!(failures.is_empty(), "{} of {} failed:\n{}", failures.len(), files.len(), failures.join("\n"));

        let door = std::fs::read(meshes.join("Architecture/shacks/shackdoor01.nif")).unwrap();
        let scene = read_scene(&door, "").unwrap();
        // "Open": b_HINGE turns from rest to -90° about Z over 1 s (XYZ quadratic keys); at 0.5 s the
        // ease curve gives Z = hermite(-0.0114, -0.1367, -1.5435, -0.3281, 0.5) = -0.7537.
        let open = &scene.sequences[0];
        assert_eq!((open.name.as_str(), open.looping(), open.frame_count(), open.tracks.len()), ("Open", false, 31, 1));
        let x_axis = |k: usize| open.tracks[0].frames[k][0];
        let angle = |k: usize| x_axis(k)[1].atan2(x_axis(k)[0]);
        assert!(angle(0).abs() < 1e-6 && (angle(30) + std::f64::consts::FRAC_PI_2).abs() < 1e-6 && (angle(15) + 0.7537).abs() < 1e-3, "{} {} {}", angle(0), angle(15), angle(30));
        assert_eq!(open.text_keys.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>(), ["start", "Sound: DRSWoodSingleShack01Open", "end"]);
        let (written, _) = write_scene(&scene).unwrap();
        let types = |b: &[u8]| NifFile::from_bytes(b, None).unwrap().blocks.iter().take(14).map(|b| b.type_name.clone()).collect::<Vec<_>>();
        assert_eq!(types(&door), types(&written));
        let bsx = NifFile::from_bytes(&written, None).unwrap().blocks.into_iter().find(|b| b.type_name == "BSXFlags").unwrap();
        assert_eq!(crate::nif_import::number(bsx.get_field("Integer Data"), 0.0) as u64 & 1, 1, "BSX Animated kept");
    }

    fn flat(value: Option<&NifValue>) -> String {
        match value {
            Some(NifValue::Struct(fields)) => fields.iter().map(|(k, v)| format!("{k}={}", flat(Some(v)))).collect::<Vec<_>>().join(" "),
            Some(NifValue::Array(items)) => format!("[{}]", items.iter().map(|v| flat(Some(v))).collect::<Vec<_>>().join(", ")),
            Some(NifValue::String(s) | NifValue::Char(s)) => s.clone(),
            other => format!("{}", crate::nif_import::number(other, f64::NAN) as f32),
        }
    }

    #[test]
    fn segments_match_vanilla_blocks_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        for relative in ["Actors/Character/CharacterAssets/MaleBody.nif", "Armor/combatarmor/f_arm_heavy_l.nif"] {
            let bytes = std::fs::read(format!("{root}/Meshes/{relative}")).unwrap();
            let (written, _) = write_scene(&read_scene(&bytes, "").unwrap()).unwrap();
            let shape = |b: &[u8]| NifFile::from_bytes(b, None).unwrap().blocks.into_iter().find(|b| b.type_name == "BSSubIndexTriShape").expect("segmented shape");
            let (before, after) = (shape(&bytes), shape(&written));
            for field in ["Num Primitives", "Num Segments", "Total Segments", "Segment", "Segment Data"] {
                assert_eq!(flat(before.get_field(field)), flat(after.get_field(field)), "{relative}: {field}");
            }
        }
    }

    /// Special nodes, multibounds, furniture markers, lights and cameras come back with every non-link field as in
    /// vanilla (the n-th block of a type against the n-th).
    #[test]
    fn special_nodes_match_vanilla_blocks_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let files = [
            ("Actors/Bloatfly/MaggotDart.nif", "BSValueNode"),
            ("Interiors/Vault/SetDressing/VltCoverCorIn_01.nif", "BSMultiBoundOBB"),
            ("DLC03/Landscape/Plants/AnglerPlant01.nif", "NiSwitchNode"),
            ("Furniture/BarberChair/CharacterAssets/BarberChair.nif", "BSFurnitureMarkerNode"),
            ("Actors/Bloatfly/CharacterAssets/BloatflyGlowAO.nif", "NiPointLight"),
            ("Actors/Character/_1stPerson/CharacterAssets/skeleton.nif", "NiCamera"),
            ("Actors/Deathclaw/CharacterAssets/DeathclawParticleFX.nif", "BSOrderedNode"),
            ("Actors/CreateABot/CharacterAssets/SentryBotOverheatParticles.nif", "NiBillboardNode"),
            ("Actors/DLC04/Bloodworm/BloatedBrahmiLuffCorpse01.nif", "BSBlastNode"),
            ("DLC03/Effects/DLC03SubBaseBun.nif", "BSDamageStage"),
            ("Water/DiamondGiantPond01.nif", "BSMultiBoundAABB"),
        ];
        let links = ["Name", "Children", "Num Children", "Extra Data List", "Num Extra Data List", "Controller", "Collision Object", "Multi Bound", "Data", "Scene", "Flags", "Translation", "Rotation", "Scale"];
        let types = ["BSValueNode", "BSOrderedNode", "NiBillboardNode", "BSBlastNode", "BSDamageStage", "NiSwitchNode", "BSMultiBoundNode", "BSMultiBoundOBB", "BSMultiBoundAABB", "BSFurnitureMarkerNode", "NiPointLight", "NiCamera"];
        for (relative, required) in files {
            let path = std::path::Path::new(&root).join("Meshes").join(relative);
            let bytes = std::fs::read(&path).unwrap();
            let (written, _) = write_scene(&read_scene(&bytes, "").unwrap()).unwrap();
            let (before, after) = (NifFile::from_bytes(&bytes, None).unwrap(), NifFile::from_bytes(&written, None).unwrap());
            assert!(before.blocks.iter().any(|b| b.type_name == required), "{relative}: no {required}");
            for kind in types {
                let of = |nif: &NifFile| nif.blocks.iter().filter(|b| b.type_name == kind).cloned().collect::<Vec<_>>();
                let (a, b) = (of(&before), of(&after));
                assert_eq!(a.len(), b.len(), "{relative}: {kind} count");
                for (x, y) in a.iter().zip(&b) {
                    for field in x.fields.keys().filter(|k| !links.contains(&k.as_str()) || ["BSMultiBoundOBB", "BSMultiBoundAABB", "BSFurnitureMarkerNode"].contains(&kind)) {
                        assert_eq!(flat(x.get_field(field)), flat(y.get_field(field)), "{relative}: {kind} {field}");
                    }
                }
            }
            // Light controllers and particle emitter shapes are not exported, so BSX bits can lack their blocks.
            if let Err(e) = compare(&path) {
                assert!(e.contains("error bsx-flags") || e.contains("BSPositionData"), "{relative}: {e}");
            }
        }
    }

    /// Per block type, each block's fields (references as the type and name of their target).
    fn block_signatures(bytes: &[u8]) -> std::collections::BTreeMap<String, Vec<String>> {
        fn canon(nif: &NifFile, value: Option<&NifValue>) -> String {
            match value {
                Some(NifValue::Ref(r)) => usize::try_from(*r).ok().and_then(|r| nif.get_block(r)).map_or("-".into(), |b| {
                    // Scene objects by name only: their block type is the node writer's business.
                    let kind = if b.get_field("Translation").is_some() { "" } else { b.type_name.as_str() };
                    format!("<{kind}:{}>", crate::nif_import::text(b, "Name"))
                }),
                Some(NifValue::Struct(fields)) => fields.iter().map(|(k, v)| format!("{k}={}", canon(nif, Some(v)))).collect::<Vec<_>>().join(" "),
                Some(NifValue::Array(items)) => format!("[{}]", items.iter().map(|v| canon(nif, Some(v))).collect::<Vec<_>>().join(", ")),
                other => flat(other),
            }
        }
        let nif = NifFile::from_bytes(bytes, None).unwrap();
        let mut out: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
        for block in &nif.blocks {
            out.entry(block.type_name.clone()).or_default().push(block.fields.iter().map(|(k, v)| format!("{k}={}", canon(&nif, Some(v)))).collect::<Vec<_>>().join("; "));
        }
        out.values_mut().for_each(|v| v.sort());
        out
    }

    /// Controllers, interpolators, their data and particle systems come back field for field (vanilla blocks vs the
    /// re-exported ones).
    #[test]
    fn controller_blocks_match_vanilla_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let ours = |t: &str| (t.contains("Controller") || t.contains("Interpolator") || t.ends_with("Data") || t.contains("PSys") || t.contains("Particle") || t.contains("Ctlr") || t.ends_with("Modifier")) && !t.ends_with("ExtraData") && !["NiControllerManager", "NiControllerSequence", "NiMultiTargetTransformController", "NiTextKeyExtraData", "BSSkin::BoneData", "BSPositionData", "NiTransformInterpolator", "NiTransformData"].contains(&t);
        let mut checked = std::collections::BTreeSet::new();
        for relative in CONTROLLER_FILES {
            let bytes = std::fs::read(format!("{root}/Meshes/{relative}")).unwrap();
            let scene = read_scene(&bytes, "").unwrap();
            assert!(scene.nodes.iter().filter(|n| prop(&n.props, "nif_type") == Some("NiParticleSystem")).all(|n| n.material.is_some()), "{relative}: particle system without its shader");
            let (written, warnings) = write_scene(&scene).map_err(|e| format!("{relative}: {e}")).unwrap();
            let bad: Vec<_> = warnings.iter()// BSX bit rules (stricter than vanilla) are the validator's.
            .filter(|w| (w.starts_with("error ") && !w.contains("bsx-flags") && !w.contains("shader-type-flags")) || w.contains("not exported:") || w.contains("not kept")).collect();
            let (before, after) = (block_signatures(&bytes), block_signatures(&written));
            for (kind, blocks) in before.iter().filter(|(k, _)| ours(k)) {
                if std::env::var("CTRL_DEBUG").is_ok() && Some(blocks) != after.get(kind) {
                    let other = after.get(kind).cloned().unwrap_or_default();
                    eprintln!("{relative}: {kind} {} vs {}
  {:?}
  {:?}", blocks.len(), other.len(), blocks.iter().find(|b| !other.contains(b)), other.iter().find(|b| !blocks.contains(b)));
                    continue;
                }
                assert_eq!(Some(blocks), after.get(kind), "{relative}: {kind}");
                checked.insert(kind.clone());
            }
            assert!(bad.is_empty(), "{relative}: {bad:?}");
        }
        eprintln!("{checked:?}");
        assert!(checked.len() >= 45, "{checked:?}");
    }

    const CONTROLLER_FILES: [&str; 13] = [
        "actors/bloatfly/characterassets/bloatflydeathexplosion.nif",
        "effects/alienblasterprojectile01.nif",
        "actors/deathclaw/characterassets/mpsdeathclawdustjet.nif",
        "actors/createabot/characterassets/sentrybotoverheatparticles.nif",
        "effects/dustfloatingfast.nif",
        "actors/radscorpion/characterassets/radscorpiondirtparticles.nif",
        "effects/fxradeffects.nif",
        "effects/ashpile01.nif",
        "effects/ashpilerobot01.nif",
        "effects/assaultronprojectile.nif",
        "setdressing/brain/neuronbridge01.nif",
        "setdressing/animated/emergencylightanim01/emergencylightanim01.nif",
        "actors/dlc03/robot/parts/robobrain/dlc03_handrightrobobrainclaw.nif",
    ];

    /// Visibility keys are a readable prop (what Max puts on the visibility track); edited keys go
    /// back into the sequence's NiBoolData, and keys on a node without a vis controller make one.
    #[test]
    fn visibility_keys_edit_and_create_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let mut scene = read_scene(&std::fs::read(format!("{root}/Meshes/effects/ashpile01.nif")).unwrap(), "").unwrap();
        let vis = crate::nif_visibility::VISIBILITY;
        let keyed = scene.nodes.iter().position(|n| prop(&n.props, vis).is_some()).expect("a vis-keyed node");
        let original = prop(&scene.nodes[keyed].props, vis).unwrap().to_string();
        assert!(original.contains('@') && original.contains(":1"), "{original}");
        let (sequence, _) = original.split(';').next().unwrap().split_once('@').unwrap();
        let edited = format!("{sequence}@0:0,0.5:1");
        scene.nodes[keyed].props.retain(|(k, _)| k != vis);
        scene.nodes[keyed].props.push((vis.into(), edited.clone()));
        let plain = scene.nodes.iter().position(|n| n.mesh.is_none() && prop(&n.props, vis).is_none() && prop(&n.props, "controllers").is_none() && n.parent.is_some()).unwrap();
        scene.nodes[plain].props.push((vis.into(), "@0:1,2:0".into()));
        let back = read_scene(&write_scene(&scene).unwrap().0, "").unwrap();
        let by_name = |name: &str| back.nodes.iter().find(|n| n.name == name).unwrap();
        assert!(prop(&by_name(&scene.nodes[keyed].name).props, vis).unwrap().contains(&edited), "{:?}", by_name(&scene.nodes[keyed].name).props);
        assert_eq!(prop(&by_name(&scene.nodes[plain].name).props, vis), Some("@0:1,2:0"));
    }

    /// Skeleton ragdolls (bhkRagdollSystem) and constrained clutter: every constraint helper comes
    /// back with its type, bodies, frames and limits (`compare`), and all six FO4 types are covered.
    #[test]
    fn vanilla_constrained_nifs_round_trip() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let files = [
            "Actors/Character/CharacterAssets/skeleton.nif",
            "Actors/Dogmeat/CharacterAssets/skeleton.nif",
            "Actors/YaoGuai/CharacterAssets/skeleton.nif",
            "Actors/SuperMutantBehemoth/CharacterAssets/skeleton.nif",
            "Actors/Turret/CharacterAssets/TurretMountedSkeleton.nif",
            "Actors/Dogmeat/CharacterAssets/DogmeatCC.nif",
            "Actors/Bloatfly/CharacterAssets/BloatflyExplodePelvis.nif",
            "Actors/Robot/Parts/TorsoSentryBot.nif",
            "Critters/Roach/RoachFakeActor.nif",
            "SetDressing/Hospital/Gurney01.nif",
            "SetDressing/Hospital/Gurney02Static.nif",
            "Interiors/Vault/Vault111/Rooms/V111GearRoomGate01.nif",
            "DLC05/SetDressing/Workshop/ConveyorBelts/DLC05WorkshopConveyorStrRollersRampDown.nif",
            "Traps/GrenadeBouquet.nif",
        ];
        let (mut helpers, mut kinds, mut failures) = (0, std::collections::BTreeSet::new(), Vec::new());
        for file in files {
            let path = std::path::Path::new(&root).join("Meshes").join(file);
            let scene = read_scene(&std::fs::read(&path).unwrap(), "").unwrap();
            let found: Vec<_> = scene.nodes.iter().filter(|n| is_constraint(n)).collect();
            if found.is_empty() || scene.nodes.iter().any(|n| prop(&n.props, "constraints").is_some()) {
                failures.push(format!("{file}: {} constraints imported, warnings {:?}", found.len(), scene.warnings));
            }
            helpers += found.len();
            kinds.extend(found.iter().filter_map(|n| prop(&n.props, crate::nif_collision::CONSTRAINT_PROP).map(str::to_string)));
            if let Err(e) = compare(&path) {
                failures.push(format!("{file}: {e}"));
            }
        }
        eprintln!("{} files, {helpers} constraints, kinds {kinds:?}", files.len());
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert_eq!(kinds.len(), 6, "{kinds:?}");
    }

    #[test]
    fn vanilla_skinned_nifs_round_trip() {
        round_trip_corpus(
            &["Armor/combatarmor", "Armor/raider02", "Armor/synth", "Armor/powerarmor", "Clothes/Bathrobe", "Clothes/BaseballUniform", "Armor/leather", "Armor/metal", "Actors/Character/CharacterAssets"],
            12,
        );
    }
}
