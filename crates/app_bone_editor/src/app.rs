use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use glam::{Mat4, Vec3};
use mesh_workspace::skeleton::{ScopeCamera, load_sighted_pose};
use mesh_workspace::skinned::{SkinnedDraw, SkinnedHandle};
use mesh_workspace::texture_dirs::asset_context;
use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use nif_core::bone_edit::bone_classifier::BoneClassifier;
use nif_core::bone_edit::quat_util::quat_to_matrix;
use nif_core::bone_edit::skeleton::SkeletonManager;
use nif_core::model::NifFile;
use nif_core::schema::SCHEMA;
use renderer::skinned::{SkinnedMesh, attach_nif_bind_worlds, compute_bone_matrices};
use renderer::{Gpu, SceneNode, TextureCache, load_nif_to_scene, update_world_transforms};

use crate::playback::{PlaybackController, load_playback_frames};
use crate::pose_session::PoseSession;
use crate::viewport_interact::{ViewportInteract, bone_matrix};

pub struct BoneEditorApp {
    pub camera: ScopeCamera,
    pub status_text: String,
    pub settings: Option<ToolkitSettings>,
    pub resource_dir: PathBuf,
    pub skeleton_nif_path: Option<PathBuf>,
    pub classifier_hidden: BTreeSet<String>,
    pub session: Option<PoseSession>,
    pub interact: ViewportInteract,
    pub playback: PlaybackController,
    pub skinned: SkinnedHandle,
    pub pending_weapon: Option<SceneNode>,
    pub has_weapon: bool,
    pub textures: TextureCache,
}

impl Default for BoneEditorApp {
    fn default() -> Self {
        Self {
            camera: ScopeCamera::default(),
            status_text: "Load a skeleton HKX to begin".into(),
            settings: None,
            resource_dir: AppPaths::discover().app_root().join("resource"),
            skeleton_nif_path: None,
            classifier_hidden: BTreeSet::new(),
            session: None,
            interact: ViewportInteract::default(),
            playback: PlaybackController::default(),
            skinned: SkinnedHandle::default(),
            pending_weapon: None,
            has_weapon: false,
            textures: TextureCache::default(),
        }
    }
}

