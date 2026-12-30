//! C ABI linked statically into the native 3ds Max plugin. Header: `include/max_core.h`.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};

use havok_native::animation::parsers::{SkeletonRecord, parse_skeleton_xml};
use havok_native::api::havok_hkx_to_xml;

pub mod body;
pub mod clip;
pub mod composite;
pub mod even_quads;
pub mod events;
pub mod bend;
pub mod export;
pub mod export_jobs;
pub mod facegen;
pub mod finger_ik;
pub mod hair_physics;
pub mod inline_material;
pub mod lathe;
pub mod material;
pub mod mesh_tools;
pub mod ngon_loops;
pub mod star_fans;
pub mod nif_anim;
pub mod nif_cloth;
mod nif_cloth_geometry;
pub mod nif_cloth_new;
pub mod nif_legacy;
pub mod nif_collision;
pub mod nif_controllers;
pub mod nif_light_camera;
pub mod nif_particles;
pub mod nif_tracks;
pub mod nif_visibility;
pub mod nif_export;
pub mod nif_extra;
pub mod nif_import;
pub mod nif_nodes;
pub mod nif_preview;
pub mod nif_shaders;
pub mod preset_steps;
pub mod presets;
pub mod ragdoll;
pub mod bone_map;
pub mod clip_detect;
pub mod retarget;
pub mod retarget_abi;
pub mod skeleton_limbs;
pub mod scene_create;
pub mod scene_fields;
pub mod sub_segments;
pub mod rig;
pub mod third_person;
pub mod tube_pattern;
pub mod rail;
pub mod knurl;
pub mod strip;
pub mod cut;
pub mod thread;
pub mod cable;
pub mod hole;
pub mod outline_extrude;
pub mod wrap;
pub mod xform;

pub struct McClip {
    sampled: clip::SampledClip,
    events: Vec<CString>,
    warnings: Vec<CString>,
}

fn c_strings(texts: impl Iterator<Item = String>) -> Vec<CString> {
    texts.map(|t| CString::new(t.replace('\0', " ")).unwrap_or_default()).collect()
}

/// Samples a Havok animation on `skeleton` (world transforms per frame, root motion applied).
/// Null on failure.
///
/// # Safety
/// `skeleton` must be a live handle; `path` a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_load(skeleton: *const McSkeleton, path: *const c_char) -> *mut McClip {
    let skeleton = unsafe { &*skeleton };
    let Ok(path) = (unsafe { CStr::from_ptr(path) }).to_str() else {
        set_error("path is not UTF-8");
        return std::ptr::null_mut();
    };
    let result = std::fs::read(path)
        .map_err(|e| format!("{path}: {e}"))
        .and_then(|bytes| clip::sample_clip(&bytes, &skeleton.record).map_err(|e| format!("{path}: {e}")));
    match result {
        Ok(sampled) => {
            let events = c_strings(sampled.events.iter().map(|(_, text)| text.clone()));
            let warnings = c_strings(sampled.warnings.iter().cloned());
            Box::into_raw(Box::new(McClip { sampled, events, warnings }))
        }
        Err(message) => {
            set_error(message);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `clip` must come from `mc_clip_load` (or be null) and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_free(clip: *mut McClip) {
    if !clip.is_null() {
        drop(unsafe { Box::from_raw(clip) });
    }
}

/// # Safety
/// `clip` must be a live handle from `mc_clip_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_frame_count(clip: *const McClip) -> i32 {
    unsafe { &*clip }.sampled.frames as i32
}

/// # Safety
/// `clip` must be a live handle from `mc_clip_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_fps(clip: *const McClip) -> f32 {
    unsafe { &*clip }.sampled.fps
}

/// # Safety
/// `clip` must be a live handle from `mc_clip_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_is_additive(clip: *const McClip) -> i32 {
    i32::from(unsafe { &*clip }.sampled.additive)
}

fn write_tm(tm: &xform::Tm, out: *mut f32) {
    let values: Vec<f32> = tm.iter().flatten().map(|v| *v as f32).collect();
    unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), out, 12) };
}

/// World transform of `bone` at `frame` (Max Matrix3 row order). Returns 0 when out of range.
///
/// # Safety
/// `clip` must be a live handle; `out` must point to 12 writable floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_world_tm(clip: *const McClip, frame: i32, bone: i32, out: *mut f32) -> i32 {
    let s = &unsafe { &*clip }.sampled;
    let (Ok(frame), Ok(bone)) = (usize::try_from(frame), usize::try_from(bone)) else { return 0 };
    if frame >= s.frames || bone >= s.bones {
        return 0;
    }
    write_tm(&s.world[frame * s.bones + bone], out);
    1
}

/// Number of annotations (timed text events).
///
/// # Safety
/// `clip` must be a live handle from `mc_clip_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_event_count(clip: *const McClip) -> i32 {
    unsafe { &*clip }.events.len() as i32
}

/// Annotation text (null when out of range); its time in seconds goes to `time`.
///
/// # Safety
/// `clip` must be a live handle; `time` must point to a writable float.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_event(clip: *const McClip, index: i32, time: *mut f32) -> *const c_char {
    let clip = unsafe { &*clip };
    let Some(i) = usize::try_from(index).ok().filter(|i| *i < clip.events.len()) else { return std::ptr::null() };
    unsafe { *time = clip.sampled.events[i].0 };
    clip.events[i].as_ptr()
}

/// # Safety
/// `clip` must be a live handle from `mc_clip_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_warning_count(clip: *const McClip) -> i32 {
    unsafe { &*clip }.warnings.len() as i32
}

/// # Safety
/// `clip` must be a live handle from `mc_clip_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_warning(clip: *const McClip, index: i32) -> *const c_char {
    let clip = unsafe { &*clip };
    usize::try_from(index).ok().and_then(|i| clip.warnings.get(i)).map_or(std::ptr::null(), |w| w.as_ptr())
}

