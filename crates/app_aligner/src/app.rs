use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use glam::{DMat3, Mat3, Mat4, Vec3};
use mesh_workspace::lines::LinesHandle;
use mesh_workspace::skeleton::display::BoneMarker;
use mesh_workspace::skeleton::nif_bones::{SkeletonBones, bones_from_pose, load_skeleton_bones};
use mesh_workspace::skeleton::pose::{SkeletonXml, parse_skeleton_xml};
use mesh_workspace::skeleton::{ScopeCamera, SkeletonDisplay, WorldPose, load_sighted_pose};
use mesh_workspace::skinned::{SkinnedDraw, SkinnedHandle};
use mesh_workspace::texture_dirs::asset_context;
use mesh_workspace::{AttachmentNode, NifRegistry, NifSession};
use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use nif_core::bone_edit::skeleton::SkeletonManager;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::array;
use nif_core::skinning::reference_body::{extract_skin_data_from_nif_path, merge_skin_data};
use renderer::overlay::connect_point::compute_cp_world_transform;
use renderer::skinned::{SkinnedMesh, attach_nif_bind_worlds, compute_bone_matrices};
use renderer::{Gpu, SceneNode, TextureCache, load_nif_to_scene, update_world_transforms};

const BONE_COLOR: [f32; 4] = [0.8, 0.8, 0.2, 1.0];
const CAMERA_COLOR: [f32; 4] = [0.2, 0.8, 1.0, 1.0];
const WEAPON_COLOR: [f32; 4] = [1.0, 0.4, 0.2, 1.0];
/// Upper body and weapon chain only: the first-person legs are vestigial and misplaced.
const KEY_BONES: [&str; 19] = [
    "COM",
    "Spine1",
    "Spine2",
    "Chest",
    "RArm_Collarbone",
    "RArm_UpperArm",
    "RArm_ForeArm1",
    "RArm_ForeArm2",
    "RArm_ForeArm3",
    "RArm_Hand",
    "LArm_Collarbone",
    "LArm_UpperArm",
    "LArm_ForeArm1",
    "LArm_ForeArm2",
    "LArm_ForeArm3",
    "LArm_Hand",
    "Weapon",
    "WeaponLeft",
    "Camera",
];
pub const OUTPUT_BONES: [&str; 20] = [
    "Root",
    "COM",
    "Pelvis",
    "Spine1",
    "Spine2",
    "Chest",
    "RArm_Collarbone",
    "RArm_UpperArm",
    "RArm_ForeArm1",
    "RArm_ForeArm2",
    "RArm_ForeArm3",
    "RArm_Hand",
    "Weapon",
    "WeaponBolt",
    "WeaponOptics1",
    "Camera",
    "Camera Control",
    "LArm_Hand",
    "Head",
    "Neck",
];

pub struct AlignerApp {
    pub camera: ScopeCamera,
    pub registry: NifRegistry,
    pub status_text: String,
    pub settings: Option<ToolkitSettings>,
    /// Camera/Weapon bones: from the skeleton NIF at start, then from the sighted pose.
    pub skeleton_data: Option<SkeletonBones>,
    pub skeleton_xml: Option<SkeletonXml>,
    pub world_pose: Option<WorldPose>,
    pub skeleton_display: SkeletonDisplay,
    pub skeleton: Option<SkeletonManager>,
    pub body_meshes: usize,
    pub skeleton_lines: Option<LinesHandle>,
    pub skinned: Option<SkinnedHandle>,
    pub scene: Option<SceneNode>,
    pub scene_dirty: bool,
    pub textures: TextureCache,
    pub resource_dir: PathBuf,
}

impl Default for AlignerApp {
    fn default() -> Self {
        Self {
            camera: ScopeCamera::default(),
            registry: NifRegistry::default(),
            status_text: "Load a weapon NIF to begin".into(),
            settings: None,
            skeleton_data: None,
            skeleton_xml: None,
            world_pose: None,
            skeleton_display: SkeletonDisplay::default(),
            skeleton: None,
            body_meshes: 0,
            skeleton_lines: None,
            skinned: None,
            scene: None,
            scene_dirty: false,
            textures: TextureCache::default(),
            resource_dir: AppPaths::discover().resource_dir(),
        }
    }
}

