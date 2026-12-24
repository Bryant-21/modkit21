//! Controller keys as Max animation. Shader float/colour and light controllers become one node prop
//! per track, which import puts on a Max track and export reads back:
//! `anim_track:<id>=<float|color>;<custom|dimmer|color>;<interpolation>;<label>;<seq>@t:v,...;...`
//! (`seq` empty for a lone controller, times in seconds from the sequence start, colour values
//! `r g b`). Lone NiTransformControllers are per-frame locals in `Scene::lone`.
//!
//! The controller blocks themselves stay in `nif_controllers`' props; export only touches their key
//! data when what comes back from Max differs from it, so an unedited file keeps its blocks exactly.

use std::collections::{BTreeMap, HashMap};

use indexmap::IndexMap;
use nif_core_native::model::{NifFile, NifValue};

use crate::nif_anim::{FPS, fill_track, sample_transform};
use crate::nif_import::{Scene, array, link, member, number, point, text};
use crate::xform::{self, Tm};

pub const PREFIX: &str = "anim_track:";
pub const LONE_TRANSFORM: &str = "lone_transform";
const TICKS: f64 = 4800.0;

/// A node's local transforms from time 0 every 1/30 s, the last frame at `stop`.
pub struct LoneTrack {
    pub node: usize,
    pub stop: f64,
    pub frames: Vec<Tm>,
}

fn frame_count(stop: f64) -> usize {
    (stop * FPS).round() as usize + 1
}

fn frame_time(k: usize, stop: f64) -> f64 {
    (k as f64 / FPS).min(stop)
}

/// (`float`|`color`, the Max track it goes on) for block types with a track.
fn classify(controller: &nif_core_native::model::NifBlock) -> Option<(&'static str, &'static str)> {
    Some(match controller.type_name.as_str() {
        "BSLightingShaderPropertyFloatController" | "BSEffectShaderPropertyFloatController" | "NiLightRadiusController" => ("float", "custom"),
        "BSLightingShaderPropertyColorController" | "BSEffectShaderPropertyColorController" => ("color", "custom"),
        "NiLightDimmerController" => ("float", "dimmer"),
        // 0 = diffuse: the colour a Max light has; ambient keys stay a custom track.
        "NiLightColorController" if number(controller.get_field("Target Color"), 0.0) == 0.0 => ("color", "color"),
        "NiLightColorController" => ("color", "custom"),
        _ => return None,
    })
}

fn label(controller: &nif_core_native::model::NifBlock) -> String {
    let variable = ["Controlled Variable", "Controlled Color"].iter().find_map(|f| controller.get_field(f)).map_or(String::new(), |v| format!(" {}", number(Some(v), 0.0)));
    format!("{}{variable}", controller.type_name.replace("Property", "").replace("Controller", ""))
}

fn key_data(nif: &NifFile, interpolator: Option<usize>) -> Option<usize> {
    let data = link(nif.get_block(interpolator?)?.get_field("Data"))?;
    matches!(nif.get_block(data)?.type_name.as_str(), "NiFloatData" | "NiPosData").then_some(data)
}

fn value_text(value: Option<&NifValue>, color: bool) -> String {
    if color {
        let p = point(value);
        format!("{} {} {}", p[0], p[1], p[2])
    } else {
        number(value, 0.0).to_string()
    }
}

fn in_range(t: f64, range: Option<(f64, f64)>) -> bool {
    range.is_none_or(|(start, stop)| t >= start && t <= stop + 0.5 / TICKS)
}

fn keys_text(nif: &NifFile, data: usize, color: bool, range: Option<(f64, f64)>) -> String {
    let start = range.map_or(0.0, |r| r.0);
    let keys = array(nif.blocks[data].get_field("Data").and_then(|d| member(d, "Keys")));
    let kept = keys.iter().filter(|k| in_range(number(member(k, "Time"), 0.0), range));
    kept.map(|k| format!("{}:{}", number(member(k, "Time"), 0.0) - start, value_text(member(k, "Value"), color))).collect::<Vec<_>>().join(",")
}

