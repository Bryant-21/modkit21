use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::Vec3;
use nif_core::model::NifValue;
use nif_core::schema::SCHEMA;
use serde_json::{Value, json};

use crate::app::ClothMakerApp;
use crate::scene::BendQuad;

pub const TOPOLOGY_PRESETS: [(&str, &str); 5] = [
    ("thin_cloth", "Thin fabric (single layer, light constraints)"),
    ("thick_cloth", "Thick fabric (double-sided, stiffer constraints)"),
    ("chain", "Chain mail (high mass, low bend stiffness)"),
    ("skirt_flaps", "Skirt/flaps (vertical strips, strong stretch)"),
    ("soft_body", "Soft body (volume-preserving, all-around constraints)"),
];

pub const MATERIAL_PRESETS: [&str; 8] = [
    "Silk", "Cotton", "Linen", "Denim", "Leather", "Heavy Wool", "Chain", "Rope",
];

/// (key, label, min, max, format) of the authoring vertex brush.
pub const BRUSH_MODES: [(&str, &str, f32, f32, &str); 5] = [
    ("mass", "Mass", 0.001, 0.5, "%.4f"),
    ("bend", "Bend Stiffness", 0.0, 1.0, "%.3f"),
    ("stretch", "Stretch Stiffness", 0.0, 1.0, "%.3f"),
    ("range", "Local Range", 0.0, 100.0, "%.1f"),
    ("fixed", "Pin/Unpin", 0.0, 1.0, ""),
];

