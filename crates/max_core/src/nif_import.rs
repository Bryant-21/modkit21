//! Bethesda NIF -> flat scene for the native Max importer (FO4 here, the older games through `nif_legacy`), read
//! straight from the NIF blocks. Node hierarchy with local transforms, mesh buffers, materials, and the NIF facts
//! export needs back (block type, flags, extra data) as `key=value` user properties.

use std::collections::{HashMap, HashSet};

use nif_core_native::model::{NifBlock, NifFile, NifValue};

use crate::nif_legacy::Game;
use crate::xform::{self, Tm};

/// Root prop naming the source game of a non-FO4 NIF (export still writes FO4 format).
pub(crate) const GAME_PROP: &str = "nif_game";

pub(crate) fn number(value: Option<&NifValue>, fallback: f64) -> f64 {
    match value {
        Some(NifValue::Float(v)) => *v,
        Some(v @ (NifValue::UInt(_) | NifValue::Int(_) | NifValue::Ref(_))) => v.as_i64() as f64,
        Some(NifValue::Bool(b)) => f64::from(u8::from(*b)),
        _ => fallback,
    }
}

pub(crate) fn member<'a>(value: &'a NifValue, name: &str) -> Option<&'a NifValue> {
    if let NifValue::Struct(fields) = value { fields.get(name) } else { None }
}

pub(crate) fn array(value: Option<&NifValue>) -> &[NifValue] {
    if let Some(NifValue::Array(v)) = value { v } else { &[] }
}

pub(crate) fn point(value: Option<&NifValue>) -> [f64; 3] {
    match value {
        Some(NifValue::Vec3(v)) => v.map(f64::from),
        Some(value) => ["x", "y", "z"].map(|key| number(member(value, key), 0.0)),
        None => [0.0; 3],
    }
}

pub(crate) fn text<'a>(block: &'a NifBlock, field: &str) -> &'a str {
    text_of(block.get_field(field))
}

fn text_of(value: Option<&NifValue>) -> &str {
    match value {
        Some(NifValue::String(s) | NifValue::Char(s)) => s,
        _ => "",
    }
}

pub(crate) fn link(value: Option<&NifValue>) -> Option<usize> {
    value.map(NifValue::as_i64).filter(|i| *i >= 0).map(|i| i as usize)
}

/// Block transform in Max row layout. NIF rotation is column-vector (`p' = R p`), so Max rows are
/// R's columns (same reading as the item-icon renderer).
pub(crate) fn local_tm(block: &NifBlock) -> Tm {
    tm_of(|field| block.get_field(field))
}

pub(crate) fn tm_of<'a>(get: impl Fn(&str) -> Option<&'a NifValue>) -> Tm {
    let scale = match number(get("Scale"), 1.0) {
        0.0 => 1.0,
        s => s,
    };
    let mut tm = xform::IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            let value = match get("Rotation") {
                Some(NifValue::Matrix33(m)) => f64::from(m[c][r]),
                Some(value) => number(member(value, &format!("m{}{}", r + 1, c + 1)), f64::from(r == c)),
                None => f64::from(r == c),
            };
            tm[r][c] = value * scale;
        }
    }
    tm[3] = point(get("Translation"));
    tm
}

#[derive(Default, Clone)]
pub struct MeshData {
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Max convention (V flipped).
    pub uvs: Vec<[f32; 2]>,
    /// RGBA 0..1; empty when the shape has no vertex colours.
    pub colors: Vec<[f32; 4]>,
    pub triangles: Vec<[u32; 3]>,
    pub skin: Option<Skin>,
    /// Per triangle, its segment part (an index into the node's `segment_parts` prop); empty when
    /// the shape has no segments.
    pub triangle_parts: Vec<u32>,
}

#[derive(Default, Clone)]
pub struct Skin {
    pub bones: Vec<usize>,
    /// Each bone's bind transform in shape space (the inverse of BSSkin::BoneData's skin-to-bone).
    pub bind: Vec<Tm>,
    /// Per vertex, four (bone slot, weight) pairs; unused slots weigh 0.
    pub indices: Vec<[u32; 4]>,
    pub weights: Vec<[f32; 4]>,
}

pub struct SceneNode {
    pub name: String,
    pub parent: Option<usize>,
    pub local: Tm,
    pub hidden: bool,
    pub mesh: Option<MeshData>,
    pub material: Option<usize>,
    pub props: Vec<(String, String)>,
}

pub struct SceneMaterial {
    pub name: String,
    /// Data-relative diffuse texture (`textures/...`), empty when unknown.
    pub diffuse: String,
    pub normal: String,
    pub alpha_blend: bool,
    pub alpha_test: bool,
    pub two_sided: bool,
    /// The BGSM/BGEM field list (read from the material file, or mapped from the inline shader).
    pub fields: Option<crate::material::Material>,
    /// The NIF's own shader blocks when no material file is named.
    pub inline: Option<crate::inline_material::Inline>,
}

