//! Special FO4 node types, lights and cameras as readable `key=value` props on their scene node, plus
//! helper nodes for what has a place in space: a BSMultiBoundNode's box (`<node>:MultiBound`, a unit
//! box scaled to the bound) and each BSFurnitureMarkerNode position (`<marker>:<i>`, heading = Z turn).

use nif_core_native::model::{NifBlock, NifFile, NifValue};

use crate::nif_import::{Scene, SceneNode, array, link, member, number, point, text, tm_of};
use crate::xform::Tm;

/// Block types written back from their `nif_type` prop (beyond NiNode/BSFadeNode/BSLeafAnimNode).
pub(crate) const NODE_TYPES: [&str; 10] =
    ["BSValueNode", "BSOrderedNode", "NiBillboardNode", "BSRangeNode", "BSBlastNode", "BSDamageStage", "NiSwitchNode", "BSMultiBoundNode", "NiPointLight", "NiCamera"];

/// NiAVObjects without children that still become scene nodes.
pub(crate) fn is_leaf(type_name: &str) -> bool {
    matches!(type_name, "NiPointLight" | "NiCamera")
}

enum Kind {
    /// Every number in the fields, comma-joined.
    Numbers,
    Enum(&'static [(u64, &'static str)]),
    /// Set bit names, `|`-joined.
    Bits(&'static [&'static str]),
}

struct Field {
    prop: &'static str,
    fields: &'static [&'static str],
    kind: Kind,
}

const BILLBOARD_MODES: &[(u64, &str)] = &[
    (0, "ALWAYS_FACE_CAMERA"),
    (1, "ROTATE_ABOUT_UP"),
    (2, "RIGID_FACE_CAMERA"),
    (3, "ALWAYS_FACE_CENTER"),
    (4, "RIGID_FACE_CENTER"),
    (5, "BSROTATE_ABOUT_UP"),
    (9, "ROTATE_ABOUT_UP2"),
];
const CULLING_MODES: &[(u64, &str)] = &[(0, "CULL_NORMAL"), (1, "CULL_ALLPASS"), (2, "CULL_ALLFAIL"), (3, "CULL_IGNOREMULTIBOUNDS"), (4, "CULL_FORCEMULTIBOUNDSNOUPDATE")];
const ANIMATION_TYPES: &[(u64, &str)] = &[(1, "Sit"), (2, "Sleep"), (4, "Lean")];
const ENTRY_POINTS: &[&str] = &["Front", "Behind", "Right", "Left", "Up"];

const FIELDS: &[Field] = &[
    Field { prop: "value", fields: &["Value"], kind: Kind::Numbers },
    Field { prop: "value_flags", fields: &["Value Node Flags"], kind: Kind::Bits(&["BillboardWorldZ", "UsePlayerAdjust"]) },
    Field { prop: "alpha_sort_bound", fields: &["Alpha Sort Bound"], kind: Kind::Numbers },
    Field { prop: "static_bound", fields: &["Static Bound"], kind: Kind::Numbers },
    Field { prop: "billboard_mode", fields: &["Billboard Mode"], kind: Kind::Enum(BILLBOARD_MODES) },
    Field { prop: "range", fields: &["Min", "Max", "Current"], kind: Kind::Numbers },
    Field { prop: "switch_flags", fields: &["Switch Node Flags"], kind: Kind::Bits(&["UpdateOnlyActiveChild", "UpdateControllers"]) },
    Field { prop: "switch_index", fields: &["Index"], kind: Kind::Numbers },
    Field { prop: "culling_mode", fields: &["Culling Mode"], kind: Kind::Enum(CULLING_MODES) },
    Field { prop: "light_dimmer", fields: &["Dimmer"], kind: Kind::Numbers },
    Field { prop: "light_ambient", fields: &["Ambient Color"], kind: Kind::Numbers },
    Field { prop: "light_diffuse", fields: &["Diffuse Color"], kind: Kind::Numbers },
    Field { prop: "light_specular", fields: &["Specular Color"], kind: Kind::Numbers },
    Field { prop: "light_attenuation", fields: &["Constant Attenuation", "Linear Attenuation", "Quadratic Attenuation"], kind: Kind::Numbers },
    Field { prop: "camera_flags", fields: &["Camera Flags"], kind: Kind::Numbers },
    Field { prop: "camera_frustum", fields: &["Frustum Left", "Frustum Right", "Frustum Top", "Frustum Bottom", "Frustum Near", "Frustum Far"], kind: Kind::Numbers },
    Field { prop: "camera_orthographic", fields: &["Use Orthographic Projection"], kind: Kind::Numbers },
    Field { prop: "camera_viewport", fields: &["Viewport Left", "Viewport Right", "Viewport Top", "Viewport Bottom"], kind: Kind::Numbers },
    Field { prop: "camera_lod_adjust", fields: &["LOD Adjust"], kind: Kind::Numbers },
];

