//! The FO4 Tools "Scene" tab: the BGS plugin's scene utilities and modifiers (Behavior Graph Data,
//! Attach Techniques, Parent Attachment, Bone LOD, Switch Node, Lag Bone, Procedural Lightning,
//! Particle Settings) as editable rows over a node's user props, written in the forms import
//! reads and export writes (`extra:` props, node props, controller/particle block JSON).
//!
//! A row is `id \t group \t label \t kind \t value`; kinds: `bool`, `int`, `float`, `text`, `path`,
//! `list` (`;`-separated), `attach` (a list with a scene-node picker), `floats` (`,`-separated), `color` (`r,g,b,a`), `flags:A,B` (`A|B`).

use std::ffi::{CStr, CString, c_char};

use serde_json::{Value, json};

const BGED: &str = "extra:BSBehaviorGraphExtraData:BGED";
const ATTACH: &str = "extra:NiStringsExtraData:AttachT";
const PARENT: &str = "extra:NiStringExtraData:Prn";
const BONE_LOD: &str = "extra:BSBoneLODExtraData:BSBoneLOD";
const SWITCH_FLAGS: &str = "UpdateOnlyActiveChild,UpdateControllers";
const BSX: &str = "extra:BSXFlags:BSX";
/// FO4 BSX bits, lowest first.
const BSX_FLAGS: &str = "Animated,Havok,Ragdoll,Complex,Addon,EditorMarker,Dynamic,Articulated,NeedsTransformUpdates,ExternalEmit";

/// Extra data a row can hold as plain text: (block type, label). Types with their own rows above
/// (behavior graph, attach techniques, parent attachment, BSX, bone LOD) are not listed again.
const SIMPLE_EXTRA: [(&str, &str); 3] = [("NiStringExtraData", "String"), ("NiIntegerExtraData", "Integer"), ("NiFloatExtraData", "Float")];

fn simple_extra(key: &str) -> Option<(&'static str, &str)> {
    let (kind, name) = key.strip_prefix("extra:")?.rsplit_once(':')?;
    let (_, label) = SIMPLE_EXTRA.iter().find(|(t, _)| *t == kind)?;
    (key != PARENT).then_some((label, name))
}

/// `value` as the export reads it for that type, or why it is not one.
fn extra_value(label: &str, value: &str) -> Result<String, String> {
    match label {
        "Integer" => value.parse::<u32>().map(|v| v.to_string()).map_err(|_| format!("{value} is not a whole number")),
        "Float" => value.parse::<f32>().map(|v| v.to_string()).map_err(|_| format!("{value} is not a number")),
        _ => Ok(value.to_string()),
    }
}

fn bsx_key(props: &[(String, String)]) -> &str {
    props.iter().map(|(k, _)| k.as_str()).find(|k| k.starts_with("extra:BSXFlags")).unwrap_or(BSX)
}
const BLOCK_PROPS: [&str; 3] = ["controllers", "shader_controllers", crate::nif_particles::FIELDS];

/// Block types with editable fields, and the group they show under.
const BLOCK_GROUPS: [(&str, &str); 22] = [
    ("BSLagBoneController", "Lag Bone"),
    ("BSProceduralLightningController", "Procedural Lightning"),
    ("NiPSysEmitterCtlr", "Particles"),
    ("NiPSysData", "Particles"),
    ("NiPSysBoxEmitter", "Particles"),
    ("NiPSysSphereEmitter", "Particles"),
    ("NiPSysCylinderEmitter", "Particles"),
    ("NiPSysMeshEmitter", "Particles"),
    ("BSPSysArrayEmitter", "Particles"),
    ("BSPSysSimpleColorModifier", "Particles"),
    ("BSPSysLODModifier", "Particles"),
    ("BSPSysScaleModifier", "Particles"),
    ("BSPSysSubTexModifier", "Particles"),
    ("BSPSysInheritVelocityModifier", "Particles"),
    ("BSPSysRecycleBoundModifier", "Particles"),
    ("BSPSysStripUpdateModifier", "Particles"),
    ("BSWindModifier", "Particles"),
    ("NiPSysGravityModifier", "Particles"),
    ("NiPSysRotationModifier", "Particles"),
    ("NiPSysDragModifier", "Particles"),
    ("NiPSysGrowFadeModifier", "Particles"),
    ("NiPSysSpawnModifier", "Particles"),
];

/// Bookkeeping fields (timing, ordering, flags, counts) that are not settings.
fn is_setting(field: &str) -> bool {
    !(matches!(field, "Flags" | "Frequency" | "Phase" | "Start Time" | "Stop Time" | "Order" | "Active" | "Name" | "Group ID" | "Keep Flags" | "Compress Flags" | "Consistency Flags" | "BS Data Flags" | "Material CRC" | "Vertex Desc" | "Aspect Flags" | "Num Active")
        || field.starts_with("Num ")
        || field.starts_with("Has "))
}

pub(crate) fn props_of(buffer: &str) -> Vec<(String, String)> {
    buffer.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim_end_matches('\r').to_string())).collect()
}