impl SceneMaterial {
    pub fn named(name: String) -> Self {
        Self { name, diffuse: String::new(), normal: String::new(), alpha_blend: false, alpha_test: false, two_sided: false, fields: None, inline: None }
    }

    pub fn fill_from_fields(&mut self) {
        let Some(fields) = &self.fields else { return };
        let get = |attr: &str| crate::material::schema(fields.effect).iter().position(|f| f.attr == attr).map(|i| &fields.values[i]);
        let text = |attr: &str| get(attr).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        self.diffuse = text(if fields.effect { "BaseTexture" } else { "DiffuseTexture" });
        self.normal = text("NormalTexture");
        self.alpha_blend = get("alpha_blend_mode0").and_then(|v| v.as_u64()).unwrap_or(0) != 0;
        self.alpha_test = get("alpha_test").and_then(|v| v.as_bool()).unwrap_or(false);
        self.two_sided = get("two_sided").and_then(|v| v.as_bool()).unwrap_or(false);
        normalize_textures(self);
    }
}

pub struct Scene {
    pub nodes: Vec<SceneNode>,
    pub materials: Vec<SceneMaterial>,
    pub warnings: Vec<String>,
    pub sequences: Vec<crate::nif_anim::Sequence>,
    pub lone: Vec<crate::nif_tracks::LoneTrack>,
}

const SHAPE_TYPES: [&str; 5] = ["BSTriShape", "BSSubIndexTriShape", "BSMeshLODTriShape", "BSDynamicTriShape", "BSLODTriShape"];

fn color(value: Option<&NifValue>) -> Option<[f32; 4]> {
    let rgba = match value? {
        NifValue::Color4(c) => *c,
        v @ NifValue::Struct(_) => ["r", "g", "b", "a"].map(|k| number(member(v, k), 255.0) as f32),
        _ => return None,
    };
    let byte_range = rgba.iter().any(|c| *c > 1.0);
    Some(if byte_range { rgba.map(|c| c / 255.0) } else { rgba })
}

fn mesh_data(block: &NifBlock) -> Option<MeshData> {
    let vertex_data = array(block.get_field("Vertex Data"));
    // BSDynamicTriShape (facegen heads) keeps its live positions in a separate array.
    let dynamic = array(block.get_field("Vertices"));
    let count = vertex_data.len();
    let triangles: Vec<[u32; 3]> = array(block.get_field("Triangles"))
        .iter()
        .map(|t| ["v1", "v2", "v3"].map(|k| number(member(t, k), 0.0) as u32))
        .filter(|t| t.iter().all(|&i| (i as usize) < count))
        .collect();
    if count == 0 || triangles.is_empty() {
        return None;
    }
    let f3 = |v: [f64; 3]| v.map(|c| c as f32);
    let vertices = if dynamic.len() == count {
        dynamic.iter().map(|v| f3(point(Some(v)))).collect()
    } else {
        vertex_data.iter().map(|v| f3(point(member(v, "Vertex")))).collect()
    };
    let colors: Vec<[f32; 4]> = vertex_data.iter().filter_map(|v| color(member(v, "Vertex Colors"))).collect();
    Some(MeshData {
        vertices,
        normals: vertex_data.iter().map(|v| f3(point(member(v, "Normal")))).collect(),
        uvs: vertex_data
            .iter()
            // NaN halves read back as their raw bits (Int); a few vanilla shapes have them, they become 0.
            .map(|v| member(v, "UV").map_or([0.0, 0.0], |uv| ["u", "v"].map(|k| if let Some(NifValue::Int(_)) = member(uv, k) { 0.0 } else { number(member(uv, k), 0.0) as f32 })))
            .map(|[u, v]| [u, 1.0 - v])
            .collect(),
        colors: if colors.len() == count { colors } else { Vec::new() },
        triangles,
        skin: None,
        triangle_parts: Vec::new(),
    })
}

fn extra_data_props(nif: &NifFile, block: &NifBlock, props: &mut Vec<(String, String)>) {
    for extra in array(block.get_field("Extra Data List")).iter().filter_map(|v| link(Some(v))) {
        let Some(data) = nif.get_block(extra) else { continue };
        let name = text(data, "Name");
        let value = match data.type_name.as_str() {
            "BSXFlags" | "NiIntegerExtraData" => format!("{}", number(data.get_field("Integer Data"), 0.0) as i64),
            "NiStringExtraData" => text(data, "String Data").to_string(),
            "NiFloatExtraData" => format!("{}", number(data.get_field("Float Data"), 0.0)),
            "BSBehaviorGraphExtraData" => {
                format!("{};{}", text(data, "Behaviour Graph File"), number(data.get_field("Controls Base Skeleton"), 0.0) as i64)
            }
            "BSConnectPoint::Children" => {
                let names: Vec<&str> = array(data.get_field("Point Name")).iter().map(|v| text_of(Some(v))).collect();
                format!("{};skinned={}", names.join(","), number(data.get_field("Skinned"), 0.0) as i64)
            }
            // The points themselves become `P-*` helper nodes (see `connect_points`).
            "BSConnectPoint::Parents" => array(data.get_field("Connect Points")).iter().map(|p| text_of(member(p, "Name"))).collect::<Vec<_>>().join(","),
            // Its positions are helper nodes (`nif_nodes`), which export writes back.
            "BSFurnitureMarkerNode" => continue,
            _ => crate::nif_extra::encode(data),
        };
        props.push((format!("extra:{}:{name}", data.type_name), value));
    }
}