const MULTIBOUND_TYPES: [&str; 3] = ["BSMultiBoundOBB", "BSMultiBoundAABB", "BSMultiBoundSphere"];
const FURNITURE: &str = "BSFurnitureMarkerNode";
const FURNITURE_MARKER: &str = "furniture_marker";
const FURNITURE_ANIMATION: &str = "furniture_animation";
const FURNITURE_ENTRY: &str = "furniture_entry";

pub(crate) fn is_node_prop(key: &str) -> bool {
    FIELDS.iter().any(|f| f.prop == key) || [FURNITURE_MARKER, FURNITURE_ANIMATION, FURNITURE_ENTRY].contains(&key)
}

fn prop<'a>(node: &'a SceneNode, key: &str) -> Option<&'a str> {
    node.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// BSX Animated | Addon, which the game (and `audit_nif`) expect whenever a BSValueNode exists.
pub(crate) fn bsx_addon_bits(scene: &Scene) -> u64 {
    if scene.nodes.iter().any(|n| prop(n, "nif_type") == Some("BSValueNode")) { 0x1 | 0x10 } else { 0 }
}

/// Multibound boxes and furniture positions: not NIF nodes, written with their parent.
pub(crate) fn is_helper(node: &SceneNode) -> bool {
    prop(node, "nif_type").is_some_and(|t| t == FURNITURE || MULTIBOUND_TYPES.contains(&t))
}

fn leaves(value: &NifValue, out: &mut Vec<f64>) {
    match value {
        NifValue::Struct(fields) => fields.values().for_each(|v| leaves(v, out)),
        NifValue::Array(items) => items.iter().for_each(|v| leaves(v, out)),
        NifValue::Vec3(v) | NifValue::Color3(v) => out.extend(v.map(f64::from)),
        NifValue::Vec4(v) | NifValue::Color4(v) | NifValue::Quaternion(v) => out.extend(v.map(f64::from)),
        other => out.push(number(Some(other), 0.0)),
    }
}

fn fill(value: &mut NifValue, numbers: &mut impl Iterator<Item = f64>) {
    match value {
        NifValue::Struct(fields) => fields.values_mut().for_each(|v| fill(v, numbers)),
        NifValue::Array(items) => items.iter_mut().for_each(|v| fill(v, numbers)),
        NifValue::Vec3(v) | NifValue::Color3(v) => v.iter_mut().for_each(|c| *c = numbers.next().unwrap_or(0.0) as f32),
        NifValue::Vec4(v) | NifValue::Color4(v) | NifValue::Quaternion(v) => v.iter_mut().for_each(|c| *c = numbers.next().unwrap_or(0.0) as f32),
        NifValue::Bool(b) => *b = numbers.next().unwrap_or(0.0) != 0.0,
        NifValue::Int(i) => *i = numbers.next().unwrap_or(0.0) as i64,
        NifValue::Float(f) => *f = numbers.next().unwrap_or(0.0),
        other => *other = NifValue::UInt(numbers.next().unwrap_or(0.0) as u64),
    }
}

