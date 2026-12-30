//! The place in 3D: a node per object, whose models are read off the UI thread, over a flat ground with a player beside it.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use glam::{DVec3, Mat4};
use mesh_workspace::lines::Lines;
use nif_core::model::NifFile;
use renderer::picking::pick_surface_point;
use renderer::texture::{DecodedTexture, ResolvedTexture, upload_pixels};
use renderer::scene::{VertexStreams, interleave_vertex_data};
use renderer::{AssetContext, Gpu, Material, Mesh, MeshArrays, SceneNode, TextureCache, rebuild_scene_from_nif, update_world_transforms};
use serde_json::Value;

use crate::catalog::Row;
use crate::document::Document;
use crate::pose::{Bounds, Pose};

const GROUND_HALF: f32 = 24_000.0;
const GROUND: [u8; 4] = [104, 96, 78, 255];
const WATER: [u8; 4] = [48, 82, 100, 255];
const PLAYER: [u8; 4] = [40, 110, 240, 255];
const PERSON: [u8; 4] = [215, 50, 40, 255];
const SPOT: [u8; 4] = [60, 190, 170, 255];
const GLOW: [u8; 4] = [255, 225, 60, 255];
const READING: [u8; 4] = [150, 150, 150, 255];
const MISSING: [u8; 4] = [235, 40, 235, 255];

/// A person of the player's height who looks towards +Y, as boxes from corner to corner.
const FIGURE: [[f32; 6]; 7] = [
    [-13.0, -6.0, 0.0, -3.0, 6.0, 62.0], [3.0, -6.0, 0.0, 13.0, 6.0, 62.0], [-16.0, -8.0, 62.0, 16.0, 8.0, 106.0],
    [-24.0, -5.0, 58.0, -17.0, 5.0, 104.0], [17.0, -5.0, 58.0, 24.0, 5.0, 104.0], [-8.0, -8.0, 108.0, 8.0, 8.0, 128.0],
    [-3.0, 8.0, 114.0, 3.0, 20.0, 120.0],
];
const LIGHT: [f32; 6] = [-6.0, -6.0, -6.0, 6.0, 6.0, 6.0];

/// The ground and the player come before the objects among the children of the scene's root.
const FIRST_OBJECT: usize = 2;

enum Model {
    Reading,
    Ready(SceneNode),
    Missing,
}

type Read = (String, Result<SceneNode, String>);

struct Reader {
    ask: Sender<(String, Arc<AssetContext>)>,
    done: Receiver<Read>,
}

impl Reader {
    fn start(gpu: Gpu) -> Self {
        let (ask, asked) = channel::<(String, Arc<AssetContext>)>();
        let (answer, done) = channel();
        std::thread::spawn(move || {
            let mut textures = TextureCache::default();
            for (model, assets) in asked {
                let node = read_model(&gpu, &mut textures, &assets, &model).map_err(|e| format!("{e:#}"));
                if answer.send((model, node)).is_err() {
                    return;
                }
            }
        });
        Self { ask, done }
    }
}

fn read_model(gpu: &Gpu, textures: &mut TextureCache, assets: &AssetContext, model: &str) -> anyhow::Result<SceneNode> {
    let below_meshes = model.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("meshes\\") || p.eq_ignore_ascii_case("meshes/"));
    let path = if below_meshes { model.to_owned() } else { format!("Meshes\\{model}") };
    let bytes = match textures.resolve_texture_path(assets, &path) {
        Some(ResolvedTexture::File(path)) => std::fs::read(path)?,
        Some(ResolvedTexture::Bytes(bytes)) => bytes,
        None => anyhow::bail!("not found in the game's files"),
    };
    let nif = NifFile::from_bytes(&bytes, None).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let node = rebuild_scene_from_nif(gpu, textures, &nif, assets, model)?;
    // Flames and smoke are particles, which leave nothing to draw or to click on.
    Ok(if has_surface(&node) { node } else { boxes(gpu, &[LIGHT], GLOW) })
}

fn has_surface(node: &SceneNode) -> bool {
    node.visible && (!node.meshes.is_empty() && node.local_tris.is_some() || node.children.iter().any(has_surface))
}