/// Writes an FO4 Havok animation. `world` holds `frames * bone_count` Max Matrix3s (12 floats,
/// frame-major, skeleton order, root motion included); events are parallel arrays. Returns 1 on
/// success, 0 on failure (see `mc_last_error`).
///
/// # Safety
/// `skeleton` must be live; `world` must hold `frames * bone_count * 12` floats; `event_times` and
/// `event_texts` must hold `event_count` entries of valid UTF-8 C strings; `out_path` UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_export(
    skeleton: *const McSkeleton,
    world: *const f32,
    frames: i32,
    fps: f32,
    event_times: *const f32,
    event_texts: *const *const c_char,
    event_count: i32,
    additive: i32,
    out_path: *const c_char,
) -> i32 {
    let skeleton = unsafe { &*skeleton };
    let frames = usize::try_from(frames).unwrap_or(0);
    let floats = unsafe { std::slice::from_raw_parts(world, frames * skeleton.record.bone_count * 12) };
    let tms: Vec<xform::Tm> = floats
        .chunks_exact(12)
        .map(|v| [0, 1, 2, 3].map(|row| [0, 1, 2].map(|col| f64::from(v[row * 3 + col]))))
        .collect();
    let events: Vec<(f32, String)> = (0..usize::try_from(event_count).unwrap_or(0))
        .map(|i| unsafe {
            (*event_times.add(i), CStr::from_ptr(*event_texts.add(i)).to_string_lossy().into_owned())
        })
        .collect();
    let Ok(path) = (unsafe { CStr::from_ptr(out_path) }).to_str() else {
        set_error("path is not UTF-8");
        return 0;
    };
    let result = export::export_clip(&skeleton.record, &tms, frames, fps, &events, additive != 0)
        .and_then(|bytes| std::fs::write(path, bytes).map_err(|e| format!("{path}: {e}")));
    match result {
        Ok(()) => 1,
        Err(message) => {
            set_error(message);
            0
        }
    }
}

/// Retargets the .hkx at `clip_path` from one FO4 actor to another (`human`, `supermutant`,
/// `powerarmor`) and writes it to `out_path`; both skeletons come from `data_dir` (see
/// `mc_skeleton_load_game`). Returns the track count written, 0 on failure.
///
/// # Safety
/// All arguments must be valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_retarget(
    data_dir: *const c_char,
    from: *const c_char,
    to: *const c_char,
    clip_path: *const c_char,
    out_path: *const c_char,
) -> i32 {
    let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (data_dir, from, to, clip_path, out_path) = (text(data_dir), text(from), text(to), text(clip_path), text(out_path));
    let result = retarget::ClipRetargeter::load(&data_dir, &from, &to).and_then(|r| {
        let bytes = std::fs::read(&clip_path).map_err(|e| format!("{clip_path}: {e}"))?;
        let out = r.retarget(&bytes).map_err(|e| format!("{clip_path}: {e}"))?;
        std::fs::write(&out_path, out.hkx).map_err(|e| format!("{out_path}: {e}"))?;
        Ok(r.target.bone_count as i32)
    });
    result.unwrap_or_else(|message| {
        set_error(message);
        0
    })
}

/// Behavior event names for an actor (`Meshes/Actors/Character`, or an absolute folder), one per
/// line; free with `mc_string_free`. Null on failure.
///
/// # Safety
/// Both arguments must be valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_behavior_event_names(data_dir: *const c_char, actor_dir: *const c_char) -> *mut c_char {
    let (data_dir, actor_dir) = unsafe { (CStr::from_ptr(data_dir).to_string_lossy(), CStr::from_ptr(actor_dir).to_string_lossy()) };
    match events::behavior_event_names(std::path::Path::new(data_dir.as_ref()), &actor_dir) {
        Ok(names) => CString::new(names.join("\n")).unwrap_or_default().into_raw(),
        Err(message) => {
            set_error(message);
            std::ptr::null_mut()
        }
    }
}

pub struct McPreview {
    meshes: Vec<nif_preview::PreviewMesh>,
    names: Vec<CString>,
    warnings: Vec<CString>,
}

/// Loads NIF geometry anchored to `skeleton` bones. `path` is a file, or Data-relative
/// (`Meshes/Weapons/44/44.nif`, loose or from the Data folder's BA2s). Null on failure.
///
/// # Safety
/// `skeleton` must be live; `data_dir` and `path` valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_preview_load(skeleton: *const McSkeleton, data_dir: *const c_char, path: *const c_char) -> *mut McPreview {
    let skeleton = unsafe { &*skeleton };
    let (data_dir, path) = unsafe { (CStr::from_ptr(data_dir).to_string_lossy(), CStr::from_ptr(path).to_string_lossy()) };
    let bytes = if std::path::Path::new(path.as_ref()).is_file() {
        std::fs::read(path.as_ref()).map_err(|e| format!("{path}: {e}"))
    } else {
        read_game_file(&data_dir, &path)
    };
    match bytes.and_then(|b| nif_preview::load_preview(&b, &skeleton.record).map_err(|e| format!("{path}: {e}"))) {
        Ok((meshes, warnings)) => {
            let names = c_strings(meshes.iter().map(|m| m.name.clone()));
            Box::into_raw(Box::new(McPreview { meshes, names, warnings: c_strings(warnings.into_iter()) }))
        }
        Err(message) => {
            set_error(message);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `preview` must come from `mc_preview_load` (or be null) and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_preview_free(preview: *mut McPreview) {
    if !preview.is_null() {
        drop(unsafe { Box::from_raw(preview) });
    }
}

/// # Safety
/// `preview` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_preview_mesh_count(preview: *const McPreview) -> i32 {
    unsafe { &*preview }.meshes.len() as i32
}

/// Mesh name, skeleton bone it follows, and its transform relative to that bone (out[12]).
///
/// # Safety
/// `preview` must be live, `index` in range, `local` 12 writable floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_preview_mesh(preview: *const McPreview, index: i32, bone: *mut i32, local: *mut f32) -> *const c_char {
    let preview = unsafe { &*preview };
    let mesh = &preview.meshes[index as usize];
    unsafe { *bone = mesh.bone as i32 };
    write_tm(&mesh.local, local);
    preview.names[index as usize].as_ptr()
}

