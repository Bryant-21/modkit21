use std::collections::HashMap;

use indexmap::IndexMap;
use nif_core::bone_edit::bone_classifier::{BoneCategory, BoneClassifier, IkChain};
use nif_core::bone_edit::ik_solver::{TwoBoneChain, solve_two_bone_ik, world_rot_delta_to_local};
use nif_core::bone_edit::pose::PoseDelta;
use nif_core::bone_edit::quat_util::{
    dot3, mat_to_quat, mat_vec, norm3, quat_conjugate, quat_multiply, quat_normalize,
    quat_to_matrix,
};
use nif_core::bone_edit::skeleton::SkeletonManager;
use nif_core::bone_edit::{Mat3, Quat, Vec3};

const UNDO_MAX: usize = 64;
const IDENTITY: Quat = [0.0, 0.0, 0.0, 1.0];

/// bone name -> (world rotation quat xyzw, world position), in skeleton order.
pub type WorldFrame = IndexMap<String, (Quat, Vec3)>;

pub struct PoseSession {
    pub skeleton: SkeletonManager,
    pub classifier: BoneClassifier,
    pub chains: HashMap<String, IkChain>,
    pub categories: IndexMap<String, BoneCategory>,
    pub pose: PoseDelta,
    baseline_world: Option<HashMap<String, (Mat3, Vec3)>>,
    /// Per-frame playback baseline; user deltas still compose on top.
    pub playback_pose: Option<WorldFrame>,
    /// Set by the playback controller: every mutation is a no-op while true.
    pub playback_active: bool,
    pub pole_targets: IndexMap<String, Vec3>,
    pole_targets_initialized: bool,
    undo_stack: Vec<PoseDelta>,
    redo_stack: Vec<PoseDelta>,
    in_drag: bool,
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn div(a: Vec3, d: f64) -> Vec3 {
    [a[0] / d, a[1] / d, a[2] / d]
}

fn transpose(m: &Mat3) -> Mat3 {
    [0, 1, 2].map(|r| [0, 1, 2].map(|c| m[c][r]))
}

impl PoseSession {
    pub fn new(skeleton: SkeletonManager) -> Self {
        Self::with_classifier(skeleton, BoneClassifier::new())
    }

    pub fn with_classifier(skeleton: SkeletonManager, classifier: BoneClassifier) -> Self {
        let chains = classifier.detect_chains(&skeleton.bone_names, &skeleton.parent_indices);
        let categories = classifier
            .classify_all(&skeleton.bone_names, Some(&chains))
            .into_iter()
            .collect();
        Self {
            skeleton,
            classifier,
            chains,
            categories,
            pose: PoseDelta::default(),
            baseline_world: None,
            playback_pose: None,
            playback_active: false,
            pole_targets: IndexMap::new(),
            pole_targets_initialized: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            in_drag: false,
        }
    }

    pub fn category(&self, bone: &str) -> BoneCategory {
        self.categories
            .get(bone)
            .copied()
            .unwrap_or(BoneCategory::LimbSegment)
    }

    pub fn set_category_override(&mut self, bone: &str, category: BoneCategory) {
        self.classifier.set_override(bone, category);
        let names = &self.skeleton.bone_names;
        self.chains = self
            .classifier
            .detect_chains(names, &self.skeleton.parent_indices);
        self.categories = self
            .classifier
            .classify_all(names, Some(&self.chains))
            .into_iter()
            .collect();
    }

    /// World-space baseline (e.g. animation frame 0); rotations are 3x3 matrices.
    pub fn set_baseline(
        &mut self,
        world_positions: &HashMap<String, Vec3>,
        world_rotations: &HashMap<String, Mat3>,
    ) {
        self.baseline_world = Some(
            self.skeleton
                .bone_names
                .iter()
                .filter_map(|name| {
                    Some((
                        name.clone(),
                        (*world_rotations.get(name)?, *world_positions.get(name)?),
                    ))
                })
                .collect(),
        );
    }