/// Boxes from corner to corner, in one plain colour.
fn boxes(gpu: &Gpu, boxes: &[[f32; 6]], color: [u8; 4]) -> SceneNode {
    let mut arrays = MeshArrays::default();
    let (mut tangents, mut bitangents) = (Vec::new(), Vec::new());
    for b in boxes {
        for axis in 0..3 {
            for side in [0, 1] {
                let start = arrays.positions.len() as u32;
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                for (du, dv) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                    let mut corner = [0.0; 3];
                    corner[axis] = b[axis + 3 * side];
                    corner[u] = b[u + 3 * du];
                    corner[v] = b[v + 3 * dv];
                    arrays.positions.push(corner);
                    let mut normal = [0.0; 3];
                    normal[axis] = if side == 1 { 1.0 } else { -1.0 };
                    arrays.normals.push(normal);
                    arrays.uvs.push([0.0; 2]);
                    tangents.push(std::array::from_fn(|k| if k == u { 1.0 } else { 0.0 }));
                    bitangents.push(std::array::from_fn(|k| if k == v { 1.0 } else { 0.0 }));
                }
                let quad = if side == 1 { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
                arrays.indices.extend(quad.map(|i| start + i));
            }
        }
    }
    let mut node = SceneNode::new("boxes", None, "poi");
    node.local_verts = Some(Arc::new(arrays.positions.clone()));
    node.local_tris = Some(Arc::new(arrays.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect()));
    let mut material = Material { double_sided: true, glossiness: 1.0, ..Material::default() };
    let pixel = DecodedTexture { width: 1, height: 1, rgba: color.to_vec() };
    material.textures.insert("diffuse".into(), upload_pixels(gpu, &pixel, false, false));
    // The game's shaders draw a mesh without colours or tangents black.
    let white = vec![[1.0; 4]; arrays.positions.len()];
    let streams = VertexStreams { uv2: None, colors: Some(&white), tangents: Some(&tangents), bitangents: Some(&bitangents) };
    let (data, layout) = interleave_vertex_data(&arrays.positions, &arrays.normals, &arrays.uvs, streams);
    node.meshes.push(Mesh::from_interleaved(gpu, &data, &arrays.indices, layout, material));
    node
}

/// What stands for an object: its model, or a shape for what has none.
#[derive(Debug, Clone, PartialEq)]
enum Look {
    Model(String),
    Person,
    Spot,
    Light,
    Box([u8; 4], [f64; 6]),
}

impl Look {
    fn of(row: Option<&Row>) -> Self {
        match row {
            None => Look::Box(MISSING, [-20.0, -20.0, 0.0, 20.0, 20.0, 40.0]),
            Some(row) if row.kind == "NPC_" => Look::Person,
            Some(row) if !row.model.is_empty() => Look::Model(row.model.clone()),
            Some(row) if row.kind == "IDLM" => Look::Spot,
            Some(_) => Look::Light,
        }
    }
}

#[derive(Clone, PartialEq)]
struct Drawn {
    look: Look,
    matrix: Mat4,
}

#[derive(Default)]
pub struct Scene {
    reader: Option<Reader>,
    models: HashMap<String, Model>,
    drawn: Vec<Drawn>,
    shown: Option<(bool, bool, Mat4)>,
}

impl Scene {
    pub fn reading(&self) -> usize {
        self.models.values().filter(|m| matches!(m, Model::Reading)).count()
    }

    /// Reads the models that were missing again, after another folder of files has come along.
    pub fn retry(&mut self) {
        self.models.retain(|_, m| !matches!(m, Model::Missing));
        self.drawn.clear();
    }