fn normalize_textures(material: &mut SceneMaterial) {
    for texture in [&mut material.diffuse, &mut material.normal] {
        // BGSM strings keep their NUL terminator.
        let lower = texture.trim_end_matches('\0').to_lowercase().replace('\\', "/");
        *texture = if lower.is_empty() || lower.starts_with("textures/") { lower } else { format!("textures/{lower}") };
    }
}

/// The `.bgsm`/`.bgem` named by `material.name` into `fields` (plus textures and alpha/two-sided);
/// false when the name is no material file or it can't be read (missing files become warnings).
pub(crate) fn fill_from_material_file(material: &mut SceneMaterial, data_dir: &str, warnings: &mut Vec<String>) -> bool {
    let Some(relative) = crate::material::material_relative(&material.name) else { return false };
    let bytes = match crate::read_game_file(data_dir, &relative) {
        Ok(bytes) => bytes,
        Err(e) => {
            warnings.push(format!("material not found: {e}"));
            return false;
        }
    };
    let Ok(fields) = crate::material::Material::read(&bytes) else { return false };
    material.fields = Some(fields);
    material.fill_from_fields();
    true
}

struct Reader<'a> {
    nif: &'a NifFile,
    game: Game,
    data_dir: &'a str,
    scene: Scene,
    visited: HashSet<usize>,
    material_index: HashMap<String, usize>,
    skipped: HashMap<String, usize>,
    collision: crate::nif_collision::Cache,
    node_of_block: HashMap<usize, usize>,
    /// (scene node, skinned shape block), resolved once every bone node exists.
    skins: Vec<(usize, usize)>,
}