    pub fn clear_baseline(&mut self) {
        self.baseline_world = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn in_drag(&self) -> bool {
        self.in_drag
    }

    fn snapshot_for_undo(&mut self) {
        self.undo_stack.push(self.pose.clone());
        if self.undo_stack.len() > UNDO_MAX {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn push_undo(&mut self) {
        if self.in_drag || self.playback_active {
            return;
        }
        self.snapshot_for_undo();
    }

    /// One undo snapshot for the whole gizmo drag.
    pub fn begin_drag(&mut self) {
        if self.in_drag {
            return;
        }
        self.snapshot_for_undo();
        self.in_drag = true;
    }

    pub fn end_drag(&mut self) {
        if !self.in_drag {
            return;
        }
        self.in_drag = false;
        if self
            .undo_stack
            .last()
            .is_some_and(|last| last.equals(&self.pose, 1e-9))
        {
            self.undo_stack.pop();
        }
    }

    pub fn undo(&mut self) {
        if self.playback_active {
            return;
        }
        if let Some(prev) = self.undo_stack.pop() {
            self.redo_stack
                .push(std::mem::replace(&mut self.pose, prev));
        }
    }

    pub fn redo(&mut self) {
        if self.playback_active {
            return;
        }
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack
                .push(std::mem::replace(&mut self.pose, next));
        }
    }

    pub fn set_local_rotation(&mut self, bone: &str, local_quat: Quat) {
        if self.playback_active {
            return;
        }
        self.push_undo();
        self.pose.set_rotation(bone, local_quat);
    }

    pub fn set_local_translation(&mut self, bone: &str, local_vec: Vec3) {
        if self.playback_active {
            return;
        }
        self.push_undo();
        self.pose.set_translation(bone, local_vec);
    }

    pub fn reset_bone(&mut self, bone: &str) {
        if self.playback_active || self.pose.get_local_transform(bone).is_none() {
            return;
        }
        self.push_undo();
        self.pose.clear_bone(bone);
    }

    pub fn reset_all(&mut self) {
        if self.playback_active || self.pose.is_empty() {
            return;
        }
        self.push_undo();
        self.pose = PoseDelta::default();
    }

    pub fn drag_ik_tip(&mut self, tip: &str, target_world_pos: Vec3) {
        let Some(chain) = self.chains.get(tip).cloned() else {
            log::debug!("No IK chain for {tip} - falling back to direct translation");
            return;
        };
        let pole = self.pole_targets.get(&chain.mid).copied();
        self.solve_and_store(&chain, target_world_pos, pole);
    }

    pub fn drag_ik_pole(&mut self, mid: &str, pole_world_pos: Vec3) {
        let Some(chain) = self.chains.values().find(|c| c.mid == mid).cloned() else {
            return;
        };
        self.pole_targets.insert(mid.to_string(), pole_world_pos);
        let Some(&(_, tip_pos)) = self.get_world_pose().get(&chain.tip) else {
            return;
        };
        self.solve_and_store(&chain, tip_pos, Some(pole_world_pos));
    }

    /// mid bone -> world pole position; defaults are created lazily on first call.
    pub fn get_pole_targets(&mut self) -> IndexMap<String, Vec3> {
        if !self.pole_targets_initialized {
            self.initialize_pole_targets();
        }
        self.pole_targets.clone()
    }

    pub fn reset_pole_targets(&mut self) {
        self.pole_targets_initialized = false;
        self.pole_targets.clear();
        self.initialize_pole_targets();
    }

    fn initialize_pole_targets(&mut self) {
        let world = self.get_world_pose();
        let mut chains: Vec<&IkChain> = self.chains.values().collect();
        chains.sort_by_key(|c| self.skeleton.get_bone_index(&c.tip));
        let mut new_poles = Vec::new();
        for chain in chains {
            if self.pole_targets.contains_key(&chain.mid) {
                continue;
            }
            let (Some(root), Some(mid), Some(tip)) = (
                world.get(&chain.root),
                world.get(&chain.mid),
                world.get(&chain.tip),
            ) else {
                continue;
            };
            new_poles.push((
                chain.mid.clone(),
                default_pole_position(root.1, mid.1, tip.1),
            ));
        }
        self.pole_targets.extend(new_poles);
        self.pole_targets_initialized = true;
    }

    fn solve_and_store(&mut self, chain: &IkChain, target_world_pos: Vec3, pole: Option<Vec3>) {
        if self.playback_active {
            return;
        }
        let world = self.get_world_pose();
        let (Some(&(root_rot_q, root_pos)), Some(&(mid_rot_q, mid_pos)), Some(&(_, tip_pos))) = (
            world.get(&chain.root),
            world.get(&chain.mid),
            world.get(&chain.tip),
        ) else {
            return;
        };
        let pole = pole.unwrap_or(mid_pos);
        let l1 = norm3(sub(mid_pos, root_pos));
        let l2 = norm3(sub(tip_pos, mid_pos));
        if l1 < 1e-6 || l2 < 1e-6 {
            return;
        }
        // Local child directions come from the current pose: PA UpperArm's rest +X is ~1.2 deg off ForeArm1,
        // so assuming +X drifts the solve.
        let root_local_child_dir = div(
            mat_vec(
                &transpose(&quat_to_matrix(root_rot_q)),
                sub(mid_pos, root_pos),
            ),
            l1,
        );
        let mid_local_child_dir = div(
            mat_vec(
                &transpose(&quat_to_matrix(mid_rot_q)),
                sub(tip_pos, mid_pos),
            ),
            l2,
        );
        let (new_root_world, new_mid_local) = solve_two_bone_ik(
            &TwoBoneChain {
                root_world_pos: root_pos,
                mid_world_pos: mid_pos,
                tip_world_pos: tip_pos,
                root_to_mid_length: l1,
                mid_to_tip_length: l2,
                root_world_rot: root_rot_q,
                mid_world_rot: mid_rot_q,
                root_local_child_dir: Some(root_local_child_dir),
                mid_local_child_dir: Some(mid_local_child_dir),
            },
            target_world_pos,
            pole,
        );
        let root_parent_world = self.parent_world_rot(&chain.root, &world);
        let local_root_delta =
            world_rot_delta_to_local(new_root_world, root_rot_q, root_parent_world);

        // FRAGILE: compose_rotation and get_local both pre-multiply, so delta = new * old^-1 with old read BEFORE the
        // compose yields exactly new_mid_local. Reordering either breaks IK drags silently.
        let Some(mid_idx) = self.skeleton.get_bone_index(&chain.mid) else {
            return;
        };
        let (old_mid_local_rot, _) =
            self.get_local(&chain.mid, mid_idx, self.baseline_world.as_ref());
        let local_mid_delta = quat_normalize(quat_multiply(
            new_mid_local,
            quat_conjugate(old_mid_local_rot),
        ));

        self.push_undo();
        self.compose_rotation(&chain.root, local_root_delta);
        self.compose_rotation(&chain.mid, local_mid_delta);
    }

    fn compose_rotation(&mut self, bone: &str, delta_q: Quat) {
        let composed = match self.pose.rotations.get(bone) {
            Some(existing) => quat_normalize(quat_multiply(delta_q, *existing)),
            None => delta_q,
        };
        self.pose.set_rotation(bone, composed);
    }

    pub fn parent_world_rot(&self, bone: &str, world: &WorldFrame) -> Quat {
        self.skeleton
            .get_bone_index(bone)
            .and_then(|i| usize::try_from(self.skeleton.parent_indices[i]).ok())
            .and_then(|p| self.skeleton.bone_names.get(p))
            .and_then(|name| world.get(name))
            .map_or(IDENTITY, |(q, _)| *q)
    }

    /// Baseline (playback frame, animation frame 0 or bind pose) composed with the pose deltas.
    pub fn get_world_pose(&self) -> WorldFrame {
        match &self.playback_pose {
            Some(playback) => {
                let baseline: HashMap<String, (Mat3, Vec3)> = playback
                    .iter()
                    .map(|(name, (q, pos))| (name.clone(), (quat_to_matrix(*q), *pos)))
                    .collect();
                self.compose_world_pose(Some(&baseline))
            }
            None => self.compose_world_pose(self.baseline_world.as_ref()),
        }
    }

    fn compose_world_pose(&self, baseline: Option<&HashMap<String, (Mat3, Vec3)>>) -> WorldFrame {
        let n = self.skeleton.bone_count();
        let mut world: Vec<(Quat, Vec3)> = Vec::with_capacity(n);
        for (i, name) in self.skeleton.bone_names.iter().enumerate() {
            let (local_rot, local_pos) = self.get_local(name, i, baseline);
            let parent = usize::try_from(self.skeleton.parent_indices[i])
                .ok()
                .filter(|&p| p < i);
            world.push(match parent {
                Some(p) => {
                    let (p_rot, p_pos) = world[p];
                    (
                        quat_normalize(quat_multiply(p_rot, local_rot)),
                        add(mat_vec(&quat_to_matrix(p_rot), local_pos), p_pos),
                    )
                }
                None => (local_rot, local_pos),
            });
        }
        self.skeleton
            .bone_names
            .iter()
            .cloned()
            .zip(world)
            .collect()
    }

    fn get_local(
        &self,
        name: &str,
        idx: usize,
        baseline: Option<&HashMap<String, (Mat3, Vec3)>>,
    ) -> (Quat, Vec3) {
        let (mut rot, mut pos) = match baseline {
            Some(b) if b.contains_key(name) => self.baseline_local(b, name, idx),
            _ => (
                self.skeleton.ref_rotations[idx],
                self.skeleton.ref_translations[idx],
            ),
        };
        if let Some(delta) = self.pose.rotations.get(name) {
            rot = quat_normalize(quat_multiply(*delta, rot));
        }
        if let Some(delta) = self.pose.translations.get(name) {
            pos = add(pos, *delta);
        }
        (rot, pos)
    }

    fn baseline_local(
        &self,
        baseline: &HashMap<String, (Mat3, Vec3)>,
        name: &str,
        idx: usize,
    ) -> (Quat, Vec3) {
        let (bone_mat, bone_pos) = &baseline[name];
        let bone_q = mat_to_quat(bone_mat);
        let parent = usize::try_from(self.skeleton.parent_indices[idx])
            .ok()
            .filter(|&p| p < self.skeleton.bone_count())
            .and_then(|p| baseline.get(&self.skeleton.bone_names[p]));
        let Some((parent_mat, parent_pos)) = parent else {
            return (bone_q, *bone_pos);
        };
        let parent_q = mat_to_quat(parent_mat);
        (
            quat_normalize(quat_multiply(quat_conjugate(parent_q), bone_q)),
            mat_vec(&transpose(parent_mat), sub(*bone_pos, *parent_pos)),
        )
    }
}

/// Pole on the far side of the current bend, ~0.75 limb lengths out so it is visible.
pub fn default_pole_position(root_pos: Vec3, mid_pos: Vec3, tip_pos: Vec3) -> Vec3 {
    let d_vec = sub(tip_pos, root_pos);
    let d_len = norm3(d_vec);
    let limb_len = norm3(sub(mid_pos, root_pos)) + norm3(sub(tip_pos, mid_pos));
    let offset_dist = (limb_len * 0.75).max(5.0);
    if d_len < 1e-6 {
        return add(mid_pos, [0.0, 0.0, offset_dist]);
    }
    let forward = div(d_vec, d_len);
    let mr = sub(mid_pos, root_pos);
    let mut perp = sub(mr, scale(forward, dot3(mr, forward)));
    let mut perp_len = norm3(perp);
    if perp_len < 1e-4 {
        let mut up = [0.0, 0.0, 1.0];
        if dot3(up, forward).abs() > 0.99 {
            up = [0.0, 1.0, 0.0];
        }
        perp = sub(up, scale(forward, dot3(up, forward)));
        perp_len = norm3(perp);
        if perp_len == 0.0 {
            perp_len = 1.0;
        }
    }
    add(mid_pos, scale(div(perp, perp_len), offset_dist))
}