pub fn weapon_transform(bones: Option<&SkeletonBones>) -> Mat4 {
    let Some(b) = bones else {
        return Mat4::IDENTITY;
    };
    let rot = b.weapon_rot.map_or(Mat3::IDENTITY, |r| r.as_mat3());
    Mat4::from_cols(
        rot.x_axis.extend(0.0),
        rot.y_axis.extend(0.0),
        rot.z_axis.extend(0.0),
        b.weapon_pos.as_vec3().extend(1.0),
    )
}

fn name_of(value: Option<&NifValue>) -> String {
    match value {
        Some(NifValue::String(s) | NifValue::Char(s)) => s.clone(),
        Some(NifValue::Array(chars)) => chars
            .iter()
            .filter_map(|c| match c {
                NifValue::String(s) | NifValue::Char(s) => Some(s.as_str()),
                _ => None,
            })
            .collect(),
        _ => String::new(),
    }
}

pub fn connect_point_names(nif: &NifFile) -> Vec<String> {
    let mut names = Vec::new();
    for block in nif
        .blocks
        .iter()
        .filter(|b| b.type_name == "BSConnectPoint::Parents")
    {
        for cp in array(block.get_field("Connect Points")) {
            if let NifValue::Struct(fields) = cp {
                let name = name_of(fields.get("Name"));
                if !name.is_empty() {
                    names.push(name);
                }
            }
        }
    }
    names
}

/// The child connect point matching a parent `P-` name; it contributes an identity offset.
pub fn find_child_connect_point(nif: &NifFile, cp_name: &str) -> Option<Mat4> {
    let target = cp_name.replace("C-", "").replace("c-", "");
    let wanted = [
        cp_name.to_owned(),
        target.clone(),
        format!("C-{target}"),
        format!("c-{target}"),
    ];
    nif.blocks
        .iter()
        .filter(|b| b.type_name == "BSConnectPoint::Children")
        .find_map(|block| {
            let names: Vec<String> = match block.get_field("Point Name") {
                Some(NifValue::Array(items)) => items.iter().map(|v| name_of(Some(v))).collect(),
                other => vec![name_of(other)],
            };
            names
                .iter()
                .any(|n| wanted.contains(n))
                .then_some(Mat4::IDENTITY)
        })
}

/// World transform of a parent connect point; identity when the weapon has none of that name.
pub fn cp_world_transform(nif: &NifFile, cp_name: &str) -> Mat4 {
    match compute_cp_world_transform(nif, cp_name) {
        Some((pos, rows)) => {
            let rot = DMat3::from_cols_array_2d(&rows).transpose().as_mat3();
            Mat4::from_cols(
                rot.x_axis.extend(0.0),
                rot.y_axis.extend(0.0),
                rot.z_axis.extend(0.0),
                Vec3::new(pos[0] as f32, pos[1] as f32, pos[2] as f32).extend(1.0),
            )
        }
        None => {
            log::warn!("CP '{cp_name}' not found, using identity");
            Mat4::IDENTITY
        }
    }
}

/// Mean of the node bound centres, radius reaching the farthest sphere.
pub fn aggregate_bounds(node: &SceneNode) -> (Vec3, f32) {
    fn collect(n: &SceneNode, out: &mut Vec<(Vec3, f32)>) {
        if n.bound_radius > 0.0 {
            out.push((n.bound_center, n.bound_radius));
        }
        for c in &n.children {
            collect(c, out);
        }
    }
    let mut spheres = Vec::new();
    collect(node, &mut spheres);
    if spheres.is_empty() {
        return (Vec3::ZERO, 0.0);
    }
    let avg = spheres.iter().map(|(c, _)| *c).sum::<Vec3>() / spheres.len() as f32;
    let radius = spheres
        .iter()
        .map(|(c, r)| (*c - avg).length() + r)
        .fold(f32::MIN, f32::max);
    (avg, radius)
}

