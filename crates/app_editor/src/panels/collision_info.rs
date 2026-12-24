//! Collision summaries for the scene tree: label suffix and tooltip lines per Havok block, plus bhkPhysicsSystem virtual rows.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{LazyLock, Mutex};

use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{field, num};
use nif_core::operations::collision_materials::{CollisionMaterial, collision_material_type_name, format_collision_material};
use nif_core::schema::SCHEMA;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HavokShapeInfo {
    pub body_id: i64,
    pub shape_index: Option<usize>,
    pub class_name: String,
    pub display_type: String,
    pub layer: Option<String>,
    pub materials: Vec<String>,
    pub material_types: Vec<String>,
    pub vertex_count: Option<i64>,
    pub triangle_count: Option<i64>,
    pub sub_shapes: Vec<HavokShapeInfo>,
}

/// One decoded preview shape: Havok preview type and mesh sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewShape {
    pub shape_type: String,
    pub vertices: usize,
    pub triangles: usize,
}

type BlobKey = (i64, usize, u64);
static SUMMARIES: LazyLock<Mutex<HashMap<BlobKey, Option<Value>>>> = LazyLock::new(Default::default);
static PREVIEWS: LazyLock<Mutex<HashMap<(BlobKey, i64), Vec<PreviewShape>>>> = LazyLock::new(Default::default);

fn blob_key(blob: &[u8], block_id: i64) -> BlobKey {
    let mut h = DefaultHasher::new();
    blob.hash(&mut h);
    (block_id, blob.len(), h.finish())
}

fn packfile_summary(blob: &[u8], block_id: i64) -> Option<Value> {
    let key = blob_key(blob, block_id);
    SUMMARIES
        .lock()
        .unwrap()
        .entry(key)
        .or_insert_with(|| {
            havok_native::api::havok_collision_summary(blob).ok().and_then(|s| serde_json::from_str(&s).ok()).or_else(|| {
                log::debug!("Failed to parse bhkPhysicsSystem packfile blob");
                None
            })
        })
        .clone()
}

fn packfile_previews(blob: &[u8], block_id: i64, body_id: i64) -> Vec<PreviewShape> {
    let key = (blob_key(blob, block_id), body_id);
    PREVIEWS
        .lock()
        .unwrap()
        .entry(key)
        .or_insert_with(|| {
            let body = usize::try_from(body_id).ok();
            match havok_native::collision::preview::extract_preview_meshes_from_blob(blob, 1.0, body) {
                Ok(meshes) => meshes.into_iter().map(|m| PreviewShape { shape_type: m.shape_type, vertices: m.vertices.len(), triangles: m.triangles.len() }).collect(),
                Err(e) => {
                    log::debug!("Failed to decode bhkPhysicsSystem preview shapes: {e}");
                    Vec::new()
                }
            }
        })
        .clone()
}

const LAYER_NAMES: [&str; 47] = [
    "UNIDENTIFIED", "STATIC", "ANIMSTATIC", "TRANSPARENT", "CLUTTER", "WEAPON", "PROJECTILE", "SPELL", "BIPED", "TREES", "PROPS", "WATER", "TRIGGER", "TERRAIN", "TRAP",
    "NONCOLLIDABLE", "CLOUD_TRAP", "GROUND", "PORTAL", "DEBRIS_SMALL", "DEBRIS_LARGE", "ACOUSTIC_SPACE", "ACTORZONE", "PROJECTILEZONE", "GASBAG", "SHELLCASING",
    "TRANSPARENT_SMALL", "INVISIBLE_WALL", "TRANSPARENT_SMALL_ANIM", "WARD", "CHARCONTROLLER", "STAIRHELPER", "DEADBIP", "BIPED_NO_CC", "AVOIDBOX", "COLLISIONBOX",
    "CAMERASPHERE", "DOORDETECTION", "CONEPROJECTILE", "CAMERAPICK", "ITEMPICK", "LINEOFSIGHT", "PATHPICK", "CUSTOMPICK1", "CUSTOMPICK2", "SPELLEXPLOSION", "DROPPINGPICK",
];
const MOTION_TYPE_NAMES: [&str; 10] = ["INVALID", "DYNAMIC", "SPHERE_INERTIA", "SPHERE_INERTIA_2", "BOX_INERTIA", "BOX_INERTIA_2", "KEYFRAMED", "FIXED", "THIN_BOX_INERTIA", "CHARACTER"];
const QUALITY_TYPE_NAMES: [&str; 10] = ["INVALID", "FIXED", "KEYFRAMED", "DEBRIS", "MOVING", "CRITICAL", "BULLET", "USER", "CHARACTER", "KEYFRAMED_REPORT"];
pub(crate) const COLL_OBJ_FLAGS: [(i64, &str); 8] =
    [(0x001, "ACTIVE"), (0x002, "NOTIFY"), (0x004, "SET_LOCAL"), (0x008, "DBD_LINEAR"), (0x010, "RESET_POS"), (0x020, "SYNC_ON_UPDATE"), (0x040, "ANIM_TARGETED"), (0x080, "USE_ABV")];