pub(crate) fn get<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Replaces (or with None removes) every `key` line, appending when absent; other lines stay as they were.
pub(crate) fn put(buffer: &str, key: &str, value: Option<&str>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut done = false;
    for line in buffer.lines() {
        if line.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            if let (Some(v), false) = (value, done) {
                lines.push(format!("{key}={v}"));
            }
            done = true;
        } else {
            lines.push(line.trim_end_matches('\r').to_string());
        }
    }
    if let (Some(v), false) = (value, done) {
        lines.push(format!("{key}={v}"));
    }
    lines.join("\r\n")
}

fn row(out: &mut String, id: &str, group: &str, label: &str, kind: &str, value: &str) {
    out.push_str(&format!("{id}\t{group}\t{label}\t{kind}\t{}\n", value.replace(['\t', '\n', '\r'], " ")));
}

fn pair_list(props: &[(String, String)], key: &str, field: &str) -> Vec<Value> {
    let Some(pairs) = get(props, key).and_then(|v| serde_json::from_str::<Value>(v).ok()) else { return Vec::new() };
    pairs.as_array().into_iter().flatten().find(|p| p[0] == field).and_then(|p| p[1].as_array().cloned()).unwrap_or_default()
}

fn bone_lods(props: &[(String, String)]) -> Vec<String> {
    pair_list(props, BONE_LOD, "BoneLOD Info")
        .iter()
        .filter_map(|e| {
            let members = e["{}"].as_array()?;
            let member = |name: &str| members.iter().find(|m| m[0] == name).map(|m| m[1].clone());
            Some(format!("{},{}", member("Distance")?.as_u64()?, member("Bone Name")?.as_str()?))
        })
        .collect()
}

/// `r,g,b,a` / `x,y,z,w` member order for plain struct values; None for other objects.
fn struct_order(map: &serde_json::Map<String, Value>) -> Option<&'static [&'static str]> {
    [&["r", "g", "b", "a"][..], &["r", "g", "b"], &["x", "y", "z", "w"], &["x", "y", "z"]]
        .into_iter()
        .find(|order| order.len() == map.len() && order.iter().all(|k| map.get(*k).is_some_and(Value::is_number)))
}

const TAGGED: [&str; 5] = ["$vec3", "$vec4", "$color3", "$color4", "$quat"];

/// Kind and display value of a settings value; None for references, strings and nested data.
fn describe(value: &Value) -> Option<(&'static str, String)> {
    let join = |v: Vec<f64>| v.iter().map(f64::to_string).collect::<Vec<_>>().join(",");
    Some(match value {
        Value::Bool(b) => ("bool", (*b as u8).to_string()),
        Value::Number(n) if n.is_f64() => ("float", n.as_f64()?.to_string()),
        Value::Number(n) => ("int", n.to_string()),
        Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_number) => ("floats", join(items.iter().filter_map(Value::as_f64).collect())),
        Value::Object(map) => {
            if let Some(order) = struct_order(map) {
                (if order[0] == "r" { "color" } else { "floats" }, join(order.iter().map(|k| map[*k].as_f64().unwrap_or(0.0)).collect()))
            } else {
                let (tag, inner) = map.iter().next()?;
                let kind = if tag.contains("color") { "color" } else { "floats" };
                if map.len() != 1 || !TAGGED.contains(&tag.as_str()) {
                    return None;
                }
                (kind, join(inner.as_array()?.iter().filter_map(Value::as_f64).collect()))
            }
        }
        _ => return None,
    })
}

/// `value` parsed into the shape of `old` (int stays int, float stays float, structs keep members).
fn reshape(old: &Value, text: &str) -> Result<Value, String> {
    let numbers: Vec<f64> = text.split(',').map(|n| n.trim().parse::<f64>().map_err(|_| format!("not a number: {n}"))).collect::<Result<_, _>>()?;
    let first = *numbers.first().ok_or("empty value")?;
    let number = |n: f64, like: &Value| if like.as_f64().is_some_and(|_| like.is_f64()) { json!(n) } else if like.is_i64() && !like.is_u64() { json!(n as i64) } else { json!(n.max(0.0) as u64) };
    Ok(match old {
        Value::Bool(_) => json!(first != 0.0),
        Value::Number(_) => number(first, old),
        Value::Array(items) => Value::Array(numbers.iter().zip(items.iter().chain(std::iter::repeat(items.last().unwrap_or(&Value::Null)))).map(|(n, like)| number(*n, like)).collect()),
        Value::Object(map) => match struct_order(map) {
            Some(order) => Value::Object(order.iter().zip(&numbers).map(|(k, n)| (k.to_string(), json!(n))).collect()),
            None => {
                let (tag, _) = map.iter().next().ok_or("empty value")?;
                json!({ tag.clone(): numbers })
            }
        },
        _ => return Err("not an editable value".into()),
    })
}

fn key_row(out: &mut String, prop: &str, data: u64, group: &str, label: &str, block: &Value) {
    let keys = block["Data"]["Keys"].as_array().cloned().unwrap_or_default();
    let text: Vec<String> = keys.iter().map(|k| format!("{},{}", k["Time"], k["Value"])).collect();
    row(out, &format!("keys|{prop}|{data}"), group, label, "list", &text.join(";"));
}

