//! The World Viewer's GPU scene (terrain, water and placed references): each top-level child of
//! [`WorldGpuScene::root`] is one [`Slot`], so culling only flips `visible`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DVec3, Mat3, Mat4, Quat, Vec3, Vec4};
use rayon::prelude::*;
use renderer::nif::prepare::PreparedNifData;
use renderer::picking::pick_surface_point;
use renderer::scene::{VertexStreams, interleave_vertex_data};
use renderer::texture::{DecodedTexture, Texture2d, upload_pixels};
use renderer::{
    AssetContext, GameId, Gpu, Material, Mesh, SceneNode, TextureCache, compute_tangents, prepare_nif_data,
    rebuild_scene_from_nif, update_world_transforms, upload_nif,
};
use world_renderer_native::land::{CELL_UNITS, LAND_GRID, LandCell, LandTexture, QUAD_GRID};
use world_renderer_native::model::{BatchKind, RenderSettings, SupportedGame, Warning, WorldScene, WorldSession};

/// Land texture repeats per quadrant (half a cell): F4FS's landscape shader scales land UV by 1/48, 12 per cell.
pub const QUAD_REPEATS: f32 = 6.0;
const POST_UNITS: f32 = CELL_UNITS / (LAND_GRID - 1) as f32;
const WATER_ALPHA: f32 = 0.7;
/// A ref is drawn while its distance is under this many times its radius (screen-size culling).
const SIZE_CULL_FACTOR: f32 = 400.0;

#[derive(Debug, Clone)]
pub struct Slot {
    pub instance_id: Option<u64>,
    pub kind: BatchKind,
    pub disabled: bool,
    pub center: Vec3,
    pub radius: f32,
}

pub struct WorldGpuScene {
    pub root: SceneNode,
    pub slots: Vec<Slot>,
    pub game: GameId,
    pub assets: AssetContext,
    pub warnings: Vec<Warning>,
    pub models_loaded: usize,
    pub models_failed: usize,
}

pub fn game_id(game: SupportedGame) -> GameId {
    match game {
        SupportedGame::Fo4 => GameId::Fo4,
        SupportedGame::Fo76 => GameId::Fo76,
        SupportedGame::Skyrimse => GameId::SkyrimSe,
        SupportedGame::Fnv => GameId::Fnv,
        // shortcut: Oblivion has no shader family of its own yet; it draws with the Gamebryo (FO3) family.
        SupportedGame::Fo3 | SupportedGame::Oblivion => GameId::Fo3,
    }
}

pub fn asset_context(session: &WorldSession) -> AssetContext {
    AssetContext {
        texture_dirs: session.data_paths.iter().map(PathBuf::from).collect(),
        archives: session.archive_paths.iter().map(PathBuf::from).collect(),
        game: game_id(session.game),
    }
}

/// One drawable piece of a cell's terrain: a quadrant's base texture or one blended layer over it.
#[derive(Debug, Clone)]
pub struct TerrainPatch {
    pub texture: Option<LandTexture>,
    pub blended: bool,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// VCLR colour, alpha = the layer's opacity (1 for a base).
    pub colors: Vec<[f32; 4]>,
    pub tris: Vec<[u32; 3]>,
}

fn post_position(land: &LandCell, row: usize, col: usize) -> [f32; 3] {
    [
        land.cell[0] as f32 * CELL_UNITS + col as f32 * POST_UNITS,
        land.cell[1] as f32 * CELL_UNITS + row as f32 * POST_UNITS,
        land.heights[row * LAND_GRID + col],
    ]
}

fn quad_tris(edge: usize, keep: impl Fn([usize; 3]) -> bool) -> Vec<[u32; 3]> {
    let mut tris = Vec::new();
    for r in 0..edge - 1 {
        for c in 0..edge - 1 {
            let (a, b, d, e) = (r * edge + c, r * edge + c + 1, (r + 1) * edge + c, (r + 1) * edge + c + 1);
            // Counter-clockwise seen from above.
            for tri in [[a, b, e], [a, e, d]] {
                if keep(tri) {
                    tris.push(tri.map(|i| i as u32));
                }
            }
        }
    }
    tris
}