fn format_numbers(numbers: &[f64]) -> String {
    numbers.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",")
}

fn enum_name(value: u64, names: &[(u64, &str)]) -> String {
    names.iter().find(|(v, _)| *v == value).map_or(value.to_string(), |(_, n)| n.to_string())
}

fn enum_value(text: &str, names: &[(u64, &str)]) -> Option<u64> {
    names.iter().find(|(_, n)| n.eq_ignore_ascii_case(text.trim())).map(|(v, _)| *v).or_else(|| text.trim().parse().ok())
}

fn bit_names(value: u64, names: &[&str]) -> String {
    let known = names.iter().enumerate().filter(|(i, _)| value >> i & 1 != 0).map(|(_, n)| n.to_string());
    let unknown = value & !((1u64 << names.len()) - 1);
    known.chain((unknown != 0).then(|| unknown.to_string())).collect::<Vec<_>>().join("|")
}

fn bit_value(text: &str, names: &[&str]) -> u64 {
    text.split('|').map(str::trim).filter(|t| !t.is_empty()).map(|t| names.iter().position(|n| n.eq_ignore_ascii_case(t)).map_or_else(|| t.parse().unwrap_or(0), |i| 1u64 << i)).fold(0, |a, b| a | b)
}

/// Each FIELDS entry the block has, as a prop.
pub(crate) fn read_fields(block: &NifBlock, props: &mut Vec<(String, String)>) {
    if !NODE_TYPES.contains(&block.type_name.as_str()) {
        return;
    }
    for field in FIELDS {
        let Some(values) = field.fields.iter().map(|f| block.get_field(f)).collect::<Option<Vec<_>>>() else { continue };
        let mut numbers = Vec::new();
        values.iter().for_each(|v| leaves(v, &mut numbers));
        let text = match field.kind {
            Kind::Numbers => format_numbers(&numbers),
            Kind::Enum(names) => enum_name(numbers[0] as u64, names),
            Kind::Bits(names) => bit_names(numbers[0] as u64, names),
        };
        props.push((field.prop.to_string(), text));
    }
}

fn helper(name: String, parent: usize, local: Tm, props: Vec<(String, String)>) -> SceneNode {
    SceneNode { name, parent: Some(parent), local, hidden: false, mesh: None, material: None, props }
}

/// The unit box (±1) scaled, turned and moved onto the bound, in the node's space.
fn multibound_tm(data: &NifBlock) -> Tm {
    let (center, size, rotation) = match data.type_name.as_str() {
        "BSMultiBoundOBB" => (point(data.get_field("Center")), point(data.get_field("Size")), data.get_field("Rotation")),
        "BSMultiBoundAABB" => (point(data.get_field("Position")), point(data.get_field("Extent")), None),
        _ => (point(data.get_field("Center")), [number(data.get_field("Radius"), 0.0); 3], None),
    };
    let mut tm = tm_of(|f| if f == "Rotation" { rotation } else { None });
    for (row, s) in tm.iter_mut().zip(size) {
        row.iter_mut().for_each(|c| *c *= s);
    }
    tm[3] = center;
    tm
}

fn furniture_tm(position: &NifValue) -> Tm {
    let heading = number(member(position, "Heading"), 0.0);
    let (s, c) = heading.sin_cos();
    [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0], point(member(position, "Offset"))]
}