/// The sequences' keyed lightning signals (Generation, Mutation, ...): rows on the export root,
/// where the `sequence_controllers:` props live.
fn lightning_signal_rows(out: &mut String, props: &[(String, String)]) {
    for (prop, text) in props.iter().filter(|(k, _)| k.starts_with(crate::nif_controllers::SEQUENCE_PREFIX)) {
        let Ok(doc) = serde_json::from_str::<Value>(text) else { continue };
        let sequence = &prop[crate::nif_controllers::SEQUENCE_PREFIX.len()..];
        let blocks = doc["blocks"].as_array().cloned().unwrap_or_default();
        for entry in doc["controlled"].as_array().into_iter().flatten().filter(|e| e["Controller Type"] == "BSProceduralLightningController") {
            let Some(index) = entry["Interpolator"]["$b"].as_u64() else { continue };
            let Some(interp) = blocks.get(index as usize) else { continue };
            let title = format!("{} ({sequence}) {}", entry["Node Name"].as_str().unwrap_or(""), entry["Interpolator ID"].as_str().unwrap_or(""));
            if let Some(data) = interp["Data"]["$b"].as_u64() {
                key_row(out, prop, data, "Procedural Lightning", &format!("{title} keys (time,value per line)"), &blocks[data as usize]);
            } else if let Some((kind, value)) = describe(&interp["Value"]).filter(|_| interp["Value"].as_f64().is_some_and(|v| v.abs() < 1e30)) {
                row(out, &format!("blk|{prop}|{index}|Value"), "Procedural Lightning", &title, kind, &value);
            }
        }
    }
}

fn block_rows(out: &mut String, props: &[(String, String)]) {
    for prop in BLOCK_PROPS {
        let Some(doc) = get(props, prop).and_then(|v| serde_json::from_str::<Value>(v).ok()) else { continue };
        let blocks = doc["blocks"].as_array().cloned().unwrap_or_default();
        if prop == crate::nif_particles::FIELDS {
            // The particle system's own fields: distance fades (near/far begin/end).
            for (field, value) in doc["fields"].as_object().into_iter().flatten().filter(|(f, _)| is_setting(f)) {
                if let Some((kind, text)) = describe(value) {
                    row(out, &format!("blk|{prop}|f|{field}"), "Particles", &format!("Particle System: {field}"), kind, &text);
                }
            }
        }
        for (index, block) in blocks.iter().enumerate() {
            let kind_name = block["$type"].as_str().unwrap_or_default();
            let Some((_, group)) = BLOCK_GROUPS.iter().find(|(t, _)| *t == kind_name) else { continue };
            let title = block["Name"].as_str().unwrap_or(kind_name);
            for (field, value) in block.as_object().into_iter().flatten().filter(|(f, _)| !f.starts_with('$') && is_setting(f)) {
                if let Some(items) = value.as_array().filter(|a| a.len() > 4 && a.iter().all(Value::is_number)) {
                    let text: Vec<String> = items.iter().filter_map(Value::as_f64).map(|v| v.to_string()).collect();
                    row(out, &format!("blk|{prop}|{index}|{field}"), group, &format!("{title}: {field} (one per line)"), "list", &text.join(";"));
                    continue;
                }
                if let Some(items) = value.as_array().filter(|a| !a.is_empty() && a.iter().all(|v| matches!(v, Value::Object(m) if struct_order(m).is_some()))) {
                    for (n, item) in items.iter().enumerate() {
                        if let Some((kind, text)) = describe(item) {
                            row(out, &format!("blk|{prop}|{index}|{field}[{n}]"), group, &format!("{title}: {field} {}", n + 1), kind, &text);
                        }
                    }
                    continue;
                }
                if let Some((kind, text)) = describe(value) {
                    row(out, &format!("blk|{prop}|{index}|{field}"), group, &format!("{title}: {field}"), kind, &text);
                    continue;
                }
                // A constant float interpolator (e.g. an emitter controller's birth rate) edits as its value.
                let Some(target) = value["$b"].as_u64().and_then(|k| blocks.get(k as usize).map(|b| (k, b))) else { continue };
                let (k, interp) = target;
                if let Some(data) = interp["Data"]["$b"].as_u64().filter(|&d| blocks.get(d as usize).is_some_and(|b| b["$type"] == "NiFloatData")) {
                    key_row(out, prop, data, group, &format!("{title}: {} keys (time,value per line)", if kind_name == "NiPSysEmitterCtlr" { "Birth Rate" } else { field.as_str() }), &blocks[data as usize]);
                } else if interp["$type"] == "NiFloatInterpolator" && interp["Value"].as_f64().is_some_and(|v| v.abs() < 1e30) {
                    let label = if kind_name == "NiPSysEmitterCtlr" { "Birth Rate".to_string() } else { field.clone() };
                    row(out, &format!("blk|{prop}|{k}|Value"), group, &format!("{title}: {label}"), "float", &interp["Value"].to_string());
                }
            }
        }
    }
}

