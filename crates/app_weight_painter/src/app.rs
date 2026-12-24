//! Weight painter state without the GPU: the viewport reads the `dirty`
//! flags and rebuilds its buffers.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use mesh_workspace::UndoStack;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::skinning::{add_bone_node, make_shape_skinned, set_rigid_weights};
use nif_core::schema::SCHEMA;
use nif_core::skinning::brushes::{
    Adjacency, Brush, MirrorSide, PaintMode, blur_weights, build_adjacency, ensure_bone_slot,
    falloff_factor, flood_fill_weight, gradient_weights, mirror_weights, normalize_vertex,
    paint_weight, smooth_weights,
};
use nif_core::skinning::importers::import_obj;
use nif_core::skinning::nif_export::write_skin_data_to_nif;
use nif_core::skinning::partitions::{
    assign_partitions_from_bones, assign_partitions_from_reference,
    rebuild_fo4_segments_from_body_parts, sync_fo4_segments_from_ids,
};
use nif_core::skinning::reference_body::{
    extract_skin_data_from_nif, extract_skin_data_from_nif_path, merge_skin_data,
};
use nif_core::skinning::{
    BoneIndices, SegmentInfo, SkinData, Weights, normalize_weights, transfer_weights,
};
use renderer::OrbitCamera;
use renderer::skinned::WeightOverlay;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    Shaded,
    Weights,
    Segments,
    AllWeights,
    VertexColors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrushType {
    Paint,
    Smooth,
    Blur,
    Gradient,
    Mirror,
    Flood,
    Segment,
    Mask,
    Unmask,
}

#[derive(Debug, Clone)]
pub struct EditState {
    pub weights: Weights,
    pub bone_indices: BoneIndices,
    pub segment_ids: Vec<i32>,
    pub segments: Vec<SegmentInfo>,
    pub mask: Option<Vec<f32>>,
}

/// GPU work the viewport owes after an edit.
#[derive(Debug, Default, Clone, Copy)]
pub struct Dirty {
    /// Full rebuild (new mesh, or segment order changed).
    pub mesh: bool,
    pub weights: bool,
    pub mask: bool,
    pub segments: bool,
    pub reference: bool,
}

pub struct WeightPainterApp {
    pub status_text: String,
    pub skin_data: Option<SkinData>,
    pub reference_skin: Option<SkinData>,
    pub selected_bone_idx: i32,
    pub selected_bone_name: String,
    pub file_path: String,
    pub nif_file: Option<NifFile>,
    pub modified: bool,
    pub display_mode: DisplayMode,
    /// Per vertex: 0 editable, 1 locked.
    pub mask: Option<Vec<f32>>,
    pub show_mask: bool,
    pub selected_segment_id: i32,
    pub adjacency: Option<Adjacency>,
    pub undo: UndoStack<EditState>,
    pub show_wireframe: bool,
    pub show_segment_edges: bool,
    pub brush_type: BrushType,
    pub brush_radius: f64,
    pub brush_strength: f64,
    pub brush_falloff: f64,
    pub paint_mode: PaintMode,
    pub auto_normalize: bool,
    pub mirror_x: bool,
    pub gradient_start: Option<[f32; 3]>,
    pub gradient_pending: bool,
    pub copied_bone_idx: i32,
    pub copied_bone_name: String,
    pub copied_weights: Option<Vec<f32>>,
    pub transfer_stats: String,
    /// Transfer dialog: 0 barycentric, 1 proximity, 2 hybrid.
    pub transfer_method: usize,
    pub transfer_bone_filter: String,
    pub transfer_segments: bool,
    pub transfer_from_file: bool,
    pub transfer_file_path: String,
    pub show_import_dialog: bool,
    /// Set once an import passed the unsaved-edits guard; the workspace then opens the picker.
    pub show_import_pick: bool,
    pub show_export_dialog: bool,
    pub show_reference_dialog: bool,
    pub show_transfer_dialog: bool,
    pub weight_overlay: WeightOverlay,
    pub camera: OrbitCamera,
    pub dirty: Dirty,
}

