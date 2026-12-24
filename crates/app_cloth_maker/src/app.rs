//! GPU-free state: the viewport reads `pending_scene` and `mesh_dirty` and does the GPU work.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use glam::{DMat3, DMat4, DVec3, Mat4, Vec3, Vec4};
use mesh_workspace::{SceneSettings, UndoStack};
use mk_core::settings::ToolkitSettings;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::cloth_skin_bind::{ClothSkinBindOptions, cloth_skin_bind};
use nif_core::operations::skinning::{
    add_bone_node, convert_to_sub_index_tri_shape, make_shape_skinned, set_rigid_weights,
};
use nif_core::schema::SCHEMA;
use nif_core::skinning::SkinData;
use nif_core::skinning::reference_body::extract_skin_data_from_nif;
use renderer::OrbitCamera;
use renderer::modes::RenderMode;
use renderer::picking::MeshPicker;

use crate::edit::{AuthoringState, ClothAreaState, ParamState, RegionState, TemplateState};
use crate::scene::{BoneTransforms, CapsuleData, ClothScene, SphereData};
use crate::sim::Preview;

pub const MAX_RECENT: usize = 10;

/// `~/.cloth_maker_recent.json`, newest first.
#[derive(Debug, Clone)]
pub struct RecentFiles {
    pub path: PathBuf,
}

impl Default for RecentFiles {
    fn default() -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        Self {
            path: home.join(".cloth_maker_recent.json"),
        }
    }
}

fn resolve(path: &str) -> String {
    std::path::absolute(path).map_or_else(|_| path.to_owned(), |p| p.display().to_string())
}

