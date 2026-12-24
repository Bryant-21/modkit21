//! Extra data blocks the scene has no dedicated prop form for (BSBound, BSEyeCenterExtraData,
//! NiBinaryExtraData, BSClothExtraData, BSPositionData, ...) kept verbatim: every field but the name
//! as a JSON prop value, which export turns back into the same block. Byte blobs are hex.

use indexmap::IndexMap;
use nif_core_native::model::{NifBlock, NifValue};
use serde_json::{Value, json};

fn f32s(v: &[f32]) -> Value {
    Value::Array(v.iter().map(|&c| json!(f64::from(c))).collect())
}

fn to_json(value: &NifValue) -> Value {
    match value {
        NifValue::Null => Value::Null,
        NifValue::Bool(b) => json!(b),
        NifValue::UInt(u) => json!(u),
        NifValue::Float(f) if f.is_finite() => json!(f),
        NifValue::Float(f) => json!({ "x": f.to_bits() }),
        NifValue::Int(i) => json!({ "i": i }),
        NifValue::FloatNan(bits) => json!({ "n": bits }),
        NifValue::String(s) => json!(s),
        NifValue::Char(s) => json!({ "ch": s }),
        NifValue::Ref(r) => json!({ "r": r }),
        NifValue::Vec3(v) => json!({ "v3": f32s(v) }),
        NifValue::Vec4(v) => json!({ "v4": f32s(v) }),
        NifValue::Color3(v) => json!({ "c3": f32s(v) }),
        NifValue::Color4(v) => json!({ "c4": f32s(v) }),
        NifValue::Quaternion(v) => json!({ "q": f32s(v) }),
        NifValue::Matrix33(m) => json!({ "m3": f32s(m.as_flattened()) }),
        NifValue::Matrix44(m) => json!({ "m4": f32s(m.as_flattened()) }),
        NifValue::Bytes(b) => json!({ "h": b.iter().map(|x| format!("{x:02x}")).collect::<String>() }),
        NifValue::Array(items) => Value::Array(items.iter().map(to_json).collect()),
        NifValue::Struct(members) => json!({ "{}": pairs(members.iter()) }),
    }
}

/// Fields as `[name, value]` pairs: JSON objects would lose the field order.
fn pairs<'a>(fields: impl Iterator<Item = (&'a String, &'a NifValue)>) -> Value {
    Value::Array(fields.map(|(k, v)| json!([k, to_json(v)])).collect())
}

fn floats<const N: usize>(v: &Value) -> Option<[f32; N]> {
    v.as_array()?.iter().map(|c| c.as_f64().map(|c| c as f32)).collect::<Option<Vec<_>>>()?.try_into().ok()
}

fn from_pairs(v: &Value) -> Option<IndexMap<String, NifValue>> {
    v.as_array()?.iter().map(|p| Some((p.get(0)?.as_str()?.to_string(), from_json(p.get(1)?)?))).collect()
}