/// The patches of one cell, bases before layers so the blended layers draw over them in game order.
pub fn terrain_patches(land: &LandCell) -> Vec<TerrainPatch> {
    let mut layers: Vec<_> = land.layers.iter().map(|l| (l.quadrant, l.texture.clone(), l.opacity.as_deref())).collect();
    for quadrant in 0..4u8 {
        if !land.layers.iter().any(|l| l.quadrant == quadrant && l.opacity.is_none()) {
            layers.insert(0, (quadrant, None, None));
        }
    }
    layers.sort_by_key(|(_, _, opacity)| opacity.is_some());
    // The game adds opacities up and the base fills the rest. Drawn over one another, a layer therefore covers its
    // share of everything drawn up to it.
    let mut drawn: [Vec<f32>; 4] = std::array::from_fn(|q| {
        let overlays = || layers.iter().filter(|(quadrant, _, _)| usize::from(*quadrant) == q).filter_map(|(_, _, opacity)| *opacity);
        (0..QUAD_GRID * QUAD_GRID).map(|i| (1.0 - overlays().map(|o| o[i]).sum::<f32>()).max(0.0)).collect()
    });
    let mut patches = Vec::new();
    for (quadrant, texture, opacity) in layers {
        let (row0, col0) = (usize::from(quadrant >> 1) * (QUAD_GRID - 1), usize::from(quadrant & 1) * (QUAD_GRID - 1));
        let covers: Option<Vec<f32>> = opacity.map(|o| {
            let drawn = drawn[usize::from(quadrant)].iter_mut();
            o.iter().zip(drawn).map(|(weight, drawn)| { *drawn += weight; if *weight > 0.0 { weight / *drawn } else { 0.0 } }).collect()
        });
        let alpha = |i: usize| covers.as_ref().map_or(1.0, |covers| covers[i]);
        if (0..QUAD_GRID * QUAD_GRID).all(|i| alpha(i) <= 0.0) {
            continue;
        }
        let mut patch = TerrainPatch {
            texture,
            blended: opacity.is_some(),
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            colors: Vec::new(),
            tris: quad_tris(QUAD_GRID, |tri| tri.iter().any(|&i| alpha(i) > 0.0)),
        };
        for r in 0..QUAD_GRID {
            for c in 0..QUAD_GRID {
                let post = (row0 + r) * LAND_GRID + col0 + c;
                patch.positions.push(post_position(land, row0 + r, col0 + c));
                patch.normals.push(land.normals[post]);
                // North is the top of the texture.
                patch.uvs.push([c as f32 / (QUAD_GRID - 1) as f32, 1.0 - r as f32 / (QUAD_GRID - 1) as f32]);
                let [red, green, blue] = land.colors[post];
                patch.colors.push([red, green, blue, alpha(r * QUAD_GRID + c)]);
            }
        }
        patches.push(patch);
    }
    patches
}

/// REFR DATA Euler angles (degrees) as the CK composes them: the stored NIF-row matrix is `Rz·Ry·Rx`, so the
/// column rotation is its transpose.
pub fn ref_rotation(degrees: [f32; 3]) -> Quat {
    let [x, y, z] = degrees.map(f32::to_radians);
    Quat::from_mat3(&(Mat3::from_rotation_x(-x) * Mat3::from_rotation_y(-y) * Mat3::from_rotation_z(-z)))
}

fn solid(gpu: &Gpu, rgba: [u8; 4]) -> Arc<Texture2d> {
    upload_pixels(gpu, &DecodedTexture { width: 1, height: 1, rgba: rgba.to_vec() }, false, false)
}