/// Editable rows for a node's prop buffer. `root`: the export root (behavior graph, attach
/// techniques, parent attachment, bone LOD and the leaf-anim root type live there, as the BGS
/// exporter put them). `triangles`: the node's triangle count, or -1 for a node without a mesh.
pub fn rows(buffer: &str, root: bool, triangles: i64) -> String {
    let props = props_of(buffer);
    let mut out = String::new();
    let nif_type = get(&props, "nif_type");
    if root {
        let (path, base) = get(&props, BGED).map_or(("", "0"), |v| v.rsplit_once(';').unwrap_or((v, "0")));
        row(&mut out, "bged_path", "Behavior Graph", "Graph file (Meshes-relative .hkx)", "path", path);
        row(&mut out, "bged_base", "Behavior Graph", "Controls base skeleton", "bool", base);
        let techniques: Vec<String> = pair_list(&props, ATTACH, "Data").iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        row(&mut out, "attach", "Attach Techniques", "Techniques (NamedNode&<node>, one per line)", "attach", &techniques.join(";"));
        row(&mut out, "parent", "Parent Attachment", "Parent bone to attach to", "text", get(&props, PARENT).unwrap_or(""));
        let bits = get(&props, bsx_key(&props)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let set: Vec<&str> = BSX_FLAGS.split(',').enumerate().filter(|(i, _)| bits >> i & 1 == 1).map(|(_, name)| name).collect();
        row(&mut out, "bsx", "BSX Flags", "Flags", &format!("flags:{BSX_FLAGS}"), &set.join("|"));
        row(&mut out, "leaf_anim", "Root", "BSLeafAnimNode root", "bool", if nif_type == Some("BSLeafAnimNode") { "1" } else { "0" });
        row(&mut out, "bone_lod", "Bone LOD", "Bones (distance,bone per line)", "list", &bone_lods(&props).join(";"));
        lightning_signal_rows(&mut out, &props);
    }
    if triangles < 0 && matches!(nif_type, None | Some("NiNode" | "NiSwitchNode")) {
        let on = nif_type == Some("NiSwitchNode");
        row(&mut out, "switch", "Switch Node", "NiSwitchNode (one child shows)", "bool", if on { "1" } else { "0" });
        if on {
            row(&mut out, "switch_index", "Switch Node", "Active child index", "int", get(&props, "switch_index").unwrap_or("0"));
            row(&mut out, "switch_flags", "Switch Node", "Flags", &format!("flags:{SWITCH_FLAGS}"), get(&props, "switch_flags").unwrap_or(""));
        }
    }
    if triangles >= 0 && matches!(nif_type, None | Some("BSTriShape" | "BSMeshLODTriShape")) {
        let on = nif_type == Some("BSMeshLODTriShape");
        row(&mut out, "mesh_lod", "Mesh LOD", "BSMeshLODTriShape", "bool", if on { "1" } else { "0" });
        if on {
            row(&mut out, "lod_sizes", "Mesh LOD", &format!("LOD0/1/2 triangles (sum = {triangles})"), "floats", get(&props, "lod_sizes").unwrap_or("0,0,0"));
        }
    }
    for (key, value) in &props {
        if let Some((label, name)) = simple_extra(key) {
            row(&mut out, &format!("extra|{key}"), "Extra Data", &format!("{name} ({label}; empty removes it)"), "text", value);
        }
    }
    row(&mut out, "extra_add", "Extra Data", "Add: String, Integer or Float, then Name=value (Integer:Count=3)", "text", "");
    block_rows(&mut out, &props);
    // Diffuse, dimmer and frustum live on the real Max light or camera; switch rows are above.
    for (key, value) in props.iter().filter(|(k, _)| crate::nif_nodes::is_node_prop(k) && !matches!(k.as_str(), "light_diffuse" | "light_dimmer" | "camera_frustum" | "switch_flags" | "switch_index")) {
        row(&mut out, &format!("prop|{key}"), "Node Data", key, "text", value);
    }
    out
}

fn on(value: &str) -> bool {
    matches!(value.trim(), "1" | "true" | "True" | "on")
}

fn set_block(buffer: &str, prop: &str, index: &str, field: &str, value: &str) -> Result<String, String> {
    let props = props_of(buffer);
    let mut doc: Value = serde_json::from_str(get(&props, prop).ok_or_else(|| format!("no {prop} prop"))?).map_err(|e| e.to_string())?;
    if index != "f" && field.ends_with(']') {
        let (name, n) = field.trim_end_matches(']').split_once('[').ok_or_else(|| format!("bad field {field}"))?;
        let i: usize = index.parse().map_err(|_| format!("bad block index {index}"))?;
        let n: usize = n.parse().map_err(|_| format!("bad field {field}"))?;
        let slot = doc["blocks"].get_mut(i).and_then(|b| b.get_mut(name)).and_then(|a| a.get_mut(n)).ok_or_else(|| format!("{prop}: no field {field}"))?;
        *slot = reshape(slot, value)?;
        return Ok(put(buffer, prop, Some(&doc.to_string())));
    }
    let slot = if index == "f" {
        doc["fields"].get_mut(field)
    } else {
        let i: usize = index.parse().map_err(|_| format!("bad block index {index}"))?;
        doc["blocks"].get_mut(i).and_then(|b| b.get_mut(field))
    };
    let slot = slot.ok_or_else(|| format!("{prop}: no field {field}"))?;
    if slot.as_array().is_some_and(|a| a.len() > 4 && a.iter().all(Value::is_number)) {
        let numbers: Vec<f64> = value.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(|n| n.parse().map_err(|_| format!("not a number: {n}"))).collect::<Result<_, _>>()?;
        if numbers.is_empty() {
            return Err(format!("{field}: at least one value"));
        }
        let count = numbers.len();
        *slot = json!(numbers);
        let block = &mut doc["blocks"][index.parse::<usize>().map_err(|_| format!("bad block index {index}"))?];
        if let Some(num) = block.get_mut(&format!("Num {field}")) {
            *num = json!(count);
        }
        return Ok(put(buffer, prop, Some(&doc.to_string())));
    }
    *slot = reshape(slot, value)?;
    Ok(put(buffer, prop, Some(&doc.to_string())))
}

/// New keys for a NiFloatData / NiBoolData block; each keeps the tangents of the old key at its index.
fn set_keys(buffer: &str, prop: &str, data: &str, value: &str) -> Result<String, String> {
    let props = props_of(buffer);
    let mut doc: Value = serde_json::from_str(get(&props, prop).ok_or_else(|| format!("no {prop} prop"))?).map_err(|e| e.to_string())?;
    let i: usize = data.parse().map_err(|_| format!("bad block index {data}"))?;
    let group = doc["blocks"].get_mut(i).and_then(|b| b.get_mut("Data")).ok_or_else(|| format!("{prop}: block {i} has no keys"))?;
    let old = group["Keys"].as_array().cloned().unwrap_or_default();
    let template = old.last().cloned().ok_or("no key to take the format from")?;
    let mut keys = Vec::new();
    for (n, line) in value.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()).enumerate() {
        let (time, v) = line.split_once(',').ok_or_else(|| format!("key '{line}': expected time,value"))?;
        let parse = |t: &str| t.trim().parse::<f64>().map_err(|_| format!("key '{line}': not a number"));
        let mut key = old.get(n).cloned().unwrap_or_else(|| template.clone());
        key["Time"] = json!(parse(time)?);
        key["Value"] = if key["Value"].is_f64() { json!(parse(v)?) } else { json!(parse(v)? as u64) };
        keys.push(key);
    }
    keys.windows(2).all(|w| w[0]["Time"].as_f64() <= w[1]["Time"].as_f64()).then_some(()).ok_or("keys must be in time order")?;
    group["Num Keys"] = json!(keys.len());
    group["Keys"] = Value::Array(keys);
    Ok(put(buffer, prop, Some(&doc.to_string())))
}