/// Vertex positions (3 floats each), UVs (2 floats each, V flipped for Max) and triangles
/// (3 indices each); pointers stay valid until `mc_preview_free`.
///
/// # Safety
/// `preview` must be live, `index` in range, and every out pointer writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_preview_mesh_geometry(
    preview: *const McPreview,
    index: i32,
    vertex_count: *mut i32,
    vertices: *mut *const f32,
    uvs: *mut *const f32,
    triangle_count: *mut i32,
    triangles: *mut *const u32,
) {
    let mesh = &unsafe { &*preview }.meshes[index as usize];
    unsafe {
        *vertex_count = mesh.vertices.len() as i32;
        *vertices = mesh.vertices.as_ptr().cast();
        *uvs = mesh.uvs.as_ptr().cast();
        *triangle_count = mesh.triangles.len() as i32;
        *triangles = mesh.triangles.as_ptr().cast();
    }
}

/// # Safety
/// `preview` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_preview_warning_count(preview: *const McPreview) -> i32 {
    unsafe { &*preview }.warnings.len() as i32
}

/// # Safety
/// `preview` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_preview_warning(preview: *const McPreview, index: i32) -> *const c_char {
    let preview = unsafe { &*preview };
    usize::try_from(index).ok().and_then(|i| preview.warnings.get(i)).map_or(std::ptr::null(), |w| w.as_ptr())
}

pub struct McScene {
    scene: nif_import::Scene,
    node_names: Vec<CString>,
    node_props: Vec<CString>,
    material_names: Vec<CString>,
    material_textures: Vec<[CString; 2]>,
    material_inline: Vec<CString>,
    warnings: Vec<CString>,
    sequence_names: Vec<CString>,
    text_keys: Vec<Vec<CString>>,
    /// Per sequence and track: 12 floats per frame.
    track_locals: Vec<Vec<Vec<f32>>>,
}

/// Reads a FO4 NIF (a file, or a Data-relative path read loose or from the BA2s) into a flat scene;
/// `data_dir` resolves materials and textures. Null on failure.
///
/// # Safety
/// Both arguments must be valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_load(data_dir: *const c_char, path: *const c_char) -> *mut McScene {
    let (data_dir, path) = unsafe { (CStr::from_ptr(data_dir).to_string_lossy(), CStr::from_ptr(path).to_string_lossy()) };
    let result = std::fs::read(path.as_ref())
        .or_else(|e| read_game_file(&data_dir, &path).map_err(|_| format!("{path}: {e}")))
        .and_then(|bytes| nif_import::read_scene(&bytes, &data_dir).map_err(|e| format!("{path}: {e}")));
    let mut scene = match result {
        Ok(scene) => scene,
        Err(message) => {
            set_error(message);
            return std::ptr::null_mut();
        }
    };
    let mut missing = Vec::new();
    let mut on_disk = |relative: &str| {
        if relative.is_empty() {
            return String::new();
        }
        game_file_on_disk(&data_dir, relative).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|e| {
            missing.push(format!("texture not found: {e}"));
            String::new()
        })
    };
    let material_textures = scene
        .materials
        .iter()
        .map(|m| [m.diffuse.as_str(), m.normal.as_str()].map(|t| CString::new(on_disk(t)).unwrap_or_default()))
        .collect();
    scene.warnings.extend(missing);
    Box::into_raw(Box::new(McScene {
        node_names: c_strings(scene.nodes.iter().map(|n| n.name.clone())),
        node_props: c_strings(scene.nodes.iter().map(|n| n.props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\r\n"))),
        material_names: c_strings(scene.materials.iter().map(|m| m.name.clone())),
        material_textures,
        material_inline: c_strings(scene.materials.iter().map(|m| m.inline.as_ref().map(|i| i.to_text()).unwrap_or_default())),
        warnings: c_strings(scene.warnings.iter().cloned()),
        sequence_names: c_strings(scene.sequences.iter().map(|s| s.name.clone())),
        text_keys: scene.sequences.iter().map(|s| c_strings(s.text_keys.iter().map(|(_, v)| v.clone()))).collect(),
        track_locals: scene.sequences.iter().map(|s| s.tracks.iter().map(|t| t.frames.iter().flatten().flatten().map(|v| *v as f32).collect()).collect()).collect(),
        scene,
    }))
}

/// # Safety
/// `scene` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_sequence_count(scene: *const McScene) -> i32 {
    unsafe { &*scene }.scene.sequences.len() as i32
}

/// Sequence name. Out: looping flag, length in seconds, frame count (frame k at min(k / 30 s, length)),
/// text key count and track count.
///
/// # Safety
/// `scene` must be live, `index` in range, every out pointer writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_sequence(
    scene: *const McScene,
    index: i32,
    looping: *mut i32,
    length: *mut f32,
    frames: *mut i32,
    text_keys: *mut i32,
    tracks: *mut i32,
) -> *const c_char {
    let s = unsafe { &*scene };
    let sequence = &s.scene.sequences[index as usize];
    unsafe {
        *looping = i32::from(sequence.looping());
        *length = (sequence.stop - sequence.start) as f32;
        *frames = sequence.frame_count() as i32;
        *text_keys = sequence.text_keys.len() as i32;
        *tracks = sequence.tracks.len() as i32;
    }
    s.sequence_names[index as usize].as_ptr()
}