fn mesh_from(gpu: &Gpu, p: &TerrainPatch, material: Material) -> Mesh {
    let (tangents, bitangents) = compute_tangents(&p.positions, &p.normals, &p.uvs, &p.tris);
    let streams =
        VertexStreams { uv2: None, colors: Some(&p.colors), tangents: Some(&tangents), bitangents: Some(&bitangents) };
    let (data, layout) = interleave_vertex_data(&p.positions, &p.normals, &p.uvs, streams);
    let indices: Vec<u32> = p.tris.iter().flatten().copied().collect();
    Mesh::from_interleaved(gpu, &data, &indices, layout, material)
}

struct Builder<'a> {
    gpu: &'a Gpu,
    assets: AssetContext,
    textures: TextureCache,
    land_materials: HashMap<Option<LandTexture>, Material>,
    archives: HashMap<PathBuf, Option<Arc<bsarchive::ArchiveReader>>>,
    warnings: Vec<Warning>,
}

impl Builder<'_> {
    fn warn(&mut self, code: &str, message: String) {
        self.warnings.push(Warning { code: code.into(), message });
    }

    fn land_material(&mut self, texture: &Option<LandTexture>, blended: bool) -> Material {
        if !self.land_materials.contains_key(texture) {
            let mut material = Material::default();
            match texture {
                Some(t) => {
                    for (slot, path) in [("diffuse", &t.diffuse), ("normal", &t.normal), ("specular", &t.specular)] {
                        if path.is_empty() {
                            continue;
                        }
                        match self.textures.load_texture_path(self.gpu, &self.assets, path) {
                            Ok(tex) => {
                                material.textures.insert(slot.into(), tex);
                            }
                            Err(err) => self.warn("missing_land_texture", err.to_string()),
                        }
                    }
                }
                None => {
                    material.textures.insert("diffuse".into(), solid(self.gpu, [110, 104, 92, 255]));
                }
            }
            material.uv_scale_offset = [QUAD_REPEATS, QUAD_REPEATS, 0.0, 0.0];
            material.glossiness = 1.0;
            self.land_materials.insert(texture.clone(), material);
        }
        let mut material = self.land_materials[texture].clone();
        if blended {
            // The FO4-family blend bit: coverage = vertex alpha x diffuse alpha, drawn over the base.
            material.alpha_flags = 8;
        }
        material
    }

    fn terrain_node(&mut self, land: &LandCell) -> SceneNode {
        let mut node = SceneNode::new(format!("terrain {},{}", land.cell[0], land.cell[1]), None, "world:terrain");
        for patch in terrain_patches(land) {
            let material = self.land_material(&patch.texture, patch.blended);
            node.meshes.push(mesh_from(self.gpu, &patch, material));
        }
        let verts = (0..LAND_GRID * LAND_GRID).map(|i| post_position(land, i / LAND_GRID, i % LAND_GRID)).collect();
        node.local_verts = Some(Arc::new(verts));
        node.local_tris = Some(Arc::new(quad_tris(LAND_GRID, |_| true)));
        node
    }

    fn water_node(&mut self, cell: [i32; 2], height: f32) -> SceneNode {
        let (x0, y0) = (cell[0] as f32 * CELL_UNITS, cell[1] as f32 * CELL_UNITS);
        let positions = vec![[x0, y0, height], [x0 + CELL_UNITS, y0, height], [x0, y0 + CELL_UNITS, height], [
            x0 + CELL_UNITS,
            y0 + CELL_UNITS,
            height,
        ]];
        let patch = TerrainPatch {
            texture: None,
            blended: true,
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0], [1.0, 0.0]],
            colors: vec![[1.0, 1.0, 1.0, WATER_ALPHA]; 4],
            tris: quad_tris(2, |_| true),
            positions,
        };
        // shortcut: water is a flat reflective blend in the family's lit shader, not the game's water shader
        // (no WATR record colours, waves or refraction); upgrade when a water program exists in `renderer`.
        let mut material = Material::default();
        material.textures.insert("diffuse".into(), solid(self.gpu, [24, 52, 60, 255]));
        // Only FO4-family programs read specular from the `_s` slot; the others read normal-map alpha, which
        // turns the default environment white.
        if matches!(self.assets.game, GameId::Fo4 | GameId::Fo76) {
            material.textures.insert("specular".into(), solid(self.gpu, [255, 235, 0, 255]));
            material.lit.env_mapping = true;
        }
        material.alpha_flags = 8;
        material.double_sided = true;
        let mut node = SceneNode::new(format!("water {},{}", cell[0], cell[1]), None, "world:water");
        node.local_verts = Some(Arc::new(patch.positions.clone()));
        node.local_tris = Some(Arc::new(patch.tris.clone()));
        node.meshes.push(mesh_from(self.gpu, &patch, material));
        node
    }

    fn archive(&mut self, path: &Path) -> Option<Arc<bsarchive::ArchiveReader>> {
        self.archives
            .entry(path.to_path_buf())
            .or_insert_with(|| bsarchive::ArchiveReader::open(path).ok().map(Arc::new))
            .clone()
    }

    fn load_models(&mut self, models: &BTreeSet<String>) -> HashMap<String, SceneNode> {
        let dirs = self.assets.texture_dirs.clone();
        let mut loose = Vec::new();
        let mut packed = Vec::new();
        for model in models {
            let candidates = model_candidates(model);
            // shortcut: `is_file` is case-insensitive on Windows only; a Linux build needs a case-folding lookup.
            match dirs.iter().flat_map(|d| candidates.iter().map(move |c| d.join(c))).find(|p| p.is_file()) {
                Some(path) => loose.push((model.clone(), path)),
                None => packed.push((model.clone(), candidates)),
            }
        }
        let assets = self.assets.clone();
        let prepared: Vec<(String, renderer::Result<PreparedNifData>)> =
            loose.into_par_iter().map(|(model, path)| (model.clone(), prepare_nif_data(&path, &assets, &model))).collect();
        let mut out = HashMap::new();
        for (model, prepared) in prepared {
            match prepared.and_then(|p| upload_nif(self.gpu, &mut self.textures, p)) {
                Ok(node) => {
                    out.insert(model, node);
                }
                Err(err) => self.warn("model_load_failed", format!("{model}: {err}")),
            }
        }
        let archives = self.assets.archives.clone();
        for (model, candidates) in packed {
            let bytes = archives.iter().find_map(|a| {
                let reader = self.archive(a)?;
                candidates.iter().find_map(|c| reader.read_file(c).ok())
            });
            let Some(bytes) = bytes else {
                self.warn("missing_model", format!("Missing model {model}"));
                continue;
            };
            let loaded = nif_core::model::NifFile::from_bytes(&bytes, Some(PathBuf::from(&model)))
                .map_err(|e| e.to_string())
                .and_then(|nif| {
                    rebuild_scene_from_nif(self.gpu, &mut self.textures, &nif, &self.assets, &model)
                        .map_err(|e| e.to_string())
                });
            match loaded {
                Ok(node) => {
                    out.insert(model, node);
                }
                Err(err) => self.warn("model_load_failed", format!("{model}: {err}")),
            }
        }
        out
    }
}