impl RecentFiles {
    pub fn list(&self) -> Vec<String> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| {
                v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|p| p.as_str().map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    fn save(&self, entries: &[String]) {
        if let Ok(text) = serde_json::to_string_pretty(entries) {
            let _ = std::fs::write(&self.path, text);
        }
    }

    pub fn add(&self, path: &str) {
        let path = resolve(path);
        let mut entries: Vec<String> = self.list().into_iter().filter(|p| *p != path).collect();
        entries.insert(0, path);
        entries.truncate(MAX_RECENT);
        self.save(&entries);
    }

    pub fn remove(&self, path: &str) {
        let path = resolve(path);
        let entries: Vec<String> = self.list().into_iter().filter(|p| *p != path).collect();
        self.save(&entries);
    }

    pub fn clear(&self) {
        self.save(&[]);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClothUndoSnapshot {
    pub blob: Option<Vec<u8>>,
    pub z_offset: f64,
    pub particle_to_vertex: Option<Vec<usize>>,
    pub vertex_to_particle: Option<Vec<i64>>,
    pub bend_quads: Vec<crate::scene::BendQuad>,
    pub particle_positions: Option<Vec<[f32; 3]>>,
    pub particle_masses: Option<Vec<f32>>,
    pub particle_radii: Option<Vec<f32>>,
    pub capsules: Vec<CapsuleData>,
    pub spheres: Vec<SphereData>,
    pub region_triangles: BTreeSet<usize>,
    pub pin_vertices: BTreeSet<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrishapeInfo {
    pub name: String,
    pub block_index: usize,
    pub num_vertices: usize,
    pub num_triangles: usize,
    /// Range in the merged `skin_data.triangles`.
    pub tri_start: usize,
    pub tri_end: usize,
}

pub struct ClothMakerApp {
    pub status_text: String,
    pub scene: ClothScene,
    pub nif_file: Option<NifFile>,
    pub skin_data: Option<SkinData>,
    pub bind_pose_matrices: Option<Vec<Mat4>>,
    pub trishape_infos: Vec<TrishapeInfo>,
    /// Becomes the cloth on export; the first shape after import.
    pub cloth_target_shape_id: Option<usize>,
    pub original_vertices: Option<Vec<[f32; 3]>>,
    pub original_normals: Option<Vec<[f32; 3]>>,
    /// Particle rest positions when the deformation started; vertices move by their particle's offset.
    pub rest_particles: Option<Vec<[f32; 3]>>,
    pub deform_mesh_enabled: bool,
    pub undo_stack: UndoStack<ClothUndoSnapshot>,
    pub wireframe: bool,
    pub backface_culling: bool,
    pub scene_settings: SceneSettings,
    pub render_mode: RenderMode,
    pub toggles: renderer::RenderToggles,
    pub exposure: f32,
    pub settings: Option<ToolkitSettings>,
    pub recent: RecentFiles,
    pub camera: OrbitCamera,
    pub picker: Option<MeshPicker>,
    pub show_controls_overlay: bool,
    pub painting: bool,
    pub region: RegionState,
    pub authoring: AuthoringState,
    pub params: ParamState,
    pub templates: TemplateState,
    pub cloth_area: ClothAreaState,
    pub preview: Preview,
    pub pending_scene: Option<PathBuf>,
    /// Set by the viewport once its CPU copies of the scene vertex buffers exist.
    pub deform_buffers_ready: bool,
    pub mesh_dirty: bool,
    /// Bumped by every undoable edit; equal to `saved_revision` right after an import or export.
    pub revision: u64,
    pub saved_revision: u64,
    pub last_export_path: Option<PathBuf>,
}

impl Default for ClothMakerApp {
    fn default() -> Self {
        Self {
            status_text: "Import a NIF to begin (with or without existing cloth data)".into(),
            scene: ClothScene::default(),
            nif_file: None,
            skin_data: None,
            bind_pose_matrices: None,
            trishape_infos: Vec::new(),
            cloth_target_shape_id: None,
            original_vertices: None,
            original_normals: None,
            rest_particles: None,
            deform_mesh_enabled: true,
            undo_stack: UndoStack::new(30),
            wireframe: false,
            backface_culling: true,
            scene_settings: SceneSettings {
                grid_visible: false,
                ..SceneSettings::default()
            },
            render_mode: RenderMode::Textured,
            toggles: renderer::RenderToggles::default(),
            exposure: renderer::ShadingTuning::default().exposure,
            settings: None,
            recent: RecentFiles::default(),
            camera: OrbitCamera::default(),
            picker: None,
            show_controls_overlay: false,
            painting: false,
            region: RegionState::default(),
            authoring: AuthoringState::default(),
            params: ParamState::default(),
            templates: TemplateState::default(),
            cloth_area: ClothAreaState::default(),
            preview: Preview::default(),
            pending_scene: None,
            deform_buffers_ready: false,
            mesh_dirty: false,
            revision: 0,
            saved_revision: 0,
            last_export_path: None,
        }
    }
}

fn block_name(nif: &NifFile, id: usize, fallback: &str) -> String {
    match nif.blocks.get(id).and_then(|b| b.get_field("Name")) {
        Some(NifValue::String(s)) if !s.is_empty() => s.clone(),
        _ => fallback.to_owned(),
    }
}

fn is_skinned(nif: &NifFile, id: usize) -> bool {
    nif.blocks[id]
        .get_field("Skin")
        .is_some_and(|s| s.as_i64() >= 0)
}

impl ClothMakerApp {
    pub fn frame_camera(&mut self, verts: &[[f32; 3]]) {
        mesh_workspace::camera::frame_on_verts(&mut self.camera, verts);
    }

    pub fn frame_on_content(&mut self) {
        if let Some(verts) = self.skin_data.as_ref().map(|s| s.vertices.clone()) {
            self.frame_camera(&verts);
        } else if let Some(pos) = self.scene.particle_data.as_ref().map(|p| p.positions.clone()) {
            self.frame_camera(&pos);
        }
    }

    pub fn import_nif(&mut self, path: &str) {
        if !Path::new(path).exists() {
            self.recent.remove(path);
            self.status_text = format!("File not found: {path}");
            return;
        }
        self.recent.add(path);
        self.undo_stack.clear();
        self.saved_revision = self.revision;
        self.last_export_path = None;
        self.preview.invalidate();
        self.reset_mesh_deformation();
        self.original_vertices = None;
        self.original_normals = None;
        self.rest_particles = None;
        self.deform_buffers_ready = false;
        self.cloth_target_shape_id = None;
        let loaded = std::fs::read(path)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Ok(self.adopt_nif_bytes(path, &bytes)?));
        match loaded {
            Ok(()) => self.pending_scene = Some(PathBuf::from(path)),
            Err(err) => {
                self.status_text = format!("Import error: {err}");
                log::error!("Failed to import {path}: {err}");
            }
        }
    }

    /// Rebuilds `scene`, `nif_file`, `skin_data`, the vertex maps and `z_offset` from NIF bytes (`path` is
    /// only the label); the viewport mesh is not reloaded.
    pub fn adopt_nif_bytes(&mut self, path: &str, bytes: &[u8]) -> Result<(), nif_core::io::ReadError> {
        self.scene.load_from_bytes(path, bytes);
        let nif = NifFile::from_bytes(bytes, Some(PathBuf::from(path)))?;
        self.trishape_infos = extract_trishape_infos(&nif);
        if !self.trishape_infos.iter().any(|t| Some(t.block_index) == self.cloth_target_shape_id) {
            self.cloth_target_shape_id = self.trishape_infos.first().map(|t| t.block_index);
        }
        match extract_skin_data_from_nif(&nif, path) {
            Ok(mut skin) => {
                self.bind_pose_matrices =
                    bind_pose_matrices(&skin, &self.scene.bone_world_transforms);
                if let Some(mats) = &self.bind_pose_matrices {
                    skin.vertices = apply_skinning(&skin.vertices, mats, &skin, true);
                    skin.normals = apply_skinning(&skin.normals, mats, &skin, false)
                        .into_iter()
                        .map(|n| {
                            let len = Vec3::from(n).length().max(1e-8);
                            (Vec3::from(n) / len).to_array()
                        })
                        .collect();
                    if self.scene.loaded() {
                        self.scene.z_offset = 0.0;
                        self.scene.extract_overlay_data();
                    }
                }
                self.frame_camera(&skin.vertices);
                self.picker = Some(MeshPicker::new(&skin.vertices, &skin.triangles));
                self.skin_data = Some(skin);
            }
            Err(err) => {
                log::debug!("No skinned mesh available: {err}");
                self.skin_data = None;
                self.picker = None;
                if let Some(pos) = self.scene.particle_data.as_ref().map(|p| p.positions.clone()) {
                    self.frame_camera(&pos);
                }
            }
        }
        self.nif_file = Some(nif);
        if let (true, Some(sd)) = (self.scene.loaded(), &self.skin_data) {
            let verts = sd.vertices.clone();
            self.scene.build_particle_to_vertex_mapping(&verts);
        }
        if let (false, Some(sd)) = (self.scene.loaded(), &self.skin_data) {
            self.region.triangles = (0..sd.triangles.len()).collect();
        }
        self.status_text = if self.scene.loaded() {
            let name = self
                .scene
                .cloth_json
                .as_ref()
                .and_then(|j| j["name"].as_str())
                .unwrap_or("")
                .to_owned();
            let particles = self
                .scene
                .active_sim_cloth()
                .and_then(|s| s["particles"].as_array())
                .map_or(0, Vec::len);
            format!(
                "{name}: {particles} particles, {} links, {} capsules",
                self.scene.constraint_links.len(),
                self.scene.capsules.len()
            )
        } else {
            let file = Path::new(path)
                .file_name()
                .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
            format!("Loaded {file} (no cloth data — use Region or Template to add cloth)")
        };
        Ok(())
    }

    /// Binds the target shape to cluster bones (unless already skinned), rigid-promotes the other unskinned
    /// shapes and writes `dest`; the source NIF is never touched.
    pub fn export_nif(&mut self, dest: &Path) {
        if self.nif_file.is_none() {
            self.status_text = "No NIF loaded".into();
            return;
        }
        if !self.scene.loaded() {
            self.status_text = "No cloth scene — author a region first".into();
            return;
        }
        let Some(shape_id) = self.cloth_target_shape_id else {
            self.status_text = "No cloth target shape selected".into();
            return;
        };
        if let Err(err) = self.export_inner(shape_id, dest) {
            self.status_text = format!("Export error: {err}");
            log::error!("Failed to export {}: {err}", dest.display());
        }
    }

    fn export_inner(&mut self, shape_id: usize, dest: &Path) -> anyhow::Result<()> {
        let sim_positions = self.scene_sim_positions();
        let blob = self.scene.blob.clone().unwrap_or_default();
        let validation: serde_json::Value = serde_json::from_str(&havok::api::cloth_validate(&blob)?)?;
        let issues = validation["issues"].as_array().cloned().unwrap_or_default();
        let errors: Vec<String> = issues
            .iter()
            .filter(|i| i["severity"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("error")))
            .map(|i| format!("{}: {}", i["code"].as_str().unwrap_or(""), i["message"].as_str().unwrap_or("")))
            .collect();
        if !errors.is_empty() {
            self.status_text = format!("Export refused, cloth data is invalid: {}", errors.join("; "));
            return Ok(());
        }
        // A copy: binding the edited source would make a later export see it "already skinned" to stale bones.
        let mut nif = self.nif_file.clone().expect("checked by export_nif");
        let nif = &mut nif;
        if nif.get_block(shape_id).is_none() {
            self.status_text = format!("Target shape {shape_id} missing from NIF");
            return Ok(());
        }
        // A plain BSTriShape next to a cloth BSSubIndexTriShape crashes rendering in game.
        let mut rigid_promoted = Vec::new();
        let others: Vec<usize> = nif
            .blocks
            .iter()
            .filter(|b| SCHEMA.is_subtype_of(&b.type_name, "BSTriShape") && b.block_id != shape_id)
            .map(|b| b.block_id)
            .collect();
        for id in others {
            if is_skinned(nif, id) {
                continue;
            }
            let name = block_name(nif, id, &format!("Shape{id}"));
            let bone = add_bone_node(nif, &format!("{name}_Root"), [0.0; 3], None, 1.0, 0)
                .map_err(anyhow::Error::msg)?;
            make_shape_skinned(nif, id, &[bone], 0, None).map_err(anyhow::Error::msg)?;
            set_rigid_weights(nif, id, 0).map_err(anyhow::Error::msg)?;
            if nif.blocks[id].type_name == "BSTriShape" {
                convert_to_sub_index_tri_shape(nif, id).map_err(anyhow::Error::msg)?;
            }
            rigid_promoted.push(name);
        }
        let bind_info = if is_skinned(nif, shape_id) {
            "already skinned".to_owned()
        } else {
            let positions = sim_positions?;
            if positions.is_empty() {
                self.status_text = "Cloth scene has no sim particles".into();
                return Ok(());
            }
            let options = ClothSkinBindOptions {
                sim_positions: Some(&positions),
                ..ClothSkinBindOptions::default()
            };
            let bones = cloth_skin_bind(nif, shape_id, &options).map_err(anyhow::Error::msg)?;
            format!("bound to {} cluster bones", bones.len())
        };
        nif.normalize_texture_paths();
        let bytes = nif_core::cloth::pack_cloth_blob(&nif.to_bytes()?, &blob)?;
        if nif_core::cloth::extract_cloth_blob(&bytes)? != blob {
            anyhow::bail!("the written NIF does not read back the cloth data");
        }
        write_atomic(dest, &bytes)?;
        let shape_name = block_name(nif, shape_id, &format!("Shape{shape_id}"));
        let rigid_note = if rigid_promoted.is_empty() {
            String::new()
        } else {
            format!(" + rigid-promoted {} other shape(s)", rigid_promoted.len())
        };
        let warnings = issues.len() - errors.len();
        let warn_note = if warnings == 0 { String::new() } else { format!(" ({warnings} validation note(s))") };
        let file = dest.file_name().unwrap_or_default().to_string_lossy();
        self.status_text = format!("Exported {file}: {shape_name} {bind_info}{rigid_note}{warn_note}");
        self.saved_revision = self.revision;
        self.last_export_path = Some(dest.to_path_buf());
        Ok(())
    }

    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    pub fn scene_sim_positions(&self) -> anyhow::Result<Vec<[f32; 3]>> {
        let scd = self
            .scene
            .active_sim_cloth()
            .ok_or_else(|| anyhow::anyhow!("No active sim cloth in scene"))?;
        let particles = scd["particles"].as_array().filter(|p| !p.is_empty());
        let particles = particles.ok_or_else(|| anyhow::anyhow!("Active sim cloth has no particles"))?;
        Ok(particles
            .iter()
            .filter_map(|p| {
                let pos = p["position"].as_array().filter(|a| a.len() >= 3)?;
                let at = |i: usize| pos[i].as_f64().unwrap_or(0.0) as f32;
                Some([at(0), at(1), at(2)])
            })
            .collect())
    }

    pub fn take_snapshot(&self) -> ClothUndoSnapshot {
        let pd = self.scene.particle_data.as_ref();
        ClothUndoSnapshot {
            blob: self.scene.blob.clone(),
            z_offset: self.scene.z_offset,
            particle_to_vertex: self.scene.particle_to_vertex.clone(),
            vertex_to_particle: self.scene.vertex_to_particle.clone(),
            bend_quads: self.scene.bend_quads.clone(),
            particle_positions: pd.map(|p| p.positions.clone()),
            particle_masses: pd.map(|p| p.masses.clone()),
            particle_radii: pd.map(|p| p.radii.clone()),
            capsules: self.scene.capsules.clone(),
            spheres: self.scene.spheres.clone(),
            region_triangles: self.region.triangles.clone(),
            pin_vertices: self.region.pins.clone(),
        }
    }

    pub fn restore_snapshot(&mut self, snap: ClothUndoSnapshot) {
        if snap.blob != self.scene.blob {
            self.preview.invalidate();
            self.reset_mesh_deformation();
            self.params.dirty = true;
            match snap.blob {
                Some(blob) => {
                    self.scene.z_offset = snap.z_offset;
                    if let Err(err) = self.scene.refresh_from_blob(blob) {
                        self.status_text = format!("Undo error: {err}");
                        log::error!("Undo could not reload the cloth blob: {err}");
                    }
                }
                None => self.scene.clear_cloth(),
            }
        }
        self.scene.z_offset = snap.z_offset;
        self.scene.particle_to_vertex = snap.particle_to_vertex;
        self.scene.vertex_to_particle = snap.vertex_to_particle;
        self.scene.bend_quads = snap.bend_quads;
        if let Some(pd) = self.scene.particle_data.as_mut() {
            fn put<T: Clone>(dst: &mut Vec<T>, src: Option<Vec<T>>) {
                if let Some(src) = src.filter(|s| s.len() == dst.len()) {
                    *dst = src;
                }
            }
            put(&mut pd.positions, snap.particle_positions);
            put(&mut pd.masses, snap.particle_masses);
            put(&mut pd.radii, snap.particle_radii);
        }
        self.scene.capsules = snap.capsules;
        self.scene.spheres = snap.spheres;
        self.scene.data_version += 1;
        self.region.triangles = snap.region_triangles;
        self.region.pins = snap.pin_vertices;
    }

    /// Call before every edit: it is also what marks the document unsaved.
    pub fn push_undo(&mut self, label: &str) {
        let snap = self.take_snapshot();
        self.undo_stack.push(label, snap);
        self.revision += 1;
    }

    pub fn undo(&mut self) {
        let label = self.undo_stack.undo_label().to_owned();
        let current = self.take_snapshot();
        if let Some(snap) = self.undo_stack.undo_swap(current) {
            self.restore_snapshot(snap);
            self.revision += 1;
            self.status_text = format!("Undo: {label}");
        }
    }

    pub fn redo(&mut self) {
        let label = self.undo_stack.redo_label().to_owned();
        let current = self.take_snapshot();
        if let Some(snap) = self.undo_stack.redo_swap(current) {
            self.restore_snapshot(snap);
            self.revision += 1;
            self.status_text = format!("Redo: {label}");
        }
    }

    /// Each mapped vertex of a dynamic particle follows it; generated cloth falls back to the particle->vertex map.
    pub fn deform_mesh(&mut self, solver_positions: &[[f32; 3]]) {
        if !self.deform_mesh_enabled || !self.deform_buffers_ready {
            return;
        }
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        if self.original_vertices.is_none() {
            self.original_vertices = Some(sd.vertices.clone());
            self.original_normals = Some(sd.normals.clone());
            self.rest_particles = self.scene.rest_particle_positions();
        }
        let orig = self.original_vertices.as_deref().unwrap_or_default();
        let rest = self.rest_particles.as_deref().unwrap_or_default();
        // Vertices follow their particle's displacement; snapping onto the particle collapses nearby vertices
        // into a point (faceted cloth).
        let target = |v: usize, p: usize| match (orig.get(v), rest.get(p)) {
            (Some(o), Some(r)) => (Vec3::from(*o) + Vec3::from(solver_positions[p]) - Vec3::from(*r)).to_array(),
            _ => solver_positions[p],
        };
        let mut moved = Vec::new();
        match &self.scene.vertex_to_particle {
            Some(v2p) => {
                let fixed = self.scene.particle_data.as_ref().map(|p| &p.is_fixed);
                for (v, &p) in v2p.iter().enumerate() {
                    let Ok(p) = usize::try_from(p) else { continue };
                    if p >= solver_positions.len() || fixed.is_some_and(|f| f.get(p) == Some(&true)) {
                        continue;
                    }
                    if v < sd.vertices.len() {
                        sd.vertices[v] = target(v, p);
                        moved.push(v);
                    }
                }
            }
            None => {
                let Some(p2v) = self.scene.particle_to_vertex.as_ref().filter(|m| !m.is_empty()) else {
                    return;
                };
                for (p, &v) in p2v.iter().enumerate().take(solver_positions.len()) {
                    if v < sd.vertices.len() {
                        sd.vertices[v] = target(v, p);
                        moved.push(v);
                    }
                }
            }
        }
        // Moved vertices would keep stale bind-pose normals (dark facets); the rest keep their authored normals.
        let reference = self.original_normals.as_deref().unwrap_or_default();
        let fresh = smooth_normals(&sd.vertices, &sd.triangles, reference);
        for v in moved {
            if let (Some(n), Some(f)) = (sd.normals.get_mut(v), fresh.get(v))
                && *f != [0.0; 3]
            {
                *n = *f;
            }
        }
        self.mesh_dirty = true;
    }

    pub fn reset_mesh_deformation(&mut self) {
        if !self.deform_buffers_ready {
            return;
        }
        let (Some(orig), Some(sd)) = (self.original_vertices.take(), self.skin_data.as_mut()) else {
            return;
        };
        sd.vertices = orig;
        self.rest_particles = None;
        if let Some(normals) = self.original_normals.take() {
            sd.normals = normals;
        }
        self.mesh_dirty = true;
    }

    pub fn step_preview(&mut self) {
        let Some(solver) = self.preview.solver.as_mut() else {
            return;
        };
        let t0 = std::time::Instant::now();
        if let Err(err) = solver.step(&self.preview.config) {
            self.preview.playing = false;
            self.status_text = format!("Simulation failed: {err}");
            return;
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.preview.step_ms = ms;
        self.preview.fps_samples.push(ms);
        if self.preview.fps_samples.len() > 60 {
            self.preview.fps_samples.remove(0);
        }
        self.preview.frame_count = solver.frame_count;
        let positions = solver.positions.clone();
        let n_particles = solver.num_particles;
        if let Some(pd) = self.scene.particle_data.as_mut() {
            if positions.len() == pd.positions.len() {
                pd.positions = positions.clone();
            } else {
                let n = positions.len().min(pd.positions.len());
                pd.positions[..n].copy_from_slice(&positions[..n]);
            }
        }
        self.deform_mesh(&positions);
        self.status_text = format!(
            "Sim frame {} — {ms:.1} ms/step — {n_particles} particles",
            self.preview.frame_count
        );
    }

    pub fn reset_preview(&mut self) {
        self.preview.playing = false;
        self.reset_mesh_deformation();
        if let Some(solver) = self.preview.solver.as_mut() {
            if self.scene.loaded() {
                self.scene.extract_overlay_data();
            }
            solver.reset();
            self.preview.frame_count = 0;
            self.preview.fps_samples.clear();
            self.preview.step_ms = 0.0;
            self.status_text = "Simulation reset".into();
        }
    }

    pub fn rebuild_preview(&mut self) {
        self.preview.playing = false;
        self.reset_mesh_deformation();
        self.preview.solver = None;
        self.preview.frame_count = 0;
        self.preview.fps_samples.clear();
        self.preview.step_ms = 0.0;
        if self.preview.ensure_solver(&self.scene) {
            self.status_text = "Solver rebuilt".into();
        }
    }

    pub fn is_brush_active(&self) -> bool {
        (self.authoring.brush_active && self.scene.loaded())
            || (self.region.brush_active && self.skin_data.is_some())
    }

    pub fn active_brush_radius(&self) -> f32 {
        if self.authoring.brush_active {
            self.authoring.brush_radius
        } else {
            self.region.brush_radius
        }
    }

    pub fn brush_color(&self) -> [f32; 4] {
        if self.painting {
            [1.0, 0.4, 0.2, 0.95]
        } else if self.region.brush_mode == crate::edit::RegionBrush::Pin {
            [0.7, 0.5, 0.2, 0.8]
        } else if self.authoring.brush_active {
            [0.4, 0.8, 1.0, 0.8]
        } else {
            [1.0, 1.0, 1.0, 0.8]
        }
    }

    /// One undo entry per stroke.
    pub fn handle_brush(&mut self, hit_point: [f32; 3], tri_idx: usize, erasing: bool) {
        if self.skin_data.is_none() {
            return;
        }
        if !self.painting {
            self.push_undo("Brush stroke");
        }
        self.painting = true;
        if self.authoring.brush_active && self.scene.loaded() {
            self.authoring_brush_stroke(hit_point, erasing);
            return;
        }
        self.region_brush_input(tri_idx, hit_point, erasing);
    }
}

/// Area-weighted vertex normals; vertices at one position whose `ref_normals` roughly agree are summed, so UV seams stay smooth
/// while the two sides of double-sided cloth do not cancel. Vertices with no triangle get `[0; 3]`.
pub fn smooth_normals(vertices: &[[f32; 3]], triangles: &[[u32; 3]], ref_normals: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let key = |v: usize| {
        let n = ref_normals.get(v).copied().unwrap_or_default().map(|c| (c * 2.0).round() as i32);
        (vertices[v].map(f32::to_bits), n)
    };
    let mut sums: std::collections::HashMap<([u32; 3], [i32; 3]), Vec3> = std::collections::HashMap::new();
    for t in triangles {
        let [a, b, c] = t.map(|i| i as usize);
        if [a, b, c].iter().any(|&i| i >= vertices.len()) {
            continue;
        }
        let [pa, pb, pc] = [a, b, c].map(|i| Vec3::from(vertices[i]));
        let n = (pb - pa).cross(pc - pa);
        for i in [a, b, c] {
            *sums.entry(key(i)).or_default() += n;
        }
    }
    (0..vertices.len())
        .map(|v| sums.get(&key(v)).map_or([0.0; 3], |n| n.normalize_or_zero().to_array()))
        .collect()
}

/// A failed write leaves an existing `dest` untouched.
fn write_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, dest).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

pub fn extract_trishape_infos(nif: &NifFile) -> Vec<TrishapeInfo> {
    let mut infos = Vec::new();
    let mut offset = 0;
    for block in &nif.blocks {
        if !SCHEMA.is_subtype_of(&block.type_name, "BSTriShape") {
            continue;
        }
        let nv = nif_core::operations::access::array(block.get_field("Vertex Data")).len();
        if nv == 0 {
            continue;
        }
        let nt = nif_core::operations::access::array(block.get_field("Triangles")).len();
        infos.push(TrishapeInfo {
            name: block_name(nif, block.block_id, &block.type_name),
            block_index: block.block_id,
            num_vertices: nv,
            num_triangles: nt,
            tri_start: offset,
            tri_end: offset + nt,
        });
        offset += nt;
    }
    infos
}

/// `world(bone) * inv_bind[i]` per skin bone (identity when either is missing); skin space -> NIF world.
pub fn bind_pose_matrices(skin: &SkinData, bones: &BoneTransforms) -> Option<Vec<Mat4>> {
    if skin.bone_names.is_empty() || skin.inv_bind_transforms.is_empty() || bones.is_empty() {
        return None;
    }
    let mats = skin
        .bone_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let (Some(inv), Some((t, r))) = (skin.inv_bind_transforms.get(i), bones.get(name)) else {
                return Mat4::IDENTITY;
            };
            let r = DMat3::from_cols_array_2d(&r.map(|c| c.map(f64::from)));
            let world = DMat4::from_mat3_translation(r, DVec3::new(t[0].into(), t[1].into(), t[2].into()));
            // inv_bind rows are [r][c] as in the source matrix.
            let inv = DMat4::from_cols_array_2d(&inv.map(|row| row.map(f64::from))).transpose();
            (world * inv).as_mat4()
        })
        .collect();
    Some(mats)
}

/// Linear blend skinning of positions (w=1) or normals (w=0).
pub fn apply_skinning(data: &[[f32; 3]], mats: &[Mat4], skin: &SkinData, homogeneous: bool) -> Vec<[f32; 3]> {
    let w = if homogeneous { 1.0 } else { 0.0 };
    let last = mats.len().saturating_sub(1) as i32;
    data.iter()
        .enumerate()
        .map(|(v, p)| {
            let p4 = Vec4::new(p[0], p[1], p[2], w);
            let mut out = Vec3::ZERO;
            let weights = skin.weights.get(v).map_or(&[][..], Vec::as_slice);
            let indices = skin.bone_indices.get(v).map_or(&[][..], Vec::as_slice);
            for (wt, bi) in weights.iter().zip(indices) {
                if let Some(m) = mats.get(bi.clamp(&0, &last).to_owned() as usize) {
                    out += *wt * (*m * p4).truncate();
                }
            }
            out.to_array()
        })
        .collect()
}