    /// Brings the nodes under `root` in line with the place. `player` is where the figure stands.
    pub fn sync(&mut self, gpu: &Gpu, root: &mut Option<SceneNode>, objects: &[(Option<&Row>, Pose)], assets: &Arc<AssetContext>, player: DVec3, ground: bool, water: bool) {
        let reader = self.reader.get_or_insert_with(|| Reader::start(gpu.clone()));
        let mut arrived = Vec::new();
        for (model, node) in reader.done.try_iter() {
            let state = node.map_or_else(
                |err| {
                    log::warn!("poi editor: {model}: {err}");
                    Model::Missing
                },
                Model::Ready,
            );
            self.models.insert(model.clone(), state);
            arrived.push(model);
        }
        let shown = (ground, water, Mat4::from_translation(player.as_vec3()));
        let root = root.get_or_insert_with(|| SceneNode::new("place", None, "poi"));
        if self.shown != Some(shown) || root.children.len() < FIRST_OBJECT {
            let half = GROUND_HALF;
            let mut plane = boxes(gpu, &[[-half, -half, -1.0, half, half, 0.0]], if water { WATER } else { GROUND });
            plane.visible = ground;
            let mut figure = boxes(gpu, &FIGURE, PLAYER);
            figure.transform = shown.2;
            for node in [&mut plane, &mut figure] {
                update_world_transforms(node, Mat4::IDENTITY);
            }
            root.children.truncate(0);
            root.children.extend([plane, figure]);
            self.drawn.clear();
            self.shown = Some(shown);
        }
        root.children.truncate(FIRST_OBJECT + objects.len());
        self.drawn.truncate(objects.len());
        for (i, (row, pose)) in objects.iter().enumerate() {
            let want = Drawn { look: Look::of(*row), matrix: pose.matrix() };
            let renewed = matches!(&want.look, Look::Model(m) if arrived.contains(m));
            if self.drawn.get(i) == Some(&want) && !renewed {
                continue;
            }
            let same_look = self.drawn.get(i).is_some_and(|d| d.look == want.look) && !renewed;
            if !same_look {
                let mut node = SceneNode::new(format!("object {i}"), None, "poi");
                node.children.push(self.node(gpu, &want.look, row.map_or([0.0; 6], |r| r.bounds), assets));
                match root.children.get_mut(FIRST_OBJECT + i) {
                    Some(old) => *old = node,
                    None => root.children.push(node),
                }
            }
            move_node(&mut root.children[FIRST_OBJECT + i], want.matrix);
            match self.drawn.get_mut(i) {
                Some(old) => *old = want,
                None => self.drawn.push(want),
            }
        }
    }

    fn node(&mut self, gpu: &Gpu, look: &Look, bounds: [f64; 6], assets: &Arc<AssetContext>) -> SceneNode {
        let as_box = |color, b: [f64; 6]| {
            let b = if b.iter().all(|&v| v == 0.0) { [-20.0, -20.0, 0.0, 20.0, 20.0, 40.0] } else { b };
            boxes(gpu, &[b.map(|v| v as f32)], color)
        };
        match look {
            Look::Person => boxes(gpu, &FIGURE, PERSON),
            Look::Spot => boxes(gpu, &FIGURE, SPOT),
            Look::Light => boxes(gpu, &[LIGHT], GLOW),
            Look::Box(color, b) => as_box(*color, *b),
            Look::Model(model) => match self.models.get(model) {
                Some(Model::Ready(node)) => node.clone(),
                Some(Model::Missing) => as_box(MISSING, bounds),
                Some(Model::Reading) => as_box(READING, bounds),
                None => {
                    self.models.insert(model.clone(), Model::Reading);
                    if let Some(reader) = &self.reader {
                        let _ = reader.ask.send((model.clone(), assets.clone()));
                    }
                    as_box(READING, bounds)
                }
            },
        }
    }

    /// Moves one object at once, for a ray later in the same frame.
    pub fn move_object(&mut self, root: &mut SceneNode, index: usize, pose: &Pose) {
        if let (Some(node), Some(drawn)) = (root.children.get_mut(FIRST_OBJECT + index), self.drawn.get_mut(index)) {
            drawn.matrix = pose.matrix();
            move_node(node, drawn.matrix);
        }
    }
}

/// The path of an object's node, for the renderer's outline.
pub fn node_path(index: usize) -> Vec<usize> {
    vec![FIRST_OBJECT + index]
}

fn move_node(node: &mut SceneNode, matrix: Mat4) {
    node.transform = matrix;
    update_world_transforms(node, Mat4::IDENTITY);
}

/// The nearest thing on a ray: where, and the object, or `None` for the ground.
pub fn pick(root: Option<&SceneNode>, origin: DVec3, direction: DVec3, skip: &[usize]) -> Option<(DVec3, Option<usize>)> {
    let ground = -origin.z / direction.z;
    let mut best = (ground.is_finite() && ground > 0.0).then_some((ground, None));
    let objects = root.into_iter().flat_map(|r| r.children.iter().skip(FIRST_OBJECT).enumerate());
    for (i, node) in objects.filter(|(i, _)| !skip.contains(i)) {
        if let Some(distance) = ray_hit(node, origin, direction)
            && best.is_none_or(|(nearest, _)| distance < nearest)
        {
            best = Some((distance, Some(i)));
        }
    }
    best.map(|(distance, object)| (origin + direction * distance, object))
}