/// MODL paths are relative to `meshes/`; some plugins store them with the prefix.
fn model_candidates(model: &str) -> Vec<String> {
    let path = model.replace('\\', "/").trim_start_matches('/').to_string();
    if path.to_ascii_lowercase().starts_with("meshes/") { vec![path] } else { vec![format!("meshes/{path}"), path] }
}

fn subtree_sphere(node: &SceneNode) -> Option<(Vec3, f32)> {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    fn walk(node: &SceneNode, lo: &mut Vec3, hi: &mut Vec3) {
        if !node.visible {
            return;
        }
        if !node.meshes.is_empty() && node.bound_radius > 0.0 {
            *lo = lo.min(node.bound_center - Vec3::splat(node.bound_radius));
            *hi = hi.max(node.bound_center + Vec3::splat(node.bound_radius));
        }
        for child in &node.children {
            walk(child, lo, hi);
        }
    }
    walk(node, &mut lo, &mut hi);
    (lo.x <= hi.x).then(|| ((lo + hi) * 0.5, (hi - lo).length() * 0.5))
}

impl WorldGpuScene {
    pub fn build(gpu: &Gpu, scene: &WorldScene, session: &WorldSession) -> Self {
        let mut b = Builder {
            gpu,
            assets: asset_context(session),
            textures: TextureCache::default(),
            land_materials: HashMap::new(),
            archives: HashMap::new(),
            warnings: Vec::new(),
        };
        let mut root = SceneNode::new("world", None, "world");
        let mut slots = Vec::new();
        let instance_at = |kind: BatchKind, cell: [i32; 2]| {
            scene.instances.iter().find(|i| i.kind == kind && i.cell == cell).map(|i| i.instance_id)
        };
        for land in &scene.land {
            root.children.push(b.terrain_node(land));
            slots.push(Slot {
                instance_id: instance_at(BatchKind::Terrain, land.cell),
                kind: BatchKind::Terrain,
                disabled: false,
                center: Vec3::ZERO,
                radius: 0.0,
            });
        }
        for water in &scene.water_surfaces {
            root.children.push(b.water_node(water.cell, water.height));
            slots.push(Slot {
                instance_id: instance_at(BatchKind::Water, water.cell),
                kind: BatchKind::Water,
                disabled: false,
                center: Vec3::ZERO,
                radius: 0.0,
            });
        }
        let placed: Vec<_> = scene
            .instances
            .iter()
            .filter(|i| matches!(i.kind, BatchKind::Static | BatchKind::Marker) && !i.model_path.starts_with("marker:"))
            .collect();
        let models = b.load_models(&placed.iter().map(|i| i.model_path.clone()).collect());
        let models_failed = b.warnings.iter().filter(|w| w.code.contains("model")).count();
        let models_loaded = models.len();
        for instance in placed {
            let Some(model) = models.get(&instance.model_path) else { continue };
            let mut node = SceneNode::new(instance.form_key.clone(), None, format!("ref:{}", instance.instance_id));
            node.transform = Mat4::from_scale_rotation_translation(
                Vec3::splat(instance.scale),
                ref_rotation(instance.rotation_degrees),
                Vec3::from(instance.position),
            );
            node.children.push(model.clone());
            root.children.push(node);
            slots.push(Slot {
                instance_id: Some(instance.instance_id),
                kind: instance.kind,
                disabled: instance.disabled,
                center: Vec3::ZERO,
                radius: 0.0,
            });
        }
        update_world_transforms(&mut root, Mat4::IDENTITY);
        for (slot, node) in slots.iter_mut().zip(&root.children) {
            (slot.center, slot.radius) = subtree_sphere(node).unwrap_or((node.world.w_axis.truncate(), 0.0));
        }
        let mut warnings = scene.load_report.warnings.clone();
        warnings.extend(b.warnings);
        Self { root, slots, game: b.assets.game, assets: b.assets, warnings, models_loaded, models_failed }
    }