/// Text key `key` of a sequence (e.g. "start", "Sound: X", "end"); its time in seconds from the
/// sequence start goes to `time`.
///
/// # Safety
/// `scene` must be live, both indices in range, `time` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_sequence_text_key(scene: *const McScene, index: i32, key: i32, time: *mut f32) -> *const c_char {
    let s = unsafe { &*scene };
    let sequence = &s.scene.sequences[index as usize];
    unsafe { *time = (sequence.text_keys[key as usize].0 - sequence.start) as f32 };
    s.text_keys[index as usize][key as usize].as_ptr()
}

/// Track `track` of a sequence: returns the node it animates; `locals` = its transform relative to
/// the parent per frame (12 floats each), valid until `mc_scene_free`.
///
/// # Safety
/// `scene` must be live, both indices in range, `locals` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_sequence_track(scene: *const McScene, index: i32, track: i32, locals: *mut *const f32) -> i32 {
    let s = unsafe { &*scene };
    unsafe { *locals = s.track_locals[index as usize][track as usize].as_ptr() };
    s.scene.sequences[index as usize].tracks[track as usize].node as i32
}

/// Adds a sequence starting at 0 and lasting `length` seconds; returns its index.
///
/// # Safety
/// `export` live; `name` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_sequence(export: *mut McExport, name: *const c_char, looping: i32, length: f32) -> i32 {
    let export = unsafe { &mut *export };
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
    export.scene.sequences.push(nif_anim::new_sequence(name, looping != 0, f64::from(length)));
    export.scene.sequences.len() as i32 - 1
}

/// Adds a text key (`time` in seconds from the sequence start).
///
/// # Safety
/// `export` live, `sequence` from `mc_export_sequence`, `text` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_sequence_text_key(export: *mut McExport, sequence: i32, time: f32, text: *const c_char) {
    let export = unsafe { &mut *export };
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    export.scene.sequences[sequence as usize].text_keys.push((f64::from(time), text));
}

/// Animates `node` in a sequence: `locals` holds `frames` transforms relative to its parent (12 floats
/// each), frame k at min(k / 30 s, length).
///
/// # Safety
/// `export` live, `sequence` and `node` valid, `locals` holds `frames * 12` floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_sequence_track(export: *mut McExport, sequence: i32, node: i32, frames: i32, locals: *const f32) {
    let export = unsafe { &mut *export };
    let floats = unsafe { std::slice::from_raw_parts(locals, usize::try_from(frames).unwrap_or(0) * 12) };
    let frames = floats.chunks_exact(12).map(|v| std::array::from_fn(|r| std::array::from_fn(|c| f64::from(v[r * 3 + c])))).collect();
    export.scene.sequences[sequence as usize].tracks.push(nif_anim::Track { node: node as usize, frames });
}

/// # Safety
/// `scene` must come from `mc_scene_load` (or be null) and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_free(scene: *mut McScene) {
    if !scene.is_null() {
        drop(unsafe { Box::from_raw(scene) });
    }
}

/// # Safety
/// `scene` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_node_count(scene: *const McScene) -> i32 {
    unsafe { &*scene }.scene.nodes.len() as i32
}

/// Node name. Out: parent index (-1 = root), local transform (12 floats, relative to the parent),
/// material index (-1 = none), hidden flag, has-mesh flag, and `key=value` user properties.
///
/// # Safety
/// `scene` must be live, `index` in range, every out pointer writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_node(
    scene: *const McScene,
    index: i32,
    parent: *mut i32,
    local: *mut f32,
    material: *mut i32,
    hidden: *mut i32,
    has_mesh: *mut i32,
    props: *mut *const c_char,
) -> *const c_char {
    let s = unsafe { &*scene };
    let i = index as usize;
    let node = &s.scene.nodes[i];
    unsafe {
        *parent = node.parent.map_or(-1, |p| p as i32);
        *material = node.material.map_or(-1, |m| m as i32);
        *hidden = i32::from(node.hidden);
        *has_mesh = i32::from(node.mesh.is_some());
        *props = s.node_props[i].as_ptr();
    }
    write_tm(&node.local, local);
    s.node_names[i].as_ptr()
}

/// Mesh buffers of a node (valid until `mc_scene_free`): xyz positions and normals, uv (V flipped),
/// rgba colours (null when the shape has none), 3 indices per triangle.
///
/// # Safety
/// `scene` must be live, `index` a node with a mesh, every out pointer writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_mesh(
    scene: *const McScene,
    index: i32,
    vertex_count: *mut i32,
    vertices: *mut *const f32,
    normals: *mut *const f32,
    uvs: *mut *const f32,
    colors: *mut *const f32,
    triangle_count: *mut i32,
    triangles: *mut *const u32,
) -> i32 {
    let Some(mesh) = unsafe { &*scene }.scene.nodes.get(index as usize).and_then(|n| n.mesh.as_ref()) else { return 0 };
    unsafe {
        *vertex_count = mesh.vertices.len() as i32;
        *vertices = mesh.vertices.as_ptr().cast();
        *normals = mesh.normals.as_ptr().cast();
        *uvs = mesh.uvs.as_ptr().cast();
        *colors = if mesh.colors.is_empty() { std::ptr::null() } else { mesh.colors.as_ptr().cast() };
        *triangle_count = mesh.triangles.len() as i32;
        *triangles = mesh.triangles.as_ptr().cast();
    }
    1
}