impl Reader<'_> {
    fn material(&mut self, shape: &NifBlock, shader_id: usize, alpha_id: Option<usize>) -> Option<usize> {
        let shader = self.nif.get_block(shader_id)?;
        let name = text(shader, "Name").to_string();
        let key = format!("{name}|{shader_id}");
        if let Some(&index) = self.material_index.get(&key).or_else(|| self.material_index.get(&name).filter(|_| !name.is_empty())) {
            return Some(index);
        }
        // FO3/FNV shaders become an FO4 lighting block on export; the stand-in name says "unnamed".
        let stand_in = if self.game == Game::Fo3Fnv { "BSLightingShaderProperty" } else { shader.type_name.as_str() };
        let mut material = SceneMaterial::named(if name.is_empty() { stand_in.to_string() } else { name.clone() });
        if !fill_from_material_file(&mut material, self.data_dir, &mut self.scene.warnings) {
            let inline = if self.game == Game::Fo4 { crate::inline_material::read(self.nif, shader_id, alpha_id) } else { crate::nif_legacy::inline(self.nif, self.game, shape, shader_id, alpha_id) };
            material.fields = inline.as_ref().map(crate::inline_material::to_material);
            material.inline = inline;
            material.fill_from_fields();
        }
        let index = self.scene.materials.len();
        self.scene.materials.push(material);
        self.material_index.insert(key, index);
        if !name.is_empty() {
            self.material_index.insert(name, index);
        }
        Some(index)
    }

    fn visit(&mut self, id: usize, parent: Option<usize>) {
        if !self.visited.insert(id) {
            return;
        }
        let Some(block) = self.nif.get_block(id) else { return };
        let is_shape = SHAPE_TYPES.contains(&block.type_name.as_str()) || crate::nif_particles::SYSTEM_TYPES.contains(&block.type_name.as_str()) || nif_core_native::operations::shape_geometry::is_tri_based(&block.type_name);
        let has_children = block.get_field("Children").is_some();
        if !is_shape && !has_children && !crate::nif_nodes::is_leaf(&block.type_name) {
            *self.skipped.entry(block.type_name.clone()).or_default() += 1;
            return;
        }
        let flags = number(block.get_field("Flags"), 0.0) as u64;
        let mut props = vec![("nif_type".to_string(), block.type_name.clone()), ("nif_flags".to_string(), flags.to_string())];
        extra_data_props(self.nif, block, &mut props);
        crate::nif_nodes::read_fields(block, &mut props);
        let mut proxies = Vec::new();
        if let Some(object) = link(block.get_field("Collision Object")) {
            match crate::nif_collision::read_proxies(self.nif, object, self.game, &mut self.collision) {
                Ok(found) => proxies = found,
                Err(e) => {
                    let name = text(block, "Name");
                    props.push(("collision".into(), "present (not imported yet)".into()));
                    self.scene.warnings.push(format!("{name}: collision not imported: {e}"));
                }
            }
        }
        let mut node = SceneNode {
            name: text(block, "Name").to_string(),
            parent,
            local: local_tm(block),
            hidden: flags & 1 != 0,
            mesh: None,
            material: None,
            props,
        };
        if is_shape {
            node.mesh = if self.game.has_fo4_layout() { mesh_data(block) } else { crate::nif_legacy::mesh_data(self.nif, block) };
            if crate::nif_legacy::has_skin(block) {
                self.skins.push((self.scene.nodes.len(), id));
            }
            let (shader, alpha) = if self.game.has_fo4_layout() { (link(block.get_field("Shader Property")), link(block.get_field("Alpha Property"))) } else { crate::nif_legacy::shape_properties(self.nif, block) };
            if let Some(shader) = shader {
                node.material = self.material(block, shader, alpha);
                if let Some(block) = self.nif.get_block(shader) {
                    node.props.push(("shader".into(), block.type_name.clone()));
                    let flags = ["Shader Flags 1:FO4", "Shader Flags 2:FO4"].map(|f| number(block.get_field(f), -1.0) as i64);
                    if flags.iter().all(|f| *f >= 0) {
                        node.props.push(("shader_flags".into(), format!("{},{}", flags[0], flags[1])));
                    }
                    if let Some(kind) = block.get_field("Shader Type") {
                        node.props.push(("shader_type".into(), (number(Some(kind), 0.0) as u64).to_string()));
                    }
                }
            }
            // Vertex attribute 0x400 = full-precision (float) positions instead of half floats.
            if (number(block.get_field("Vertex Desc"), 0.0) as u64 >> 44) & 0x400 != 0 {
                node.props.push(("full_precision".into(), "1".into()));
            }
            if block.get_field("LOD0 Size").is_some() {
                let sizes = ["LOD0 Size", "LOD1 Size", "LOD2 Size"].map(|f| (number(block.get_field(f), 0.0) as u64).to_string());
                node.props.push(("lod_sizes".into(), sizes.join(",")));
            }
            if block.type_name == "BSSubIndexTriShape" {
                let triangles = number(block.get_field("Num Triangles"), 0.0) as usize;
                match read_segments(block, triangles) {
                    Ok((parts, ssf, triangle_parts)) if node.mesh.as_ref().is_some_and(|m| m.triangles.len() == triangles) => {
                        node.props.push((SEGMENT_PARTS.into(), parts));
                        if !ssf.is_empty() {
                            node.props.push((SEGMENT_SSF.into(), ssf));
                        }
                        node.mesh.as_mut().expect("checked").triangle_parts = triangle_parts;
                    }
                    Ok(_) => self.scene.warnings.push(format!("{}: segments not imported: some triangles were unreadable", node.name)),
                    Err(e) => self.scene.warnings.push(format!("{}: segments not imported: {e}", node.name)),
                }
            }
        }
        crate::nif_extra::node_props(self.nif, block, node.mesh.is_some(), &mut node.props);
        let index = self.scene.nodes.len();
        self.node_of_block.insert(id, index);
        let name = node.name.clone();
        self.scene.nodes.push(node);
        let count = proxies.len();
        for (i, proxy) in proxies.into_iter().enumerate() {
            self.scene.nodes.push(SceneNode {
                name: if count == 1 { format!("{name}:Collision") } else { format!("{name}:Collision{i}") },
                parent: Some(index),
                local: proxy.local,
                hidden: false,
                mesh: (!proxy.mesh.vertices.is_empty()).then_some(proxy.mesh),
                material: None,
                props: proxy.props,
            });
        }
        for child in array(block.get_field("Children")).iter().filter_map(|c| link(Some(c))) {
            self.visit(child, Some(index));
        }
    }
}

/// Node prop listing a BSSubIndexTriShape's parts in Per Segment Data order, `;`-separated: each
/// segment, then its sub-segments marked `>`. A part is `user index,bone id[,cut offset...]`.
pub(crate) const SEGMENT_PARTS: &str = "segment_parts";
pub(crate) const SEGMENT_SSF: &str = "segment_ssf";