fn interpolation(nif: &NifFile, data: usize) -> u64 {
    number(nif.blocks[data].get_field("Data").and_then(|d| member(d, "Interpolation")), 1.0) as u64
}

fn field_text(entry: &NifValue, field: &str) -> String {
    match member(entry, field) {
        Some(NifValue::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn entry_id(entry: &NifValue) -> String {
    ["Controller Type", "Property Type", "Controller ID", "Interpolator ID"].map(|f| field_text(entry, f)).join("|")
}

struct Found {
    kind: &'static str,
    target: &'static str,
    interpolation: u64,
    label: String,
    segments: Vec<String>,
}

fn add(tracks: &mut BTreeMap<(usize, String), Found>, node: usize, id: String, found: Found) {
    tracks.entry((node, id)).and_modify(|t| t.segments.extend(found.segments.clone())).or_insert(found);
}

pub(crate) fn read(nif: &NifFile, node_of_block: &HashMap<usize, usize>, scene: &mut Scene) {
    let mut tracks = BTreeMap::new();
    let mut sequenced = std::collections::HashSet::new();
    let mut seen_names = std::collections::HashSet::new();
    if let Some(manager) = nif.blocks.iter().find(|b| b.type_name == "NiControllerManager") {
        for sequence in array(manager.get_field("Controller Sequences")).iter().filter_map(|v| nif.get_block(link(Some(v))?)) {
            let name = text(sequence, "Name").to_string();
            let repeated = !seen_names.insert(name.clone());
            let range = (number(sequence.get_field("Start Time"), 0.0), number(sequence.get_field("Stop Time"), 0.0));
            for entry in array(sequence.get_field("Controlled Blocks")) {
                let controller = link(member(entry, "Controller"));
                let Some((kind, target)) = controller.and_then(|c| classify(&nif.blocks[c])) else { continue };
                sequenced.extend(controller);
                // shortcut: a repeated sequence name or one with ';'/'@' has no key segment; its keys stay NIF-block data.
                if repeated || name.contains([';', '@']) {
                    continue;
                }
                let (Some(node), Some(data)) = (scene.nodes.iter().position(|n| n.name == field_text(entry, "Node Name")), key_data(nif, link(member(entry, "Interpolator")))) else { continue };
                let keys = keys_text(nif, data, kind == "color", Some(range));
                if keys.is_empty() {
                    continue;
                }
                let found = Found { kind, target, interpolation: interpolation(nif, data), label: label(&nif.blocks[controller.expect("classified")]), segments: vec![format!("{name}@{keys}")] };
                add(&mut tracks, node, entry_id(entry), found);
            }
        }
    }
    let mut owned: Vec<(usize, usize)> = node_of_block.iter().map(|(&b, &n)| (b, n)).collect();
    owned.sort();
    for &(block, node) in &owned {
        for (key, field) in crate::nif_controllers::OWNERS {
            let owner = match field {
                None => Some(block),
                Some(f) => link(nif.blocks[block].get_field(f)),
            };
            for (i, controller) in owner.map_or(Vec::new(), |o| crate::nif_controllers::chain(nif, o)).into_iter().enumerate() {
                let Some((kind, target)) = classify(&nif.blocks[controller]).filter(|_| !sequenced.contains(&controller)) else { continue };
                let Some(data) = key_data(nif, link(nif.blocks[controller].get_field("Interpolator"))) else { continue };
                let found = Found { kind, target, interpolation: interpolation(nif, data), label: label(&nif.blocks[controller]), segments: vec![format!("@{}", keys_text(nif, data, kind == "color", None))] };
                add(&mut tracks, node, format!("lone|{key}|{i}"), found);
            }
        }
    }
    for ((node, id), t) in tracks {
        scene.nodes[node].props.push((format!("{PREFIX}{id}"), format!("{};{};{};{};{}", t.kind, t.target, t.interpolation, t.label, t.segments.join(";"))));
    }
    read_lone_transforms(nif, &owned, scene);
}

fn group_stop(group: Option<&NifValue>) -> f64 {
    array(group.and_then(|g| member(g, "Keys"))).iter().map(|k| number(member(k, "Time"), 0.0)).fold(0.0, f64::max)
}

fn data_stop(data: &nif_core_native::model::NifBlock) -> f64 {
    let rotations = array(data.get_field("Quaternion Keys")).iter().map(|k| number(member(k, "Time"), 0.0));
    let euler = array(data.get_field("XYZ Rotations")).iter().map(|g| group_stop(Some(g)));
    rotations.chain(euler).chain([group_stop(data.get_field("Translations")), group_stop(data.get_field("Scales"))]).fold(0.0, f64::max)
}

fn lone_interpolator(nif: &NifFile, chain: impl IntoIterator<Item = usize>) -> Option<(usize, usize)> {
    chain.into_iter().filter(|&c| nif.blocks[c].type_name == "NiTransformController").find_map(|c| {
        let interpolator = link(nif.blocks[c].get_field("Interpolator")).filter(|&i| nif.blocks[i].type_name == "NiTransformInterpolator")?;
        Some((interpolator, link(nif.blocks[interpolator].get_field("Data")).filter(|&d| nif.blocks[d].type_name == "NiTransformData")?))
    })
}

fn read_lone_transforms(nif: &NifFile, owned: &[(usize, usize)], scene: &mut Scene) {
    let in_sequence: std::collections::HashSet<usize> = scene.sequences.iter().flat_map(|s| s.tracks.iter().map(|t| t.node)).collect();
    // By node: parents first, so Max keys each child against its parent's keyed pose.
    let mut by_node = owned.to_vec();
    by_node.sort_by_key(|&(_, node)| node);
    for (block, node) in by_node {
        let Some((interpolator, data)) = lone_interpolator(nif, crate::nif_controllers::chain(nif, block)).filter(|_| !in_sequence.contains(&node)) else { continue };
        let stop = data_stop(&nif.blocks[data]);
        if stop <= 0.0 {
            continue;
        }
        let rest = xform::to_pose(&scene.nodes[node].local);
        let frames = (0..frame_count(stop)).map(|k| sample_transform(nif, &nif.blocks[interpolator], &rest, frame_time(k, stop))).collect();
        scene.lone.push(LoneTrack { node, stop, frames });
        scene.nodes[node].props.push((LONE_TRANSFORM.into(), stop.to_string()));
    }
}

fn parse_value(text: &str, color: bool) -> Option<[f64; 3]> {
    if color {
        let mut parts = text.split(' ').map(|p| p.trim().parse::<f64>());
        Some([parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?])
    } else {
        Some([text.trim().parse().ok()?, 0.0, 0.0])
    }
}

fn parse_keys(list: &str, color: bool) -> Vec<(i64, [f64; 3])> {
    let mut keys: Vec<(i64, [f64; 3])> = Vec::new();
    for (t, v) in list.split(',').filter_map(|k| k.split_once(':')) {
        let (Ok(t), Some(v)) = (t.trim().parse::<f64>(), parse_value(v, color)) else { continue };
        let tick = (t * TICKS).round() as i64;
        keys.retain(|k| k.0 != tick);
        keys.push((tick, v));
    }
    keys.sort_by_key(|k| k.0);
    keys
}

fn same_value(a: &[f64; 3], b: &[f64; 3]) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= 1e-5 * (1.0 + b[i].abs()))
}

fn set_member(key: &mut NifValue, field: &str, value: NifValue) {
    if let NifValue::Struct(members) = key {
        members.insert(field.to_string(), value);
    }
}

/// Writes `incoming` over the in-range keys of `data`, unless they are what the block already holds.
fn apply_keys(nif: &mut NifFile, data: usize, incoming: &[(i64, [f64; 3])], color: bool, range: Option<(f64, f64)>) {
    let start = range.map_or(0.0, |r| r.0);
    let Some(group) = nif.blocks[data].get_field("Data").cloned() else { return };
    let old = array(member(&group, "Keys")).to_vec();
    let time = |k: &NifValue| number(member(k, "Time"), 0.0);
    let kept: Vec<NifValue> = old.iter().filter(|k| in_range(time(k), range)).cloned().collect();
    let as_ticks = |k: &NifValue| ((time(k) - start) * TICKS).round() as i64;
    let value = |k: &NifValue| if color { point(member(k, "Value")) } else { [number(member(k, "Value"), 0.0), 0.0, 0.0] };
    let mut stored: Vec<(i64, [f64; 3])> = Vec::new();
    for key in &kept {
        stored.retain(|s| s.0 != as_ticks(key));
        stored.push((as_ticks(key), value(key)));
    }
    if incoming.is_empty() || (stored.len() == incoming.len() && stored.iter().zip(incoming).all(|(a, b)| a.0 == b.0 && same_value(&a.1, &b.1))) {
        return;
    }
    let mut rebuilt = Vec::with_capacity(incoming.len());
    for (i, (tick, v)) in incoming.iter().enumerate() {
        // shortcut: quadratic/TBC keys keep the tangents of the old key at the same index, new keys get flat ones.
        let mut key = kept.get(i).or(kept.last()).cloned().unwrap_or_else(|| NifValue::Struct(IndexMap::new()));
        set_member(&mut key, "Time", NifValue::Float(*tick as f64 / TICKS + start));
        let new_value = if color { NifValue::Struct(["x", "y", "z"].iter().zip(v).map(|(k, c)| (k.to_string(), NifValue::Float(*c))).collect()) } else { NifValue::Float(v[0]) };
        set_member(&mut key, "Value", new_value);
        if i >= kept.len() {
            for tangent in ["Forward", "Backward"] {
                if member(&key, tangent).is_some() {
                    let flat = if color { NifValue::Struct(["x", "y", "z"].iter().map(|k| (k.to_string(), NifValue::Float(0.0))).collect()) } else { NifValue::Float(0.0) };
                    set_member(&mut key, tangent, flat);
                }
            }
        }
        rebuilt.push(key);
    }
    let keys: Vec<NifValue> = old.iter().filter(|k| time(k) < start).cloned().chain(rebuilt).chain(old.iter().filter(|k| !in_range(time(k), range) && time(k) >= start).cloned()).collect();
    let mut group = group;
    set_member(&mut group, "Num Keys", NifValue::UInt(keys.len() as u64));
    set_member(&mut group, "Keys", NifValue::Array(keys));
    nif.blocks[data].set_field("Data", group);
}

fn split_track(value: &str) -> Option<(bool, Vec<&str>)> {
    let mut parts = value.split(';');
    let color = parts.next()? == "color";
    parts.nth(2)?;
    Some((color, parts.collect()))
}

pub(crate) fn write(nif: &mut NifFile, scene: &Scene, blocks: &[Option<usize>], chains: &HashMap<(usize, String), Vec<usize>>) {
    for (index, node) in scene.nodes.iter().enumerate() {
        for (key, value) in node.props.iter().filter(|(k, _)| k.starts_with(PREFIX)) {
            let Some((color, segments)) = split_track(value) else { continue };
            let id = &key[PREFIX.len()..];
            for segment in segments {
                let (sequence, list) = segment.split_once('@').unwrap_or(("", segment));
                let incoming = parse_keys(list, color);
                if let Some(lone) = id.strip_prefix("lone|") {
                    let (owner, i) = lone.split_once('|').unwrap_or((lone, "0"));
                    let controller = i.parse::<usize>().ok().and_then(|i| chains.get(&(index, owner.to_string()))?.get(i).copied());
                    if let Some(data) = key_data(nif, controller.and_then(|c| link(nif.blocks[c].get_field("Interpolator")))) {
                        apply_keys(nif, data, &incoming, color, None);
                    }
                    continue;
                }
                let found = nif.blocks.iter().find(|b| b.type_name == "NiControllerSequence" && text(b, "Name") == sequence).and_then(|s| {
                    let entry = array(s.get_field("Controlled Blocks")).iter().find(|e| field_text(e, "Node Name") == node.name && entry_id(e) == id)?;
                    Some(((number(s.get_field("Start Time"), 0.0), number(s.get_field("Stop Time"), 0.0)), key_data(nif, link(member(entry, "Interpolator")))?))
                });
                if let Some((range, data)) = found {
                    apply_keys(nif, data, &incoming, color, Some(range));
                }
            }
        }
    }
    for track in &scene.lone {
        let Some(chain) = blocks[track.node].and_then(|_| chains.get(&(track.node, "controllers".to_string()))) else { continue };
        let Some((interpolator, data)) = lone_interpolator(nif, chain.iter().copied()) else { continue };
        let rest = xform::to_pose(&scene.nodes[track.node].local);
        let times: Vec<f64> = (0..track.frames.len()).map(|k| frame_time(k, track.stop)).collect();
        let edited = track.frames.iter().zip(&times).any(|(frame, t)| !same_tm(frame, &sample_transform(nif, &nif.blocks[interpolator], &rest, *t)));
        if edited {
            fill_track(nif, interpolator, data, &track.frames, &times);
        }
    }
}

fn same_tm(a: &Tm, b: &Tm) -> bool {
    (0..4).all(|r| (0..3).all(|c| (a[r][c] - b[r][c]).abs() <= if r == 3 { 0.01 } else { 1e-3 }))
}

/// # Safety
/// `scene` live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_lone_count(scene: *const crate::McScene) -> i32 {
    unsafe { &*scene }.scene.lone.len() as i32
}