/// One mesh per skinned BSTriShape: PA parts carry different inverse binds for the same bone name per shape,
/// so merging would misplace later shapes.
fn skinned_shapes(gpu: &Gpu, nif: &NifFile) -> Vec<SkinnedMesh> {
    nif.blocks
        .iter()
        .filter(|b| SCHEMA.is_subtype_of(&b.type_name, "BSTriShape"))
        .filter(|b| {
            ["Skin Instance", "Skin"]
                .iter()
                .filter_map(|field| b.get_field(field))
                .any(|skin| nif_core::operations::access::ref_id(skin) >= 0)
        })
        .filter_map(|b| SkinnedMesh::from_nif_shape(gpu, nif, b))
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl BoneEditorApp {
    pub fn skeleton(&self) -> Option<&SkeletonManager> {
        self.session.as_ref().map(|s| &s.skeleton)
    }

    pub fn mesh_count(&self) -> usize {
        self.skinned.borrow().meshes.len()
    }

    /// HKX skeleton plus `skeleton.nif` bones (next to the HKX unless given).
    pub fn load_skeleton(&mut self, hkx: &Path, nif: Option<&Path>) -> anyhow::Result<()> {
        let mut skeleton =
            SkeletonManager::from_hkx_bytes(&std::fs::read(hkx)?).map_err(anyhow::Error::msg)?;
        let nif = nif
            .map(Path::to_path_buf)
            .or_else(|| hkx.parent().map(|p| p.join("skeleton.nif")))
            .filter(|p| p.exists());
        if let Some(nif) = &nif {
            skeleton
                .augment_from_nif_path(nif)
                .map_err(anyhow::Error::msg)?;
        }
        self.skeleton_nif_path = nif;
        let classifier = BoneClassifier::new();
        self.classifier_hidden = classifier.hidden_bones(&skeleton.bone_names);
        let mut session = PoseSession::with_classifier(skeleton, classifier);
        // Frames sampled for the old skeleton's bones no longer apply.
        self.playback.clear();
        self.playback.sync(&mut session);
        log::info!("Skeleton loaded: {} bones", session.skeleton.bone_count());
        self.session = Some(session);
        self.frame_camera_on_skeleton();
        self.update_camera_bone_pos();
        Ok(())
    }

    fn set_meshes(&mut self, mut meshes: Vec<SkinnedMesh>) -> anyhow::Result<()> {
        if !meshes.is_empty()
            && let Some(nif) = &self.skeleton_nif_path
        {
            attach_nif_bind_worlds(nif, &mut meshes)?;
        }
        self.skinned.borrow_mut().meshes = meshes
            .into_iter()
            .map(|mesh| SkinnedDraw {
                mesh,
                bone_matrices: Vec::new(),
            })
            .collect();
        Ok(())
    }

    pub fn load_mesh(&mut self, gpu: &Gpu, path: &Path) -> anyhow::Result<()> {
        let nif = NifFile::load(path)?;
        self.set_meshes(skinned_shapes(gpu, &nif))
    }

    pub fn load_composite_body(
        &mut self,
        gpu: &Gpu,
        hkx: &Path,
        skeleton_nif: Option<&Path>,
        body_nifs: &[PathBuf],
    ) -> anyhow::Result<()> {
        self.load_skeleton(hkx, skeleton_nif)?;
        self.skinned.borrow_mut().meshes.clear();
        let mut meshes = Vec::new();
        let mut loaded_nifs = 0;
        for path in body_nifs {
            match NifFile::load(path) {
                Ok(nif) => {
                    let shapes = skinned_shapes(gpu, &nif);
                    loaded_nifs += usize::from(!shapes.is_empty());
                    meshes.extend(shapes);
                }
                Err(err) => log::warn!("Failed to load {}: {err}", file_name(path)),
            }
        }
        if meshes.is_empty() {
            self.status_text = "No body parts could be loaded".into();
            return Ok(());
        }
        let shapes = meshes.len();
        self.set_meshes(meshes)?;
        self.status_text = format!("Body: {loaded_nifs} NIFs, {shapes} shapes");
        self.frame_camera_on_skeleton();
        self.update_camera_bone_pos();
        Ok(())
    }

    pub fn load_weapon(&mut self, gpu: &Gpu, path: &Path) -> anyhow::Result<()> {
        let mods = AppPaths::discover().app_root().join("mods");
        let assets = asset_context(self.settings.as_ref(), "fo4", Some(path), Some(&mods));
        let mut root = load_nif_to_scene(gpu, &mut self.textures, path, &assets)?;
        self.apply_weapon_bone_transform(&mut root);
        self.pending_weapon = Some(root);
        self.has_weapon = true;
        Ok(())
    }

    /// Frame 0 becomes the baseline; the whole clip is sampled for playback when possible.
    pub fn load_reference_pose(&mut self, hkx: &Path) -> anyhow::Result<()> {
        let pose = load_sighted_pose(hkx, &self.resource_dir.join("skeleton.xml"))?;
        let Some(session) = self.session.as_mut() else {
            return Ok(());
        };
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
        session.set_baseline(&positions, &rotations);
        match load_playback_frames(hkx, &session.skeleton) {
            Ok(Some((frames, fps))) => {
                log::info!(
                    "Playback frames loaded: {} frames @ {fps:.1}fps",
                    frames.len()
                );
                self.playback.set_frames(frames, fps);
            }
            Ok(None) => self.playback.clear(),
            Err(err) => {
                log::warn!(
                    "Playback frame sampling failed for {}: {err:#}",
                    hkx.display()
                );
                self.playback.clear();
            }
        }
        self.playback.sync(session);
        self.update_camera_bone_pos();
        Ok(())
    }

    /// The weapon follows the Weapon bone (RArm_Hand without one) of the live pose.
    pub fn apply_weapon_bone_transform(&self, root: &mut SceneNode) {
        let Some(session) = &self.session else {
            return;
        };
        let world = session.get_world_pose();
        let Some(&(rot, pos)) = world.get("Weapon").or_else(|| world.get("RArm_Hand")) else {
            return;
        };
        root.transform = bone_matrix(rot, pos);
        update_world_transforms(root, Mat4::IDENTITY);
    }

    pub fn frame_camera_on_skeleton(&mut self) {
        let Some(skeleton) = self.skeleton() else {
            return;
        };
        let positions: Vec<[f64; 3]> = skeleton
            .world_transforms()
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        if positions.is_empty() {
            return;
        }
        let n = positions.len() as f64;
        let axis = |i: usize| positions.iter().map(move |p| p[i]);
        let center = [0, 1, 2].map(|i| axis(i).sum::<f64>() / n);
        let spread = [0, 1, 2]
            .map(|i| axis(i).fold(f64::MIN, f64::max) - axis(i).fold(f64::MAX, f64::min))
            .into_iter()
            .fold(f64::MIN, f64::max);
        let center = Vec3::new(center[0] as f32, center[1] as f32, center[2] as f32);
        self.camera
            .orbit
            .frame_on_bounds(center, (spread * 0.5) as f32);
    }

    pub fn update_camera_bone_pos(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        if let Some((_, p)) = session.get_world_pose().get("Camera") {
            self.camera.camera_bone_pos = Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
        }
    }

    pub fn update_body_pose(&self) {
        let Some(session) = &self.session else {
            return;
        };
        let mut handle = self.skinned.borrow_mut();
        if handle.meshes.is_empty() {
            return;
        }
        let world = session.get_world_pose();
        let positions: HashMap<String, [f64; 3]> =
            world.iter().map(|(n, (_, p))| (n.clone(), *p)).collect();
        let rotations: HashMap<String, [[f64; 3]; 3]> = world
            .iter()
            .map(|(n, (q, _))| (n.clone(), quat_to_matrix(*q)))
            .collect();
        for draw in &mut handle.meshes {
            draw.bone_matrices = compute_bone_matrices(
                &session.skeleton,
                &draw.mesh,
                None,
                Some(&positions),
                Some(&rotations),
            );
        }
    }
}