fn read_segments(block: &NifBlock, triangle_count: usize) -> Result<(String, String, Vec<u32>), String> {
    let shared = block.get_field("Segment Data");
    let per = shared.map_or(&[][..], |s| array(member(s, "Per Segment Data")));
    let starts = shared.map_or(&[][..], |s| array(member(s, "Segment Starts")));
    // Without sub-segments FO4 stores no shared data; a segment's user index is then its own index.
    let part = |p: usize, segment: usize| match per.get(p) {
        Some(e) => {
            let mut text = format!("{},{}", number(member(e, "User Index"), 0.0) as u64, number(member(e, "Bone ID"), 0.0) as u64);
            for cut in array(member(e, "Cut Offsets")) {
                text += &format!(",{}", number(Some(cut), 0.0) as f32);
            }
            text
        }
        None => format!("{segment},{}", u32::MAX),
    };
    let mut parts = Vec::new();
    let mut triangle_parts = vec![u32::MAX; triangle_count];
    let mut assign = |range: &NifValue, part: usize| -> Result<(), String> {
        let start = number(member(range, "Start Index"), 0.0) as usize / 3;
        let count = number(member(range, "Num Primitives"), 0.0) as usize;
        triangle_parts.get_mut(start..start + count).ok_or("a segment runs past the triangles")?.fill(part as u32);
        Ok(())
    };
    for (i, segment) in array(block.get_field("Segment")).iter().enumerate() {
        let p = parts.len();
        if !starts.is_empty() && starts.get(i).map(|s| number(Some(s), -1.0) as i64) != Some(p as i64) {
            return Err("segment starts are not each segment followed by its sub-segments".into());
        }
        parts.push(part(p, i));
        assign(segment, p)?;
        for sub in array(member(segment, "Sub Segment")) {
            let q = parts.len();
            parts.push(format!(">{}", part(q, i)));
            assign(sub, q)?;
        }
    }
    if !per.is_empty() && per.len() != parts.len() {
        return Err(format!("{} per-segment entries for {} parts", per.len(), parts.len()));
    }
    if triangle_parts.contains(&u32::MAX) {
        return Err("some triangles are in no segment".into());
    }
    let ssf = shared.map_or("", |s| text_of(member(s, "SSF File"))).to_string();
    Ok((parts.join(";"), ssf, triangle_parts))
}

fn read_skin(nif: &NifFile, shape: &NifBlock, node_of_block: &HashMap<usize, usize>) -> Result<Skin, String> {
    let instance = link(shape.get_field("Skin")).and_then(|s| nif.get_block(s)).ok_or("missing skin block")?;
    if instance.type_name != "BSSkin::Instance" {
        return Err(format!("{} is not a FO4 skin", instance.type_name));
    }
    let bones = array(instance.get_field("Bones"))
        .iter()
        .map(|b| link(Some(b)).and_then(|b| node_of_block.get(&b).copied()))
        .collect::<Option<Vec<usize>>>()
        .ok_or("a bone is not a node in this file")?;
    let entries = link(instance.get_field("Data")).and_then(|d| nif.get_block(d)).map_or(&[][..], |d| array(d.get_field("Bone List")));
    if entries.len() != bones.len() {
        return Err(format!("{} bones but {} bone-data entries", bones.len(), entries.len()));
    }
    let (mut indices, mut weights) = (Vec::new(), Vec::new());
    for vertex in array(shape.get_field("Vertex Data")) {
        let (i, w) = (array(member(vertex, "Bone Indices")), array(member(vertex, "Bone Weights")));
        let slot: [u32; 4] = std::array::from_fn(|k| i.get(k).map_or(0, |x| number(Some(x), 0.0) as u32));
        let weight: [f32; 4] = std::array::from_fn(|k| w.get(k).map_or(0.0, |x| number(Some(x), 0.0) as f32));
        if (0..4).any(|k| weight[k] > 0.0 && slot[k] as usize >= bones.len()) {
            return Err("a vertex weight names a bone past the bone list".into());
        }
        indices.push(slot);
        weights.push(weight);
    }
    Ok(Skin { bind: entries.iter().map(|e| xform::inverse(&tm_of(|f| member(e, f)))).collect(), bones, indices, weights })
}