/// The height of the first surface at or below `from`, and never lower than the ground.
pub fn surface_below(root: Option<&SceneNode>, from: DVec3, skip: &[usize]) -> f64 {
    if from.z <= 0.0 {
        return 0.0;
    }
    pick(root, from, DVec3::NEG_Z, skip).map_or(0.0, |(at, _)| at.z.max(0.0))
}

/// `direction` is a unit vector, so the result is a distance.
fn ray_hit(node: &SceneNode, origin: DVec3, direction: DVec3) -> Option<f64> {
    if !node.visible {
        return None;
    }
    let mut best = node.children.iter().filter_map(|child| ray_hit(child, origin, direction)).reduce(f64::min);
    if let (Some(verts), Some(tris)) = (&node.local_verts, &node.local_tris) {
        let to_center = node.bound_center.as_dvec3() - origin;
        let past = (to_center - to_center.dot(direction) * direction).length();
        if past <= f64::from(node.bound_radius) * 1.01 {
            let inverse = node.world.as_dmat4().inverse();
            let hit = pick_surface_point(inverse.transform_point3(origin), inverse.transform_vector3(direction), verts, tris);
            if let Some((point, _)) = hit {
                let distance = (node.world.as_dmat4().transform_point3(point) - origin).length();
                best = Some(best.map_or(distance, |b| b.min(distance)));
            }
        }
    }
    best
}

const FOOTPRINT: [f32; 4] = [1.0, 0.82, 0.2, 1.0];
pub const FRONT: [f32; 4] = [0.45, 0.95, 0.45, 1.0];
const SELECTED: [f32; 4] = [0.35, 0.65, 1.0, 1.0];
const LANDING: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const WALL: [f32; 4] = [0.95, 0.35, 0.3, 0.9];
const DOORWAY: [f32; 4] = [0.4, 0.95, 0.4, 0.9];
const WINDOW: [f32; 4] = [0.4, 0.7, 1.0, 0.9];
const GRID: [f32; 4] = [0.0, 0.0, 0.0, 0.25];
const GRID_STEP: i32 = 256;

/// Half the width and depth of the footprint; the radius twice for a round one.
pub fn half_size(doc: &Document) -> [f64; 2] {
    let lot = doc.pair("size").filter(|_| doc.text("kind") == "lot");
    lot.map_or([doc.number("radius").unwrap_or(400.0); 2], |size| size.map(|v| v / 2.0)).map(|v| v.clamp(50.0, 12_000.0))
}

fn line(lines: &mut Lines, a: DVec3, b: DVec3, color: [f32; 4]) {
    lines.batch.push(a.as_vec3().into(), b.as_vec3().into(), color);
}

fn ring(lines: &mut Lines, center: DVec3, radius: f64, color: [f32; 4]) {
    let at = |k: u32| {
        let turn = f64::from(k) / 96.0 * std::f64::consts::TAU;
        center + DVec3::new(turn.cos(), turn.sin(), 0.0) * radius
    };
    (0..96).for_each(|k| line(lines, at(k), at(k + 1), color));
}

pub fn grid(lines: &mut Lines, doc: &Document) {
    lines.batch.clear();
    let reach = half_size(doc)[0].max(half_size(doc)[1]) * 1.5;
    let steps = (reach / f64::from(GRID_STEP)).ceil() as i32;
    let edge = f64::from(steps * GRID_STEP);
    for k in -steps..=steps {
        let at = f64::from(k * GRID_STEP);
        line(lines, DVec3::new(at, -edge, 2.0), DVec3::new(at, edge, 2.0), GRID);
        line(lines, DVec3::new(-edge, at, 2.0), DVec3::new(edge, at, 2.0), GRID);
    }
}

/// The tip of the arrow that points out of the front.
pub fn front_tip(doc: &Document) -> DVec3 {
    let [_, depth] = half_size(doc);
    DVec3::new(0.0, -depth - (depth * 0.25).clamp(80.0, 400.0), 1.0)
}