/// The buffer with row `id` set to `value` (a row's display form).
pub fn set(buffer: &str, id: &str, value: &str, triangles: i64) -> Result<String, String> {
    let props = props_of(buffer);
    let value = value.trim();
    Ok(match id {
        "bged_path" | "bged_base" => {
            let (path, base) = get(&props, BGED).map_or(("", "0"), |v| v.rsplit_once(';').unwrap_or((v, "0")));
            let (path, base) = if id == "bged_path" { (value.replace('/', "\\"), base.to_string()) } else { (path.to_string(), (on(value) as u8).to_string()) };
            put(buffer, BGED, (!path.is_empty()).then(|| format!("{path};{base}")).as_deref())
        }
        "attach" => {
            let items: Vec<&str> = value.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()).collect();
            put(buffer, ATTACH, (!items.is_empty()).then(|| json!([["Num Strings", items.len()], ["Data", items]]).to_string()).as_deref())
        }
        "parent" => put(buffer, PARENT, (!value.is_empty()).then_some(value)),
        "extra_add" => {
            if value.is_empty() {
                return Ok(buffer.to_string());
            }
            let parsed = value.split_once(':').and_then(|(label, rest)| Some((label.trim(), rest.split_once('=')?)));
            let Some((label, (name, text))) = parsed else { return Err("write it as Type:Name=value, e.g. String:Tag=abc".into()) };
            let kind = SIMPLE_EXTRA.iter().find(|(_, l)| l.eq_ignore_ascii_case(label)).ok_or(format!("{label} is not String, Integer or Float"))?;
            let name = name.trim();
            if name.is_empty() {
                return Err("the extra data needs a name".into());
            }
            put(buffer, &format!("extra:{}:{name}", kind.0), Some(&extra_value(kind.1, text.trim())?))
        }
        _ if id.starts_with("extra|") => {
            let key = &id["extra|".len()..];
            let (label, _) = simple_extra(key).ok_or(format!("{key} is not editable extra data"))?;
            put(buffer, key, if value.is_empty() { None } else { Some(extra_value(label, value)?) }.as_deref())
        }
        "bsx" => {
            let mut bits = 0u64;
            for name in value.split('|').map(str::trim).filter(|s| !s.is_empty()) {
                bits |= 1 << BSX_FLAGS.split(',').position(|f| f == name).ok_or(format!("unknown BSX flag {name}"))?;
            }
            put(buffer, bsx_key(&props), (bits != 0).then(|| bits.to_string()).as_deref())
        }
        "leaf_anim" => put(buffer, "nif_type", Some(if on(value) { "BSLeafAnimNode" } else { "NiNode" })),
        "bone_lod" => {
            let mut info = Vec::new();
            for line in value.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()) {
                let (distance, bone) = line.split_once(',').ok_or_else(|| format!("bone LOD '{line}': expected distance,bone"))?;
                let distance: u64 = distance.trim().parse().map_err(|_| format!("bone LOD '{line}': distance is not a whole number"))?;
                info.push(json!({ "{}": [["Distance", distance], ["Bone Name", bone.trim()]] }));
            }
            put(buffer, BONE_LOD, (!info.is_empty()).then(|| json!([["BoneLOD Count", info.len()], ["BoneLOD Info", info]]).to_string()).as_deref())
        }
        "switch" if on(value) => {
            let b = put(buffer, "nif_type", Some("NiSwitchNode"));
            let b = put(&b, "switch_flags", Some(get(&props, "switch_flags").unwrap_or("UpdateOnlyActiveChild|UpdateControllers")));
            put(&b, "switch_index", Some(get(&props, "switch_index").unwrap_or("0")))
        }
        "switch" => put(&put(&put(buffer, "nif_type", Some("NiNode")), "switch_flags", None), "switch_index", None),
        "switch_index" => put(buffer, "switch_index", Some(&value.parse::<u32>().map_err(|_| format!("switch index '{value}' is not a whole number"))?.to_string())),
        "switch_flags" => put(buffer, "switch_flags", Some(value)),
        "mesh_lod" if on(value) => put(&put(buffer, "nif_type", Some("BSMeshLODTriShape")), "lod_sizes", Some(get(&props, "lod_sizes").map_or(format!("{},0,0", triangles.max(0)), str::to_string).as_str())),
        "mesh_lod" => put(&put(buffer, "nif_type", Some("BSTriShape")), "lod_sizes", None),
        "lod_sizes" => {
            let sizes: Vec<u64> = value.split(',').map(|n| n.trim().parse::<f64>().map(|n| n.max(0.0) as u64).map_err(|_| format!("LOD size '{n}' is not a number"))).collect::<Result<_, _>>()?;
            let sizes: Vec<String> = sizes.iter().chain(std::iter::repeat(&0)).take(3).map(u64::to_string).collect();
            put(buffer, "lod_sizes", Some(&sizes.join(",")))
        }
        other => {
            let mut parts = other.splitn(4, '|');
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some("blk"), Some(prop), Some(index), Some(field)) if BLOCK_PROPS.contains(&prop) || prop.starts_with(crate::nif_controllers::SEQUENCE_PREFIX) => set_block(buffer, prop, index, field, value)?,
                (Some("keys"), Some(prop), Some(data), None) => set_keys(buffer, prop, data, value)?,
                (Some("prop"), Some(key), None, None) if crate::nif_nodes::is_node_prop(key) => put(buffer, key, Some(value)),
                _ => return Err(format!("unknown scene field {other}")),
            }
        }
    })
}