pub(crate) fn read_helpers(nif: &NifFile, node_of_block: &std::collections::HashMap<usize, usize>, scene: &mut Scene) {
    let mut owners: Vec<(usize, usize)> = node_of_block.iter().map(|(&b, &n)| (n, b)).collect();
    owners.sort();
    for (node, block_id) in owners {
        let Some(block) = nif.get_block(block_id) else { continue };
        let name = scene.nodes[node].name.clone();
        let data = link(block.get_field("Multi Bound")).and_then(|m| nif.get_block(m)).and_then(|m| nif.get_block(link(m.get_field("Data"))?));
        if let Some(data) = data.filter(|d| MULTIBOUND_TYPES.contains(&d.type_name.as_str())) {
            scene.nodes.push(helper(format!("{name}:MultiBound"), node, multibound_tm(data), vec![("nif_type".into(), data.type_name.clone())]));
        }
        for extra in array(block.get_field("Extra Data List")).iter().filter_map(|v| nif.get_block(link(Some(v))?)) {
            if extra.type_name != FURNITURE {
                continue;
            }
            let marker = text(extra, "Name");
            for (i, position) in array(extra.get_field("Positions")).iter().enumerate() {
                let props = vec![
                    ("nif_type".into(), FURNITURE.into()),
                    (FURNITURE_MARKER.into(), marker.to_string()),
                    (FURNITURE_ANIMATION.into(), enum_name(number(member(position, "Animation Type"), 0.0) as u64, ANIMATION_TYPES)),
                    (FURNITURE_ENTRY.into(), bit_names(number(member(position, "Entry Properties"), 0.0) as u64, ENTRY_POINTS)),
                ];
                scene.nodes.push(helper(format!("{marker}:{i}"), node, furniture_tm(position), props));
            }
        }
    }
}

fn row_length(row: &[f64; 3]) -> f64 {
    row.iter().map(|c| c * c).sum::<f64>().sqrt()
}

fn xyz(v: [f64; 3]) -> NifValue {
    NifValue::Struct([("x", v[0]), ("y", v[1]), ("z", v[2])].into_iter().map(|(k, c)| (k.to_string(), NifValue::Float(c))).collect())
}

fn write_multibound(nif: &mut NifFile, helper: &SceneNode, kind: &str) -> usize {
    let tm = &helper.local;
    let size = [0, 1, 2].map(|r| row_length(&tm[r]));
    let data = nif.add_block(kind, None);
    let b = &mut nif.blocks[data];
    match kind {
        "BSMultiBoundOBB" => {
            b.set_field("Center", xyz(tm[3]));
            b.set_field("Size", xyz(size));
            let rotation = (0..3).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| (format!("m{}{}", r + 1, c + 1), NifValue::Float(if size[r] > 1e-12 { tm[r][c] / size[r] } else { f64::from(r == c) })));
            b.set_field("Rotation", NifValue::Struct(rotation.collect()));
        }
        "BSMultiBoundAABB" => {
            b.set_field("Position", xyz(tm[3]));
            b.set_field("Extent", xyz(size));
        }
        _ => {
            b.set_field("Center", xyz(tm[3]));
            b.set_field("Radius", NifValue::Float(size[0]));
        }
    }
    let bound = nif.add_block("BSMultiBound", None);
    nif.blocks[bound].set_field("Data", NifValue::Ref(data as i32));
    bound
}

/// Z turn of the helper in [0, 2π), as vanilla stores it (BarberChair: 1.57, 3.14, 4.71).
fn heading(tm: &Tm) -> f64 {
    let h = tm[0][1].atan2(tm[0][0]);
    if h < 0.0 { h + std::f64::consts::TAU } else { h }
}