fn layer_name(id: i64) -> String {
    usize::try_from(id).ok().and_then(|i| LAYER_NAMES.get(i)).map_or_else(|| format!("LAYER_{id}"), |s| (*s).to_owned())
}

fn table_name(table: &[&str], id: i64) -> String {
    usize::try_from(id).ok().and_then(|i| table.get(i)).map_or_else(|| id.to_string(), |s| (*s).to_owned())
}

pub fn is_collision_block(type_name: &str) -> bool {
    type_name.starts_with("bhk")
}

fn as_int(value: Option<&NifValue>) -> Option<i64> {
    match value? {
        NifValue::Ref(r) => Some(i64::from(*r)),
        v @ NifValue::Struct(_) => ["value", "Value", "block_id"].iter().find_map(|k| field(v, k)).and_then(|v| as_int(Some(v))),
        v => num(v).map(|n| n as i64),
    }
}

fn json_int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

fn float(block: &NifBlock, name: &str) -> Option<f64> {
    match block.get_field(name)? {
        v @ (NifValue::Float(_) | NifValue::Int(_) | NifValue::UInt(_)) => num(v),
        _ => None,
    }
}

fn material_int(value: Option<&NifValue>) -> Option<i64> {
    match value? {
        v @ NifValue::Struct(_) => ["Material", "value", "Value"].iter().find_map(|k| field(v, k)).and_then(|v| as_int(Some(v))),
        v => as_int(Some(v)),
    }
}

fn material_label(value: Option<i64>) -> Option<String> {
    let mat = value?;
    Some(format_collision_material(Some(&CollisionMaterial::Crc(mat)), None).ok().flatten().unwrap_or_else(|| format!("0x{mat:08X} ({mat})")))
}

fn material_type_label(value: Option<i64>) -> Option<String> {
    collision_material_type_name(Some(&CollisionMaterial::Crc(value?)), None).ok().flatten()
}

fn append_material_lines(lines: &mut Vec<String>, value: Option<i64>) {
    if let Some(m) = material_label(value) {
        lines.push(format!("Material: {m}"));
    }
    if let Some(t) = material_type_label(value) {
        lines.push(format!("Material Type: {t}"));
    }
}

fn v3(value: &NifValue) -> Option<[f64; 3]> {
    match value {
        NifValue::Struct(_) => Some(["x", "y", "z"].map(|k| field(value, k).and_then(num).unwrap_or(0.0))),
        NifValue::Vec3(v) => Some(v.map(f64::from)),
        _ => None,
    }
}

fn fmt_v3(v: [f64; 3], precision: usize) -> String {
    format!("({:.p$}, {:.p$}, {:.p$})", v[0], v[1], v[2], p = precision)
}

fn layer_from_filter(filter: Option<&NifValue>) -> Option<i64> {
    let filter = filter?;
    if let NifValue::Struct(_) = filter {
        if let Some(layer) = field(filter, "Layer") {
            return as_int(Some(layer));
        }
        if let Some(combined) = field(filter, "Layer & Flags") {
            return as_int(Some(combined)).map(|v| v & 0xFF);
        }
    }
    as_int(Some(filter)).map(|v| v & 0xFF)
}

fn layer_label(layer: Option<i64>) -> Option<String> {
    layer.map(|id| format!("{} ({id})", layer_name(id)))
}

fn ref_label(value: Option<&NifValue>) -> Option<String> {
    as_int(value).filter(|r| *r >= 0).map(|r| format!("#{r}"))
}

fn shape_class_label(class: Option<&str>) -> Option<String> {
    Some(
        match class? {
            "hknpCompressedMeshShape" => "compressed mesh",
            "hknpConvexPolytopeShape" => "convex polytope",
            "hknpDynamicCompoundShape" => "compound",
            other => other,
        }
        .to_owned(),
    )
}