impl Default for WeightPainterApp {
    fn default() -> Self {
        Self {
            status_text: "Import a mesh to begin".into(),
            skin_data: None,
            reference_skin: None,
            selected_bone_idx: -1,
            selected_bone_name: String::new(),
            file_path: String::new(),
            nif_file: None,
            modified: false,
            display_mode: DisplayMode::Weights,
            mask: None,
            show_mask: true,
            selected_segment_id: -1,
            adjacency: None,
            undo: UndoStack::new(50),
            show_wireframe: false,
            show_segment_edges: true,
            brush_type: BrushType::Paint,
            brush_radius: 5.0,
            brush_strength: 0.5,
            brush_falloff: 0.5,
            paint_mode: PaintMode::Add,
            auto_normalize: true,
            mirror_x: false,
            gradient_start: None,
            gradient_pending: false,
            copied_bone_idx: -1,
            copied_bone_name: String::new(),
            copied_weights: None,
            transfer_stats: String::new(),
            transfer_method: 2,
            transfer_bone_filter: String::new(),
            transfer_segments: true,
            transfer_from_file: false,
            transfer_file_path: String::new(),
            show_import_dialog: false,
            show_import_pick: false,
            show_export_dialog: false,
            show_reference_dialog: false,
            show_transfer_dialog: false,
            weight_overlay: WeightOverlay::default(),
            camera: OrbitCamera::default(),
            dirty: Dirty::default(),
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn centroids(sd: &SkinData) -> Vec<[f32; 3]> {
    sd.triangles
        .iter()
        .map(|t| {
            // Alignment with `triangles` matters; a corrupt triangle gets a centroid no brush reaches.
            let [Some(a), Some(b), Some(c)] = t.map(|i| sd.vertices.get(i as usize)) else {
                return [f32::INFINITY; 3];
            };
            [0, 1, 2].map(|k| (a[k] + b[k] + c[k]) / 3.0)
        })
        .collect()
}

/// Gives every unskinned BSTriShape a `<name>_Root` bone and rigid weights; returns their names.
pub fn promote_unskinned_shapes(nif: &mut NifFile) -> Result<Vec<String>, String> {
    let candidates: Vec<(usize, String)> = nif
        .blocks
        .iter()
        .filter(|b| SCHEMA.is_subtype_of(&b.type_name, "BSTriShape"))
        .filter(|b| b.get_field("Skin").is_none_or(|s| s.as_i64() < 0))
        .map(|b| {
            let name = match b.get_field("Name") {
                Some(NifValue::String(s)) if !s.is_empty() => s.clone(),
                _ => format!("Shape{}", b.block_id),
            };
            (b.block_id, name)
        })
        .collect();
    let mut promoted = Vec::new();
    for (shape_id, name) in candidates {
        let bone = add_bone_node(nif, &format!("{name}_Root"), [0.0; 3], None, 1.0, 0)?;
        make_shape_skinned(nif, shape_id, &[bone], 0, None)?;
        set_rigid_weights(nif, shape_id, 0)?;
        promoted.push(name);
    }
    Ok(promoted)
}

fn bone_column(sd: &SkinData, bone: i32) -> Vec<f32> {
    sd.weights
        .iter()
        .zip(&sd.bone_indices)
        .map(|(w, bi)| {
            let mut out = 0.0;
            for (wj, bj) in w.iter().zip(bi) {
                if *bj == bone && *wj > 0.0 {
                    out = *wj;
                }
            }
            out
        })
        .collect()
}

impl WeightPainterApp {
    fn snapshot(&self) -> Option<EditState> {
        let sd = self.skin_data.as_ref()?;
        Some(EditState {
            weights: sd.weights.clone(),
            bone_indices: sd.bone_indices.clone(),
            segment_ids: sd.segment_ids.clone(),
            segments: sd.segments.clone(),
            mask: self.mask.clone(),
        })
    }

    fn restore(&mut self, state: EditState) {
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        sd.weights = state.weights;
        sd.bone_indices = state.bone_indices;
        sd.segment_ids = state.segment_ids;
        sd.segments = state.segments;
        if state.mask.is_some() {
            self.mask = state.mask;
        }
        self.dirty.weights = true;
        self.dirty.mesh = true;
        self.dirty.mask = true;
    }

    pub fn push_undo(&mut self, label: &str) {
        if let Some(state) = self.snapshot() {
            self.undo.push(label, state);
        }
    }

    pub fn undo(&mut self) {
        let Some(current) = self.snapshot().filter(|_| self.undo.can_undo()) else {
            return;
        };
        let label = self.undo.undo_label().to_owned();
        if let Some(state) = self.undo.undo_swap(current) {
            self.restore(state);
            self.status_text = format!("Undo: {label}");
        }
    }

    pub fn redo(&mut self) {
        let Some(current) = self.snapshot().filter(|_| self.undo.can_redo()) else {
            return;
        };
        let label = self.undo.redo_label().to_owned();
        if let Some(state) = self.undo.redo_swap(current) {
            self.restore(state);
            self.status_text = format!("Redo: {label}");
        }
    }

    /// `.nif` (unskinned shapes are promoted first) or `.obj`.
    pub fn import_mesh(&mut self, path: &Path) {
        if !path.exists() {
            self.status_text = format!("File not found: {}", path.display());
            log::warn!("Import failed: {}", self.status_text);
            return;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let loaded = match ext.as_str() {
            "nif" => self.load_nif(path),
            "obj" => import_obj(path)
                .map(|sd| (sd, None))
                .map_err(|e| e.to_string()),
            _ => {
                self.status_text = format!("Unsupported format: .{ext}");
                return;
            }
        };
        let (sd, nif) = match loaded {
            Ok(v) => v,
            Err(err) => {
                self.status_text = format!("Import error: {err}");
                log::error!("Import failed: {err}");
                return;
            }
        };
        self.nif_file = nif;
        self.file_path = path.to_string_lossy().into_owned();
        self.selected_bone_idx = -1;
        self.selected_bone_name.clear();
        self.undo.clear();
        self.modified = false;
        self.mask = Some(vec![0.0; sd.num_vertices()]);
        self.adjacency = Some(build_adjacency(&sd.triangles, sd.num_vertices()));
        mesh_workspace::camera::frame_on_verts(&mut self.camera, &sd.vertices);
        let status = format!(
            "Loaded: {} — {} verts, {} tris, {} bones",
            path.file_name().unwrap_or_default().to_string_lossy(),
            sd.num_vertices(),
            sd.num_triangles(),
            sd.bone_names.len()
        );
        let has_bones = !sd.bone_names.is_empty();
        self.skin_data = Some(sd);
        self.dirty.mesh = true;
        if has_bones {
            self.select_bone(0);
        }
        self.status_text = status;
    }

    fn load_nif(&mut self, path: &Path) -> Result<(SkinData, Option<NifFile>), String> {
        let mut nif = NifFile::load(path).map_err(|e| e.to_string())?;
        let promoted = promote_unskinned_shapes(&mut nif)?;
        if !promoted.is_empty() {
            log::info!(
                "Promoted {} unskinned shape{}: {}",
                promoted.len(),
                plural(promoted.len()),
                promoted.join(", ")
            );
        }
        let sd = extract_skin_data_from_nif(&nif, &path.to_string_lossy()).map_err(|e| e.to_string())?;
        Ok((sd, Some(nif)))
    }

    pub fn load_reference_preset(&mut self, body_nifs: &[PathBuf]) {
        let parts: Vec<SkinData> = body_nifs
            .iter()
            .filter_map(|p| {
                extract_skin_data_from_nif_path(p)
                    .map_err(|e| log::warn!("Failed to load {}: {e}", p.display()))
                    .ok()
            })
            .collect();
        let merged = match parts.len() {
            0 => {
                self.status_text = "No body parts could be loaded".into();
                return;
            }
            1 => parts.into_iter().next().expect("one part"),
            _ => merge_skin_data(&parts),
        };
        if self.skin_data.is_none() {
            mesh_workspace::camera::frame_on_verts(&mut self.camera, &merged.vertices);
        }
        self.status_text = format!(
            "Reference: {}v, {} bones",
            merged.num_vertices(),
            merged.bone_names.len()
        );
        self.reference_skin = Some(merged);
        self.dirty.reference = true;
    }

    pub fn load_reference(&mut self, path: &Path) {
        if !path.exists() {
            self.status_text = format!("Reference not found: {}", path.display());
            return;
        }
        let loaded = NifFile::load(path)
            .map_err(|e| e.to_string())
            .and_then(|nif| {
                extract_skin_data_from_nif(&nif, &path.to_string_lossy()).map_err(|e| e.to_string())
            });
        match loaded {
            Ok(reference) => {
                if self.skin_data.is_none() {
                    mesh_workspace::camera::frame_on_verts(&mut self.camera, &reference.vertices);
                }
                self.status_text = format!(
                    "Reference: {} — {} verts, {} bones",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    reference.num_vertices(),
                    reference.bone_names.len()
                );
                self.reference_skin = Some(reference);
                self.dirty.reference = true;
            }
            Err(err) => {
                self.status_text = format!("Reference load error: {err}");
                log::error!("Reference load failed: {err}");
            }
        }
    }

    /// Weights from the reference body (`barycentric`, `proximity` or `hybrid`).
    pub fn auto_skin(&mut self, method: &str) {
        if self.skin_data.is_none() {
            self.status_text = "No mesh loaded".into();
            return;
        }
        if self.reference_skin.is_none() {
            self.status_text = "No reference body loaded — assign bone names first".into();
            log::warn!("Auto-skin skipped: no reference body");
            return;
        }
        self.push_undo("Auto-skin");
        let (Some(sd), Some(reference)) = (self.skin_data.as_mut(), self.reference_skin.as_ref())
        else {
            return;
        };
        let (weights, bones, stats) = transfer_weights(reference, &sd.vertices, method, 10.0, 0.0);
        sd.bone_names = reference.bone_names.clone();
        let (weights, bones, _) = normalize_weights(&weights, &bones, 4, &HashSet::new());
        sd.weights = weights;
        sd.bone_indices = bones;
        let body_parts = assign_partitions_from_bones(sd);
        self.set_segments_from_body_parts(&body_parts);
        self.modified = true;
        self.dirty.weights = true;
        self.dirty.segments = true;
        self.status_text = format!(
            "Auto-skin ({method}): {} verts, {} fallbacks",
            stats.transferred, stats.fallback_count
        );
    }

    /// Weights from `source` (a NIF) or the reference body; `bone_filter` keeps other bones.
    pub fn transfer_weights_from_mesh(
        &mut self,
        source: Option<&Path>,
        method: &str,
        bone_filter: &str,
        transfer_segments: bool,
    ) {
        if self.skin_data.is_none() {
            self.status_text = "No target mesh loaded".into();
            return;
        }
        let loaded;
        let source_skin = match source {
            Some(path) => {
                let result = NifFile::load(path).map_err(|e| e.to_string()).and_then(|nif| {
                    extract_skin_data_from_nif(&nif, &path.to_string_lossy()).map_err(|e| e.to_string())
                });
                match result {
                    Ok(sd) => {
                        loaded = sd;
                        &loaded
                    }
                    Err(err) => {
                        self.status_text = format!("Source load error: {err}");
                        return;
                    }
                }
            }
            None => match self.reference_skin.take() {
                Some(r) => {
                    loaded = r;
                    &loaded
                }
                None => {
                    self.status_text =
                        "No source mesh — load a reference body or browse for a NIF".into();
                    return;
                }
            },
        };
        let result = self.transfer_from(source_skin, method, bone_filter, transfer_segments);
        if source.is_none() {
            self.reference_skin = Some(loaded);
        }
        if let Err(msg) = result {
            self.status_text = msg;
        }
    }

    fn transfer_from(
        &mut self,
        source: &SkinData,
        method: &str,
        bone_filter: &str,
        transfer_segments: bool,
    ) -> Result<(), String> {
        if source.num_vertices() == 0 {
            return Err("Source mesh is empty".into());
        }
        self.push_undo("Transfer Weights");
        let sd = self.skin_data.as_mut().ok_or("No target mesh loaded")?;
        let (weights, bones, stats) = transfer_weights(source, &sd.vertices, method, 10.0, 0.0);

        let mut target_names = sd.bone_names.clone();
        let mut src_to_tgt: HashMap<i32, i32> = HashMap::new();
        let filter = bone_filter.trim().to_lowercase();
        for (si, name) in source.bone_names.iter().enumerate() {
            if !filter.is_empty() && !name.to_lowercase().contains(&filter) {
                continue;
            }
            let ti = target_names.iter().position(|n| n == name).unwrap_or_else(|| {
                target_names.push(name.clone());
                target_names.len() - 1
            });
            src_to_tgt.insert(si as i32, ti as i32);
        }
        if src_to_tgt.is_empty() {
            return Err("No matching bones between source and target".into());
        }

        let slots = weights.first().map_or(0, Vec::len);
        let mut remapped_w = vec![vec![0.0f32; slots]; weights.len()];
        let mut remapped_bi = vec![vec![0i32; slots]; weights.len()];
        for vi in 0..weights.len() {
            for j in 0..slots {
                let w = weights[vi][j];
                if let Some(t) = src_to_tgt.get(&bones[vi][j]).filter(|_| w > 0.0) {
                    remapped_bi[vi][j] = *t;
                    remapped_w[vi][j] = w;
                }
            }
        }
        if !filter.is_empty() {
            // Merge: only the filtered bones are overwritten.
            let filtered: HashSet<i32> = src_to_tgt.values().copied().collect();
            for vi in 0..sd.num_vertices() {
                let mut existing: Vec<(i32, f64)> = Vec::new();
                let mut add = |bi: i32, w: f64| match existing.iter_mut().find(|(b, _)| *b == bi) {
                    Some(e) => e.1 += w,
                    None => existing.push((bi, w)),
                };
                for (w, bi) in sd.weights[vi].iter().zip(&sd.bone_indices[vi]) {
                    if *w > 0.0 && !filtered.contains(bi) {
                        add(*bi, f64::from(*w));
                    }
                }
                for j in 0..slots {
                    if remapped_w[vi][j] > 0.0 {
                        add(remapped_bi[vi][j], f64::from(remapped_w[vi][j]));
                    }
                }
                existing.sort_by(|a, b| b.1.total_cmp(&a.1));
                remapped_w[vi].fill(0.0);
                remapped_bi[vi].fill(0);
                for (j, (bi, w)) in existing.into_iter().take(4).enumerate() {
                    if j < slots {
                        remapped_bi[vi][j] = bi;
                        remapped_w[vi][j] = w as f32;
                    }
                }
            }
        }
        sd.bone_names = target_names;
        let (w, bi, _) = normalize_weights(&remapped_w, &remapped_bi, 4, &HashSet::new());
        sd.weights = w;
        sd.bone_indices = bi;
        if transfer_segments {
            self.set_segments_from_reference(source);
        }
        self.modified = true;
        self.dirty.weights = true;
        self.dirty.segments = true;
        self.transfer_stats = format!(
            "{} verts, {} bones mapped, {} fallbacks",
            stats.transferred,
            src_to_tgt.len(),
            stats.fallback_count
        );
        self.status_text = format!("Transfer ({method}): {}", self.transfer_stats);
        Ok(())
    }

    /// Writes into the imported NIF; unskinned shapes are rescued first.
    pub fn export_nif(&mut self, path: &Path) {
        if self.skin_data.is_none() {
            self.status_text = "No mesh to export".into();
            return;
        }
        let Some(nif) = self.nif_file.as_mut() else {
            self.status_text = "Export requires an original NIF — re-import from NIF first".into();
            log::warn!("Export skipped: no NIF file template");
            return;
        };
        let result = (|| -> Result<(), String> {
            let rescued = promote_unskinned_shapes(nif)?;
            if !rescued.is_empty() {
                log::warn!("Export rescue: promoted {} unskinned shape(s): {rescued:?}", rescued.len());
                let fresh = extract_skin_data_from_nif(nif, &self.file_path).map_err(|e| e.to_string())?;
                let old_len = self.skin_data.as_ref().map(SkinData::num_vertices);
                if old_len != Some(fresh.num_vertices()) {
                    self.mask = Some(vec![0.0; fresh.num_vertices()]);
                    self.adjacency = Some(build_adjacency(&fresh.triangles, fresh.num_vertices()));
                    self.undo.clear();
                }
                self.skin_data = Some(fresh);
                self.dirty.mesh = true;
            }
            let sd = self.skin_data.as_mut().ok_or("No mesh to export")?;
            write_skin_data_to_nif(nif, sd, path).map_err(|e| e.to_string())
        })();
        match result {
            Ok(()) => {
                self.modified = false;
                self.status_text = format!(
                    "Exported: {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
            }
            Err(err) => {
                self.status_text = format!("Export error: {err}");
                log::error!("NIF export failed: {err}");
            }
        }
    }

    pub fn select_bone(&mut self, bone_idx: i32) {
        let Some(sd) = &self.skin_data else {
            return;
        };
        match usize::try_from(bone_idx).ok().and_then(|i| sd.bone_names.get(i)) {
            Some(name) => {
                self.selected_bone_idx = bone_idx;
                self.selected_bone_name = name.clone();
                self.weight_overlay.select_bone(bone_idx, name);
            }
            None => {
                self.selected_bone_idx = -1;
                self.selected_bone_name.clear();
                self.weight_overlay.clear();
            }
        }
        self.status_text = if self.selected_bone_name.is_empty() {
            "No bone selected".into()
        } else {
            format!("Bone: {}", self.selected_bone_name)
        };
    }

    pub fn close_mesh(&mut self) {
        *self = Self {
            reference_skin: self.reference_skin.take(),
            camera: self.camera.clone(),
            brush_type: self.brush_type,
            brush_radius: self.brush_radius,
            brush_strength: self.brush_strength,
            brush_falloff: self.brush_falloff,
            paint_mode: self.paint_mode,
            auto_normalize: self.auto_normalize,
            mirror_x: self.mirror_x,
            show_mask: self.show_mask,
            show_wireframe: self.show_wireframe,
            show_segment_edges: self.show_segment_edges,
            dirty: Dirty {
                mesh: true,
                ..Dirty::default()
            },
            ..Self::default()
        };
    }

    pub fn select_segment(&mut self, id: i32) {
        if self.selected_segment_id != id {
            self.dirty.segments = true;
        }
        self.selected_segment_id = id;
        if id >= 0 {
            self.display_mode = DisplayMode::Segments;
        }
    }

    pub fn set_display_mode(&mut self, mode: DisplayMode) {
        if mode == DisplayMode::AllWeights || (mode == DisplayMode::Segments && self.display_mode != mode) {
            self.dirty.segments = true;
        }
        self.display_mode = mode;
    }

    fn connected_vertex_selection(&self, hit_tri: Option<usize>) -> Option<Vec<bool>> {
        let (sd, adjacency) = (self.skin_data.as_ref()?, self.adjacency.as_ref()?);
        let tri = sd.triangles.get(hit_tri?)?;
        let mut selected = vec![false; sd.num_vertices()];
        let mut stack: Vec<usize> = tri.iter().map(|&v| v as usize).filter(|&v| v < selected.len()).collect();
        for &v in &stack {
            selected[v] = true;
        }
        while let Some(v) = stack.pop() {
            for &n in adjacency.get(v).into_iter().flatten() {
                if selected.get(n) == Some(&false) {
                    selected[n] = true;
                    stack.push(n);
                }
            }
        }
        Some(selected)
    }

    fn connected_triangle_selection(&self, hit_tri: Option<usize>) -> Option<Vec<bool>> {
        let vertices = self.connected_vertex_selection(hit_tri)?;
        let sd = self.skin_data.as_ref()?;
        Some(
            sd.triangles
                .iter()
                .map(|t| t.iter().any(|&v| vertices.get(v as usize) == Some(&true)))
                .collect(),
        )
    }

    fn nearest_triangle_index(&self, point: [f32; 3]) -> Option<usize> {
        let sd = self.skin_data.as_ref()?;
        centroids(sd)
            .iter()
            .map(|c| dist(*c, point))
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// L/R counterpart by name pattern, else `bone_idx`.
    pub fn mirrored_bone_index(&self, bone_idx: i32) -> i32 {
        let Some(names) = self.skin_data.as_ref().map(|sd| &sd.bone_names) else {
            return bone_idx;
        };
        let Some(name) = usize::try_from(bone_idx).ok().and_then(|i| names.get(i)) else {
            return bone_idx;
        };
        let find = |n: String| names.iter().position(|b| *b == n).map(|i| i as i32);
        for (left, right) in [
            ("LArm", "RArm"),
            ("LLeg", "RLeg"),
            ("Left", "Right"),
            ("L_", "R_"),
            ("l_", "r_"),
            ("L", "R"),
        ] {
            if name.contains(left)
                && let Some(i) = find(name.replacen(left, right, 1))
            {
                return i;
            }
            if name.contains(right)
                && let Some(i) = find(name.replacen(right, left, 1))
            {
                return i;
            }
        }
        bone_idx
    }

    fn apply_weight_brush_at(&mut self, center: [f32; 3], bone_idx: i32, selection: Option<&[bool]>) {
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        let brush = Brush {
            positions: &sd.vertices,
            center,
            radius: self.brush_radius,
            strength: self.brush_strength,
            vertex_mask: self.mask.as_deref(),
            selection_mask: selection,
        };
        let (w, bi) = match self.brush_type {
            BrushType::Paint => paint_weight(
                &sd.weights,
                &sd.bone_indices,
                bone_idx,
                &brush,
                self.paint_mode,
                self.brush_falloff,
                self.auto_normalize,
            ),
            BrushType::Smooth => {
                let Some(adjacency) = &self.adjacency else {
                    return;
                };
                smooth_weights(&sd.weights, &sd.bone_indices, adjacency, &brush, 1)
            }
            BrushType::Blur => blur_weights(&sd.weights, &sd.bone_indices, &brush),
            BrushType::Flood => {
                let Some(adjacency) = &self.adjacency else {
                    return;
                };
                let start = sd
                    .vertices
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| selection.is_none_or(|s| s[*i]))
                    .map(|(i, v)| (i, dist(*v, center)))
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                let Some((start, _)) = start else {
                    return;
                };
                flood_fill_weight(
                    &sd.weights,
                    &sd.bone_indices,
                    bone_idx,
                    self.brush_strength,
                    start,
                    adjacency,
                    0.01,
                    self.auto_normalize,
                    self.mask.as_deref(),
                    selection,
                )
            }
            BrushType::Gradient
            | BrushType::Mirror
            | BrushType::Segment
            | BrushType::Mask
            | BrushType::Unmask => return,
        };
        sd.weights = w;
        sd.bone_indices = bi;
    }

    /// The current brush at a world point; `hit_tri` limits it to that connected piece.
    pub fn apply_brush(&mut self, center: [f32; 3], hit_tri: Option<usize>) {
        if self.skin_data.is_none() || self.selected_bone_idx < 0 {
            return;
        }
        match self.brush_type {
            BrushType::Paint | BrushType::Smooth | BrushType::Blur | BrushType::Flood => {
                let selection = self.connected_vertex_selection(hit_tri);
                self.apply_weight_brush_at(center, self.selected_bone_idx, selection.as_deref());
                if self.mirror_x {
                    let mirrored = [-center[0], center[1], center[2]];
                    let tri = self.nearest_triangle_index(mirrored);
                    let selection = self.connected_vertex_selection(tri);
                    let bone = self.mirrored_bone_index(self.selected_bone_idx);
                    self.apply_weight_brush_at(mirrored, bone, selection.as_deref());
                }
            }
            BrushType::Gradient | BrushType::Segment | BrushType::Mask | BrushType::Unmask => return,
            BrushType::Mirror => {
                let Some(sd) = self.skin_data.as_mut() else {
                    return;
                };
                let (w, bi) = mirror_weights(
                    &sd.weights,
                    &sd.bone_indices,
                    &sd.bone_names,
                    &sd.vertices,
                    0,
                    0.01,
                    MirrorSide::Positive,
                );
                sd.weights = w;
                sd.bone_indices = bi;
            }
        }
        self.modified = true;
        self.dirty.weights = true;
    }

    pub fn apply_gradient(&mut self, start: [f32; 3], end: [f32; 3]) {
        let Some(sd) = self.skin_data.as_mut().filter(|_| self.selected_bone_idx >= 0) else {
            return;
        };
        let (w, bi) = gradient_weights(
            &sd.weights,
            &sd.bone_indices,
            self.selected_bone_idx,
            &sd.vertices,
            start,
            end,
            self.auto_normalize,
        );
        sd.weights = w;
        sd.bone_indices = bi;
        self.modified = true;
        self.dirty.weights = true;
    }

    pub fn copy_bone_weights(&mut self) {
        let Some(sd) = self.skin_data.as_ref().filter(|_| self.selected_bone_idx >= 0) else {
            return;
        };
        self.copied_weights = Some(bone_column(sd, self.selected_bone_idx));
        self.copied_bone_idx = self.selected_bone_idx;
        self.copied_bone_name = self.selected_bone_name.clone();
        self.status_text = format!("Copied weights from {}", self.selected_bone_name);
    }

    pub fn paste_bone_weights(&mut self) {
        let (Some(n), Some(copied)) = (
            self.skin_data.as_ref().map(SkinData::num_vertices),
            self.copied_weights.clone(),
        ) else {
            return;
        };
        if self.selected_bone_idx < 0 {
            return;
        }
        if copied.len() != n {
            self.status_text = "Paste failed: vertex count mismatch".into();
            return;
        }
        self.push_undo("Paste weights");
        let target = self.selected_bone_idx;
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        for (vi, &w) in copied.iter().enumerate() {
            if w > 0.0 {
                let slot = ensure_bone_slot(&mut sd.weights[vi], &mut sd.bone_indices[vi], target);
                sd.weights[vi][slot] = w;
            }
            if self.auto_normalize {
                normalize_vertex(&mut sd.weights[vi]);
            }
        }
        self.modified = true;
        self.dirty.weights = true;
        self.status_text = format!(
            "Pasted weights from {} → {}",
            self.copied_bone_name, self.selected_bone_name
        );
    }

    pub fn swap_bone_weights(&mut self) {
        let (src, dst) = (self.copied_bone_idx, self.selected_bone_idx);
        if self.skin_data.is_none() || dst < 0 || src < 0 || self.copied_weights.is_none() || src == dst {
            return;
        }
        self.push_undo("Swap weights");
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        for vi in 0..sd.num_vertices() {
            let (mut src_w, mut dst_w) = (0.0, 0.0);
            for (w, b) in sd.weights[vi].iter().zip(&sd.bone_indices[vi]) {
                if *b == src && *w > 0.0 {
                    src_w = *w;
                }
                if *b == dst && *w > 0.0 {
                    dst_w = *w;
                }
            }
            if src_w > 0.0 || dst_w > 0.0 {
                let s = ensure_bone_slot(&mut sd.weights[vi], &mut sd.bone_indices[vi], src);
                let d = ensure_bone_slot(&mut sd.weights[vi], &mut sd.bone_indices[vi], dst);
                sd.weights[vi][s] = dst_w;
                sd.weights[vi][d] = src_w;
                if self.auto_normalize {
                    normalize_vertex(&mut sd.weights[vi]);
                }
            }
        }
        self.modified = true;
        self.dirty.weights = true;
        self.status_text = format!(
            "Swapped weights: {} ↔ {}",
            self.copied_bone_name, self.selected_bone_name
        );
    }

    /// Raises (or with `unmask` lowers) the mask with the brush falloff.
    pub fn apply_mask_brush(&mut self, center: [f32; 3], unmask: bool, hit_tri: Option<usize>) {
        let connected = self.connected_vertex_selection(hit_tri);
        let (Some(sd), Some(mask)) = (self.skin_data.as_ref(), self.mask.as_mut()) else {
            return;
        };
        for (vi, v) in sd.vertices.iter().enumerate() {
            let d = dist(*v, center);
            if f64::from(d) >= self.brush_radius || connected.as_ref().is_some_and(|c| !c[vi]) {
                continue;
            }
            let delta = (self.brush_strength * falloff_factor(f64::from(d), self.brush_radius, self.brush_falloff)) as f32;
            mask[vi] = if unmask {
                (mask[vi] - delta).max(0.0)
            } else {
                (mask[vi] + delta).min(1.0)
            };
        }
        self.dirty.mask = true;
    }

    pub fn clear_mask(&mut self) {
        if self.mask.is_none() {
            return;
        }
        self.push_undo("Clear Mask");
        if let Some(mask) = self.mask.as_mut() {
            mask.fill(0.0);
        }
        self.dirty.mask = true;
        self.status_text = "Mask cleared".into();
    }

    pub fn invert_mask(&mut self) {
        if self.mask.is_none() {
            return;
        }
        self.push_undo("Invert Mask");
        if let Some(mask) = self.mask.as_mut() {
            for m in mask.iter_mut() {
                *m = 1.0 - *m;
            }
        }
        self.dirty.mask = true;
        self.status_text = "Mask inverted".into();
    }

    pub fn apply_segment_brush(&mut self, center: [f32; 3], hit_tri: usize) {
        if self.selected_segment_id < 0 {
            return;
        }
        let connected = self.connected_triangle_selection(Some(hit_tri));
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        if sd.segment_ids.len() != sd.num_triangles() {
            return;
        }
        let target = self.selected_segment_id;
        let hits: Vec<usize> = centroids(sd)
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                f64::from(dist(**c, center)) < self.brush_radius
                    && connected.as_ref().is_none_or(|t| t[*i])
            })
            .map(|(i, _)| i)
            .collect();
        if hits.is_empty() {
            if let Some(id) = sd.segment_ids.get_mut(hit_tri) {
                *id = target;
            }
        } else {
            for i in hits {
                sd.segment_ids[i] = target;
            }
        }
        if !sd.segments.is_empty() {
            match sync_fo4_segments_from_ids(sd) {
                Ok(segments) => sd.segments = segments,
                Err(err) => log::warn!("segment sync failed: {err}"),
            }
        }
        self.modified = true;
        self.dirty.mesh = true;
    }

    fn set_segments_from_body_parts(&mut self, body_parts: &[i32]) {
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        match rebuild_fo4_segments_from_body_parts(sd, body_parts) {
            Ok((segments, ids)) => {
                sd.segments = segments;
                sd.segment_ids = ids;
            }
            Err(err) => log::warn!("segment rebuild failed: {err}"),
        }
    }

    fn set_segments_from_reference(&mut self, source: &SkinData) {
        let Some(sd) = self.skin_data.as_mut() else {
            return;
        };
        sd.segment_ids = assign_partitions_from_reference(sd, source);
        if source.segments.is_empty() {
            let ids = sd.segment_ids.clone();
            self.set_segments_from_body_parts(&ids);
            return;
        }
        sd.segments = source.segments.clone();
        match sync_fo4_segments_from_ids(sd) {
            Ok(segments) => sd.segments = segments,
            Err(err) => log::warn!("segment sync failed: {err}"),
        }
    }

    /// `bones` (from weights) or `reference` (nearest reference triangle).
    pub fn auto_assign_segments(&mut self, method: &str) {
        let Some(sd) = self.skin_data.as_ref() else {
            return;
        };
        if method == "bones" {
            let parts = assign_partitions_from_bones(sd);
            self.set_segments_from_body_parts(&parts);
            self.status_text = "Segments assigned from bone weights".into();
        } else if let (true, Some(reference)) = (method == "reference", self.reference_skin.take()) {
            self.set_segments_from_reference(&reference);
            self.reference_skin = Some(reference);
            self.status_text = "Segments assigned from reference body".into();
        } else {
            self.status_text = "No reference body for segment assignment".into();
            return;
        }
        self.modified = true;
        self.dirty.segments = true;
    }

    pub fn weighted_bones(&self) -> BTreeSet<i32> {
        let Some(sd) = &self.skin_data else {
            return BTreeSet::new();
        };
        sd.weights
            .iter()
            .zip(&sd.bone_indices)
            .flat_map(|(w, b)| w.iter().zip(b).filter(|(w, _)| **w > 0.0).map(|(_, b)| *b))
            .collect()
    }

    /// Default export path: `<stem>_skinned.nif` next to the import.
    pub fn default_export_path(&self) -> Option<PathBuf> {
        let p = Path::new(&self.file_path);
        let stem = p.file_stem()?.to_string_lossy();
        let ext = p.extension().map(|e| e.to_string_lossy().into_owned());
        let name = match ext {
            Some(ext) => format!("{stem}_skinned.{ext}"),
            None => format!("{stem}_skinned"),
        };
        Some(p.with_file_name(name))
    }
}

/// `get_segment_color`: golden-ratio hue per segment, dark red when unassigned.
pub fn segment_color(id: i32) -> [f32; 3] {
    if id < 0 {
        return [0.4, 0.1, 0.1];
    }
    hsv_to_rgb((f64::from(id) * 0.618_033_988_749_895) % 1.0, 0.7, 0.85)
}

/// `colorsys.hsv_to_rgb`.
pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [f32; 3] {
    if s == 0.0 {
        return [v as f32; 3];
    }
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let rgb = match (i as i64).rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    };
    rgb.map(|c| c as f32)
}

/// Per-vertex colour of the first triangle using it; others dimmed to 25% when one is selected.
pub fn segment_vertex_colors(sd: &SkinData, selected: i32) -> Vec<[f32; 3]> {
    let mut colors = vec![[0.0; 3]; sd.num_vertices()];
    if sd.segment_ids.is_empty() {
        return colors;
    }
    let mut assigned = vec![false; sd.num_vertices()];
    for (tri, &id) in sd.triangles.iter().zip(&sd.segment_ids) {
        let mut color = segment_color(id);
        if selected >= 0 && id != selected {
            color = color.map(|c| c * 0.25);
        }
        for &v in tri {
            let v = v as usize;
            if !assigned[v] {
                colors[v] = color;
                assigned[v] = true;
            }
        }
    }
    colors
}

/// Weighted blend of one golden-ratio hue per bone (`_compute_all_bone_colors`).
pub fn all_bone_colors(sd: &SkinData) -> Vec<[f32; 3]> {
    let n_bones = sd.bone_names.len();
    let bone_colors: Vec<[f32; 3]> = (0..n_bones.max(1))
        .map(|i| {
            if i < n_bones {
                hsv_to_rgb((i as f64 * 0.618_033_988_749_895) % 1.0, 0.85, 0.95)
            } else {
                [0.0; 3]
            }
        })
        .collect();
    sd.weights
        .iter()
        .zip(&sd.bone_indices)
        .map(|(w, b)| {
            let mut c = [0.0f32; 3];
            for (wj, bj) in w.iter().zip(b) {
                if *wj > 0.0 {
                    let bone = (*bj).clamp(0, n_bones.saturating_sub(1) as i32) as usize;
                    for k in 0..3 {
                        c[k] += wj * bone_colors[bone][k];
                    }
                }
            }
            c.map(|v| v.clamp(0.0, 1.0))
        })
        .collect()
}

/// Triangles stably sorted by segment id, and one `(segment, first index, triangle count)` per run.
pub fn segment_submeshes(sd: &SkinData) -> (Vec<[u32; 3]>, Vec<(i32, u32, u32)>) {
    let n = sd.num_triangles();
    if n == 0 || sd.segment_ids.len() != n {
        return (sd.triangles.clone(), Vec::new());
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| sd.segment_ids[i]);
    let sorted: Vec<[u32; 3]> = order.iter().map(|&i| sd.triangles[i]).collect();
    let mut runs = Vec::new();
    let mut i = 0;
    while i < n {
        let id = sd.segment_ids[order[i]];
        let start = i;
        while i < n && sd.segment_ids[order[i]] == id {
            i += 1;
        }
        runs.push((id, (start * 3) as u32, (i - start) as u32));
    }
    (sorted, runs)
}

pub fn wireframe_edges(sd: &SkinData) -> Vec<[u32; 2]> {
    let mut set = BTreeSet::new();
    for t in &sd.triangles {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[0], t[2])] {
            set.insert([a.min(b), a.max(b)]);
        }
    }
    set.into_iter().collect()
}

/// Edges between triangles of different segments, plus open mesh edges.
pub fn segment_boundary_edges(sd: &SkinData) -> Vec<[u32; 2]> {
    if sd.segment_ids.len() != sd.num_triangles() || sd.segment_ids.is_empty() {
        return Vec::new();
    }
    let mut edge_tris: indexmap::IndexMap<[u32; 2], Vec<usize>> = indexmap::IndexMap::new();
    for (ti, t) in sd.triangles.iter().enumerate() {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[0], t[2])] {
            edge_tris.entry([a.min(b), a.max(b)]).or_default().push(ti);
        }
    }
    edge_tris
        .into_iter()
        .filter(|(_, tris)| match tris.as_slice() {
            [_] => true,
            [a, b, ..] => sd.segment_ids[*a] != sd.segment_ids[*b],
            [] => false,
        })
        .map(|(e, _)| e)
        .collect()
}