pub fn guides(lines: &mut Lines, doc: &Document, selected: &[Bounds], landing: Option<&Bounds>, rooms: bool) {
    lines.batch.clear();
    let [w, d] = half_size(doc);
    if doc.text("kind") == "lot" {
        let corners = [[-w, -d], [w, -d], [w, d], [-w, d]].map(|[x, y]| DVec3::new(x, y, 1.0));
        (0..4).for_each(|k| line(lines, corners[k], corners[(k + 1) % 4], FOOTPRINT));
    } else {
        ring(lines, DVec3::Z, w, FOOTPRINT);
    }
    let tip = front_tip(doc);
    let head = (-d - tip.y) * 0.4;
    line(lines, DVec3::new(0.0, -d, 1.0), tip, FRONT);
    for side in [-0.6, 0.6] {
        line(lines, tip, tip + DVec3::new(side * head, head, 0.0), FRONT);
    }
    selected.iter().for_each(|b| cuboid(lines, b, SELECTED));
    if let Some(b) = landing {
        cuboid(lines, b, LANDING);
        ring(lines, DVec3::new(b.center.x, b.center.y, b.low.z), b.half.x.hypot(b.half.y), LANDING);
    }
    if rooms {
        doc.root.get("rooms").and_then(Value::as_array).into_iter().flatten().for_each(|r| room(lines, r));
    }
}

fn cuboid(lines: &mut Lines, b: &Bounds, color: [f32; 4]) {
    let corners = b.corners();
    for i in 0..8usize {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                line(lines, corners[i], corners[i | bit], color);
            }
        }
    }
}

fn room(lines: &mut Lines, room: &Value) {
    let numbers = |key: &str| -> Option<DVec3> {
        let v = room.get(key)?;
        Some(DVec3::new(v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?))
    };
    let (Some(at), Some(size)) = (numbers("at"), numbers("size")) else { return };
    let yaw = room.get("yaw").and_then(Value::as_f64).unwrap_or(0.0);
    let half = size / 2.0;
    let pose = Pose { at, turn: [0.0, 0.0, yaw], scale: 1.0 };
    let b = Bounds::new([-half.x, -half.y, 0.0, half.x, half.y, size.z], &pose);
    cuboid(lines, &b, WALL);
    for gap in room.get("gaps").and_then(Value::as_array).into_iter().flatten() {
        let (Some(from), Some(to)) = (gap["span"][0].as_f64(), gap["span"][1].as_f64()) else { continue };
        let sill = gap.get("sill").and_then(Value::as_f64);
        let on_side = |along: f64| {
            let (x, y) = match gap["side"].as_str() {
                Some("south") => (along, -half.y),
                Some("north") => (along, half.y),
                Some("west") => (-half.x, along),
                _ => (half.x, along),
            };
            at + b.axes[0] * x + b.axes[1] * y + DVec3::Z * sill.unwrap_or(2.0)
        };
        let color = if sill.is_some() { WINDOW } else { DOORWAY };
        let up = DVec3::Z * (size.z - sill.unwrap_or(0.0)).min(130.0);
        let (a, c) = (on_side(from), on_side(to));
        for (p, q) in [(a, c), (a, a + up), (c, c + up), (a + up, c + up)] {
            line(lines, p, q, color);
        }
    }
}

/// The player stands beside the way in.
pub fn player_spot(doc: &Document) -> DVec3 {
    let [w, d] = half_size(doc);
    DVec3::new((w * 0.3).min(160.0), -d - 40.0, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slab(low: [f32; 3], high: [f32; 3]) -> SceneNode {
        let corner = |i: usize| std::array::from_fn(|k| if i >> k & 1 == 0 { low[k] } else { high[k] });
        let faces: [[u32; 4]; 6] = [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]];
        let mut node = SceneNode::new("slab", None, "test");
        node.local_verts = Some(Arc::new((0..8).map(corner).collect()));
        node.local_tris = Some(Arc::new(faces.iter().flat_map(|f| [[f[0], f[1], f[2]], [f[0], f[2], f[3]]]).collect()));
        node.bound_radius = 100.0;
        node
    }

    #[test]
    fn things_land_on_what_is_below_them() {
        let mut root = SceneNode::new("place", None, "test");
        root.children = vec![SceneNode::new("ground", None, ""), SceneNode::new("player", None, ""), slab([-10.0; 3], [10.0, 10.0, 50.0])];
        let above = DVec3::new(3.0, 2.0, 100.0);
        assert_eq!(pick(Some(&root), above, DVec3::NEG_Z, &[]), Some((DVec3::new(3.0, 2.0, 50.0), Some(0))));
        assert_eq!(surface_below(Some(&root), above, &[]), 50.0);
        assert_eq!(surface_below(Some(&root), above, &[0]), 0.0);
        assert_eq!(surface_below(Some(&root), DVec3::new(30.0, 0.0, 100.0), &[]), 0.0);
        assert_eq!(pick(Some(&root), above, DVec3::Z, &[]), None);
    }
}