fn summary_bodies(summary: Option<&Value>) -> &[Value] {
    summary.and_then(|s| s.get("bodies")).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn find_body(summary: Option<&Value>, body_id: Option<i64>) -> Option<&Value> {
    let body_id = body_id?;
    summary_bodies(summary).iter().find(|b| json_int(b.get("body_id")) == Some(body_id))
}

fn body_label_from_summary(summary: Option<&Value>, body_id: Option<i64>) -> Option<String> {
    let body = find_body(summary, body_id)?;
    let parts: Vec<String> = [shape_class_label(body.get("shape_class").and_then(Value::as_str)), layer_label(json_int(body.get("layer"))), material_label(json_int(body.get("material_crc")))]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn physics_system_blob(block: &NifBlock) -> Option<Vec<u8>> {
    let data = field(block.get_field("Binary Data")?, "Data")?;
    let bytes = match data {
        NifValue::Bytes(b) => b.clone(),
        NifValue::Array(items) => items.iter().map(|v| (v.as_i64() & 0xFF) as u8).collect(),
        _ => return None,
    };
    (!bytes.is_empty()).then_some(bytes)
}

fn preview_class_name(shape_type: &str) -> String {
    match shape_type {
        "box" => "hknpBoxShape",
        "capsule" => "hknpCapsuleShape",
        "compressed_mesh" => "hknpCompressedMeshShape",
        "convex_hull" => "hknpConvexPolytopeShape",
        "sphere" => "hknpSphereShape",
        "" => "Unknown",
        other => other,
    }
    .to_owned()
}

fn display_shape_type(class_name: &str) -> String {
    match class_name {
        "hknpBoxShape" => "Box",
        "hknpCapsuleShape" => "Capsule",
        "hknpCompressedMeshShape" => "Compressed Mesh",
        "hknpCompoundShape" => "Compound",
        "hknpConvexPolytopeShape" => "Convex Polytope",
        "hknpDynamicCompoundShape" => "Dynamic Compound",
        "hknpSphereShape" => "Sphere",
        "hknpStaticCompoundShape" => "Static Compound",
        "" => "Unknown Shape",
        other => other,
    }
    .to_owned()
}

fn dedup(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in values {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

fn body_material_labels(body: &Value) -> (Vec<String>, Vec<String>) {
    let mut values = Vec::new();
    values.extend(json_int(body.get("material_crc")));
    for material in body.get("bs_materials").and_then(Value::as_array).into_iter().flatten() {
        values.extend(json_int(material.get("material_crc")));
    }
    let mut unique: Vec<i64> = Vec::new();
    for v in values {
        if !unique.contains(&v) {
            unique.push(v);
        }
    }
    (unique.iter().filter_map(|v| material_label(Some(*v))).collect(), dedup(unique.iter().filter_map(|v| material_type_label(Some(*v)))))
}

fn shape_objects<'a>(summary: &'a Value, class_name: &str) -> Vec<&'a Value> {
    summary.get("objects").and_then(Value::as_array).into_iter().flatten().filter(|o| o.get("class_name").and_then(Value::as_str) == Some(class_name)).collect()
}

pub fn inspect_physics_system_shapes(block: &NifBlock) -> Vec<HavokShapeInfo> {
    if block.type_name != "bhkPhysicsSystem" {
        return Vec::new();
    }
    let Some(blob) = physics_system_blob(block) else { return Vec::new() };
    let block_id = block.block_id as i64;
    let Some(summary) = packfile_summary(&blob, block_id) else { return Vec::new() };
    shapes_from_summary(&summary, |body_id| packfile_previews(&blob, block_id, body_id))
}

fn shapes_from_summary(summary: &Value, previews_for: impl Fn(i64) -> Vec<PreviewShape>) -> Vec<HavokShapeInfo> {
    let mut bodies: Vec<Value> = summary_bodies(Some(summary)).to_vec();
    if bodies.is_empty() {
        let class = match summary.get("shape_kind").and_then(Value::as_str) {
            Some("compressed_mesh") => Some("hknpCompressedMeshShape"),
            Some("compound_mesh" | "compound_polytope") => Some("hknpDynamicCompoundShape"),
            Some("convex_polytope") => Some("hknpConvexPolytopeShape"),
            _ => None,
        };
        bodies.extend(class.map(|c| serde_json::json!({"body_id": 0, "shape_class": c})));
    }
    let mut result: Vec<HavokShapeInfo> = Vec::new();
    for body in &bodies {
        let body_id = json_int(body.get("body_id")).unwrap_or(result.len() as i64);
        let outer_class = body.get("shape_class").and_then(Value::as_str).unwrap_or("").to_owned();
        let previews = previews_for(body_id);
        let (materials, material_types) = body_material_labels(body);
        let layer = layer_label(json_int(body.get("layer")));
        let is_compound = outer_class.contains("CompoundShape") || previews.len() > 1;
        let base = |class_name: String| HavokShapeInfo {
            body_id,
            shape_index: None,
            display_type: display_shape_type(&class_name),
            class_name,
            layer: layer.clone(),
            materials: materials.clone(),
            material_types: material_types.clone(),
            vertex_count: None,
            triangle_count: None,
            sub_shapes: Vec::new(),
        };

        let mut offsets: HashMap<String, usize> = HashMap::new();
        let children: Vec<HavokShapeInfo> = previews
            .iter()
            .enumerate()
            .map(|(index, preview)| {
                let class_name = preview_class_name(&preview.shape_type);
                let candidates = shape_objects(summary, &class_name);
                let offset = offsets.entry(class_name.clone()).or_insert(0);
                let source = candidates.get(*offset).copied();
                *offset += 1;
                let count = |key, fallback: usize| json_int(source.and_then(|s| s.get(key))).or((fallback > 0).then_some(fallback as i64));
                HavokShapeInfo { shape_index: Some(index), vertex_count: count("n_vertices", preview.vertices), triangle_count: count("n_faces", preview.triangles), ..base(class_name) }
            })
            .collect();

        if is_compound {
            let class = if outer_class.is_empty() { "hknpCompoundShape".to_owned() } else { outer_class };
            result.push(HavokShapeInfo { sub_shapes: children, ..base(class) });
            continue;
        }
        let child = children.first();
        let class_name = if !outer_class.is_empty() { outer_class } else { child.map_or_else(|| "Unknown".to_owned(), |c| c.class_name.clone()) };
        let source = shape_objects(summary, &class_name).first().copied();
        let (vertex_count, triangle_count) = match child {
            Some(c) => (c.vertex_count, c.triangle_count),
            None => (json_int(source.and_then(|s| s.get("n_vertices"))), json_int(source.and_then(|s| s.get("n_faces")))),
        };
        result.push(HavokShapeInfo { vertex_count, triangle_count, ..base(class_name) });
    }
    result
}

pub fn find_physics_system_shape(block: &NifBlock, body_id: i64, shape_index: Option<usize>) -> Option<HavokShapeInfo> {
    let body = inspect_physics_system_shapes(block).into_iter().find(|b| b.body_id == body_id)?;
    match shape_index {
        None => Some(body),
        Some(i) => body.sub_shapes.into_iter().find(|s| s.shape_index == Some(i)),
    }
}

pub fn havok_shape_detail_lines(shape: &HavokShapeInfo) -> Vec<String> {
    let mut lines = vec![format!("Type: {}", shape.display_type), format!("Havok Class: {}", shape.class_name), format!("Body ID: {}", shape.body_id)];
    lines.extend(shape.shape_index.map(|i| format!("Sub-shape Index: {i}")));
    lines.extend(shape.layer.as_ref().map(|l| format!("Layer: {l}")));
    lines.extend(shape.materials.iter().map(|m| format!("Material: {m}")));
    lines.extend(shape.material_types.iter().map(|m| format!("Material Type: {m}")));
    lines.extend(shape.vertex_count.map(|v| format!("Vertices: {v}")));
    lines.extend(shape.triangle_count.map(|t| format!("Triangles: {t}")));
    if !shape.sub_shapes.is_empty() {
        lines.push(format!("Sub-shapes: {}", shape.sub_shapes.len()));
    }
    lines
}

pub fn summarize_np_body_shape(nif: &NifFile, coll_obj: &NifBlock) -> Option<String> {
    if coll_obj.type_name != "bhkNPCollisionObject" {
        return None;
    }
    let data_id = as_int(coll_obj.get_field("Data")).filter(|d| *d >= 0)?;
    let body_id = as_int(coll_obj.get_field("Body ID"));
    let phys = nif.get_block(data_id as usize).filter(|b| b.type_name == "bhkPhysicsSystem")?;
    let blob = physics_system_blob(phys)?;
    body_label_from_summary(packfile_summary(&blob, data_id).as_ref(), body_id)
}

fn decode_flags(flags: i64, map: &[(i64, &str)]) -> String {
    let named: Vec<&str> = map.iter().filter(|(bit, _)| flags & bit != 0).map(|(_, n)| *n).collect();
    if named.is_empty() { format!("0x{flags:02X}") } else { named.join(", ") }
}

fn resolve_shape_type(nif: Option<&NifFile>, value: Option<&NifValue>) -> Option<String> {
    let id = as_int(value).filter(|r| *r >= 0)?;
    nif?.get_block(id as usize).map(|b| b.type_name.clone())
}

fn shape_line(nif: Option<&NifFile>, value: Option<&NifValue>, lines: &mut Vec<String>) {
    if let Some(label) = ref_label(value) {
        match resolve_shape_type(nif, value) {
            Some(t) => lines.push(format!("Shape: {label} ({t})")),
            None => lines.push(format!("Shape: {label}")),
        }
    }
}

fn len_or_count(block: &NifBlock, count: &str, list: &str) -> Option<i64> {
    as_int(block.get_field(count)).or_else(|| match block.get_field(list) {
        Some(NifValue::Array(items)) => Some(items.len() as i64),
        Some(NifValue::Bytes(items)) => Some(items.len() as i64),
        _ => None,
    })
}

fn summarize_collision_object(nif: Option<&NifFile>, block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    if let Some(flags) = as_int(block.get_field("Flags")) {
        lines.push(format!("Flags: {}", decode_flags(flags, &COLL_OBJ_FLAGS)));
    }
    let Some(nif) = nif else { return (String::new(), lines) };
    let body_id = as_int(block.get_field("Body ID"));
    lines.extend(body_id.map(|b| format!("Body ID: {b}")));
    let defs: HashMap<&str, _> = SCHEMA.get_all_fields(&block.type_name).into_iter().map(|f| (f.name, f)).collect();
    for (name, value) in &block.fields {
        let Some(def) = defs.get(name.as_str()).filter(|_| name != "Flags") else { continue };
        let is_ref = matches!(def.type_name, "Ref" | "Ptr") || matches!(def.template, Some("Ref" | "Ptr"));
        let NifValue::Ref(id) = value else { continue };
        if !is_ref || *id < 0 {
            continue;
        }
        let Some(target) = nif.get_block(*id as usize) else { continue };
        lines.push(format!("{name}: #{id} ({})", target.type_name));
        match target.type_name.as_str() {
            "bhkRigidBody" | "bhkRigidBodyT" => {
                if let Some(shape) = resolve_shape_type(Some(nif), target.get_field("Shape")) {
                    lines.push(format!("  Shape: {shape}"));
                }
                if let Some(rbi @ NifValue::Struct(_)) = target.get_field("Rigid Body Info") {
                    if let Some(layer) = as_int(field(rbi, "Layer")) {
                        lines.push(format!("  Layer: {}", layer_label(Some(layer)).unwrap()));
                    }
                    if let Some(motion) = as_int(field(rbi, "Motion System")) {
                        lines.push(format!("  Motion: {}", table_name(&MOTION_TYPE_NAMES, motion)));
                    }
                }
            }
            "bhkPhysicsSystem" | "bhkRagdollSystem" => {
                let binary = target.get_field("Binary Data");
                let blob = physics_system_blob(target);
                let size = binary.and_then(|b| as_int(field(b, "Size"))).or(blob.as_ref().map(|b| b.len() as i64));
                lines.extend(size.map(|s| format!("  NP binary: {s} bytes")));
                let summary = blob.as_ref().and_then(|b| packfile_summary(b, i64::from(*id)));
                if let Some(label) = body_label_from_summary(summary.as_ref(), body_id) {
                    lines.push(format!("  Body {}: {label}", body_id.unwrap()));
                }
            }
            _ => {}
        }
    }
    (String::new(), lines)
}

fn summarize_rigid_body(nif: Option<&NifFile>, block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let info = block.get_field("Rigid Body Info").filter(|v| matches!(v, NifValue::Struct(_)));
    let pick = |name: &str| info.and_then(|i| field(i, name)).or_else(|| block.get_field(name));
    let pick_float = |name: &str| pick(name).filter(|v| matches!(v, NifValue::Float(_) | NifValue::Int(_) | NifValue::UInt(_))).and_then(num);
    let mass = pick_float("Mass");
    for (label, value) in [("Mass", mass), ("Friction", pick_float("Friction")), ("Restitution", pick_float("Restitution")), ("Linear Damping", pick_float("Linear Damping")), ("Angular Damping", pick_float("Angular Damping"))] {
        lines.extend(value.map(|v| format!("{label}: {v:.3}")));
    }
    let filter = info.and_then(|i| field(i, "Havok Filter")).or_else(|| block.get_field("Havok Filter"));
    let layer = info
        .and_then(|i| as_int(field(i, "Layer")))
        .or_else(|| as_int(block.get_field("Layer")))
        .or_else(|| layer_from_filter(filter))
        .or_else(|| layer_from_filter(info.and_then(|i| field(i, "Havok Filter Copy")).or_else(|| block.get_field("Havok Filter Copy"))));
    lines.extend(layer.map(|l| format!("Layer: {}", layer_label(Some(l)).unwrap())));
    let group = info.and_then(|i| as_int(field(i, "Group"))).or_else(|| filter.filter(|f| matches!(f, NifValue::Struct(_))).and_then(|f| as_int(field(f, "Group"))));
    lines.extend(group.map(|g| format!("Group: {g}")));
    if let Some(motion) = as_int(pick("Motion System").or_else(|| pick("Motion Type"))) {
        lines.push(format!("Motion Type: {}", table_name(&MOTION_TYPE_NAMES, motion)));
    }
    if let Some(quality) = as_int(pick("Quality Type")) {
        lines.push(format!("Quality Type: {}", table_name(&QUALITY_TYPE_NAMES, quality)));
    }
    shape_line(nif, block.get_field("Shape"), &mut lines);
    let mut parts = Vec::new();
    parts.extend(mass.map(|m| format!("mass {m:.1}")));
    parts.extend(layer.map(layer_name));
    let suffix = if parts.is_empty() { String::new() } else { format!("({})", parts.join(", ")) };
    (suffix, lines)
}

fn summarize_box_shape(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let dims = block.get_field("Dimensions").and_then(v3);
    lines.extend(dims.map(|d| format!("Dimensions: {}", fmt_v3(d, 3))));
    lines.extend(float(block, "Radius").map(|r| format!("Radius: {r:.3}")));
    append_material_lines(&mut lines, material_int(block.get_field("Material")));
    let suffix = dims.map(|d| format!("(box {:.2} x {:.2} x {:.2})", d[0], d[1], d[2])).unwrap_or_default();
    (suffix, lines)
}

fn summarize_sphere_shape(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let radius = float(block, "Radius");
    lines.extend(radius.map(|r| format!("Radius: {r:.3}")));
    append_material_lines(&mut lines, material_int(block.get_field("Material")));
    (radius.map(|r| format!("(sphere r={r:.2})")).unwrap_or_default(), lines)
}

fn summarize_capsule_shape(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let radius = float(block, "Radius");
    for (label, value) in [("Radius", radius), ("Radius 1", float(block, "Radius 1")), ("Radius 2", float(block, "Radius 2"))] {
        lines.extend(value.map(|v| format!("{label}: {v:.3}")));
    }
    let p1 = block.get_field("First Point").filter(|v| matches!(v, NifValue::Struct(_))).and_then(v3);
    let p2 = block.get_field("Second Point").filter(|v| matches!(v, NifValue::Struct(_))).and_then(v3);
    lines.extend(p1.map(|p| format!("First Point: {}", fmt_v3(p, 3))));
    lines.extend(p2.map(|p| format!("Second Point: {}", fmt_v3(p, 3))));
    let length = p1.zip(p2).map(|(a, b)| ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt());
    lines.extend(length.map(|l| format!("Length: {l:.3}")));
    append_material_lines(&mut lines, material_int(block.get_field("Material")));
    let suffix = radius.zip(length).map(|(r, l)| format!("(capsule r={r:.2} len={l:.2})")).unwrap_or_default();
    (suffix, lines)
}

fn summarize_convex_vertices(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let verts = len_or_count(block, "Num Vertices", "Vertices");
    lines.extend(verts.map(|v| format!("Vertices: {v}")));
    lines.extend(len_or_count(block, "Num Normals", "Normals").map(|n| format!("Normals: {n}")));
    lines.extend(float(block, "Radius").map(|r| format!("Radius: {r:.3}")));
    append_material_lines(&mut lines, material_int(block.get_field("Material")));
    (verts.map_or_else(|| "(convex hull)".to_owned(), |v| format!("(convex hull, {v} verts)")), lines)
}

fn summarize_transform_shape(nif: Option<&NifFile>, block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    append_material_lines(&mut lines, material_int(block.get_field("Material")));
    lines.extend(float(block, "Radius").map(|r| format!("Radius: {r:.3}")));
    shape_line(nif, block.get_field("Shape"), &mut lines);
    if let Some(xform @ NifValue::Struct(_)) = block.get_field("Transform") {
        if let Some(t) = field(xform, "Translation").filter(|t| matches!(t, NifValue::Struct(_))).and_then(v3) {
            lines.push(format!("Translation: {}", fmt_v3(t, 3)));
        } else {
            let pick = |keys: [&str; 3]| keys.iter().find_map(|k| field(xform, k)).and_then(num);
            if let (Some(x), Some(y), Some(z)) = (pick(["m14", "m41", "m03"]), pick(["m24", "m42", "m13"]), pick(["m34", "m43", "m23"])) {
                lines.push(format!("Translation: ({x:.3}, {y:.3}, {z:.3})"));
            }
        }
    }
    ("(transform)".into(), lines)
}

fn summarize_list_shape(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let n = len_or_count(block, "Num Sub Shapes", "Sub Shapes");
    lines.extend(n.map(|n| format!("Sub Shapes: {n}")));
    append_material_lines(&mut lines, material_int(block.get_field("Material")));
    (n.map_or_else(|| "(list)".to_owned(), |n| format!("(list, {n} shapes)")), lines)
}

fn summarize_mopp(nif: Option<&NifFile>, block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    shape_line(nif, block.get_field("Shape"), &mut lines);
    lines.extend(len_or_count(block, "MOPP Data Size", "MOPP Data").map(|s| format!("MOPP Data Size: {s}")));
    append_material_lines(&mut lines, material_int(block.get_field("Material")));
    lines.extend(float(block, "Scale").map(|s| format!("Scale: {s:.3}")));
    ("(MOPP)".into(), lines)
}

fn scale_line(block: &NifBlock, lines: &mut Vec<String>) {
    match block.get_field("Scale") {
        Some(v @ NifValue::Struct(_)) => lines.push(format!("Scale: {}", fmt_v3(v3(v).unwrap(), 3))),
        _ => lines.extend(float(block, "Scale").map(|s| format!("Scale: {s:.3}"))),
    }
}

fn summarize_compressed_mesh_shape(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    lines.extend(float(block, "Radius").map(|r| format!("Radius: {r:.3}")));
    lines.extend(float(block, "Radius Copy").map(|r| format!("Radius Copy: {r:.3}")));
    scale_line(block, &mut lines);
    ("(compressed mesh)".into(), lines)
}

fn summarize_compressed_mesh_data(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let chunks = len_or_count(block, "Num Chunks", "Chunks");
    let big = len_or_count(block, "Num Big Verts", "Big Verts");
    let tris = len_or_count(block, "Num Triangles", "Big Tris");
    lines.extend(chunks.map(|c| format!("Chunks: {c}")));
    lines.extend(big.map(|b| format!("Big Verts: {b}")));
    lines.extend(tris.map(|t| format!("Triangles: {t}")));
    let parts: Vec<String> = [chunks.map(|c| format!("{c} chunks")), tris.map(|t| format!("{t} tris"))].into_iter().flatten().collect();
    (if parts.is_empty() { String::new() } else { format!("({})", parts.join(", ")) }, lines)
}

fn summarize_tri_strips_shape(block: &NifBlock) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    lines.extend(len_or_count(block, "Num Data", "Strips Data").map(|d| format!("Data: {d}")));
    lines.extend(len_or_count(block, "Num Sub Shapes", "Sub Shapes").map(|s| format!("Sub Shapes: {s}")));
    lines.extend(float(block, "Radius").map(|r| format!("Radius: {r:.3}")));
    scale_line(block, &mut lines);
    ("(tri strips)".into(), lines)
}

fn summarize_physics_system(block: &NifBlock) -> (String, Vec<String>) {
    let Some(blob) = physics_system_blob(block) else {
        let size = block.get_field("Binary Data").and_then(|b| as_int(field(b, "Size"))).map_or_else(|| "?".to_owned(), |s| s.to_string());
        return (format!("({size} bytes)"), vec![format!("Binary Data Size: {size}")]);
    };
    physics_summary_lines(blob.len(), packfile_summary(&blob, block.block_id as i64).as_ref())
}

fn objects(summary: &Value) -> &[Value] {
    summary.get("objects").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn body0_material_lines(summary: &Value, lines: &mut Vec<String>) {
    let crc = find_body(Some(summary), Some(0)).and_then(|b| json_int(b.get("material_crc")));
    if let Some(m) = material_label(crc) {
        lines.push(format!("Material: {m}"));
    }
    if let Some(t) = material_type_label(crc) {
        lines.push(format!("Material Type: {t}"));
    }
}

fn physics_summary_lines(blob_len: usize, summary: Option<&Value>) -> (String, Vec<String>) {
    let mut lines = vec![format!("Binary Data Size: {blob_len} bytes")];
    let Some(summary) = summary else { return (format!("({blob_len} bytes)"), lines) };
    let bodies = summary_bodies(Some(summary));
    if bodies.len() > 1 {
        let mut labels = Vec::new();
        for body in bodies {
            let id = json_int(body.get("body_id")).map_or_else(|| "?".to_owned(), |i| i.to_string());
            let shape = shape_class_label(body.get("shape_class").and_then(Value::as_str)).unwrap_or_else(|| "unknown".into());
            let crc = json_int(body.get("material_crc"));
            let detail: Vec<String> = [Some(shape.clone()), layer_label(json_int(body.get("layer"))), material_label(crc)].into_iter().flatten().collect();
            lines.push(format!("Body {id}: {}", detail.join(", ")));
            if let Some(t) = material_type_label(crc) {
                lines.push(format!("Body {id} Material Type: {t}"));
            }
            labels.push(shape);
        }
        let unique = dedup(labels);
        let detail = if unique.is_empty() { "mixed".to_owned() } else { unique.join(" + ") };
        return (format!("({} bodies: {detail})", bodies.len()), lines);
    }
    let count = |o: &Value, k| json_int(o.get(k));
    let suffix = match summary.get("shape_kind").and_then(Value::as_str) {
        Some("convex_polytope") => {
            let shape = objects(summary).iter().find(|o| o.get("class_name").and_then(Value::as_str) == Some("hknpConvexPolytopeShape"));
            let (nv, nf, np) = shape.map_or((None, None, None), |o| (count(o, "n_vertices"), count(o, "n_faces"), count(o, "n_planes")));
            let empty = summary.get("geometry_status").and_then(Value::as_str) == Some("empty_polytope") || (nv == Some(0) && nf == Some(0) && np == Some(0));
            let detail: Vec<String> = [nv.map(|v| format!("{v} vertices")), nf.map(|f| format!("{f} faces"))].into_iter().flatten().collect();
            let suffix = if empty {
                "(Unsupported/empty polytope)".to_owned()
            } else if detail.is_empty() {
                "(Convex Polytope)".to_owned()
            } else {
                format!("(Convex Polytope, {})", detail.join(", "))
            };
            if shape.is_some() {
                if empty {
                    lines.push("Shape: hknpConvexPolytopeShape (no decoded geometry)".into());
                } else {
                    let none = |v: Option<i64>| v.map_or_else(|| "None".to_owned(), |v| v.to_string());
                    let planes = np.map(|p| format!(", {p} planes")).unwrap_or_default();
                    lines.push(format!("Shape: hknpConvexPolytopeShape ({} vertices, {} faces{planes})", none(nv), none(nf)));
                }
            }
            body0_material_lines(summary, &mut lines);
            for o in objects(summary) {
                let cn = o.get("class_name").and_then(Value::as_str).unwrap_or("");
                if matches!(cn, "hkRefCountedProperties" | "hknpShapeMassProperties" | "hknpBSMaterialProperties") {
                    lines.push(format!("Properties: {cn}"));
                }
            }
            suffix
        }
        Some(kind @ ("compound_polytope" | "compound_mesh")) => {
            let n_sub = json_int(summary.get("n_subshapes")).unwrap_or(0);
            let sub_label = if kind == "compound_polytope" { "polytope" } else { "mesh" };
            lines.push("Outer: hknpDynamicCompoundShape".into());
            let subs: Vec<&Value> = objects(summary).iter().filter(|o| matches!(o.get("class_name").and_then(Value::as_str), Some("hknpConvexPolytopeShape" | "hknpCompressedMeshShape"))).collect();
            for (i, o) in subs.iter().take(3).enumerate() {
                let detail: Vec<String> = [count(o, "n_vertices").map(|v| format!("{v} verts")), count(o, "n_faces").map(|f| format!("{f} faces"))].into_iter().flatten().collect();
                lines.push(format!("Sub-shape {}/{n_sub}: {} ({})", i + 1, o["class_name"].as_str().unwrap_or(""), detail.join(", ")));
            }
            if subs.len() > 3 {
                lines.push(format!("  \u{2026} and {} more", subs.len() - 3));
            }
            if objects(summary).iter().any(|o| o.get("class_name").and_then(Value::as_str) == Some("hknpDynamicCompoundShapeData")) {
                lines.push("Tree: hknpDynamicCompoundShapeData".into());
            }
            body0_material_lines(summary, &mut lines);
            format!("(Compound, {n_sub} {sub_label} sub-shapes)")
        }
        Some("compressed_mesh") => {
            lines.push("Shape: hknpCompressedMeshShape".into());
            body0_material_lines(summary, &mut lines);
            "(Compressed Mesh)".into()
        }
        _ => format!("({blob_len} bytes)"),
    };
    (suffix, lines)
}

/// `(label suffix, tooltip lines)` for a Havok block; empty for anything else.
pub fn summarize_collision_block(nif: Option<&NifFile>, block: &NifBlock) -> (String, Vec<String>) {
    match block.type_name.as_str() {
        "bhkCollisionObject" | "bhkNPCollisionObject" | "bhkBlendCollisionObject" | "bhkSPCollisionObject" => summarize_collision_object(nif, block),
        "bhkRigidBody" | "bhkRigidBodyT" => summarize_rigid_body(nif, block),
        "bhkBoxShape" => summarize_box_shape(block),
        "bhkSphereShape" => summarize_sphere_shape(block),
        "bhkCapsuleShape" => summarize_capsule_shape(block),
        "bhkConvexVerticesShape" => summarize_convex_vertices(block),
        "bhkConvexTransformShape" | "bhkTransformShape" => summarize_transform_shape(nif, block),
        "bhkListShape" => summarize_list_shape(block),
        "bhkMoppBvTreeShape" => summarize_mopp(nif, block),
        "bhkCompressedMeshShape" => summarize_compressed_mesh_shape(block),
        "bhkCompressedMeshShapeData" => summarize_compressed_mesh_data(block),
        "bhkNiTriStripsShape" | "bhkPackedNiTriStripsShape" => summarize_tri_strips_shape(block),
        "bhkPhysicsSystem" => summarize_physics_system(block),
        _ => (String::new(), Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn multi_body_and_material_type_lines() {
        let summary = json!({"shape_kind": "multi_body_mixed", "objects": [], "bodies": [
            {"body_id": 0, "shape_class": "hknpCompressedMeshShape", "layer": 1, "material_crc": 4146539321u32},
            {"body_id": 1, "shape_class": "hknpConvexPolytopeShape", "layer": 2}]});
        let (suffix, lines) = physics_summary_lines(2, Some(&summary));
        assert_eq!(suffix, "(2 bodies: compressed mesh + convex polytope)");
        assert!(lines.contains(&"Body 0: compressed mesh, STATIC (1), WeaponPistol (4146539321)".to_owned()), "{lines:?}");
        assert!(lines.contains(&"Body 0 Material Type: MaterialWeaponPistol".to_owned()));
        assert!(lines.contains(&"Body 1: convex polytope, ANIMSTATIC (2)".to_owned()));
        assert_eq!(body_label_from_summary(Some(&summary), Some(0)).unwrap(), "compressed mesh, STATIC (1), WeaponPistol (4146539321)");

        let single = json!({"shape_kind": "compressed_mesh", "objects": [], "bodies": [{"body_id": 0, "shape_class": "hknpCompressedMeshShape", "layer": 1, "material_crc": 4146539321u32}]});
        let (_, lines) = physics_summary_lines(2, Some(&single));
        assert!(lines.contains(&"Material: WeaponPistol (4146539321)".to_owned()) && lines.contains(&"Material Type: MaterialWeaponPistol".to_owned()));

        let empty = json!({"shape_kind": "convex_polytope", "geometry_status": "empty_polytope", "bodies": [],
            "objects": [{"class_name": "hknpConvexPolytopeShape", "n_vertices": 0, "n_faces": 0, "n_planes": 0}]});
        let (suffix, lines) = physics_summary_lines(2, Some(&empty));
        assert_eq!(suffix, "(Unsupported/empty polytope)");
        assert!(lines.contains(&"Shape: hknpConvexPolytopeShape (no decoded geometry)".to_owned()));
    }

    #[test]
    fn compound_children_take_counts_from_summary_then_previews() {
        let summary = json!({"shape_kind": "compound_polytope", "n_subshapes": 2,
            "objects": [{"class_name": "hknpDynamicCompoundShape"}, {"class_name": "hknpConvexPolytopeShape", "n_vertices": 12, "n_faces": 8}, {"class_name": "hknpCapsuleShape"}],
            "bodies": [{"body_id": 3, "shape_class": "hknpDynamicCompoundShape", "layer": 4, "material_crc": 4146539321u32, "bs_materials": []}]});
        let previews = |_| vec![PreviewShape { shape_type: "convex_hull".into(), vertices: 20, triangles: 16 }, PreviewShape { shape_type: "capsule".into(), vertices: 24, triangles: 32 }];
        let bodies = shapes_from_summary(&summary, previews);
        assert_eq!(bodies.len(), 1);
        let body = &bodies[0];
        assert_eq!((body.display_type.as_str(), body.layer.as_deref()), ("Dynamic Compound", Some("CLUTTER (4)")));
        assert_eq!(body.materials, ["WeaponPistol (4146539321)"]);
        let subs: Vec<_> = body.sub_shapes.iter().map(|s| (s.display_type.as_str(), s.vertex_count, s.triangle_count)).collect();
        assert_eq!(subs, [("Convex Polytope", Some(12), Some(8)), ("Capsule", Some(24), Some(32))]);
        assert!(havok_shape_detail_lines(body).contains(&"Sub-shapes: 2".to_owned()));
    }
}