/// Each triangle's segment part, or null when the shape has no segments.
///
/// # Safety
/// `scene` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_mesh_parts(scene: *const McScene, index: i32) -> *const u32 {
    let mesh = usize::try_from(index).ok().and_then(|i| unsafe { &*scene }.scene.nodes.get(i)).and_then(|n| n.mesh.as_ref());
    mesh.filter(|m| !m.triangle_parts.is_empty()).map_or(std::ptr::null(), |m| m.triangle_parts.as_ptr())
}

/// The source Max vertex of each exported vertex of `node`'s mesh (call after `mc_export_mesh`, cloth
/// particle meshes only): the vertex index is the particle index.
///
/// # Safety
/// `export` live, `node` has a mesh; `sources` holds one entry per exported vertex.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_cloth_vertices(export: *mut McExport, node: i32, sources: *const i32) {
    let export = unsafe { &mut *export };
    let Some(n) = export.scene.nodes.get_mut(node as usize) else { return };
    let Some(count) = n.mesh.as_ref().map(|m| m.vertices.len()) else { return };
    let list = unsafe { std::slice::from_raw_parts(sources, count) }.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
    n.props.push((nif_cloth::VERTEX_MAP_PROP.to_string(), list));
}

/// Each triangle's segment part for `node`'s mesh (call after `mc_export_mesh`).
///
/// # Safety
/// `export` live, `node` has a mesh; `parts` holds one entry per triangle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_mesh_parts(export: *mut McExport, node: i32, parts: *const u32) {
    let export = unsafe { &mut *export };
    if let Some(mesh) = export.scene.nodes.get_mut(node as usize).and_then(|n| n.mesh.as_mut()) {
        mesh.triangle_parts = unsafe { std::slice::from_raw_parts(parts, mesh.triangles.len()) }.to_vec();
    }
}

fn scene_skin(scene: &McScene, index: i32) -> Option<&nif_import::Skin> {
    scene.scene.nodes.get(usize::try_from(index).ok()?)?.mesh.as_ref()?.skin.as_ref()
}

/// Skin of a node's mesh: returns its bone count (0 = not skinned). Out: 4 bone slots and 4 weights
/// per vertex, valid until `mc_scene_free`.
///
/// # Safety
/// `scene` must be live and both out pointers writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_skin(scene: *const McScene, index: i32, indices: *mut *const u32, weights: *mut *const f32) -> i32 {
    let Some(skin) = scene_skin(unsafe { &*scene }, index) else { return 0 };
    unsafe {
        *indices = skin.indices.as_ptr().cast();
        *weights = skin.weights.as_ptr().cast();
    }
    skin.bones.len() as i32
}

/// Bone `slot` of a skinned node: returns its node index (-1 when out of range); `bind` = the bone's
/// bind transform in the shape's space.
///
/// # Safety
/// `scene` must be live; `bind` must point to 12 writable floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_skin_bone(scene: *const McScene, index: i32, slot: i32, bind: *mut f32) -> i32 {
    let Some(skin) = scene_skin(unsafe { &*scene }, index) else { return -1 };
    let Some((bone, tm)) = usize::try_from(slot).ok().and_then(|s| Some((*skin.bones.get(s)?, skin.bind.get(s)?))) else { return -1 };
    write_tm(tm, bind);
    bone as i32
}

/// # Safety
/// `scene` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_material_count(scene: *const McScene) -> i32 {
    unsafe { &*scene }.scene.materials.len() as i32
}

/// Material name (`.bgsm`/`.bgem` path). Out: diffuse and normal texture files on disk ("" when not
/// found) and flags bit 0 alpha blend, bit 1 alpha test, bit 2 two-sided.
///
/// # Safety
/// `scene` must be live, `index` in range, every out pointer writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_material(
    scene: *const McScene,
    index: i32,
    diffuse: *mut *const c_char,
    normal: *mut *const c_char,
    flags: *mut i32,
) -> *const c_char {
    let s = unsafe { &*scene };
    let i = index as usize;
    let m = &s.scene.materials[i];
    unsafe {
        *diffuse = s.material_textures[i][0].as_ptr();
        *normal = s.material_textures[i][1].as_ptr();
        *flags = i32::from(m.alpha_blend) | i32::from(m.alpha_test) << 1 | i32::from(m.two_sided) << 2;
    }
    s.material_names[i].as_ptr()
}

/// # Safety
/// `scene` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_warning_count(scene: *const McScene) -> i32 {
    unsafe { &*scene }.warnings.len() as i32
}

/// # Safety
/// `scene` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_warning(scene: *const McScene, index: i32) -> *const c_char {
    let s = unsafe { &*scene };
    usize::try_from(index).ok().and_then(|i| s.warnings.get(i)).map_or(std::ptr::null(), |w| w.as_ptr())
}

/// Frees a string returned by a `max_core` call.
///
/// # Safety
/// `text` must come from `max_core` (or be null) and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_string_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

/// CAT `.rig` preset text that rebuilds the skeleton as a CAT rig named after its bones. Returns
/// null on failure; free with `mc_string_free`.
///
/// # Safety
/// `skeleton` must be a live handle from `mc_skeleton_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_cat_rig(skeleton: *const McSkeleton) -> *mut c_char {
    let skeleton = unsafe { &*skeleton };
    let view = rig::Skeleton {
        names: &skeleton.record.bone_names,
        parents: &skeleton.record.parent_indices,
        world: &skeleton.world,
    };
    match rig::generate_rig_text(&view) {
        Ok(text) => CString::new(text).map_or(std::ptr::null_mut(), CString::into_raw),
        Err(message) => {
            set_error(message);
            std::ptr::null_mut()
        }
    }
}

/// A NIF being assembled from Max: nodes and meshes are added, then `mc_export_write` serializes it.
pub struct McExport {
    scene: nif_import::Scene,
    warnings: Vec<CString>,
}