    /// Centre and radius of the terrain (or everything, without terrain).
    pub fn bounds(&self) -> Option<(Vec3, f32)> {
        let terrain: Vec<_> = self.slots.iter().filter(|s| s.kind == BatchKind::Terrain).collect();
        let set = if terrain.is_empty() { self.slots.iter().collect() } else { terrain };
        let lo = set.iter().map(|s| s.center - Vec3::splat(s.radius)).reduce(Vec3::min)?;
        let hi = set.iter().map(|s| s.center + Vec3::splat(s.radius)).reduce(Vec3::max)?;
        Some(((lo + hi) * 0.5, ((hi - lo).length() * 0.5).max(1.0)))
    }

    /// Shows the enabled slots inside the frustum and `draw_distance` (refs also by screen size); returns how many.
    pub fn cull(&mut self, eye: Vec3, view_proj: Mat4, settings: &RenderSettings, draw_distance: f32) -> usize {
        let planes = frustum_planes(view_proj);
        let mut shown = 0;
        for (slot, node) in self.slots.iter().zip(self.root.children.iter_mut()) {
            let layer = match slot.kind {
                BatchKind::Terrain => settings.include_terrain,
                BatchKind::Water => settings.include_water,
                BatchKind::Static => settings.include_statics,
                BatchKind::Marker => settings.include_markers,
            };
            let distance = (slot.center - eye).length() - slot.radius;
            let near_enough = match slot.kind {
                BatchKind::Static | BatchKind::Marker => {
                    distance < draw_distance && distance < slot.radius * SIZE_CULL_FACTOR
                }
                _ => distance < draw_distance * 2.0,
            };
            let in_frustum = planes.iter().all(|p| p.truncate().dot(slot.center) + p.w >= -slot.radius * p.truncate().length());
            node.visible = layer && (!slot.disabled || settings.include_disabled_refs) && near_enough && in_frustum;
            shown += usize::from(node.visible);
        }
        shown
    }