fn from_json(v: &Value) -> Option<NifValue> {
    Some(match v {
        Value::Null => NifValue::Null,
        Value::Bool(b) => NifValue::Bool(*b),
        Value::Number(n) if n.is_f64() => NifValue::Float(n.as_f64()?),
        Value::Number(n) => NifValue::UInt(n.as_u64()?),
        Value::String(s) => NifValue::String(s.clone()),
        Value::Array(items) => NifValue::Array(items.iter().map(from_json).collect::<Option<_>>()?),
        Value::Object(tagged) => {
            let (tag, inner) = tagged.iter().next()?;
            match tag.as_str() {
                "x" => NifValue::Float(f64::from_bits(inner.as_u64()?)),
                "i" => NifValue::Int(inner.as_i64()?),
                "n" => NifValue::FloatNan(inner.as_u64()?),
                "ch" => NifValue::Char(inner.as_str()?.to_string()),
                "r" => NifValue::Ref(i32::try_from(inner.as_i64()?).ok()?),
                "v3" => NifValue::Vec3(floats(inner)?),
                "v4" => NifValue::Vec4(floats(inner)?),
                "c3" => NifValue::Color3(floats(inner)?),
                "c4" => NifValue::Color4(floats(inner)?),
                "q" => NifValue::Quaternion(floats(inner)?),
                "m3" => {
                    let m: [f32; 9] = floats(inner)?;
                    NifValue::Matrix33(std::array::from_fn(|r| std::array::from_fn(|c| m[r * 3 + c])))
                }
                "m4" => {
                    let m: [f32; 16] = floats(inner)?;
                    NifValue::Matrix44(std::array::from_fn(|r| std::array::from_fn(|c| m[r * 4 + c])))
                }
                "h" => {
                    let hex = inner.as_str()?;
                    NifValue::Bytes((0..hex.len()).step_by(2).map(|i| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect::<Option<_>>()?)
                }
                "{}" => NifValue::Struct(from_pairs(inner)?),
                _ => return None,
            }
        }
    })
}

/// The block's fields (all but `Name`, which the prop key carries) as the `extra:` prop value.
pub fn encode(block: &NifBlock) -> String {
    pairs(block.fields.iter().filter(|(k, _)| k.as_str() != "Name")).to_string()
}

/// The fields `encode` wrote; None when `text` is not that form (an older `<Type>` placeholder).
pub fn decode(text: &str) -> Option<IndexMap<String, NifValue>> {
    from_pairs(&serde_json::from_str(text).ok()?)
}

/// BSTreeNode bone lists (node names, `,`-joined) and shapes without vertex data (particle mesh
/// emitters keep their vertices in BSPositionData): `vertices,triangles` and the bounding sphere.
const TREE_BONES: [(&str, &str, &str); 2] = [("tree_bones1", "Num Bones 1", "Bones 1"), ("tree_bones2", "Num Bones 2", "Bones")];
const EMPTY_SHAPE: &str = "empty_shape";

pub fn node_props(nif: &nif_core_native::model::NifFile, block: &NifBlock, has_mesh: bool, props: &mut Vec<(String, String)>) {
    use crate::nif_import::{array, link, member, number, point, text};
    raw_segments(block, props);
    nan_uvs(block, props);
    if block.type_name == "BSTreeNode" {
        for (prop, _, field) in TREE_BONES {
            let names: Vec<&str> = array(block.get_field(field)).iter().filter_map(|b| nif.get_block(link(Some(b))?)).map(|b| text(b, "Name")).collect();
            props.push((prop.into(), names.join(",")));
        }
    }
    if !has_mesh && block.get_field("Vertex Desc").is_some() {
        let sphere = block.get_field("Bounding Sphere");
        let [x, y, z] = point(sphere.and_then(|s| member(s, "Center")));
        let counts = ["Num Vertices", "Num Triangles"].map(|f| number(block.get_field(f), 0.0) as u64);
        props.push((EMPTY_SHAPE.into(), format!("{},{};{x},{y},{z},{}", counts[0], counts[1], number(sphere.and_then(|s| member(s, "Radius")), 0.0))));
    }
}

/// BSSubIndexTriShape segment fields kept verbatim when they don't map onto the triangles (vanilla
/// BaseMaleHeadBrows: 2 segments covering 2 of 128 triangles), so the shape keeps its type.
const SEGMENT_RAW: &str = "segment_raw";
// Num Primitives is left out: the writer derives it from the triangles.
const SEGMENT_FIELDS: [&str; 4] = ["Num Segments", "Total Segments", "Segment", "Segment Data"];

fn raw_segments(block: &NifBlock, props: &mut Vec<(String, String)>) {
    if block.type_name == "BSSubIndexTriShape" && !props.iter().any(|(k, _)| k == crate::nif_import::SEGMENT_PARTS) {
        props.push((SEGMENT_RAW.into(), pairs(block.fields.iter().filter(|(k, _)| SEGMENT_FIELDS.contains(&k.as_str()))).to_string()));
    }
}

pub fn has_raw_segments(props: &[(String, String)]) -> bool {
    props.iter().any(|(k, _)| k == SEGMENT_RAW)
}

pub fn write_raw_segments(nif: &mut nif_core_native::model::NifFile, block: usize, props: &[(String, String)]) {
    if let Some(fields) = props.iter().find(|(k, _)| k == SEGMENT_RAW).and_then(|(_, v)| decode(v)) {
        for (k, v) in fields {
            nif.blocks[block].set_field(&k, v);
        }
    }
}

pub fn is_empty_shape(props: &[(String, String)]) -> bool {
    props.iter().any(|(k, _)| k == EMPTY_SHAPE)
}

pub fn write_empty_shape(nif: &mut nif_core_native::model::NifFile, block: usize, props: &[(String, String)]) -> bool {
    let Some((_, value)) = props.iter().find(|(k, _)| k == EMPTY_SHAPE) else { return false };
    let (counts, sphere) = value.split_once(';').unwrap_or((value, ""));
    let n: Vec<u64> = counts.split(',').map(|c| c.parse().unwrap_or(0)).collect();
    let s: Vec<f64> = sphere.split(',').map(|c| c.parse().unwrap_or(0.0)).collect();
    let f = |i: usize| NifValue::Float(s.get(i).copied().unwrap_or(0.0));
    let center = [("x", f(0)), ("y", f(1)), ("z", f(2))].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let b = &mut nif.blocks[block];
    b.set_field("Bounding Sphere", NifValue::Struct([("Center".to_string(), NifValue::Struct(center)), ("Radius".to_string(), f(3))].into_iter().collect()));
    b.set_field("Vertex Desc", NifValue::Int(0));
    b.set_field("Num Vertices", NifValue::UInt(n.first().copied().unwrap_or(0)));
    b.set_field("Num Triangles", NifValue::UInt(n.get(1).copied().unwrap_or(0)));
    b.set_field("Data Size", NifValue::UInt(0));
    true
}

/// NaN UV halves, which Max can't carry (import makes them 0): `x,y,z,u,v;...` by position (Max
/// reorders vertices), raw half bits or `-` for a channel that isn't NaN.
const NAN_UVS: &str = "nan_uvs";

fn nan_uvs(block: &NifBlock, props: &mut Vec<(String, String)>) {
    use crate::nif_import::{array, member, point};
    let raw = |uv: Option<&NifValue>, k: &str| match uv.and_then(|uv| member(uv, k)) {
        Some(NifValue::Int(bits)) => Some(*bits),
        _ => None,
    };
    let text = |c: Option<i64>| c.map_or("-".to_string(), |b| b.to_string());
    let list: Vec<String> = array(block.get_field("Vertex Data"))
        .iter()
        .filter_map(|v| {
            let uv = member(v, "UV");
            let (u, w) = (raw(uv, "u"), raw(uv, "v"));
            let [x, y, z] = point(member(v, "Vertex"));
            (u.is_some() || w.is_some()).then(|| format!("{x},{y},{z},{},{}", text(u), text(w)))
        })
        .collect();
    if !list.is_empty() {
        props.push((NAN_UVS.into(), list.join(";")));
    }
}

/// Puts the NaN bits back on the written vertices at those positions whose channel is still 0 (an
/// edited UV stays as edited).
pub fn write_nan_uvs(nif: &mut nif_core_native::model::NifFile, block: usize, props: &[(String, String)]) {
    use crate::nif_import::{array, member, point};
    let Some((_, list)) = props.iter().find(|(k, _)| k == NAN_UVS) else { return };
    let mut vertices = array(nif.blocks[block].get_field("Vertex Data")).to_vec();
    for entry in list.split(';') {
        let f: Vec<&str> = entry.split(',').collect();
        let [Ok(x), Ok(y), Ok(z)] = [f[0], f[1], f[2]].map(str::parse::<f64>) else { continue };
        for vertex in &mut vertices {
            let p = point(member(vertex, "Vertex"));
            if (p[0] - x).abs() > 1e-2 || (p[1] - y).abs() > 1e-2 || (p[2] - z).abs() > 1e-2 {
                continue;
            }
            let NifValue::Struct(fields) = vertex else { continue };
            let Some(NifValue::Struct(uv)) = fields.get_mut("UV") else { continue };
            for (channel, bits) in [("u", f[3]), ("v", f[4])] {
                if let (Some(NifValue::Float(value)), Ok(bits)) = (uv.get(channel), bits.parse::<i64>())
                    && *value == 0.0
                {
                    uv.insert(channel.to_string(), NifValue::Int(bits));
                }
            }
        }
    }
    nif.blocks[block].set_field("Vertex Data", NifValue::Array(vertices));
}

pub fn finish_tree_nodes(nif: &mut nif_core_native::model::NifFile, scene: &crate::nif_import::Scene, blocks: &[Option<usize>]) {
    let block_of = |name: &str| scene.nodes.iter().zip(blocks).find(|(n, b)| n.name == name && b.is_some()).and_then(|(_, b)| *b);
    for (node, block) in scene.nodes.iter().zip(blocks) {
        let Some(block) = *block else { continue };
        if nif.blocks[block].type_name != "BSTreeNode" {
            continue;
        }
        for (prop, count, field) in TREE_BONES {
            let names = node.props.iter().find(|(k, _)| k == prop).map_or("", |(_, v)| v.as_str());
            let ids: Vec<NifValue> = names.split(',').filter(|n| !n.is_empty()).filter_map(block_of).map(|b| NifValue::Ref(b as i32)).collect();
            nif.blocks[block].set_field(count, NifValue::UInt(ids.len() as u64));
            nif.blocks[block].set_field(field, NifValue::Array(ids));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_value_kind_survives_encode_decode() {
        let mut block = NifBlock::new(0, "BSClothExtraData");
        let fields = [
            ("Name", NifValue::String("Cloth".into())),
            ("A", NifValue::UInt(7)),
            ("B", NifValue::Int(-3)),
            ("C", NifValue::Float(1.0)),
            ("D", NifValue::Float(f64::INFINITY)),
            ("E", NifValue::FloatNan(0x7FC0_0000)),
            ("F", NifValue::Bytes(vec![0, 1, 0xAB, 0xFF])),
            ("G", NifValue::Vec3([0.1, -2.5, 3.0])),
            ("H", NifValue::Matrix33([[1.0, 0.0, 0.0], [0.0, 0.3, 0.0], [0.0, 0.0, 1.0]])),
            ("I", NifValue::Ref(-1)),
            ("J", NifValue::Struct([("z".to_string(), NifValue::Bool(true)), ("a".to_string(), NifValue::Null)].into_iter().collect())),
            ("K", NifValue::Array(vec![NifValue::Float(0.1), NifValue::String("x".into())])),
        ];
        for (k, v) in fields.clone() {
            block.fields.insert(k.into(), v);
        }
        let decoded = decode(&encode(&block)).expect("decodes");
        let expected: IndexMap<String, NifValue> = fields.into_iter().skip(1).map(|(k, v)| (k.to_string(), v)).collect();
        assert_eq!(decoded, expected);
        assert!(decode("<BSBound>").is_none());
    }
}