#[unsafe(no_mangle)]
pub extern "C" fn mc_export_begin() -> *mut McExport {
    let scene = nif_import::Scene { nodes: Vec::new(), materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
    Box::into_raw(Box::new(McExport { scene, warnings: Vec::new() }))
}

/// # Safety
/// `export` must come from `mc_export_begin` (or be null) and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_free(export: *mut McExport) {
    if !export.is_null() {
        drop(unsafe { Box::from_raw(export) });
    }
}

/// Adds a node (`parent` -1 only for the first, the root) with its transform relative to the parent
/// and `key=value` user-prop lines; returns its index.
///
/// # Safety
/// `export` live; strings NUL-terminated; `local` 12 floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_node(export: *mut McExport, name: *const c_char, parent: i32, local: *const f32, hidden: i32, props: *const c_char) -> i32 {
    let export = unsafe { &mut *export };
    let local = unsafe { std::slice::from_raw_parts(local, 12) };
    let props = unsafe { CStr::from_ptr(props) }.to_string_lossy();
    let node = nif_import::SceneNode {
        name: unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned(),
        parent: usize::try_from(parent).ok(),
        local: std::array::from_fn(|r| std::array::from_fn(|c| f64::from(local[r * 3 + c]))),
        hidden: hidden != 0,
        mesh: None,
        material: None,
        props: props.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.to_string())).collect(),
    };
    export.scene.nodes.push(node);
    export.scene.nodes.len() as i32 - 1
}

/// Sets (or replaces) one user prop of an exported node, e.g. keys read back from a Max track.
///
/// # Safety
/// `export` live, `node` from `mc_export_node`, strings NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_node_prop(export: *mut McExport, node: i32, key: *const c_char, value: *const c_char) {
    let export = unsafe { &mut *export };
    let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (key, value) = (text(key), text(value));
    let props = &mut export.scene.nodes[node as usize].props;
    props.retain(|(k, _)| *k != key);
    props.push((key, value));
}

/// Per-vertex buffers (already split per corner), UVs in Max convention; `colors` RGBA or null.
///
/// # Safety
/// `export` live, `node` from `mc_export_node`; buffers hold `vertex_count`/`triangle_count` entries.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_mesh(
    export: *mut McExport,
    node: i32,
    vertex_count: i32,
    vertices: *const f32,
    normals: *const f32,
    uvs: *const f32,
    colors: *const f32,
    triangle_count: i32,
    triangles: *const u32,
) {
    let export = unsafe { &mut *export };
    let n = vertex_count as usize;
    let chunks3 = |p: *const f32| unsafe { std::slice::from_raw_parts(p, n * 3) }.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let mesh = nif_import::MeshData {
        vertices: chunks3(vertices),
        normals: chunks3(normals),
        uvs: unsafe { std::slice::from_raw_parts(uvs, n * 2) }.chunks_exact(2).map(|c| [c[0], c[1]]).collect(),
        colors: if colors.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(colors, n * 4) }.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect() },
        triangles: unsafe { std::slice::from_raw_parts(triangles, triangle_count as usize * 3) }.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        skin: None,
        triangle_parts: Vec::new(),
    };
    export.scene.nodes[node as usize].mesh = Some(mesh);
}

/// Skins `node`'s mesh (call after `mc_export_mesh`): `bones` are node indices, `binds` 12 floats per
/// bone (its bind transform in the shape's space), 4 bone slots + 4 weights per vertex.
///
/// # Safety
/// `export` live, `node` has a mesh; `bones` holds `bone_count`, `binds` 12 * `bone_count`, and
/// `indices`/`weights` 4 per mesh vertex.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_skin(
    export: *mut McExport,
    node: i32,
    bone_count: i32,
    bones: *const i32,
    binds: *const f32,
    indices: *const u32,
    weights: *const f32,
) {
    let export = unsafe { &mut *export };
    let Some(mesh) = export.scene.nodes.get_mut(node as usize).and_then(|n| n.mesh.as_mut()) else { return };
    let (b, n) = (bone_count as usize, mesh.vertices.len());
    let binds = unsafe { std::slice::from_raw_parts(binds, b * 12) };
    mesh.skin = Some(nif_import::Skin {
        bones: unsafe { std::slice::from_raw_parts(bones, b) }.iter().map(|&i| i as usize).collect(),
        bind: binds.chunks_exact(12).map(|c| std::array::from_fn(|r| std::array::from_fn(|k| f64::from(c[r * 3 + k])))).collect(),
        indices: unsafe { std::slice::from_raw_parts(indices, n * 4) }.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
        weights: unsafe { std::slice::from_raw_parts(weights, n * 4) }.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
    });
}

/// Sets `node`'s material; materials are shared by name. `flags`: bit0 alpha blend, bit1 alpha
/// test, bit2 two-sided (used when the name is no readable `.bgsm`/`.bgem`).
///
/// # Safety
/// `export` live, `node` from `mc_export_node`; strings NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_material(export: *mut McExport, node: i32, name: *const c_char, diffuse: *const c_char, normal: *const c_char, flags: i32) {
    let export = unsafe { &mut *export };
    let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let name = text(name);
    let index = match export.scene.materials.iter().position(|m| m.name == name) {
        Some(index) => index,
        None => {
            export.scene.materials.push(nif_import::SceneMaterial {
                diffuse: text(diffuse),
                normal: text(normal),
                alpha_blend: flags & 1 != 0,
                alpha_test: flags & 2 != 0,
                two_sided: flags & 4 != 0,
                ..nif_import::SceneMaterial::named(name)
            });
            export.scene.materials.len() - 1
        }
    };
    export.scene.nodes[node as usize].material = Some(index);
}