/// Reads each skinned shape's skin, then moves its bones to their bind pose so the mesh shows at
/// rest: vanilla armor keeps its bone nodes elsewhere (in game the actor's skeleton drives it).
fn resolve_skins(nif: &NifFile, reader: &mut Reader) {
    for (node, shape) in std::mem::take(&mut reader.skins) {
        let Some(block) = nif.get_block(shape) else { continue };
        if reader.game.has_fo4_layout() {
            match read_skin(nif, block, &reader.node_of_block) {
                Ok(skin) => {
                    if let Some(mesh) = reader.scene.nodes[node].mesh.as_mut().filter(|m| m.vertices.len() == skin.weights.len()) {
                        mesh.skin = Some(skin);
                    }
                }
                Err(e) => reader.scene.warnings.push(format!("{}: skin not imported: {e}", reader.scene.nodes[node].name)),
            }
            continue;
        }
        // Older files can skin to bones the node tree doesn't reach.
        for bone in crate::nif_legacy::skin_bone_blocks(nif, block) {
            if !reader.node_of_block.contains_key(&bone) {
                reader.visited.remove(&bone);
                reader.visit(bone, Some(0));
            }
        }
        // The game places a skinned shape by the skin data alone; the file's node transform can
        // disagree, and bones (where the file has them right) then match the skin data's place.
        if let Some(overall) = crate::nif_legacy::skin_overall(nif, block) {
            let to_world = |nodes: &[SceneNode], mut at: Option<usize>| {
                let mut world = xform::IDENTITY;
                while let Some(i) = at {
                    world = xform::mul(&world, &nodes[i].local);
                    at = nodes[i].parent;
                }
                world
            };
            let shape_world = xform::mul(&reader.scene.nodes[node].local, &to_world(&reader.scene.nodes, reader.scene.nodes[node].parent));
            let pair = xform::mul(&shape_world, &overall);
            if (0..4).any(|r| (0..3).any(|c| (pair[r][c] - xform::IDENTITY[r][c]).abs() > 1e-3)) {
                let parent_world = to_world(&reader.scene.nodes, reader.scene.nodes[node].parent);
                reader.scene.nodes[node].local = xform::mul(&xform::inverse(&overall), &xform::inverse(&parent_world));
            }
        }
        let Some(mesh) = reader.scene.nodes[node].mesh.as_ref() else { continue };
        match crate::nif_legacy::read_skin(nif, block, mesh, &reader.node_of_block) {
            Ok((skin, parts)) => {
                let target = &mut reader.scene.nodes[node];
                if let Some((text, triangle_parts)) = parts {
                    target.props.push((SEGMENT_PARTS.into(), text));
                    target.mesh.as_mut().expect("checked").triangle_parts = triangle_parts;
                }
                target.mesh.as_mut().expect("checked").skin = Some(skin);
            }
            Err(e) => reader.scene.warnings.push(format!("{}: skin not imported: {e}", reader.scene.nodes[node].name)),
        }
    }
    let nodes = &mut reader.scene.nodes;
    let mut moved = HashSet::new();
    // A moved bone can carry another skinned shape, whose binds then ask for new targets (vanilla
    // Liberty Prime, CG nuke trees); settling here is what makes a re-import land on the same pose.
    for _ in 0..8 {
        let mut world: Vec<Tm> = Vec::with_capacity(nodes.len());
        for node in nodes.iter() {
            world.push(node.parent.map_or(node.local, |p| xform::mul(&node.local, &world[p])));
        }
        let mut target: Vec<Option<Tm>> = vec![None; nodes.len()];
        for (index, node) in nodes.iter().enumerate() {
            let Some(skin) = node.mesh.as_ref().and_then(|m| m.skin.as_ref()) else { continue };
            let ancestors: Vec<usize> = std::iter::successors(node.parent, |&p| nodes[p].parent).collect();
            for (&bone, bind) in skin.bones.iter().zip(&skin.bind) {
                // Moving a bone above its own shape moves the shape too, so no pose satisfies the bind
                // (Liberty Prime's PROJECTILE); it stays put, else every re-import moves it again.
                if ancestors.contains(&bone) {
                    continue;
                }
                target[bone].get_or_insert_with(|| xform::mul(bind, &world[index]));
            }
        }
        let mut changed = false;
        let mut new_world = world.clone();
        for i in 0..nodes.len() {
            let parent = nodes[i].parent;
            new_world[i] = match (target[i], parent) {
                (Some(t), _) => t,
                (None, Some(p)) => xform::mul(&nodes[i].local, &new_world[p]),
                (None, None) => world[i],
            };
            if let Some(t) = target[i] {
                if (0..4).any(|r| (0..3).any(|c| (t[r][c] - world[i][r][c]).abs() > 1e-4)) {
                    moved.insert(i);
                    changed = true;
                }
                nodes[i].local = parent.map_or(t, |p| xform::mul(&t, &xform::inverse(&new_world[p])));
            }
        }
        if !changed {
            break;
        }
    }
    let moved = moved.len();
    if moved > 0 {
        reader.scene.warnings.push(format!("{moved} bone(s) moved to their skin bind pose"));
    }
}