fn c_text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

/// `rows` over a NUL-terminated prop buffer; free with `mc_string_free`.
///
/// # Safety
/// `props` is NULL or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_fields(props: *const c_char, root: i32, triangles: i64) -> *mut c_char {
    CString::new(rows(&c_text(props), root != 0, triangles)).unwrap_or_default().into_raw()
}

/// The buffer with row `id` set; NULL (mc_last_error) when the id or value is bad. Free with `mc_string_free`.
///
/// # Safety
/// Strings are NULL or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_field_set(props: *const c_char, id: *const c_char, value: *const c_char, triangles: i64) -> *mut c_char {
    match set(&c_text(props), &c_text(id), &c_text(value), triangles) {
        Ok(text) => CString::new(text).unwrap_or_default().into_raw(),
        Err(e) => {
            crate::set_error(e);
            std::ptr::null_mut()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::{Scene, read_scene};

    fn buffer(props: &[(String, String)]) -> String {
        props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\r\n")
    }

    fn value_of(rows: &str, id: &str) -> Option<String> {
        rows.lines().map(|l| l.split('\t').collect::<Vec<_>>()).find(|r| r[0] == id).map(|r| r[4].to_string())
    }

    fn set_props(scene: &mut Scene, node: usize, edits: &[(&str, &str)]) {
        let mut b = buffer(&scene.nodes[node].props);
        for (id, value) in edits {
            b = set(&b, id, value, scene.nodes[node].mesh.as_ref().map_or(-1, |m| m.triangles.len() as i64)).unwrap();
        }
        scene.nodes[node].props = props_of(&b);
    }

    #[test]
    fn root_fields_write_the_bgs_extra_data_and_read_back() {
        let mut b = set("nif_type=NiNode", "bged_path", "Actors/Deathclaw/Behaviors/x.hkx", -1).unwrap();
        b = set(&b, "bged_base", "1", -1).unwrap();
        b = set(&b, "attach", "NamedNode&Head\nNamedNode&RArm_Hand", -1).unwrap();
        b = set(&b, "parent", "WEAPON", -1).unwrap();
        b = set(&b, "bone_lod", "1504,L_RibHelper;2500,LLeg_Toe1", -1).unwrap();
        b = set(&b, "leaf_anim", "1", -1).unwrap();
        let props = props_of(&b);
        assert_eq!(get(&props, BGED), Some("Actors\\Deathclaw\\Behaviors\\x.hkx;1"));
        assert_eq!(get(&props, ATTACH), Some(r#"[["Num Strings",2],["Data",["NamedNode&Head","NamedNode&RArm_Hand"]]]"#));
        assert_eq!(get(&props, PARENT), Some("WEAPON"));
        assert_eq!(get(&props, "nif_type"), Some("BSLeafAnimNode"));
        let rows = rows(&b, true, -1);
        assert_eq!(value_of(&rows, "bone_lod").as_deref(), Some("1504,L_RibHelper;2500,LLeg_Toe1"));
        assert_eq!(value_of(&rows, "attach").as_deref(), Some("NamedNode&Head;NamedNode&RArm_Hand"));
        let bsx = set(&b, "bsx", "Havok|Dynamic", -1).unwrap();
        assert_eq!(get(&props_of(&bsx), BSX), Some("66"));
        assert_eq!(value_of(&super::rows(&bsx, true, -1), "bsx").as_deref(), Some("Havok|Dynamic"));
        let imported = set("extra:BSXFlags:Other=3", "bsx", "Animated", -1).unwrap();
        assert_eq!(imported, "extra:BSXFlags:Other=1");
        assert!(!set(&bsx, "bsx", "", -1).unwrap().contains("BSXFlags") && set(&b, "bsx", "Nope", -1).is_err());
        let extra = set(&set("", "extra_add", "integer: Count = 3", -1).unwrap(), "extra_add", "String:Tag=a=b", -1).unwrap();
        assert_eq!(extra, "extra:NiIntegerExtraData:Count=3\r\nextra:NiStringExtraData:Tag=a=b");
        assert_eq!(value_of(&super::rows(&extra, false, -1), "extra|extra:NiIntegerExtraData:Count").as_deref(), Some("3"));
        let edited = set(&extra, "extra|extra:NiIntegerExtraData:Count", "7", -1).unwrap();
        assert!(edited.contains("Count=7") && set(&extra, "extra|extra:NiIntegerExtraData:Count", "x", -1).is_err());
        assert_eq!(set(&edited, "extra|extra:NiIntegerExtraData:Count", "", -1).unwrap(), "extra:NiStringExtraData:Tag=a=b");
        assert!(set("", "extra_add", "Blob:X=1", -1).is_err() && set("", "extra_add", "String:=1", -1).is_err());
        assert!(!super::rows(&b, true, -1).contains("extra|extra:NiStringExtraData:Prn"));
        let cleared = set(&set(&b, "parent", "", -1).unwrap(), "bged_path", "", -1).unwrap();
        assert!(!cleared.contains("Prn") && !cleared.contains("BGED"), "{cleared}");
        assert!(set(&b, "bone_lod", "far,Head", -1).is_err());
    }

    /// Edits through the rows reach the written NIF blocks (vanilla brahmin pack lag bones, angler
    /// plant switch, eyebot lightning, mist particles, skeleton bone LOD).
    #[test]
    fn edits_reach_the_exported_blocks_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let load = |f: &str| read_scene(&std::fs::read(std::path::Path::new(&root).join("meshes").join(f)).unwrap(), "").unwrap();
        let written = |scene: &Scene| nif_core_native::model::NifFile::from_bytes(&crate::nif_export::write_scene(scene).unwrap().0, None).unwrap();
        let block = |nif: &nif_core_native::model::NifFile, t: &str| nif.blocks.iter().find(|b| b.type_name == t).cloned().unwrap_or_else(|| panic!("no {t}"));
        let num = |b: &nif_core_native::model::NifBlock, f: &str| crate::nif_import::number(b.get_field(f), f64::NAN);

        let mut pack = load("actors/brahmin/characterassets/packbase01.nif");
        let lag = pack.nodes.iter().position(|n| n.name == "BaseLagBone").unwrap();
        let rows = rows(&buffer(&pack.nodes[lag].props), false, -1);
        assert_eq!(value_of(&rows, "blk|controllers|0|Linear Velocity").as_deref(), Some("10.100000381469727"), "{rows}");
        set_props(&mut pack, lag, &[("blk|controllers|0|Linear Velocity", "20"), ("blk|controllers|0|Maximum Distance", "7.5")]);
        let nif = written(&pack);
        let ctrl = block(&nif, "BSLagBoneController");
        assert_eq!((num(&ctrl, "Linear Velocity"), num(&ctrl, "Maximum Distance")), (20.0, 7.5));

        let mut plant = load("landscape/plants/bloodleaf01.nif");
        let switch = plant.nodes.iter().position(|n| n.props.iter().any(|(k, v)| k == "nif_type" && v == "NiSwitchNode")).unwrap();
        assert_eq!(value_of(&rows_for(&plant, switch), "switch").as_deref(), Some("1"));
        set_props(&mut plant, switch, &[("switch_index", "1"), ("switch_flags", "UpdateControllers")]);
        let node = block(&written(&plant), "NiSwitchNode");
        assert_eq!((num(&node, "Index"), num(&node, "Switch Node Flags")), (1.0, 2.0));

        let mut eyebot = load("actors/eyebot/characterassets/eyebotbigdigao.nif");
        let bolt = eyebot.nodes.iter().position(|n| n.name == "ProceduralGeometry").unwrap();
        assert!(rows_for(&eyebot, bolt).contains("Procedural Lightning\t"));
        set_props(&mut eyebot, bolt, &[("blk|controllers|0|Subdivisions", "4"), ("blk|controllers|0|Width", "2.5"), ("blk|controllers|0|Fade Main Bolt", "0")]);
        let ctrl = block(&written(&eyebot), "BSProceduralLightningController");
        assert_eq!((num(&ctrl, "Subdivisions"), num(&ctrl, "Width"), num(&ctrl, "Fade Main Bolt")), (4.0, 2.5, 0.0));
        let root_rows = rows_for(&eyebot, 0);
        assert_eq!(value_of(&root_rows, "bged_path").as_deref(), Some("GenericBehaviors\\CharFXAttachBurst\\CharFXAttachBurst.hkx"));
        assert_eq!(value_of(&root_rows, "attach").as_deref(), Some("NamedNode&BDexploHelper"));

        let mut mist = load("effects/attachfxmist01.nif");
        let system = mist.nodes.iter().position(|n| n.name == "BitsDefucus").unwrap();
        let rows = rows_for(&mist, system);
        let color = rows.lines().find(|l| l.starts_with("blk|nif_fields|") && l.contains("\tcolor\t")).expect("a colour row").split('\t').next().unwrap().to_string();
        assert_eq!(value_of(&rows, "blk|controllers|8|Value").as_deref(), Some("9.899999618530273"), "birth rate");
        set_props(&mut mist, system, &[("blk|nif_fields|3|Life Span", "4"), ("blk|controllers|8|Value", "20"), ("blk|nif_fields|f|Far End", "900"), (&color, "1,0,0,0.5")]);
        let nif = written(&mist);
        assert_eq!(num(&block(&nif, "NiPSysBoxEmitter"), "Life Span"), 4.0);
        assert!(nif.blocks.iter().any(|b| b.type_name == "NiFloatInterpolator" && num(b, "Value") == 20.0));
        assert_eq!(num(&block(&nif, "NiParticleSystem"), "Far End"), 900.0);

        let mut rain = load("effects/rain/rain_rainsplashground_generica.nif");
        let system = rain.nodes.iter().position(|n| n.name == "PCloud_rainSplashA").unwrap();
        let rows = rows_for(&rain, system);
        let scales = rows.lines().find(|l| l.contains("Scales (one per line)")).expect("scales row").split('\t').next().unwrap().to_string();
        let colour = rows.lines().find(|l| l.contains("Colors 2\t")).expect("colour stop").split('\t').next().unwrap().to_string();
        set_props(&mut rain, system, &[(&scales, "1\n2\n0.5"), (&colour, "0.5,0.25,1,0.75")]);
        let nif = written(&rain);
        let scale = block(&nif, "BSPSysScaleModifier");
        assert_eq!(num(&scale, "Num Scales"), 3.0);
        assert!(format!("{:?}", scale.get_field("Scales")).contains("0.5"));
        let stops = format!("{:?}", block(&nif, "BSPSysSimpleColorModifier").get_field("Colors"));
        assert!(stops.contains("0.25"), "{stops}");

        let mut beam = load("effects/lasersmallbeamltblue.nif");
        let rows = rows_for(&beam, 0);
        let arc = rows.lines().find(|l| l.contains("ArcOffset keys")).expect("keyed arc offset").split('\t').next().unwrap().to_string();
        assert!(rows.contains("Generation"), "{rows}");
        set_props(&mut beam, 0, &[(&arc, "0,1\n0.5,70\n1,3")]);
        let back = read_scene(&crate::nif_export::write_scene(&beam).unwrap().0, "").unwrap();
        assert!(rows_for(&back, 0).contains("0.5,70.0;1.0,3.0"), "keyed signal survives the round trip");

        let mut skeleton = load("actors/character/characterassets/skeleton.nif");
        assert_eq!(value_of(&rows_for(&skeleton, 0), "bone_lod").as_deref(), Some("1504,L_RibHelper;2500,LLeg_Toe1;3500,LArm_UpperTwist1"));
        set_props(&mut skeleton, 0, &[("bone_lod", "1000,Head")]);
        let lod = block(&written(&skeleton), "BSBoneLODExtraData");
        assert_eq!(num(&lod, "BoneLOD Count"), 1.0);
        assert!(format!("{:?}", lod.get_field("BoneLOD Info")).contains("Head"));
    }

    #[test]
    fn node_data_rows_edit_the_props() {
        let b = "nif_type=NiCamera\r\ncamera_lod_adjust=1\r\ncamera_frustum=-1,1,1,-1,1,50";
        let rows = rows(b, false, -1);
        assert_eq!(value_of(&rows, "prop|camera_lod_adjust").as_deref(), Some("1"));
        assert_eq!(value_of(&rows, "prop|camera_frustum"), None, "edited on the Max camera");
        assert!(set(b, "prop|camera_lod_adjust", "0.5", -1).unwrap().contains("camera_lod_adjust=0.5"));
        assert!(set(b, "prop|not_a_field", "0.5", -1).is_err());
    }

    fn rows_for(scene: &Scene, node: usize) -> String {
        rows(&buffer(&scene.nodes[node].props), scene.nodes[node].parent.is_none(), scene.nodes[node].mesh.as_ref().map_or(-1, |m| m.triangles.len() as i64))
    }
}