/// The block tree of the NIF at `path` as indented text (free with `mc_string_free`). NULL with
/// `mc_last_error` on failure.
///
/// # Safety
/// `path` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_nif_tree(path: *const c_char) -> *mut c_char {
    let path = unsafe { CStr::from_ptr(path).to_string_lossy() };
    match std::fs::read(path.as_ref()).map_err(|e| format!("{path}: {e}")).and_then(|bytes| nif_import::tree(&bytes)) {
        Ok(text) => CString::new(text).unwrap_or_default().into_raw(),
        Err(e) => {
            set_error(e);
            std::ptr::null_mut()
        }
    }
}

/// Writes the NIF to `path`; `data_dir` (`;`-joined) re-reads `.bgsm`/`.bgem` for textures and alpha.
/// Returns 1 on success (warnings via `mc_export_warning*`), 0 with `mc_last_error` on failure.
///
/// # Safety
/// `export` live; strings NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_write(export: *mut McExport, data_dir: *const c_char, path: *const c_char) -> i32 {
    let export = unsafe { &mut *export };
    let (data_dir, path) = unsafe { (CStr::from_ptr(data_dir).to_string_lossy(), CStr::from_ptr(path).to_string_lossy()) };
    let mut warnings = Vec::new();
    // Native Max materials already carry their fields; only names from other materials are re-read.
    for material in export.scene.materials.iter_mut().filter(|m| m.fields.is_none()) {
        nif_import::fill_from_material_file(material, &data_dir, &mut warnings);
    }
    facegen::inline_materials(&mut export.scene, &mut warnings);
    let result = nif_export::write_scene(&export.scene).and_then(|(bytes, more)| {
        warnings.extend(more);
        std::fs::write(path.as_ref(), bytes).map_err(|e| format!("{path}: {e}"))
    });
    export.warnings = c_strings(warnings.into_iter());
    match result {
        Ok(()) => 1,
        Err(message) => {
            set_error(message);
            0
        }
    }
}

/// # Safety
/// `export` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_warning_count(export: *const McExport) -> i32 {
    unsafe { &*export }.warnings.len() as i32
}

/// # Safety
/// `export` live and `index` in range; the string lives until the next write or free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_export_warning(export: *const McExport, index: i32) -> *const c_char {
    unsafe { &*export }.warnings[index as usize].as_ptr()
}

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

pub(crate) fn set_error(message: impl std::fmt::Display) {
    let text = CString::new(message.to_string().replace('\0', " ")).unwrap_or_default();
    LAST_ERROR.with(|slot| *slot.borrow_mut() = text);
}

/// Message of the last failed call on this thread; valid until the next failure.
#[unsafe(no_mangle)]
pub extern "C" fn mc_last_error() -> *const c_char {
    LAST_ERROR.with(|slot| slot.borrow().as_ptr())
}

pub struct McSkeleton {
    pub record: SkeletonRecord,
    pub world: Vec<xform::Tm>,
    names: Vec<CString>,
}

pub fn load_skeleton(path: &str) -> Result<McSkeleton, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    skeleton_from_bytes(&bytes, path)
}

/// The Data folder's Meshes/Animations archives (BA2, or BSA for the older games), sorted.
pub fn game_archives(data: &std::path::Path) -> Result<Vec<std::path::PathBuf>, String> {
    archives_named(data, &["meshes", "animations"])
}

// shortcut: vanilla archive naming only (`Fallout4 - Textures1.ba2`); mod BA2s named otherwise
// (`MyMod - Main.ba2`) are skipped until a load-order aware lookup exists.
fn archives_named(data: &std::path::Path, keywords: &[&str]) -> Result<Vec<std::path::PathBuf>, String> {
    let mut archives: Vec<_> = std::fs::read_dir(data)
        .map_err(|e| format!("{}: {e}", data.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            (name.ends_with(".ba2") || name.ends_with(".bsa")) && keywords.iter().any(|k| name.contains(k))
        })
        .collect();
    archives.sort();
    Ok(archives)
}

/// A file from the game's Data folder: loose first, then the BA2s of its top folder's family
/// (`meshes/` → Meshes + Animations, `materials/` → Materials, `textures/` → Textures).
/// `data_dir` may list several folders separated by `;` (e.g. a mod's Data, then the game's).
pub fn read_game_file(data_dir: &str, relative: &str) -> Result<Vec<u8>, String> {
    let dirs: Vec<&std::path::Path> = data_dir.split(';').filter(|d| !d.is_empty()).map(std::path::Path::new).collect();
    for data in &dirs {
        let loose = data.join(relative);
        if loose.is_file() {
            return std::fs::read(&loose).map_err(|e| format!("{}: {e}", loose.display()));
        }
    }
    let key = relative.to_lowercase().replace('\\', "/");
    let family = key.split('/').next().unwrap_or_default();
    let keywords: &[&str] = if family == "meshes" { &["meshes", "animations"] } else { &[family] };
    for data in &dirs {
        for archive in archives_named(data, keywords).unwrap_or_default() {
            if let Ok(bytes) = bsarchive_native::archive_api::extract_one_impl(&archive, &key) {
                return Ok(bytes);
            }
        }
    }
    Err(format!("{relative} is not loose in {data_dir} or in its {family} archives"))
}

/// A game file as a path on disk: the loose file, or a copy extracted from the BA2s into
/// `%LOCALAPPDATA%\ModBox21\GameFileCache` (Max needs real files for textures).
pub fn game_file_on_disk(data_dir: &str, relative: &str) -> Result<std::path::PathBuf, String> {
    if let Some(loose) = data_dir.split(';').filter(|d| !d.is_empty()).map(|d| std::path::Path::new(d).join(relative)).find(|p| p.is_file()) {
        return Ok(loose);
    }
    let cache_root = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let cached = cache_root.join("ModBox21").join("GameFileCache").join(relative.to_lowercase().replace('/', "\\"));
    if cached.is_file() {
        return Ok(cached);
    }
    let bytes = read_game_file(data_dir, relative)?;
    if let Some(parent) = cached.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&cached, bytes).map_err(|e| format!("{}: {e}", cached.display()))?;
    Ok(cached)
}

