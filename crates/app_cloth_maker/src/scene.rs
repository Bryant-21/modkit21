use std::collections::{BTreeMap, HashMap};

use glam::{DMat3, DMat4, DVec3, DVec4};
use havok::geometry::weight_transfer::KdTree;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::{array, field, ref_id, rotation_rows, vec3_lenient};
use nif_core::schema::SCHEMA;
use serde_json::Value;

/// Bone name -> world (translation, rotation), float32.
pub type BoneTransforms = HashMap<String, ([f32; 3], [[f32; 3]; 3])>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParticleData {
    pub positions: Vec<[f32; 3]>,
    pub masses: Vec<f32>,
    pub inv_masses: Vec<f32>,
    pub radii: Vec<f32>,
    pub is_fixed: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstraintLink {
    pub particle_a: i64,
    pub particle_b: i64,
    /// "standard", "stretch", "bend", "localrange" or "unknown".
    pub constraint_type: &'static str,
    pub stiffness: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapsuleData {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub radius: f32,
    pub bone_name: String,
    /// Index in the sim cloth's `perInstanceCollidables`, which the native capsule edits take.
    pub collidable_index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SphereData {
    pub center: [f32; 3],
    pub radius: f32,
    pub bone_name: String,
}

/// (a, b, c, d, stiffness): a-b the shared edge, c and d the tips of the two triangles.
pub type BendQuad = (usize, usize, usize, usize, f32);

pub struct ClothScene {
    pub nif_path: String,
    pub blob: Option<Vec<u8>>,
    pub cloth_json: Option<Value>,
    pub particle_data: Option<ParticleData>,
    pub constraint_links: Vec<ConstraintLink>,
    pub capsules: Vec<CapsuleData>,
    pub spheres: Vec<SphereData>,
    pub bend_quads: Vec<BendQuad>,
    pub bone_world_transforms: BoneTransforms,
    /// Havok -> NIF Z offset (0 once the mesh is moved to world space).
    pub z_offset: f64,
    pub show_particles: bool,
    pub show_constraints: bool,
    pub show_capsules: bool,
    pub show_pins: bool,
    pub data_version: u64,
    pub particle_to_vertex: Option<Vec<usize>>,
    /// -1 = not cloth.
    pub vertex_to_particle: Option<Vec<i64>>,
    pub selected_sim_cloth_idx: usize,
}

impl Default for ClothScene {
    fn default() -> Self {
        Self {
            nif_path: String::new(),
            blob: None,
            cloth_json: None,
            particle_data: None,
            constraint_links: Vec::new(),
            capsules: Vec::new(),
            spheres: Vec::new(),
            bend_quads: Vec::new(),
            bone_world_transforms: HashMap::new(),
            z_offset: 0.0,
            show_particles: true,
            show_constraints: true,
            show_capsules: true,
            show_pins: true,
            data_version: 0,
            particle_to_vertex: None,
            vertex_to_particle: None,
            selected_sim_cloth_idx: 0,
        }
    }
}

fn f(v: &Value, default: f64) -> f64 {
    v.as_f64().unwrap_or(default)
}

fn vec3_json(v: &Value) -> [f32; 3] {
    let a = v.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let at = |i: usize| a.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
    [at(0), at(1), at(2)]
}

fn dvec(v: [f32; 3]) -> DVec3 {
    DVec3::new(v[0].into(), v[1].into(), v[2].into())
}

fn to_f32(v: DVec3) -> [f32; 3] {
    [v.x as f32, v.y as f32, v.z as f32]
}

fn dmat(m: [[f32; 3]; 3]) -> DMat3 {
    DMat3::from_cols_array_2d(&m.map(|c| c.map(f64::from)))
}

impl ClothScene {
    pub fn loaded(&self) -> bool {
        self.blob.is_some() && self.cloth_json.is_some()
    }

    pub fn nif_loaded(&self) -> bool {
        !self.nif_path.is_empty()
    }

    pub fn active_sim_cloth(&self) -> Option<&Value> {
        self.cloth_json.as_ref()?["sim_cloths"]
            .as_array()?
            .get(self.selected_sim_cloth_idx)
    }

    /// A NIF without `BSClothExtraData` keeps only its path and bones.
    pub fn load_from_nif(&mut self, nif_path: &str) {
        let bytes = std::fs::read(nif_path).unwrap_or_else(|err| {
            log::warn!("Failed to read {nif_path}: {err}");
            Vec::new()
        });
        self.load_from_bytes(nif_path, &bytes);
    }

    /// `nif_path` is only the label.
    pub fn load_from_bytes(&mut self, nif_path: &str, bytes: &[u8]) {
        self.nif_path = nif_path.to_owned();
        self.selected_sim_cloth_idx = 0;
        (self.blob, self.cloth_json) = match load_cloth(bytes) {
            Ok(Some((blob, json))) => (Some(blob), Some(json)),
            Ok(None) => {
                log::warn!("HKX loaded but no sim cloths in {nif_path}");
                (None, None)
            }
            Err(err) => {
                log::info!("No cloth data in {nif_path} — loaded as bare NIF ({err})");
                (None, None)
            }
        };
        let nif = NifFile::from_bytes(bytes, Some(nif_path.into()));
        self.bone_world_transforms = match &nif {
            Ok(nif) => nif_bone_world_transforms(nif),
            Err(err) => {
                log::warn!("Failed to load bone transforms from {nif_path}: {err}");
                HashMap::new()
            }
        };
        if self.cloth_json.is_some() {
            self.z_offset = nif
                .as_ref()
                .map_or(0.0, |nif| compute_z_offset(nif, &self.bone_world_transforms));
            self.extract_overlay_data();
        } else {
            self.clear_cloth();
        }
    }

    pub fn clear_cloth(&mut self) {
        self.blob = None;
        self.cloth_json = None;
        self.z_offset = 0.0;
        self.particle_data = None;
        self.particle_to_vertex = None;
        self.vertex_to_particle = None;
        self.constraint_links.clear();
        self.bend_quads.clear();
        self.capsules.clear();
        self.spheres.clear();
        self.data_version += 1;
    }

    /// Nearest-particle maps both ways; vertices farther than 2.5x the mean particle spacing stay -1.
    pub fn build_particle_to_vertex_mapping(&mut self, mesh_vertices: &[[f32; 3]]) {
        let Some(pd) = self.particle_data.as_ref().filter(|_| !mesh_vertices.is_empty()) else {
            self.particle_to_vertex = None;
            self.vertex_to_particle = None;
            return;
        };
        let particles = &pd.positions;
        let mesh_tree = KdTree::build(mesh_vertices);
        self.particle_to_vertex = Some(
            particles
                .iter()
                .map(|p| mesh_tree.nearest(*p).unwrap_or(0))
                .collect(),
        );
        let particle_tree = KdTree::build(particles);
        let nearest: Vec<(usize, f32)> = mesh_vertices
            .iter()
            .map(|v| {
                let i = particle_tree.nearest(*v).unwrap_or(0);
                (i, dist(*v, particles[i]))
            })
            .collect();
        let threshold = if particles.len() > 1 {
            let spacing: f64 = particles
                .iter()
                .map(|p| {
                    particle_tree
                        .k_nearest(*p, 2)
                        .into_iter()
                        .map(|i| dist(*p, particles[i]))
                        .fold(0.0f32, f32::max) as f64
                })
                .sum::<f64>()
                / particles.len() as f64;
            (spacing * 2.5) as f32
        } else {
            nearest.iter().map(|(_, d)| *d).fold(0.0f32, f32::max) + 1.0
        };
        let v2p: Vec<i64> = nearest
            .iter()
            .map(|&(i, d)| if d > threshold { -1 } else { i as i64 })
            .collect();
        log::info!(
            "Built vertex→particle mapping: {}/{} mesh verts mapped to {} particles",
            v2p.iter().filter(|&&p| p >= 0).count(),
            mesh_vertices.len(),
            particles.len()
        );
        self.vertex_to_particle = Some(v2p);
    }

    pub fn extract_overlay_data(&mut self) {
        let Some(scd) = self.active_sim_cloth().cloned() else {
            return;
        };
        self.particle_data = extract_particles(&scd, self.z_offset);
        self.constraint_links.clear();
        self.bend_quads.clear();
        for cs in scd["constraint_sets"].as_array().into_iter().flatten() {
            let kind = classify_constraint(cs["class_name"].as_str().unwrap_or(""));
            self.constraint_links.extend(links_from_constraint_json(cs, kind));
            if kind == "bend" {
                self.bend_quads.extend(bend_quads_from_json(cs));
            }
        }
        self.capsules.clear();
        self.spheres.clear();
        // shortcut: the inspect JSON skips collidables without a shape, which would skew this index; none seen in game data.
        for (i, col) in scd["collidables"].as_array().into_iter().flatten().enumerate() {
            extract_collidable(
                i,
                col,
                &mut self.capsules,
                &mut self.spheres,
                &self.bone_world_transforms,
                self.z_offset,
            );
        }
        self.data_version += 1;
    }

    /// The inverse of the capsule extraction: undoes the Z offset and the collidable bone's world transform.
    pub fn world_segment_to_bone_local(
        &self,
        collidable_bone_name: &str,
        start_world: [f32; 3],
        end_world: [f32; 3],
    ) -> ([f64; 3], [f64; 3]) {
        let lift = DVec3::new(0.0, 0.0, self.z_offset);
        let (s, e) = (dvec(start_world) + lift, dvec(end_world) + lift);
        let Some(bone) = resolve_collidable_bone(
            collidable_bone_name,
            self.bone_world_transforms.keys().map(String::as_str),
        ) else {
            return (s.to_array(), e.to_array());
        };
        let (t, r) = self.bone_world_transforms[&bone];
        let inv = dmat(r).transpose();
        let t = dvec(t);
        ((inv * (s - t)).to_array(), (inv * (e - t)).to_array())
    }

    pub fn rest_particle_positions(&self) -> Option<Vec<[f32; 3]>> {
        extract_particles(self.active_sim_cloth()?, self.z_offset).map(|p| p.positions)
    }

    pub fn refresh_from_blob(&mut self, new_blob: Vec<u8>) -> anyhow::Result<()> {
        let json = havok::api::cloth_inspect_full_json(&new_blob)?;
        self.cloth_json = Some(serde_json::from_str(&json)?);
        self.blob = Some(new_blob);
        self.extract_overlay_data();
        Ok(())
    }
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// `Some` when the NIF has a cloth blob with at least one sim cloth.
fn load_cloth(bytes: &[u8]) -> anyhow::Result<Option<(Vec<u8>, Value)>> {
    let blob = nif_core::cloth::extract_cloth_blob(bytes)?;
    let json: Value = serde_json::from_str(&havok::api::cloth_inspect_full_json(&blob)?)?;
    let has_sim = json["sim_cloths"].as_array().is_some_and(|a| !a.is_empty());
    Ok(has_sim.then_some((blob, json)))
}

fn node_name(nif: &NifFile, id: usize) -> Option<String> {
    match nif.blocks.get(id)?.get_field("Name") {
        Some(NifValue::String(name)) if !name.is_empty() => Some(name.clone()),
        _ => None,
    }
}

pub fn nif_bone_world_transforms(nif: &NifFile) -> BoneTransforms {
    let mut bones: BTreeMap<usize, (String, DVec3, DMat3)> = BTreeMap::new();
    let mut parent: HashMap<usize, usize> = HashMap::new();
    for (i, block) in nif.blocks.iter().enumerate() {
        if block.type_name != "NiNode" {
            continue;
        }
        let Some(name) = node_name(nif, i) else {
            continue;
        };
        let t = DVec3::from(vec3_lenient(block.get_field("Translation")));
        let r = DMat3::from_cols_array_2d(&rotation_rows(block.get_field("Rotation")));
        bones.insert(i, (name, t, r));
        for child in array(block.get_field("Children")) {
            if let Ok(id) = usize::try_from(ref_id(child)) {
                parent.insert(id, i);
            }
        }
    }
    let mut cache: HashMap<usize, (DVec3, DMat3)> = HashMap::new();
    fn world(
        id: usize,
        bones: &BTreeMap<usize, (String, DVec3, DMat3)>,
        parent: &HashMap<usize, usize>,
        cache: &mut HashMap<usize, (DVec3, DMat3)>,
    ) -> (DVec3, DMat3) {
        if let Some(w) = cache.get(&id) {
            return *w;
        }
        let w = match bones.get(&id) {
            None => (DVec3::ZERO, DMat3::IDENTITY),
            Some((_, t, r)) => match parent.get(&id).filter(|p| bones.contains_key(p)) {
                None => (*t, *r),
                Some(&p) => {
                    let (pt, pr) = world(p, bones, parent, cache);
                    (pr * *t + pt, pr * *r)
                }
            },
        };
        cache.insert(id, w);
        w
    }
    bones
        .iter()
        .map(|(&id, (name, _, _))| {
            let (t, r) = world(id, &bones, &parent, &mut cache);
            let r = r.to_cols_array_2d().map(|c| c.map(|v| v as f32));
            (name.clone(), (to_f32(t), r))
        })
        .collect()
}

/// Median over skinned bones of (bone world Z - bone origin Z in skin space).
pub fn compute_z_offset(nif: &NifFile, bones: &BoneTransforms) -> f64 {
    let mut inv_binds: HashMap<String, DMat4> = HashMap::new();
    for block in &nif.blocks {
        if !SCHEMA.is_subtype_of(&block.type_name, "BSTriShape") {
            continue;
        }
        let Some(skin) = block
            .get_field("Skin")
            .and_then(|v| usize::try_from(ref_id(v)).ok())
        else {
            continue;
        };
        let Some(skin_inst) = nif
            .blocks
            .get(skin)
            .filter(|b| b.type_name == "BSSkin::Instance")
        else {
            continue;
        };
        let Some(data) = skin_inst
            .get_field("Data")
            .and_then(|v| usize::try_from(ref_id(v)).ok())
            .and_then(|d| nif.blocks.get(d))
        else {
            continue;
        };
        let infos = array(data.get_field("Bone List"));
        for (bi, bone_ref) in array(skin_inst.get_field("Bones")).iter().enumerate() {
            let Ok(bone) = usize::try_from(ref_id(bone_ref)) else {
                continue;
            };
            let Some(name) = node_name(nif, bone) else {
                continue;
            };
            if inv_binds.contains_key(&name) {
                continue;
            }
            let Some(info) = infos.get(bi) else {
                continue;
            };
            let r = DMat3::from_cols_array_2d(&rotation_rows(field(info, "Rotation")));
            let t = DVec3::from(vec3_lenient(field(info, "Translation")));
            let m = DMat4::from_cols(
                r.x_axis.extend(0.0),
                r.y_axis.extend(0.0),
                r.z_axis.extend(0.0),
                DVec4::new(t.x, t.y, t.z, 1.0),
            );
            inv_binds.insert(name, m);
        }
    }
    if inv_binds.is_empty() || bones.is_empty() {
        return 0.0;
    }
    let mut offsets: Vec<f64> = inv_binds
        .iter()
        .filter_map(|(name, inv_bind)| {
            let (t, _) = bones.get(name)?;
            Some(f64::from(t[2]) - inv_bind.inverse().w_axis.z)
        })
        .collect();
    if offsets.is_empty() {
        return 0.0;
    }
    offsets.sort_by(f64::total_cmp);
    let n = offsets.len();
    if n % 2 == 1 {
        offsets[n / 2]
    } else {
        (offsets[n / 2 - 1] + offsets[n / 2]) / 2.0
    }
}

/// `Collidable_LLeg_Thigh001` -> NIF bone: exact (with `_skin` first), case-insensitive, then the shortest
/// name containing the core.
pub fn resolve_collidable_bone<'a>(
    collidable_name: &str,
    nif_bone_names: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let core = collidable_name
        .strip_prefix("Collidable_")
        .unwrap_or(collidable_name);
    let core = core.trim_end_matches(|c: char| c.is_ascii_digit());
    let mut names: Vec<&str> = nif_bone_names.collect();
    names.sort_unstable();
    for suffix in ["_skin", ""] {
        let candidate = format!("{core}{suffix}");
        if names.contains(&candidate.as_str()) {
            return Some(candidate);
        }
    }
    let lower = core.to_lowercase();
    let skin = format!("{lower}_skin");
    if let Some(n) = names.iter().find(|n| {
        let l = n.to_lowercase();
        l == lower || l == skin
    }) {
        return Some((*n).to_owned());
    }
    // Equal-length ties break by sorted name, not hash-set order (random per run), so the pick is deterministic.
    names
        .iter()
        .rev()
        .filter(|n| n.to_lowercase().contains(&lower))
        .min_by_key(|n| n.len())
        .map(|n| (*n).to_owned())
}

pub fn classify_constraint(class_name: &str) -> &'static str {
    match class_name {
        "hclStandardLinkConstraintSet" => "standard",
        "hclStretchLinkConstraintSet" => "stretch",
        "hclBendStiffnessConstraintSet" => "bend",
        "hclLocalRangeConstraintSet" => "localrange",
        _ => "unknown",
    }
}

fn idx(entry: &Value, key: &str) -> i64 {
    entry[key].as_i64().unwrap_or(-1)
}

fn bend_quads_from_json(cs: &Value) -> Vec<BendQuad> {
    cs["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let [a, b, c, d] = ["particleA", "particleB", "particleC", "particleD"].map(|k| idx(e, k));
            let stiff = f(&e["bendStiffness"], 1.0).abs() as f32;
            (a >= 0 && b >= 0 && c >= 0 && d >= 0)
                .then(|| (a as usize, b as usize, c as usize, d as usize, stiff))
        })
        .collect()
}

fn links_from_constraint_json(cs: &Value, kind: &'static str) -> Vec<ConstraintLink> {
    let mut links = Vec::new();
    let link = |a, b, stiffness| ConstraintLink {
        particle_a: a,
        particle_b: b,
        constraint_type: kind,
        stiffness,
    };
    for e in cs["links"].as_array().into_iter().flatten() {
        let (a, b) = (idx(e, "particleA"), idx(e, "particleB"));
        if kind == "bend" {
            let (c, d) = (idx(e, "particleC"), idx(e, "particleD"));
            let stiff = f(&e["bendStiffness"], 1.0).abs() as f32;
            if a >= 0 && b >= 0 {
                links.push(link(a, b, stiff));
            }
            if c >= 0 && d >= 0 {
                links.push(link(c, d, stiff));
            }
        } else if a >= 0 && b >= 0 {
            links.push(link(a, b, f(&e["stiffness"], 1.0) as f32));
        }
    }
    links
}

fn extract_particles(scd: &Value, z_offset: f64) -> Option<ParticleData> {
    let particles = scd["particles"].as_array().filter(|p| !p.is_empty())?;
    let fixed: std::collections::HashSet<i64> = scd["fixed_particle_indices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    let mut pd = ParticleData::default();
    for (i, p) in particles.iter().enumerate() {
        let mut pos = p["position"]
            .as_array()
            .filter(|a| a.len() >= 3)
            .map_or([0.0; 3], |_| vec3_json(&p["position"]));
        pos[2] -= z_offset as f32;
        pd.positions.push(pos);
        pd.masses.push(f(&p["mass"], 0.0) as f32);
        pd.inv_masses.push(f(&p["inv_mass"], -1.0) as f32);
        pd.radii.push(f(&p["radius"], 0.0) as f32);
        pd.is_fixed.push(fixed.contains(&(i as i64)));
    }
    Some(pd)
}

fn bone_transform(
    bone_name: &str,
    bones: &BoneTransforms,
) -> Option<(DVec3, DMat3)> {
    let bone = resolve_collidable_bone(bone_name, bones.keys().map(String::as_str))?;
    let (t, r) = bones[&bone];
    Some((dvec(t), dmat(r)))
}

fn extract_collidable(
    collidable_index: usize,
    col: &Value,
    capsules: &mut Vec<CapsuleData>,
    spheres: &mut Vec<SphereData>,
    bones: &BoneTransforms,
    z_offset: f64,
) {
    let bone_name = col["name"].as_str().unwrap_or("").to_owned();
    let transform = |p: [f32; 3]| -> [f32; 3] {
        let mut out = match bone_transform(&bone_name, bones) {
            Some((t, r)) => to_f32(r * dvec(p) + t),
            None => {
                log::debug!("No NIF bone found for collidable {bone_name:?}");
                p
            }
        };
        out[2] -= z_offset as f32;
        out
    };
    match col["shape_class"].as_str().unwrap_or("") {
        "hclCapsuleShape" => capsules.push(CapsuleData {
            start: transform(vec3_json(&col["start"])),
            end: transform(vec3_json(&col["end"])),
            radius: f(&col["radius"], 1.0) as f32,
            bone_name,
            collidable_index,
        }),
        "hclSphereShape" => spheres.push(SphereData {
            center: transform(vec3_json(&col["center"])),
            radius: f(&col["radius"], 1.0) as f32,
            bone_name,
        }),
        _ => {}
    }
}