fn write_furniture(nif: &mut NifFile, marker: &str, helpers: &[&SceneNode]) -> usize {
    let positions = helpers
        .iter()
        .map(|h| {
            let tm = &h.local;
            let animation = prop(h, FURNITURE_ANIMATION).and_then(|a| enum_value(a, ANIMATION_TYPES)).unwrap_or(1);
            let entry = prop(h, FURNITURE_ENTRY).map_or(0, |e| bit_value(e, ENTRY_POINTS));
            NifValue::Struct(
                [
                    ("Offset".to_string(), xyz(tm[3])),
                    ("Heading".to_string(), NifValue::Float(heading(tm))),
                    ("Animation Type".to_string(), NifValue::UInt(animation)),
                    ("Entry Properties".to_string(), NifValue::UInt(entry)),
                ]
                .into_iter()
                .collect(),
            )
        })
        .collect::<Vec<_>>();
    let id = nif.add_block(FURNITURE, None);
    let b = &mut nif.blocks[id];
    b.set_field("Name", NifValue::String(marker.to_string()));
    b.set_field("Num Positions", NifValue::UInt(positions.len() as u64));
    b.set_field("Positions", NifValue::Array(positions));
    id
}

/// The node's typed fields, its multibound and its furniture markers (appended to its extra data).
pub(crate) fn write(nif: &mut NifFile, block: usize, scene: &Scene, index: usize, warnings: &mut Vec<String>) {
    let node = &scene.nodes[index];
    for field in FIELDS {
        let Some(text) = prop(node, field.prop) else { continue };
        if !field.fields.iter().all(|f| nif.blocks[block].get_field(f).is_some()) {
            continue;
        }
        let mut numbers: Vec<f64> = match field.kind {
            Kind::Numbers => text.split(',').filter_map(|n| n.trim().parse().ok()).collect(),
            Kind::Enum(names) => enum_value(text, names).map(|v| v as f64).into_iter().collect(),
            Kind::Bits(names) => vec![bit_value(text, names) as f64],
        };
        // Fresh blocks also hold other versions' members (NiBound's DIV2 AABB), so a default can
        // have more leaves than FO4 writes: fill in order, and only too many values is an error.
        let room: usize = field.fields.iter().map(|f| nif.blocks[block].get_field(f).map_or(0, |v| { let mut n = Vec::new(); leaves(v, &mut n); n.len() })).sum();
        if numbers.is_empty() || numbers.len() > room {
            warnings.push(format!("{}: {}={text} is not a valid value, not exported", node.name, field.prop));
            continue;
        }
        let mut numbers = numbers.drain(..);
        for f in field.fields {
            fill(nif.blocks[block].get_field_mut(f).expect("checked"), &mut numbers);
        }
    }
    let children: Vec<&SceneNode> = scene.nodes.iter().filter(|n| n.parent == Some(index) && is_helper(n)).collect();
    if nif.blocks[block].type_name == "BSMultiBoundNode" {
        let bound = children.iter().find_map(|h| prop(h, "nif_type").filter(|t| MULTIBOUND_TYPES.contains(t)).map(|t| write_multibound(nif, h, t)));
        nif.blocks[block].set_field("Multi Bound", NifValue::Ref(bound.map_or(-1, |b| b as i32)));
    } else if children.iter().any(|h| prop(h, "nif_type") != Some(FURNITURE)) {
        warnings.push(format!("{}: a multibound helper needs a BSMultiBoundNode parent (nif_type), skipped", node.name));
    }
    let furniture: Vec<&SceneNode> = children.into_iter().filter(|h| prop(h, "nif_type") == Some(FURNITURE)).collect();
    let mut markers: Vec<&str> = Vec::new();
    for marker in furniture.iter().map(|h| prop(h, FURNITURE_MARKER).unwrap_or("FRN")) {
        if !markers.contains(&marker) {
            markers.push(marker);
        }
    }
    for marker in markers {
        let helpers: Vec<&SceneNode> = furniture.iter().copied().filter(|h| prop(h, FURNITURE_MARKER).unwrap_or("FRN") == marker).collect();
        let id = write_furniture(nif, marker, &helpers);
        let mut list = array(nif.blocks[block].get_field("Extra Data List")).to_vec();
        list.push(NifValue::Ref(id as i32));
        nif.blocks[block].set_field("Num Extra Data List", NifValue::UInt(list.len() as u64));
        nif.blocks[block].set_field("Extra Data List", NifValue::Array(list));
    }
}