/// Parameter panel presets: (name, mass, stiffness factor, damping, friction, gravity Z).
pub const PARAM_PRESETS: [(&str, f32, f32, f32, f32, f32); 8] = [
    ("Silk", 0.02, 0.3, 0.9995, 0.15, -686.7),
    ("Cotton", 0.05, 0.6, 0.9998, 0.25, -686.7),
    ("Linen", 0.07, 0.7, 0.9998, 0.30, -686.7),
    ("Denim", 0.10, 0.9, 0.9999, 0.40, -686.7),
    ("Leather", 0.15, 1.2, 0.9999, 0.50, -686.7),
    ("Heavy Wool", 0.12, 1.0, 0.9999, 0.35, -686.7),
    ("Chain", 0.25, 1.5, 0.9990, 0.10, -686.7),
    ("Rope", 0.08, 0.8, 0.9997, 0.20, -686.7),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RegionBrush {
    #[default]
    Region,
    Pin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegionState {
    pub brush_active: bool,
    pub brush_mode: RegionBrush,
    pub brush_radius: f32,
    pub brush_strength: f32,
    /// Painted cloth triangles (merged skin_data indices).
    pub triangles: BTreeSet<usize>,
    pub pins: BTreeSet<usize>,
    pub topology_idx: usize,
    pub material_idx: usize,
    pub generate_error: String,
    pub generate_success: String,
}

impl Default for RegionState {
    fn default() -> Self {
        Self {
            brush_active: false,
            brush_mode: RegionBrush::Region,
            brush_radius: 5.0,
            brush_strength: 1.0,
            triangles: BTreeSet::new(),
            pins: BTreeSet::new(),
            topology_idx: 0,
            material_idx: 1,
            generate_error: String::new(),
            generate_success: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuthoringState {
    pub selection: BTreeSet<usize>,
    pub brush_active: bool,
    pub brush_mode_idx: usize,
    pub brush_radius: f32,
    pub brush_value: f32,
    pub last_affected_count: usize,
    /// False forces the capsule sliders to reload from the selection.
    pub capsule_tool_active: bool,
    pub capsule_idx: usize,
    pub capsule_radius: f32,
    pub capsule_length: f32,
    pub add_bone: String,
    pub add_radius: f32,
    pub add_start: [f32; 3],
    pub add_end: [f32; 3],
    pub bake_error: String,
    pub bake_success: String,
}

impl Default for AuthoringState {
    fn default() -> Self {
        Self {
            selection: BTreeSet::new(),
            brush_active: false,
            brush_mode_idx: 0,
            brush_radius: 5.0,
            brush_value: 0.1,
            last_affected_count: 0,
            capsule_tool_active: false,
            capsule_idx: 0,
            capsule_radius: 3.0,
            capsule_length: 10.0,
            add_bone: "bone_0".into(),
            add_radius: 3.0,
            add_start: [0.0; 3],
            add_end: [0.0, 10.0, 0.0],
            bake_error: String::new(),
            bake_success: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamState {
    pub summary: Option<Value>,
    pub dirty: bool,
    pub mass: f32,
    pub stiffness_scale: f32,
    pub bend_stiffness_scale: f32,
    pub stretch_stiffness_scale: f32,
    pub damping: f32,
    pub friction: f32,
    pub gravity_z: f32,
    pub collision_tolerance: f32,
    pub substeps: i32,
    pub iterations: i32,
    pub capsule_radius_scale: f32,
    pub particle_radius: f32,
    pub selected_preset: Option<usize>,
}

impl Default for ParamState {
    fn default() -> Self {
        Self {
            summary: None,
            dirty: true,
            mass: 0.1,
            stiffness_scale: 1.0,
            bend_stiffness_scale: 1.0,
            stretch_stiffness_scale: 1.0,
            damping: 0.9999,
            friction: 0.2,
            gravity_z: -686.7,
            collision_tolerance: 14.0,
            substeps: 3,
            iterations: 1,
            capsule_radius_scale: 1.0,
            particle_radius: 1.4,
            selected_preset: None,
        }
    }
}

impl ParamState {
    /// The first value the native setters must not get, as a message.
    pub fn validate(&self) -> Result<(), String> {
        let positive = [
            ("Mass", self.mass),
            ("Radius", self.particle_radius),
            ("Standard Stiffness", self.stiffness_scale),
            ("Stretch Stiffness", self.stretch_stiffness_scale),
            ("Bend Stiffness", self.bend_stiffness_scale),
            ("Collision Tolerance", self.collision_tolerance),
            ("Radius Scale", self.capsule_radius_scale),
        ];
        if let Some((name, _)) = positive.iter().find(|(_, v)| !(v.is_finite() && *v > 0.0)) {
            return Err(format!("{name} must be above 0"));
        }
        if !(0.0..=1.0).contains(&self.friction) {
            return Err("Friction must be between 0 and 1".into());
        }
        if !(self.damping > 0.0 && self.damping <= 1.0) {
            return Err("Damping must be above 0 and at most 1".into());
        }
        if !self.gravity_z.is_finite() {
            return Err("Gravity Z must be a number".into());
        }
        if self.substeps < 1 || self.iterations < 1 {
            return Err("Substeps and Solver Iterations must be at least 1".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateInfo {
    pub name: String,
    pub description: String,
    pub category: String,
    pub particle_count: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplateState {
    pub templates: Vec<TemplateInfo>,
    pub selected_idx: Option<usize>,
    pub registry_loaded: bool,
    pub bone_names: Vec<String>,
    pub selected_bone_idx: usize,
    pub apply_error: String,
    pub apply_success: String,
}

/// Include/exclude checkboxes per shape block id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClothAreaState {
    pub selected: HashMap<usize, bool>,
    pub excluded: HashMap<usize, bool>,
}

fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    Vec3::from(a).distance_squared(Vec3::from(b))
}

fn within(points: &[[f32; 3]], center: [f32; 3], radius: f32) -> Vec<usize> {
    let r_sq = radius * radius;
    points
        .iter()
        .enumerate()
        .filter(|(_, p)| dist_sq(**p, center) <= r_sq)
        .map(|(i, _)| i)
        .collect()
}

/// One quad per interior edge (shared by exactly two triangles), when the topology uses bend stiffness.
pub fn build_bend_quads(triangles: &[[usize; 3]], topology_name: &str) -> Vec<BendQuad> {
    let Ok(preset) = havok::api::cloth_topology_get(topology_name)
        .map_err(anyhow::Error::from)
        .and_then(|t| Ok(serde_json::from_str::<Value>(&t)?))
    else {
        return Vec::new();
    };
    if !preset["use_bend_stiffness"].as_bool().unwrap_or(false) {
        return Vec::new();
    }
    let stiff = preset["bend_stiffness"].as_f64().unwrap_or(0.0) as f32;
    if stiff <= 0.0 {
        return Vec::new();
    }
    // Insertion order.
    let mut order: Vec<(usize, usize)> = Vec::new();
    let mut edges: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for &[a, b, c] in triangles {
        for (ea, eb, opp) in [(a, b, c), (b, c, a), (c, a, b)] {
            let key = (ea.min(eb), ea.max(eb));
            edges.entry(key).or_insert_with(|| {
                order.push(key);
                Vec::new()
            });
            edges.get_mut(&key).expect("inserted").push(opp);
        }
    }
    order
        .into_iter()
        .filter_map(|(a, b)| match edges[&(a, b)][..] {
            [c, d] => Some((a, b, c, d, stiff)),
            _ => None,
        })
        .collect()
}

impl ClothAreaState {
    pub fn excluded_triangles(&self, app_infos: &[crate::app::TrishapeInfo]) -> BTreeSet<usize> {
        app_infos
            .iter()
            .filter(|i| self.excluded.get(&i.block_index).copied().unwrap_or(false))
            .flat_map(|i| i.tri_start..i.tri_end)
            .collect()
    }
}

impl ClothMakerApp {
    fn excluded_vertices(&self) -> BTreeSet<usize> {
        let tris = self.cloth_area.excluded_triangles(&self.trishape_infos);
        let Some(sd) = self.skin_data.as_ref() else {
            return BTreeSet::new();
        };
        tris.iter()
            .filter_map(|&t| sd.triangles.get(t))
            .flat_map(|t| t.map(|v| v as usize))
            .collect()
    }

    pub fn triangles_in_radius(&self, center: [f32; 3]) -> BTreeSet<usize> {
        let Some(sd) = self.skin_data.as_ref() else {
            return BTreeSet::new();
        };
        let excluded = self.cloth_area.excluded_triangles(&self.trishape_infos);
        let r_sq = self.region.brush_radius * self.region.brush_radius;
        sd.triangles
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                let corners = t.map(|v| sd.vertices.get(v as usize));
                let [Some(a), Some(b), Some(c)] = corners else { return false };
                let c = (Vec3::from(*a) + Vec3::from(*b) + Vec3::from(*c)) / 3.0;
                c.distance_squared(Vec3::from(center)) <= r_sq && !excluded.contains(i)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn region_brush_input(&mut self, hit_tri: usize, hit_point: [f32; 3], erasing: bool) {
        let _ = hit_tri;
        match self.region.brush_mode {
            RegionBrush::Region => {
                let affected = self.triangles_in_radius(hit_point);
                if erasing {
                    self.region.triangles.retain(|t| !affected.contains(t));
                } else {
                    self.region.triangles.extend(affected);
                }
            }
            RegionBrush::Pin if self.scene.loaded() && self.scene.particle_data.is_some() => {
                self.pin_live_particles(hit_point, !erasing);
            }
            RegionBrush::Pin => {
                let Some(sd) = self.skin_data.as_ref() else { return };
                let excluded = self.excluded_vertices();
                let affected: Vec<usize> = within(&sd.vertices, hit_point, self.region.brush_radius)
                    .into_iter()
                    .filter(|v| !excluded.contains(v))
                    .collect();
                for v in affected {
                    if erasing {
                        self.region.pins.remove(&v);
                    } else {
                        self.region.pins.insert(v);
                    }
                }
            }
        }
    }

    /// Pins against the current particle positions, so the brush tracks what the viewport shows.
    fn pin_live_particles(&mut self, hit_point: [f32; 3], pin: bool) {
        let Some(pd) = self.scene.particle_data.as_ref() else { return };
        let ids = within(&pd.positions, hit_point, self.region.brush_radius);
        if ids.is_empty() {
            return;
        }
        if let Err(err) = self.set_fixed(&ids, pin) {
            log::warn!("Failed to update live pins: {err}");
            return;
        }
        self.preview.invalidate();
    }

    fn set_fixed(&mut self, ids: &[usize], pin: bool) -> anyhow::Result<()> {
        let blob = self.scene.blob.clone().unwrap_or_default();
        let ids32: Vec<u32> = ids.iter().map(|&i| i as u32).collect();
        let (new_blob, _) = havok::api::cloth_set_particles_fixed(&blob, &ids32, pin, self.scene.selected_sim_cloth_idx)?;
        self.scene.refresh_from_blob(new_blob)?;
        if let Some(pd) = self.scene.particle_data.as_mut() {
            for &i in ids {
                if let Some(f) = pd.is_fixed.get_mut(i) {
                    *f = pin;
                }
            }
        }
        Ok(())
    }

    pub fn select_all_triangles(&mut self) {
        if self.nif_file.is_none() {
            return;
        }
        self.push_undo("Select all");
        let Some(nif) = self.nif_file.as_ref() else {
            return;
        };
        match nif_core::skinning::reference_body::extract_skin_data_from_nif(nif, &self.scene.nif_path) {
            Ok(sd) => self.region.triangles = (0..sd.triangles.len()).collect(),
            Err(err) => log::warn!("Failed to select all triangles: {err}"),
        }
    }

    pub fn generate_cloth(&mut self) {
        if self.region.triangles.is_empty() {
            return;
        }
        let (topology, _) = TOPOLOGY_PRESETS[self.region.topology_idx];
        let material = MATERIAL_PRESETS[self.region.material_idx];
        self.region.generate_error.clear();
        self.region.generate_success.clear();
        let before = self.take_snapshot();
        let Some(sd) = self.skin_data.as_ref() else {
            self.region.generate_error = "No skin data available — import a NIF first".into();
            return;
        };
        let region_tris: Vec<[usize; 3]> = self
            .region
            .triangles
            .iter()
            .filter_map(|&t| sd.triangles.get(t))
            .map(|t| t.map(|v| v as usize))
            .collect();
        if region_tris.iter().flatten().any(|&v| v >= sd.vertices.len()) {
            self.region.generate_error = "Mesh triangle references a vertex outside the mesh".into();
            return;
        }
        let unique: Vec<usize> = region_tris
            .iter()
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let old_to_new: BTreeMap<usize, usize> = unique.iter().enumerate().map(|(n, &o)| (o, n)).collect();
        let positions: Vec<[f32; 4]> = unique
            .iter()
            .map(|&v| {
                let p = sd.vertices[v];
                [p[0], p[1], p[2], 0.0]
            })
            .collect();
        let triangles: Vec<[usize; 3]> = region_tris.iter().map(|t| t.map(|v| old_to_new[&v])).collect();
        let fixed: Vec<usize> = self.region.pins.iter().filter_map(|v| old_to_new.get(v).copied()).collect();
        let n_verts = sd.vertices.len();
        // Matches the generator's default: skin bones outside the FO4 human skeleton are cloth bones.
        let cloth_bones_in_region = unique.iter().any(|&v| {
            let weights = sd.weights.get(v).map_or(&[][..], Vec::as_slice);
            let bones = sd.bone_indices.get(v).map_or(&[][..], Vec::as_slice);
            weights.iter().zip(bones).any(|(w, &b)| {
                *w > 0.0
                    && usize::try_from(b)
                        .ok()
                        .and_then(|b| sd.bone_names.get(b))
                        .is_some_and(|n| !havok::cloth::skeleton::is_fo4_human_bone(n))
            })
        });
        let region = json!({
            "name": "ClothRegion",
            "positions": positions,
            "triangles": triangles,
            "fixed_indices": fixed,
            "normals": unique.iter().map(|&v| sd.normals.get(v).copied().unwrap_or([0.0, 0.0, 1.0])).collect::<Vec<_>>(),
            "skin": region_skin(sd, &self.scene.bone_world_transforms, &unique),
        });
        let generated = havok::api::cloth_region_generate(
            &region.to_string(),
            topology,
            &json!({ "material": material }).to_string(),
        )
        .and_then(|setup| havok::api::cloth_bake(&setup))
        .map_err(anyhow::Error::from)
        .and_then(|blob| {
            // Generated positions are already in NIF space.
            self.scene.z_offset = 0.0;
            self.scene.refresh_from_blob(blob)
        });
        if let Err(err) = generated {
            self.region.generate_error = err.to_string();
            log::error!("Cloth generation failed: {err}");
            return;
        }
        self.undo_stack.push("Generate cloth", before);
        self.revision += 1;
        self.scene.bend_quads = build_bend_quads(&triangles, topology);
        let mut v2p = vec![-1i64; n_verts];
        for (p, &v) in unique.iter().enumerate() {
            if v < n_verts {
                v2p[v] = p as i64;
            }
        }
        self.scene.particle_to_vertex = Some(unique);
        self.scene.vertex_to_particle = Some(v2p);
        self.params.dirty = true;
        self.preview.solver = None;
        self.region.generate_success = format!(
            "Generated: {} particles, {} triangles ({topology}, {material})",
            positions.len(),
            triangles.len()
        );
        if !cloth_bones_in_region {
            self.region.generate_success +=
                ". The painted area has no cloth bones, so Cloth_BN_ClothRegion_* bones were generated: weight the mesh to them for the cloth to move it";
        }
        self.status_text = self.region.generate_success.clone();
    }

    pub fn authoring_brush_stroke(&mut self, hit_point: [f32; 3], erasing: bool) {
        if !self.authoring.brush_active {
            return;
        }
        let Some(pd) = self.scene.particle_data.as_ref() else { return };
        let affected = within(&pd.positions, hit_point, self.authoring.brush_radius);
        if affected.is_empty() {
            self.authoring.last_affected_count = 0;
            return;
        }
        let mode = BRUSH_MODES[self.authoring.brush_mode_idx].0;
        if mode == "fixed" {
            let pin = !erasing;
            if let Err(err) = self.set_fixed(&affected, pin) {
                self.status_text = format!("Pin error: {err}");
                log::error!("Failed to toggle fixed: {err}");
                return;
            }
            self.authoring.last_affected_count = affected.len();
            self.preview.invalidate();
            let action = if pin { "pinned" } else { "unpinned" };
            self.status_text = format!(
                "Brush {action}: {} particles ({} in radius)",
                affected.len(),
                affected.len()
            );
            return;
        }
        let default = match mode {
            "mass" => 0.1,
            "range" => 1.4,
            _ => return,
        };
        let value = if erasing { default } else { self.authoring.brush_value };
        if !(value.is_finite() && value > 0.0) {
            self.status_text = format!("Brush {mode} must be above 0");
            return;
        }
        if let Some(pd) = self.scene.particle_data.as_mut() {
            let target = if mode == "mass" { &mut pd.masses } else { &mut pd.radii };
            for &i in &affected {
                target[i] = value;
            }
        }
        self.authoring.last_affected_count = affected.len();
        let blob = self.scene.blob.clone().unwrap_or_default();
        let sc = self.scene.selected_sim_cloth_idx;
        let persisted = if mode == "mass" {
            havok::api::cloth_set_particles_mass(&blob, &affected, value, sc)
        } else {
            havok::api::cloth_set_particles_radius(&blob, &affected, value, sc)
        };
        if let Err(err) = persisted
            .map_err(anyhow::Error::from)
            .and_then(|(b, _)| self.scene.refresh_from_blob(b))
        {
            log::warn!("Failed to persist {mode} to HKX: {err}");
        }
        self.preview.invalidate();
        let action = if erasing { "erase" } else { "paint" };
        self.status_text = format!("Brush {action}: {} particles, {mode}={value:.4}", affected.len());
    }

    pub fn add_capsule(&mut self) {
        if !self.scene.loaded() {
            self.status_text = "No cloth loaded".into();
            return;
        }
        let a = &self.authoring;
        let invalid = if a.add_bone.trim().is_empty() {
            Some("enter a bone name")
        } else if !(a.add_radius.is_finite() && a.add_radius > 0.0) {
            Some("the radius must be above 0")
        } else if a.add_start.iter().chain(&a.add_end).any(|v| !v.is_finite()) {
            Some("the end points must be numbers")
        } else if Vec3::from(a.add_start).distance(Vec3::from(a.add_end)) < 1e-3 {
            Some("start and end must differ")
        } else {
            None
        };
        if let Some(why) = invalid {
            self.status_text = format!("Add capsule: {why}");
            return;
        }
        // Snapshot now, record it only on success: an unknown bone name must leave no undo step or dirty flag.
        let before = self.take_snapshot();
        let a = &self.authoring;
        let [s, e] = [a.add_start, a.add_end].map(|p| [p[0], p[1], p[2], 0.0]);
        let blob = self.scene.blob.clone().unwrap_or_default();
        let sc = self.scene.selected_sim_cloth_idx;
        let result = havok::api::cloth_add_capsule(&blob, a.add_bone.trim(), a.add_radius, s, e, sc)
            .map_err(anyhow::Error::from)
            .and_then(|(b, idx)| self.scene.refresh_from_blob(b).map(|()| idx));
        match result {
            Ok(idx) => {
                self.undo_stack.push("Add capsule", before);
                self.revision += 1;
                let at = self.scene.capsules.iter().position(|c| c.collidable_index == idx);
                let a = &mut self.authoring;
                a.capsule_idx = at.unwrap_or(idx);
                a.capsule_tool_active = false;
                self.status_text = format!("Added capsule {idx} ({}): r={:.1}", a.add_bone, a.add_radius);
            }
            Err(err) => self.status_text = format!("Add capsule error: {err}"),
        }
    }

    pub fn remove_capsule(&mut self) {
        let idx = self.authoring.capsule_idx;
        let Some(cap) = self.scene.capsules.get(idx).cloned() else {
            self.status_text = "No capsule selected".into();
            return;
        };
        self.push_undo("Remove capsule");
        let blob = self.scene.blob.clone().unwrap_or_default();
        let result = havok::api::cloth_remove_capsule(&blob, cap.collidable_index, self.scene.selected_sim_cloth_idx)
            .map_err(anyhow::Error::from)
            .and_then(|b| self.scene.refresh_from_blob(b));
        match result {
            Ok(()) => {
                let n = self.scene.capsules.len();
                if self.authoring.capsule_idx >= n {
                    self.authoring.capsule_idx = n.saturating_sub(1);
                }
                self.authoring.capsule_tool_active = false;
                self.status_text = format!("Removed capsule {idx} ({})", cap.bone_name);
            }
            Err(err) => self.status_text = format!("Remove capsule error: {err}"),
        }
    }

    pub fn apply_capsule_changes(&mut self) {
        let idx = self.authoring.capsule_idx;
        let Some(cap) = self.scene.capsules.get(idx).cloned() else {
            self.status_text = "No capsule selected".into();
            return;
        };
        let (radius, length) = (self.authoring.capsule_radius, self.authoring.capsule_length);
        if !(radius.is_finite() && radius > 0.0 && length.is_finite() && length > 0.0) {
            self.status_text = "Capsule radius and length must be above 0".into();
            return;
        }
        self.push_undo("Modify capsule");
        let (col, sc) = (cap.collidable_index, self.scene.selected_sim_cloth_idx);
        let result = (|| -> anyhow::Result<()> {
            let mut blob = havok::api::cloth_set_capsule_radius(
                self.scene.blob.as_deref().unwrap_or_default(),
                col,
                radius,
                sc,
            )?;
            let (s, e) = (Vec3::from(cap.start), Vec3::from(cap.end));
            let cur = (e - s).length();
            if cur > 1e-6 {
                let axis = (e - s) / cur;
                let mid = (s + e) / 2.0;
                let half = length / 2.0;
                let (ls, le) = self.scene.world_segment_to_bone_local(
                    &cap.bone_name,
                    (mid - axis * half).to_array(),
                    (mid + axis * half).to_array(),
                );
                let four = |p: [f64; 3]| [p[0] as f32, p[1] as f32, p[2] as f32, 0.0];
                blob = havok::api::cloth_set_capsule_endpoints(&blob, col, four(ls), four(le), sc)?;
            }
            self.scene.refresh_from_blob(blob)
        })();
        self.status_text = match result {
            Ok(()) => format!(
                "Updated capsule {idx} ({}): r={radius:.1}, l={length:.1}",
                cap.bone_name
            ),
            Err(err) => format!("Capsule edit error: {err}"),
        };
    }

    /// The blob is always current; "bake" reports its size.
    pub fn bake(&mut self) {
        self.authoring.bake_error.clear();
        self.authoring.bake_success.clear();
        match &self.scene.blob {
            Some(blob) => {
                self.authoring.bake_success =
                    format!("Baked successfully ({:.1} KB)", blob.len() as f64 / 1024.0);
                self.status_text = self.authoring.bake_success.clone();
            }
            None => self.authoring.bake_error = "No cloth data loaded".into(),
        }
    }

    /// Reloads the cloth summary when stale; false without cloth.
    pub fn ensure_params(&mut self) -> bool {
        if !self.scene.loaded() {
            self.params.summary = None;
            return false;
        }
        if self.params.summary.is_none() || self.params.dirty {
            let summary = havok::api::cloth_summary_json(
                self.scene.blob.as_deref().unwrap_or_default(),
                self.scene.selected_sim_cloth_idx,
            )
                .map_err(anyhow::Error::from)
                .and_then(|s| Ok(serde_json::from_str::<Value>(&s)?));
            match summary {
                Ok(s) => self.params.summary = Some(s),
                Err(err) => {
                    log::warn!("Failed to load cloth summary: {err}");
                    self.params.summary = None;
                    return false;
                }
            }
            self.load_param_values();
            self.params.dirty = false;
        }
        true
    }

    fn load_param_values(&mut self) {
        let p = &mut self.params;
        let Some(s) = p.summary.clone() else { return };
        let si = &s["simulation_info"];
        let num = |v: &Value, d: f64| v.as_f64().unwrap_or(d) as f32;
        p.gravity_z = num(&si["gravity"][2], -686.7);
        p.damping = num(&si["globalDampingPerSecond"], 0.9999);
        p.collision_tolerance = num(&si["collisionTolerance"], 14.0);
        p.mass = num(&s["mass_range"][1], 0.1);
        p.particle_radius = num(&s["radius_range"][0], 1.4);
        p.friction = num(&s["friction_range"][0], 0.2);
        p.substeps = s["operator"]["substeps"].as_i64().unwrap_or(3) as i32;
        p.iterations = s["operator"]["iterations"].as_i64().unwrap_or(1) as i32;
        p.stiffness_scale = 1.0;
        p.bend_stiffness_scale = 1.0;
        p.stretch_stiffness_scale = 1.0;
        p.capsule_radius_scale = 1.0;
    }

    pub fn apply_param_preset(&mut self, idx: usize) {
        let (_, mass, stiff, damping, friction, gravity) = PARAM_PRESETS[idx];
        let p = &mut self.params;
        p.selected_preset = Some(idx);
        (p.mass, p.stiffness_scale, p.damping, p.friction, p.gravity_z) = (mass, stiff, damping, friction, gravity);
    }

    pub fn apply_params(&mut self) {
        if self.params.summary.is_none() {
            return;
        }
        if let Err(why) = self.params.validate() {
            self.status_text = format!("Apply error: {why}");
            return;
        }
        self.push_undo("Apply parameters");
        let p = self.params.clone();
        let sc = self.scene.selected_sim_cloth_idx;
        let result = (|| -> anyhow::Result<Value> {
            use havok::api as h;
            let mut blob = self.scene.blob.clone().unwrap_or_default();
            blob = h::cloth_set_particle_mass_all(&blob, p.mass, sc)?.0;
            blob = h::cloth_set_particle_radius_all(&blob, p.particle_radius, sc)?.0;
            blob = h::cloth_set_particle_friction_all(&blob, p.friction, sc)?.0;
            for (class, scale) in [
                ("standard", p.stiffness_scale),
                ("stretch", p.stretch_stiffness_scale),
                ("bend", p.bend_stiffness_scale),
            ] {
                if scale != 1.0 {
                    blob = h::cloth_scale_stiffness(&blob, Some(class), scale, sc)?.0;
                }
            }
            blob = h::cloth_set_gravity(&blob, [0.0, 0.0, p.gravity_z, 1.0], sc)?;
            blob = h::cloth_set_damping(&blob, p.damping, sc)?;
            blob = h::cloth_set_collision_tolerance(&blob, p.collision_tolerance, sc)?;
            blob = h::cloth_set_substeps(&blob, p.substeps.max(0) as u32)?;
            blob = h::cloth_set_solver_iterations(&blob, p.iterations.max(0) as u32)?;
            if p.capsule_radius_scale != 1.0 {
                blob = h::cloth_scale_all_capsule_radii(&blob, p.capsule_radius_scale, sc)?.0;
            }
            let summary = serde_json::from_str(&h::cloth_summary_json(&blob, sc)?)?;
            self.scene.refresh_from_blob(blob)?;
            Ok(summary)
        })();
        match result {
            Ok(summary) => {
                let p = &mut self.params;
                p.summary = Some(summary);
                p.stiffness_scale = 1.0;
                p.stretch_stiffness_scale = 1.0;
                p.bend_stiffness_scale = 1.0;
                p.capsule_radius_scale = 1.0;
                p.dirty = false;
                if self.preview.solver.is_some() {
                    self.preview.invalidate();
                }
                self.status_text = "Parameters applied".into();
            }
            Err(err) => self.status_text = format!("Apply error: {err}"),
        }
    }

    pub fn load_template_registry(&mut self) {
        let t = &mut self.templates;
        if t.registry_loaded {
            return;
        }
        t.registry_loaded = true;
        let list = havok::api::cloth_template_list()
            .map_err(anyhow::Error::from)
            .and_then(|s| Ok(serde_json::from_str::<Value>(&s)?));
        t.templates = match list {
            Ok(Value::Array(items)) => items
                .iter()
                .map(|s| TemplateInfo {
                    name: s["name"].as_str().unwrap_or("").to_owned(),
                    description: s["description"].as_str().unwrap_or("").to_owned(),
                    category: s["category"].as_str().unwrap_or("General").to_owned(),
                    particle_count: s["num_particles"]
                        .as_u64()
                        .map_or("?".into(), |n| n.to_string()),
                })
                .collect(),
            Ok(_) => Vec::new(),
            Err(err) => {
                log::warn!("Failed to load template registry: {err}");
                Vec::new()
            }
        };
    }

    /// Sorted unique node names of the loaded NIF, or `COM`.
    pub fn load_template_bones(&mut self) {
        if !self.templates.bone_names.is_empty() || !self.scene.loaded() {
            return;
        }
        let names: BTreeSet<String> = self
            .nif_file
            .iter()
            .flat_map(|nif| &nif.blocks)
            .filter(|b| SCHEMA.is_subtype_of(&b.type_name, "NiNode"))
            .filter_map(|b| match b.get_field("Name") {
                Some(NifValue::String(s)) if !s.is_empty() => Some(s.clone()),
                _ => None,
            })
            .collect();
        self.templates.bone_names = if names.is_empty() {
            vec!["COM".into()]
        } else {
            names.into_iter().collect()
        };
    }

    /// Applies the template's cloth to the loaded NIF in memory; the source file is only written by Export NIF.
    pub fn apply_template(&mut self) {
        let Some(t) = self.templates.selected_idx.and_then(|i| self.templates.templates.get(i)).cloned() else {
            return;
        };
        let bone = self
            .templates
            .bone_names
            .get(self.templates.selected_bone_idx)
            .cloned()
            .unwrap_or_else(|| "COM".into());
        self.templates.apply_error.clear();
        self.templates.apply_success.clear();
        let path = self.scene.nif_path.clone();
        let result = (|| -> anyhow::Result<Value> {
            let source = std::fs::read(&path)?;
            let args = json!({ "parent_bone": bone }).to_string();
            let nif = nif_core::cloth::apply_cloth_template(&t.name, &source, &args)?;
            self.reset_mesh_deformation();
            self.original_vertices = None;
            self.adopt_nif_bytes(&path, &nif)?;
            Ok(serde_json::from_str(&havok::api::cloth_template_get(&t.name)?)?)
        })();
        match result {
            Ok(info) => {
                // Undo snapshots cannot restore the replaced NIF, so the template starts a fresh history.
                self.undo_stack.clear();
                self.revision += 1;
                self.params.dirty = true;
                self.preview.solver = None;
                let count = info["num_particles"].as_u64().map_or("?".into(), |n| n.to_string());
                self.templates.apply_success =
                    format!("Applied '{}' to bone '{bone}' ({count} particles)", t.name);
                self.status_text = self.templates.apply_success.clone();
            }
            Err(err) => self.templates.apply_error = err.to_string(),
        }
    }

    pub fn apply_cloth_area_include(&mut self, replace: bool) {
        let tris: BTreeSet<usize> = self
            .trishape_infos
            .iter()
            .filter(|i| self.cloth_area.selected.get(&i.block_index).copied().unwrap_or(false))
            .flat_map(|i| i.tri_start..i.tri_end)
            .collect();
        if tris.is_empty() {
            return;
        }
        self.push_undo("Set cloth area");
        if replace {
            self.region.triangles = tris;
        } else {
            self.region.triangles.extend(tris);
        }
        self.region.generate_error.clear();
        self.region.generate_success.clear();
    }
}

/// The skin for `cloth_region_generate`: every skin bone with its parent and bind transform in the vertices' space
/// (the NIF bone world when the mesh was posed into it, else the inverse of the skin's inverse bind), and
/// per-vertex `[bone, weight]` pairs.
fn region_skin(sd: &nif_core::skinning::SkinData, bone_worlds: &crate::scene::BoneTransforms, vertices: &[usize]) -> Value {
    use glam::{DMat3, DMat4, DVec3};
    let posed = crate::app::bind_pose_matrices(sd, bone_worlds).is_some();
    let bones: Vec<Value> = sd
        .bone_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let world = match (posed, bone_worlds.get(name)) {
                (true, Some((t, r))) => DMat4::from_mat3_translation(
                    DMat3::from_cols_array_2d(&r.map(|c| c.map(f64::from))),
                    DVec3::new(t[0].into(), t[1].into(), t[2].into()),
                ),
                _ => sd.inv_bind_transforms.get(i).map_or(DMat4::IDENTITY, |inv| {
                    DMat4::from_cols_array_2d(&inv.map(|row| row.map(f64::from))).transpose().inverse()
                }),
            };
            json!({
                "name": name,
                "parent": sd.bone_parents.get(i).copied().unwrap_or(-1),
                "world": world.as_mat4().to_cols_array(),
            })
        })
        .collect();
    let weights: Vec<Vec<(usize, f32)>> = vertices
        .iter()
        .map(|&v| {
            let w = sd.weights.get(v).map_or(&[][..], Vec::as_slice);
            let b = sd.bone_indices.get(v).map_or(&[][..], Vec::as_slice);
            w.iter()
                .zip(b)
                .filter(|(w, b)| **w > 0.0 && **b >= 0 && (**b as usize) < sd.bone_names.len())
                .map(|(w, b)| (*b as usize, *w))
                .collect()
        })
        .collect();
    if bones.is_empty() {
        return Value::Null;
    }
    json!({ "bones": bones, "weights": weights })
}