pub fn yaml_text(camera: &ScopeCamera) -> String {
    format!(
        "ZoomDataCameraOffsetX: {:.4}\nZoomDataCameraOffsetY: {:.4}\nZoomDataCameraOffsetZ: {:.4}\nZoomDataFOVMult: {:.4}",
        camera.offset.x, camera.offset.y, camera.offset.z, camera.fov_mult
    )
}

/// XYZ Euler angles in degrees, as the output panel shows them for comparison with 3ds Max.
pub fn euler_xyz_degrees(r: &DMat3) -> [f64; 3] {
    let m = |i: usize, j: usize| r.row(i)[j];
    let sy = (m(0, 0).powi(2) + m(1, 0).powi(2)).sqrt();
    let (ex, ez) = if sy > 1e-6 {
        (m(2, 1).atan2(m(2, 2)), m(1, 0).atan2(m(0, 0)))
    } else {
        ((-m(1, 2)).atan2(m(1, 1)), 0.0)
    };
    [
        ex.to_degrees(),
        (-m(2, 0)).atan2(sy).to_degrees(),
        ez.to_degrees(),
    ]
}

pub fn key_bone_markers(skeleton: &SkeletonXml, pose: &WorldPose) -> Vec<BoneMarker> {
    let size = mesh_workspace::skeleton::display::MARKER_SIZE;
    let mut out = Vec::new();
    for (i, name) in skeleton.bone_names.iter().enumerate() {
        if !KEY_BONES.contains(&name.as_str()) {
            continue;
        }
        let Some(pos) = pose.position(name) else {
            continue;
        };
        let (color, scale) = match name.as_str() {
            "Camera" => (CAMERA_COLOR, 2.0),
            "Weapon" => (WEAPON_COLOR, 1.5),
            _ => (BONE_COLOR, 1.0),
        };
        let parent = skeleton
            .parent_indices
            .get(i)
            .and_then(|p| usize::try_from(*p).ok())
            .and_then(|p| skeleton.bone_names.get(p))
            .and_then(|p| pose.position(p));
        out.push(BoneMarker {
            name: name.clone(),
            position: pos.as_vec3(),
            parent: parent.map(|p| p.as_vec3()),
            color,
            size: size * scale,
        });
    }
    out
}

impl AlignerApp {
    pub fn skeleton_xml_path(&self) -> PathBuf {
        self.resource_dir.join("skeleton.xml")
    }

    /// `setup`: Camera/Weapon from the bundled skeleton NIF, defaults on failure.
    pub fn load_skeleton(&mut self) {
        match load_skeleton_bones(&self.resource_dir.join("skeleton.nif")) {
            Ok(bones) => {
                self.camera
                    .set_from_skeleton(bones.camera_pos.as_vec3(), bones.aim_direction.as_vec3());
                self.skeleton_data = Some(bones);
            }
            Err(err) => log::error!("Failed to load skeleton, using defaults: {err:#}"),
        }
    }