/// The root's `BSConnectPoint::Parents` points as `P-*` nodes under their parent node, so mods
/// (whose root carries the matching `C-*` child point) can attach to them and export can rebuild them.
fn connect_points(nif: &NifFile, scene: &mut Scene) {
    let Some(root) = nif.get_block(0) else { return };
    let parents = array(root.get_field("Extra Data List"))
        .iter()
        .filter_map(|v| nif.get_block(link(Some(v))?))
        .filter(|b| b.type_name == "BSConnectPoint::Parents");
    for block in parents {
        for cp in array(block.get_field("Connect Points")) {
            let parent_name = text_of(member(cp, "Parent"));
            let parent = scene.nodes.iter().position(|n| n.name.eq_ignore_ascii_case(parent_name)).unwrap_or(0);
            let rotation = member(cp, "Rotation");
            let q = [("x", 0.0), ("y", 0.0), ("z", 0.0), ("w", 1.0)].map(|(k, d)| number(rotation.and_then(|r| member(r, k)), d) as f32);
            let s = number(member(cp, "Scale"), 1.0) as f32;
            let pose = havok_native::animation::parsers::BonePose {
                t: point(member(cp, "Translation")).map(|c| c as f32),
                q,
                s: [s; 3],
            };
            scene.nodes.push(SceneNode {
                name: text_of(member(cp, "Name")).to_string(),
                parent: Some(parent),
                local: xform::from_pose(&pose),
                hidden: false,
                mesh: None,
                material: None,
                props: vec![("nif_type".into(), "BSConnectPoint::Parents".into()), ("connect_parent".into(), parent_name.to_string())],
            });
        }
    }
}

fn refs_in(value: &NifValue, out: &mut Vec<usize>) {
    match value {
        NifValue::Ref(i) if *i >= 0 => out.push(*i as usize),
        NifValue::Array(items) => items.iter().for_each(|v| refs_in(v, out)),
        NifValue::Struct(fields) => fields.values().for_each(|v| refs_in(v, out)),
        _ => {}
    }
}

fn tree_line(nif: &NifFile, id: usize, depth: usize, seen: &mut HashSet<usize>, out: &mut String) {
    let Some(block) = nif.get_block(id).filter(|_| seen.insert(id)) else { return };
    let mut line = format!("{}{}", "  ".repeat(depth), block.type_name);
    let name = text(block, "Name");
    if !name.is_empty() {
        line += &format!(" \"{name}\"");
    }
    for field in ["Integer Data", "String Data", "Float Data", "Num Vertices", "Num Triangles"] {
        match block.get_field(field) {
            Some(NifValue::String(s)) => line += &format!("  {field}: {s}"),
            Some(v @ (NifValue::UInt(_) | NifValue::Int(_) | NifValue::Float(_))) => line += &format!("  {field}: {}", number(Some(v), 0.0)),
            _ => {}
        }
    }
    out.push_str(&line);
    out.push('\n');
    let mut children = Vec::new();
    block.fields.values().for_each(|v| refs_in(v, &mut children));
    for child in children {
        tree_line(nif, child, depth + 1, seen, out);
    }
}

/// The NIF's blocks as an indented tree from the root, each block once under the first block that
/// references it (so back-pointers add nothing); blocks nothing reaches are listed at the end.
pub fn tree(bytes: &[u8]) -> Result<String, String> {
    let nif = NifFile::from_bytes(bytes, None).map_err(|e| e.to_string())?;
    let (mut seen, mut out) = (HashSet::new(), String::new());
    tree_line(&nif, 0, 0, &mut seen, &mut out);
    for id in 0..nif.blocks.len() {
        if !seen.contains(&id) {
            out.push_str("(not referenced from the root)\n");
            tree_line(&nif, id, 1, &mut seen, &mut out);
        }
    }
    Ok(out)
}