/// Frame count of lone track `index`; `node` receives its scene node.
///
/// # Safety
/// `scene` live, `index` in range, `node` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_lone_frames(scene: *const crate::McScene, index: i32, node: *mut i32) -> i32 {
    let track = &unsafe { &*scene }.scene.lone[index as usize];
    unsafe { *node = track.node as i32 };
    track.frames.len() as i32
}

/// Copies lone track `index`'s frames (12 floats each).
///
/// # Safety
/// `scene` live, `index` in range, `out` holds 12 floats per frame.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_lone_copy(scene: *const crate::McScene, index: i32, out: *mut f32) {
    let track = &unsafe { &*scene }.scene.lone[index as usize];
    let out = unsafe { std::slice::from_raw_parts_mut(out, track.frames.len() * 12) };
    for (slot, value) in out.iter_mut().zip(track.frames.iter().flatten().flatten()) {
        *slot = *value as f32;
    }
}

/// Max's per-frame locals for a node's lone controller, compared with its keys at write time.
///
/// # Safety
/// `export` live, `node` from `mc_export_node`, `locals` holds 12 floats per frame.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_lone_track(export: *mut crate::McExport, node: i32, stop: f32, frames: i32, locals: *const f32) {
    let locals = unsafe { std::slice::from_raw_parts(locals, frames as usize * 12) };
    let frames = locals.chunks_exact(12).map(|f| std::array::from_fn(|r| std::array::from_fn(|c| f64::from(f[r * 3 + c])))).collect();
    unsafe { &mut *export }.scene.lone.push(LoneTrack { node: node as usize, stop: f64::from(stop), frames });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::read_scene;

    fn prop<'a>(scene: &'a Scene, node: usize, key: &str) -> Option<&'a str> {
        scene.nodes[node].props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Spotlight sequences (shader float/colour, light dimmer/colour), an edit that reaches only its
    /// data block, lone shader keys and a lone transform.
    #[test]
    fn tracks_read_and_write_back_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let load = |f: &str| read_scene(&std::fs::read(format!("{root}/Meshes/{f}")).unwrap(), "").unwrap();
        let written = |s: &Scene| NifFile::from_bytes(&crate::nif_export::write_scene(s).unwrap().0, None).unwrap();

        let mut lounger = load("lights/memorylounger01light.nif");
        let light = lounger.nodes.iter().position(|n| n.name == "object0").unwrap();
        let id = "anim_track:NiLightDimmerController|||";
        let value = prop(&lounger, light, id).unwrap().to_string();
        assert!(value.starts_with("float;dimmer;2;") && value.contains("Enter@0:0,") && value.contains("Exit@"), "{value}");

        let before = written(&lounger);
        let rounded: Vec<String> = value.split(';').map(|s| {
            let Some((name, list)) = s.split_once('@') else { return s.to_string() };
            let keys: Vec<String> = list.split(',').map(|k| { let (t, v) = k.split_once(':').unwrap(); format!("{}:{v}", (t.parse::<f64>().unwrap() * TICKS).round() / TICKS) }).collect();
            format!("{name}@{}", keys.join(","))
        }).collect();
        lounger.nodes[light].props.retain(|(k, _)| k != id);
        lounger.nodes[light].props.push((id.into(), rounded.join(";")));
        let dump = |n: &NifFile, t: &str| n.blocks.iter().filter(|b| b.type_name == t).map(|b| format!("{:?}", b.fields)).collect::<Vec<_>>();
        assert_eq!(dump(&before, "NiFloatData"), dump(&written(&lounger), "NiFloatData"));

        let edited = rounded.join(";").replace("Exit@0:1,", "Exit@0:0.25,");
        lounger.nodes[light].props.retain(|(k, _)| k != id);
        lounger.nodes[light].props.push((id.into(), edited));
        let after = written(&lounger);
        let changed: Vec<_> = dump(&before, "NiFloatData").into_iter().zip(dump(&after, "NiFloatData")).filter(|(a, b)| a != b).collect();
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert!(changed[0].1.contains("0.25"), "{changed:?}");
        assert_eq!(dump(&before, "NiPosData"), dump(&after, "NiPosData"));

        let spotlight = load("lights/spotlightcombatzone01/spotlightcombatzone01.nif");
        let all: Vec<&str> = spotlight.nodes.iter().flat_map(|n| n.props.iter().filter(|(k, _)| k.starts_with(PREFIX)).map(|(_, v)| v.as_str())).collect();
        assert!(all.iter().any(|v| v.starts_with("color;color;")), "{all:?}");
        assert!(all.iter().any(|v| v.starts_with("color;custom;")), "{all:?}");
        assert!(all.iter().any(|v| v.starts_with("float;custom;")), "{all:?}");

        let water = load("landscape/water/marshscuml01.nif");
        assert!(water.nodes.iter().any(|n| n.props.iter().any(|(k, v)| k.starts_with("anim_track:lone|shader_controllers|") && v.contains(";@"))));

        let mut camera = load("vatscameras/bulletflybycam01.nif");
        assert_eq!(camera.lone.len(), 1);
        assert_eq!(prop(&camera, camera.lone[0].node, LONE_TRANSFORM).map(|s| s.parse::<f64>().unwrap() as i64), Some(17));
        let transform = |n: &NifFile| dump(n, "NiTransformData");
        let original = transform(&written(&camera));
        camera.lone[0].frames[3][3][0] += 25.0;
        let mut moved = written(&camera);
        assert_ne!(original, transform(&moved));
        let back = read_scene(&moved.to_bytes().unwrap(), "").unwrap();
        assert!((back.lone[0].frames[3][3][0] - camera.lone[0].frames[3][3][0]).abs() < 0.01);
    }
}