    pub fn load_sighted_animation(&mut self, hkx: &Path) -> anyhow::Result<()> {
        let pose = load_sighted_pose(hkx, &self.skeleton_xml_path())?;
        let bones = bones_from_pose(&pose);
        self.camera
            .set_from_skeleton(bones.camera_pos.as_vec3(), bones.aim_direction.as_vec3());
        self.skeleton_data = Some(bones);
        let skeleton = parse_skeleton_xml(&std::fs::read_to_string(self.skeleton_xml_path())?)?;
        if let Some(lines) = &self.skeleton_lines {
            let mut lines = lines.borrow_mut();
            self.skeleton_display
                .rebuild(&mut lines.batch, &key_bone_markers(&skeleton, &pose));
            if let Some(cam) = pose.position("Camera") {
                SkeletonDisplay::push_aim_line(&mut lines.batch, cam.as_vec3());
            }
        }
        let has_weapon = pose.position("Weapon").is_some();
        self.skeleton_xml = Some(skeleton);
        self.world_pose = Some(pose);
        if has_weapon && let Some(scene) = self.scene.as_mut() {
            scene.transform = weapon_transform(self.skeleton_data.as_ref());
            update_world_transforms(scene, Mat4::IDENTITY);
            self.scene_dirty = true;
            let (center, radius) = aggregate_bounds(scene);
            if radius > 0.0 {
                self.camera.orbit.frame_on_bounds(center, radius);
            }
        }
        self.status_text = format!("Animation: {}", file_name(hkx));
        Ok(())
    }

    fn assets(&self, nif: &Path) -> renderer::AssetContext {
        let mods = AppPaths::discover().app_root().join("mods");
        asset_context(self.settings.as_ref(), "fo4", Some(nif), Some(&mods))
    }

    pub fn load_weapon(&mut self, gpu: &Gpu, path: &Path) {
        if let Err(err) = self.try_load_weapon(gpu, path) {
            log::error!("Failed to load weapon: {err:#}");
            self.status_text = format!("Error: {err}");
        }
    }

    fn try_load_weapon(&mut self, gpu: &Gpu, path: &Path) -> anyhow::Result<()> {
        let assets = self.assets(path);
        let mut root = load_nif_to_scene(gpu, &mut self.textures, path, &assets)?;
        let nif = NifFile::load(path)?;
        if self.skeleton_data.is_some() {
            root.transform = weapon_transform(self.skeleton_data.as_ref());
            update_world_transforms(&mut root, Mat4::IDENTITY);
        }
        self.registry.clear();
        self.registry.add_session(NifSession::new(
            "main",
            nif,
            path.to_string_lossy(),
            root.clone(),
        ));
        self.registry.active_id = "main".into();
        let (center, radius) = aggregate_bounds(&root);
        if radius > 0.0 {
            self.camera.orbit.frame_on_bounds(center, radius);
        }
        self.scene = Some(root);
        self.scene_dirty = true;
        self.status_text = format!("Loaded: {}", file_name(path));
        Ok(())
    }

    /// Attaches the scope under the weapon at `connect_point`; returns the new session id.
    pub fn load_scope(&mut self, gpu: &Gpu, path: &Path, connect_point: &str) -> Option<String> {
        if self.registry.get_session("main").is_none() {
            log::error!("No weapon loaded");
            return None;
        }
        let nif_id = self.registry.next_child_id();
        let assets = self.assets(path);
        let loaded = load_nif_to_scene(gpu, &mut self.textures, path, &assets)
            .map_err(anyhow::Error::from)
            .and_then(|root| Ok((root, NifFile::load(path)?)));
        let (root, nif) = match loaded {
            Ok(v) => v,
            Err(err) => {
                log::error!("Failed to load scope NIF {}: {err:#}", path.display());
                return None;
            }
        };
        let child_cp = connect_point.replace("P-", "C-").replace("p-", "c-");
        let parent = self.registry.get_session("main").expect("checked above");
        let mut transform = cp_world_transform(&parent.nif, connect_point);
        if let Some(offset) = find_child_connect_point(&nif, &child_cp) {
            transform *= offset;
        }
        let mut node = SceneNode::new(format!("attach_{connect_point}"), None, "main");
        node.transform = transform;
        node.children.push(root.clone());
        let attachment = AttachmentNode {
            node: node.clone(),
            parent_nif_id: "main".into(),
            child_nif_id: nif_id.clone(),
            connect_point_name: connect_point.into(),
        };
        if let Some(scene) = self.scene.as_mut() {
            scene.children.push(node);
            update_world_transforms(scene, Mat4::IDENTITY);
            self.scene_dirty = true;
        }
        let mut session = NifSession::new(nif_id.clone(), nif, path.to_string_lossy(), root);
        session.parent_nif_id = Some("main".into());
        session.attachment_point = Some(connect_point.into());
        session.attachment_node = Some(attachment);
        self.registry.add_session(session);
        self.status_text = format!("Attached: {} at {connect_point}", file_name(path));
        Some(nif_id)
    }