pub fn read_scene(bytes: &[u8], data_dir: &str) -> Result<Scene, String> {
    let nif = NifFile::from_bytes(bytes, None).map_err(|e| e.to_string())?;
    let game = Game::of(&nif);
    let mut reader = Reader {
        nif: &nif,
        game,
        data_dir,
        scene: Scene { nodes: Vec::new(), materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() },
        visited: HashSet::new(),
        material_index: HashMap::new(),
        skipped: HashMap::new(),
        collision: Default::default(),
        node_of_block: HashMap::new(),
        skins: Vec::new(),
    };
    reader.visit(0, None);
    if reader.scene.nodes.is_empty() {
        return Err("block 0 is not a node or shape".into());
    }
    if let Some(id) = game.id() {
        reader.scene.nodes[0].props.push((GAME_PROP.into(), id.into()));
    }
    resolve_skins(&nif, &mut reader);
    crate::nif_collision::read_constraint_helpers(&nif, &reader.node_of_block, &reader.collision, &mut reader.scene);
    connect_points(&nif, &mut reader.scene);
    crate::nif_nodes::read_helpers(&nif, &reader.node_of_block, &mut reader.scene);
    crate::nif_anim::read_sequences(&nif, &mut reader.scene);
    crate::nif_controllers::read(&nif, &reader.node_of_block, &mut reader.scene);
    crate::nif_cloth::import(&mut reader.scene);
    let mut skipped: Vec<_> = reader.skipped.into_iter().collect();
    skipped.sort();
    for (kind, count) in skipped {
        reader.scene.warnings.push(format!("{count} {kind} block(s) not imported yet"));
    }
    Ok(reader.scene)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nif_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                nif_files(&path, out);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif")) {
                out.push(path);
            }
        }
    }

    #[test]
    fn vanilla_nifs_read_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_default();
        let meshes = std::path::Path::new(&root).join("Meshes");
        if !meshes.is_dir() {
            return;
        }
        let mut files = Vec::new();
        for top in ["Weapons", "Armor", "Actors", "Architecture", "SetDressing", "Clutter", "Interiors", "Landscape"] {
            nif_files(&meshes.join(top), &mut files);
        }
        files.sort();
        let step = (files.len() / 400).max(1);
        let (mut read, mut meshes_seen, mut failed) = (0, 0, Vec::new());
        for path in files.iter().step_by(step) {
            match read_scene(&std::fs::read(path).unwrap(), "") {
                Ok(scene) => {
                    read += 1;
                    meshes_seen += scene.nodes.iter().filter(|n| n.mesh.is_some()).count();
                }
                Err(e) => failed.push(format!("{}: {e}", path.display())),
            }
        }
        eprintln!("read {read} NIFs ({meshes_seen} meshes), failed {}: {:?}", failed.len(), failed.iter().take(5).collect::<Vec<_>>());
        assert!(failed.len() * 50 <= read, "too many failures");
    }

    #[test]
    fn armor_skin_reads_and_bones_sit_at_bind_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_default();
        let nif = format!("{root}/Meshes/Armor/combatarmor/f_arm_heavy_l.nif");
        if !std::path::Path::new(&nif).exists() {
            return;
        }
        let scene = read_scene(&std::fs::read(&nif).unwrap(), "").unwrap();
        let shape = scene.nodes.iter().position(|n| n.name == "F_Arm_Heavy_L:0").unwrap();
        let skin = scene.nodes[shape].mesh.as_ref().unwrap().skin.as_ref().expect("skin");
        assert_eq!(skin.bones.len(), 12);
        assert_eq!(scene.nodes[skin.bones[1]].name, "LArm_ForeArm1");
        assert_eq!(skin.indices[0], [10, 11, 9, 0]);
        assert!((skin.weights[0][0] - 0.567_382_8).abs() < 1e-6, "{:?}", skin.weights[0]);
        let to_bone = xform::inverse(&skin.bind[1]);
        assert!((to_bone[3][0] - -29.932_575).abs() < 1e-3 && (to_bone[3][1] - 23.331_417).abs() < 1e-3, "{to_bone:?}");
        let bone = &scene.nodes[skin.bones[1]];
        assert!((0..4).all(|r| (0..3).all(|c| (bone.local[r][c] - skin.bind[1][r][c]).abs() < 1e-6)), "{:?}", bone.local);
        assert!(scene.warnings.iter().any(|w| w.contains("moved to their skin bind pose")), "{:?}", scene.warnings);
    }

    #[test]
    fn pistol_scene_keeps_hierarchy_meshes_and_materials_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_default();
        let nif = format!("{root}/Meshes/Weapons/44/44.nif");
        if !std::path::Path::new(&nif).exists() {
            return;
        }
        let listing = tree(&std::fs::read(&nif).unwrap()).unwrap();
        let blocks = NifFile::from_bytes(&std::fs::read(&nif).unwrap(), None).unwrap().blocks.len();
        assert_eq!(listing.lines().filter(|l| !l.starts_with('(')).count(), blocks, "{listing}");
        assert!(!listing.starts_with(' ') && listing.contains("\n  BSXFlags \"BSX\"  Integer Data: "), "{listing}");
        let started = std::time::Instant::now();
        let scene = read_scene(&std::fs::read(&nif).unwrap(), &root).unwrap();
        eprintln!("{} nodes, {} materials in {:?}; warnings {:?}", scene.nodes.len(), scene.materials.len(), started.elapsed(), scene.warnings);
        let cylinder = scene.nodes.iter().find(|n| n.name == "44MagnumCylinder:0").unwrap();
        assert_eq!(scene.nodes[cylinder.parent.unwrap()].name, "WeaponMagazineChild1");
        let mesh = cylinder.mesh.as_ref().unwrap();
        assert_eq!((mesh.vertices.len(), mesh.triangles.len()), (741, 878));
        assert_eq!(mesh.normals.len(), mesh.vertices.len());
        let material = &scene.materials[cylinder.material.unwrap()];
        assert!(material.name.to_lowercase().ends_with("44.bgsm"), "{}", material.name);
        assert!(scene.nodes[0].props.iter().any(|(k, _)| k.starts_with("extra:BSXFlags")), "{:?}", scene.nodes[0].props);
        assert!(scene.nodes[0].props.iter().any(|(k, v)| k.starts_with("extra:BSConnectPoint::Children") && v == "C-Receiver;skinned=0"));
        let grip = scene.nodes.iter().find(|n| n.name == "P-Grip").expect("P-Grip connect point");
        assert_eq!(scene.nodes[grip.parent.unwrap()].name, "44MagnumReceiver");
        assert!((grip.local[3][2] - -4.2269).abs() < 1e-3, "{:?}", grip.local);
    }
}