    pub fn pick(&self, origin: DVec3, direction: DVec3) -> Option<u64> {
        let mut best: Option<(f64, u64)> = None;
        for (slot, node) in self.slots.iter().zip(&self.root.children) {
            let Some(id) = slot.instance_id.filter(|_| node.visible) else { continue };
            let to_center = slot.center.as_dvec3() - origin;
            let along = to_center.dot(direction);
            if (to_center - along * direction).length() > f64::from(slot.radius) {
                continue;
            }
            if let Some(t) = ray_hit(node, origin, direction)
                && best.is_none_or(|(bt, _)| t < bt)
            {
                best = Some((t, id));
            }
        }
        best.map(|(_, id)| id)
    }
}

fn ray_hit(node: &SceneNode, origin: DVec3, direction: DVec3) -> Option<f64> {
    if !node.visible {
        return None;
    }
    let mut best = None::<f64>;
    if let (Some(verts), Some(tris)) = (&node.local_verts, &node.local_tris) {
        let inverse = node.world.as_dmat4().inverse();
        let local_origin = inverse.transform_point3(origin);
        let local_direction = inverse.transform_vector3(direction);
        if let Some((point, _)) = pick_surface_point(local_origin, local_direction, verts, tris) {
            best = Some((node.world.as_dmat4().transform_point3(point) - origin).length());
        }
    }
    for child in &node.children {
        if let Some(t) = ray_hit(child, origin, direction) {
            best = Some(best.map_or(t, |b| b.min(t)));
        }
    }
    best
}

/// Plane equations (xyz normal, w offset) of a 0..1-depth view-projection, inside where `n·p + w >= 0`.
pub fn frustum_planes(m: Mat4) -> [Vec4; 6] {
    let (r0, r1, r2, r3) = (m.row(0), m.row(1), m.row(2), m.row(3));
    [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2]
}

#[cfg(test)]
mod tests {
    use super::*;
    use world_renderer_native::land::LandLayer;

    fn flat_land(layers: Vec<LandLayer>) -> LandCell {
        let posts = LAND_GRID * LAND_GRID;
        LandCell {
            cell: [1, -1],
            form_key: "T.esm:000001".into(),
            heights: (0..posts).map(|i| i as f32).collect(),
            normals: vec![[0.0, 0.0, 1.0]; posts],
            colors: vec![[1.0; 3]; posts],
            layers,
        }
    }

    fn texture(name: &str) -> Option<LandTexture> {
        Some(LandTexture { diffuse: name.into(), ..LandTexture::default() })
    }