    /// Removes an attached scope without moving the camera.
    pub fn detach_scope(&mut self, nif_id: &str) {
        let Some(session) = self.registry.remove_session(nif_id) else {
            return;
        };
        if let (Some(scene), Some(att)) = (self.scene.as_mut(), session.attachment_node) {
            scene.children.retain(|c| c.name != att.node.name);
            self.scene_dirty = true;
        }
    }

    /// Loads the HKX skeleton (plus NIF `_skin` bones) and merges the body parts into one skinned mesh.
    pub fn load_composite_body(
        &mut self,
        gpu: &Gpu,
        hkx: &Path,
        skeleton_nif: Option<&Path>,
        body_nifs: &[PathBuf],
    ) -> anyhow::Result<()> {
        let mut skeleton =
            SkeletonManager::from_hkx_bytes(&std::fs::read(hkx)?).map_err(anyhow::Error::msg)?;
        let skeleton_nif = skeleton_nif.filter(|p| p.exists());
        if let Some(nif) = skeleton_nif {
            let added = skeleton
                .augment_from_nif_path(nif)
                .map_err(anyhow::Error::msg)?;
            log::info!("Augmented with NIF skeleton: +{added} bones");
        }
        let parts: Vec<_> = body_nifs
            .iter()
            .filter_map(|p| {
                extract_skin_data_from_nif_path(p)
                    .map_err(|e| log::warn!("Failed to extract skin from {}: {e}", file_name(p)))
                    .ok()
            })
            .collect();
        self.skeleton = Some(skeleton);
        if parts.is_empty() {
            self.status_text = "No body parts could be loaded".into();
            return Ok(());
        }
        let merged = if parts.len() > 1 {
            merge_skin_data(&parts)
        } else {
            parts[0].clone()
        };
        let Some(mesh) = SkinnedMesh::from_skin_data(gpu, &merged, None) else {
            self.status_text = "Failed to build skinned mesh".into();
            return Ok(());
        };
        let mut meshes = vec![mesh];
        if let Some(nif) = skeleton_nif {
            attach_nif_bind_worlds(nif, &mut meshes).context("attaching NIF bind worlds")?;
        }
        if let Some(handle) = &self.skinned {
            handle.borrow_mut().meshes = meshes
                .into_iter()
                .map(|mesh| SkinnedDraw {
                    mesh,
                    bone_matrices: Vec::new(),
                })
                .collect();
        }
        self.body_meshes = 1;
        self.status_text = format!("Body: {} parts, {}v", parts.len(), merged.vertices.len());
        Ok(())
    }

    /// Bone palettes for the body in the current sighted pose (reference pose without one).
    pub fn update_body_pose(&self) {
        let (Some(handle), Some(skeleton)) = (&self.skinned, &self.skeleton) else {
            return;
        };
        let anim = self.world_pose.as_ref().map(|pose| {
            let positions: HashMap<String, [f64; 3]> = pose
                .bones
                .iter()
                .map(|(n, p, _)| (n.clone(), p.to_array()))
                .collect();
            let rotations: HashMap<String, [[f64; 3]; 3]> = pose
                .bones
                .iter()
                .map(|(n, _, r)| (n.clone(), [0, 1, 2].map(|i| r.row(i).to_array())))
                .collect();
            (positions, rotations)
        });
        for draw in &mut handle.borrow_mut().meshes {
            draw.bone_matrices = compute_bone_matrices(
                skeleton,
                &draw.mesh,
                None,
                anim.as_ref().map(|a| &a.0),
                anim.as_ref().map(|a| &a.1),
            );
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