fn skeleton_from_bytes(bytes: &[u8], path: &str) -> Result<McSkeleton, String> {
    let xml = havok_hkx_to_xml(bytes).map_err(|e| format!("{path}: {e}"))?;
    let record = parse_skeleton_xml(&xml).map_err(|e| format!("{path}: {e}"))?;
    let names = record
        .bone_names
        .iter()
        .map(|n| CString::new(n.as_str()).unwrap_or_default())
        .collect();
    let world = xform::world_matrices(&record.reference_pose, &record.parent_indices);
    Ok(McSkeleton { record, world, names })
}

/// World reference-pose transform as 12 floats in Max `Matrix3` row order (X, Y, Z axes, then
/// translation). Returns 0 when `index` is out of range.
///
/// # Safety
/// `skeleton` must be a live handle; `out` must point to 12 writable floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_world_tm(skeleton: *const McSkeleton, index: i32, out: *mut f32) -> i32 {
    let skeleton = unsafe { &*skeleton };
    let Some(tm) = usize::try_from(index).ok().and_then(|i| skeleton.world.get(i)) else {
        return 0;
    };
    let values: Vec<f32> = tm.iter().flatten().map(|v| *v as f32).collect();
    unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), out, 12) };
    1
}

/// Loads `skeleton.hkx` (packfile or tagfile). Returns null on failure; see `mc_last_error`.
///
/// # Safety
/// `path` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_load(path: *const c_char) -> *mut McSkeleton {
    let Ok(path) = (unsafe { CStr::from_ptr(path) }).to_str() else {
        set_error("path is not UTF-8");
        return std::ptr::null_mut();
    };
    match load_skeleton(path) {
        Ok(skeleton) => Box::into_raw(Box::new(skeleton)),
        Err(message) => {
            set_error(message);
            std::ptr::null_mut()
        }
    }
}

/// Loads a skeleton by its Data-relative path (loose or from the game's BA2s). Null on failure.
///
/// # Safety
/// Both arguments must be valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_load_game(data_dir: *const c_char, relative: *const c_char) -> *mut McSkeleton {
    let (Ok(data_dir), Ok(relative)) =
        (unsafe { CStr::from_ptr(data_dir) }.to_str(), unsafe { CStr::from_ptr(relative) }.to_str())
    else {
        set_error("path is not UTF-8");
        return std::ptr::null_mut();
    };
    match read_game_file(data_dir, relative).and_then(|bytes| skeleton_from_bytes(&bytes, relative)) {
        Ok(skeleton) => Box::into_raw(Box::new(skeleton)),
        Err(message) => {
            set_error(message);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `skeleton` must come from `mc_skeleton_load` (or be null) and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_free(skeleton: *mut McSkeleton) {
    if !skeleton.is_null() {
        drop(unsafe { Box::from_raw(skeleton) });
    }
}

/// # Safety
/// `skeleton` must be a live handle from `mc_skeleton_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_bone_count(skeleton: *const McSkeleton) -> i32 {
    unsafe { &*skeleton }.record.bone_count as i32
}

/// Bone name, valid for the handle's lifetime; null when `index` is out of range.
///
/// # Safety
/// `skeleton` must be a live handle from `mc_skeleton_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_bone_name(skeleton: *const McSkeleton, index: i32) -> *const c_char {
    let skeleton = unsafe { &*skeleton };
    usize::try_from(index)
        .ok()
        .and_then(|i| skeleton.names.get(i))
        .map_or(std::ptr::null(), |name| name.as_ptr())
}

/// Parent bone index, -1 for roots (and for an out-of-range `index`).
///
/// # Safety
/// `skeleton` must be a live handle from `mc_skeleton_load`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_parent(skeleton: *const McSkeleton, index: i32) -> i32 {
    let skeleton = unsafe { &*skeleton };
    usize::try_from(index)
        .ok()
        .and_then(|i| skeleton.record.parent_indices.get(i).copied())
        .unwrap_or(-1)
}

/// Writes the bone's local reference pose as `[tx,ty,tz, qx,qy,qz,qw, sx,sy,sz]`. Returns 0 when
/// `index` is out of range.
///
/// # Safety
/// `skeleton` must be a live handle; `out` must point to 10 writable floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_reference_pose(skeleton: *const McSkeleton, index: i32, out: *mut f32) -> i32 {
    let skeleton = unsafe { &*skeleton };
    let Some(pose) = usize::try_from(index).ok().and_then(|i| skeleton.record.reference_pose.get(i)) else {
        return 0;
    };
    let values: Vec<f32> = pose.t.iter().chain(&pose.q).chain(&pose.s).copied().collect();
    unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), out, 10) };
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_sets_error() {
        let path = CString::new("does/not/exist/skeleton.hkx").unwrap();
        let handle = unsafe { mc_skeleton_load(path.as_ptr()) };
        assert!(handle.is_null());
        let message = unsafe { CStr::from_ptr(mc_last_error()) }.to_string_lossy();
        assert!(message.contains("skeleton.hkx"), "{message}");
    }

    #[test]
    fn reads_skeleton_from_game_archives_when_installed() {
        let Ok(data) = std::env::var("FO4_DATA_DIR") else { return };
        for actor in ["Character", "SuperMutant", "PowerArmor"] {
            let rel = format!("Meshes/Actors/{actor}/CharacterAssets/skeleton.hkx");
            let bytes = read_game_file(&data, &rel).unwrap();
            assert!(skeleton_from_bytes(&bytes, &rel).unwrap().record.bone_count > 50, "{actor}");
        }
    }
}