    #[test]
    fn patches_cover_each_quadrant_with_a_base_then_its_layers() {
        let mut opacity = vec![0.0; QUAD_GRID * QUAD_GRID];
        opacity[QUAD_GRID + 1] = 0.5;
        let land = flat_land(vec![
            LandLayer { quadrant: 3, layer: -1, texture: texture("grass"), opacity: None },
            LandLayer { quadrant: 3, layer: 0, texture: texture("dirt"), opacity: Some(opacity) },
            LandLayer { quadrant: 0, layer: 1, texture: texture("empty"), opacity: Some(vec![0.0; 289]) },
        ]);
        let patches = terrain_patches(&land);
        assert_eq!(patches.len(), 5, "4 bases (3 fallbacks) and one non-empty layer");
        assert!(patches[..4].iter().all(|p| !p.blended) && patches[4].blended);
        let dirt = &patches[4];
        assert_eq!(dirt.texture, texture("dirt"));
        // Only the 6 triangles around the one weighted post survive.
        assert_eq!(dirt.tris.len(), 6);
        // Quadrant 3 (NE) starts at post (16, 16) of cell (1, -1).
        assert_eq!(dirt.positions[0], [4096.0 + 2048.0, -4096.0 + 2048.0, (16 * 33 + 16) as f32]);
        assert_eq!(dirt.colors[QUAD_GRID + 1][3], 0.5);
        assert_eq!(dirt.uvs[0], [0.0, 1.0]);
    }

    #[test]
    fn layers_drawn_over_one_another_show_their_added_up_weights() {
        let layer = |layer, name, opacity: Option<f32>| LandLayer { quadrant: 0, layer, texture: texture(name), opacity: opacity.map(|o| vec![o; 289]) };
        let patches = terrain_patches(&flat_land(vec![layer(-1, "grass", None), layer(0, "dirt", Some(0.25)), layer(1, "rock", Some(0.5))]));
        let covers = |name: &str| patches.iter().find(|p| p.texture == texture(name)).unwrap().colors[0][3];
        let (rock, dirt) = (covers("rock"), covers("dirt"));
        assert_eq!((rock, dirt * (1.0 - rock), (1.0 - dirt) * (1.0 - rock)), (0.5, 0.25, 0.25));
    }

    #[test]
    fn triangles_wind_counter_clockwise_from_above() {
        let land = flat_land(Vec::new());
        let patch = &terrain_patches(&land)[0];
        let [a, b, c] = patch.tris[0].map(|i| Vec3::from(patch.positions[i as usize]));
        assert!((b - a).cross(c - a).z > 0.0);
    }

    #[test]
    fn ref_rotation_turns_clockwise_for_positive_z() {
        let east = ref_rotation([0.0, 0.0, 90.0]) * Vec3::X;
        assert!((east - Vec3::NEG_Y).length() < 1e-5, "{east}");
    }

    #[test]
    fn frustum_keeps_what_the_camera_faces() {
        let view = glam::camera::rh::view::look_at_mat4(Vec3::ZERO, Vec3::Y, Vec3::Z);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 1.0, 1000.0);
        let planes = frustum_planes(proj * view);
        let inside = |p: Vec3| planes.iter().all(|pl| pl.truncate().dot(p) + pl.w >= 0.0);
        assert!(inside(Vec3::new(0.0, 100.0, 0.0)));
        assert!(!inside(Vec3::new(0.0, -100.0, 0.0)));
        assert!(!inside(Vec3::new(0.0, 2000.0, 0.0)));
    }

    #[test]
    fn model_paths_gain_the_meshes_prefix() {
        assert_eq!(model_candidates("Landscape\\Rock.nif"), ["meshes/Landscape/Rock.nif", "Landscape/Rock.nif"]);
        assert_eq!(model_candidates("Meshes\\A.nif"), ["Meshes/A.nif"]);
    }
}
