//! All mutations go through `PoseSession`.
use dear_imguizmo::Operation;
use glam::{Mat4, Vec3, Vec4};
use mesh_workspace::skeleton::display::POLE_HANDLE_PREFIX;
use nif_core::bone_edit::Quat;
use nif_core::bone_edit::bone_classifier::BoneCategory;
use nif_core::bone_edit::ik_solver::world_rot_delta_to_local;
use nif_core::bone_edit::quat_util::{
    mat_to_quat, mat_vec, quat_multiply, quat_normalize, quat_to_matrix,
};
use ui_kit::dear_app::imgui::{Key, MouseButton, Ui};
use ui_kit::gizmo::{GizmoInput, GizmoManager, GizmoOutput};

use crate::pose_session::PoseSession;

const PICK_RADIUS: f32 = 20.0;

/// Edge of the gizmo's `is_using` -> begin_drag / end_drag; runs every frame because ImGuizmo reports using a
/// frame or more early.
#[derive(Default)]
pub struct DragEdge {
    was_using: bool,
}

impl DragEdge {
    pub fn update(&mut self, now_using: bool, session: &mut PoseSession) {
        if now_using && !self.was_using {
            session.begin_drag();
        } else if self.was_using && !now_using {
            session.end_drag();
        }
        self.was_using = now_using;
    }
}

pub struct ViewportInteract {
    pub gizmo: GizmoManager,
    pub selected_bone: Option<String>,
    pub gizmo_using: bool,
    drag: DragEdge,
    /// `(name, screen position, color)` of the drawn markers, for click picking.
    pub projected_labels: Vec<(String, [f32; 2], [f32; 4])>,
}

impl Default for ViewportInteract {
    fn default() -> Self {
        let mut gizmo = GizmoManager::default();
        gizmo.manipulate_active = false;
        Self {
            gizmo,
            selected_bone: None,
            gizmo_using: false,
            drag: DragEdge::default(),
            projected_labels: Vec::new(),
        }
    }
}

fn pole_mid_name(selected: &str) -> Option<&str> {
    selected.strip_prefix(POLE_HANDLE_PREFIX)
}

fn translation(pos: [f64; 3]) -> Mat4 {
    Mat4::from_translation(Vec3::new(pos[0] as f32, pos[1] as f32, pos[2] as f32))
}

pub fn bone_matrix(rot: Quat, pos: [f64; 3]) -> Mat4 {
    let r = quat_to_matrix(rot);
    let col = |c: usize| Vec4::new(r[0][c] as f32, r[1][c] as f32, r[2][c] as f32, 0.0);
    Mat4::from_cols(col(0), col(1), col(2), translation(pos).w_axis)
}

fn position(m: &Mat4) -> [f64; 3] {
    m.w_axis.truncate().as_dvec3().to_array()
}

fn extract_quat(m: &Mat4) -> Quat {
    mat_to_quat(&[0, 1, 2].map(|r| [0, 1, 2].map(|c| f64::from(m.col(c)[r]))))
}

impl ViewportInteract {
    pub fn select_bone(&mut self, bone: Option<String>, session: &PoseSession) {
        self.selected_bone = bone;
        let Some(bone) = self.selected_bone.as_deref() else {
            self.gizmo.deactivate_manipulate();
            return;
        };
        if bone.starts_with(POLE_HANDLE_PREFIX) {
            self.gizmo.set_operation(Operation::TRANSLATE);
            return;
        }
        self.gizmo
            .set_operation(if session.category(bone) == BoneCategory::LimbSegment {
                Operation::ROTATE
            } else {
                Operation::TRANSLATE
            });
    }

    pub fn set_translate_if_allowed(&mut self, session: &PoseSession) {
        let Some(bone) = self.selected_bone.as_deref() else {
            return;
        };
        if bone.starts_with(POLE_HANDLE_PREFIX)
            || session.category(bone) != BoneCategory::LimbSegment
        {
            self.gizmo.set_operation(Operation::TRANSLATE);
        }
    }

    /// Gizmo, click-pick and hotkeys, inert while playback runs; fills `input.selected_world` and returns the
    /// gizmo output (corner-cube orbit).
    pub fn handle_input(
        &mut self,
        ui: &Ui,
        session: &mut PoseSession,
        mut input: GizmoInput,
        window_hovered: bool,
    ) -> GizmoOutput {
        if session.playback_active {
            self.gizmo_using = false;
            return GizmoOutput::default();
        }
        if window_hovered && ui.is_mouse_clicked(MouseButton::Left) && !self.gizmo_using {
            self.pick_bone(ui.io().mouse_pos(), session);
        }
        let selected = if self.gizmo.manipulate_active {
            self.selected_bone_matrix(session)
        } else {
            None
        };
        input.selected_world = selected;
        let out = self.gizmo.draw(ui, &input);
        if let (Some(old), Some(new)) = (selected, out.manipulated) {
            self.apply_gizmo_result(session, &old, &new);
        }
        self.gizmo_using = out.using;
        self.drag.update(out.using, session);

        if window_hovered || ui.is_window_focused() {
            let ctrl = ui.io().key_ctrl();
            let pressed = |key| ui.is_key_pressed_with_repeat(key, false);
            if ctrl && pressed(Key::Z) {
                session.undo();
            } else if ctrl && pressed(Key::Y) {
                session.redo();
            } else if pressed(Key::W) {
                self.set_translate_if_allowed(session);
            } else if pressed(Key::E) {
                self.gizmo.set_operation(Operation::ROTATE);
            } else if pressed(Key::G) {
                if self.gizmo.manipulate_active {
                    self.gizmo.deactivate_manipulate();
                } else {
                    self.gizmo.set_operation(self.gizmo.operation);
                }
            } else if pressed(Key::Escape) {
                self.gizmo.deactivate_manipulate();
            }
        }
        out
    }

    fn pick_bone(&mut self, mouse: [f32; 2], session: &PoseSession) {
        let mut nearest = None;
        let mut nearest_dist = PICK_RADIUS;
        for (name, [sx, sy], _) in &self.projected_labels {
            let d = ((sx - mouse[0]).powi(2) + (sy - mouse[1]).powi(2)).sqrt();
            if d < nearest_dist {
                nearest_dist = d;
                nearest = Some(name.clone());
            }
        }
        if nearest.is_some() {
            self.select_bone(nearest, session);
        }
    }

    /// Pole handles and IK_POLE bones edit the pole target, so the gizmo sits on the pole.
    pub fn selected_bone_matrix(&self, session: &mut PoseSession) -> Option<Mat4> {
        let bone = self.selected_bone.as_deref()?;
        if let Some(mid) = pole_mid_name(bone) {
            return session.pole_targets.get(mid).map(|p| translation(*p));
        }
        if session.category(bone) == BoneCategory::IkPole
            && let Some(pos) = session.get_pole_targets().get(bone)
        {
            return Some(translation(*pos));
        }
        let (rot, pos) = *session.get_world_pose().get(bone)?;
        Some(bone_matrix(rot, pos))
    }

    pub fn apply_gizmo_result(&self, session: &mut PoseSession, old: &Mat4, new: &Mat4) {
        let Some(bone) = self.selected_bone.as_deref() else {
            return;
        };
        if let Some(mid) = pole_mid_name(bone) {
            session.drag_ik_pole(mid, position(new));
            return;
        }
        let category = session.category(bone);
        if self.gizmo.operation == Operation::TRANSLATE {
            let new_pos = position(new);
            match category {
                BoneCategory::IkTip => session.drag_ik_tip(bone, new_pos),
                BoneCategory::IkPole => session.drag_ik_pole(bone, new_pos),
                BoneCategory::Mount => {
                    let old_pos = position(old);
                    let world_delta = [0, 1, 2].map(|i| new_pos[i] - old_pos[i]);
                    let world = session.get_world_pose();
                    let parent = quat_to_matrix(session.parent_world_rot(bone, &world));
                    let transposed = [0, 1, 2].map(|r| [0, 1, 2].map(|c| parent[c][r]));
                    let local = mat_vec(&transposed, world_delta);
                    let existing = session
                        .pose
                        .translations
                        .get(bone)
                        .copied()
                        .unwrap_or_default();
                    session.set_local_translation(bone, [0, 1, 2].map(|i| existing[i] + local[i]));
                }
                // Limb segments never get the translate gizmo.
                BoneCategory::LimbSegment => {}
            }
        } else if self.gizmo.operation == Operation::ROTATE {
            let world = session.get_world_pose();
            let parent = session.parent_world_rot(bone, &world);
            let delta = world_rot_delta_to_local(extract_quat(new), extract_quat(old), parent);
            // Same pre-multiply cancellation as PoseSession::solve_and_store; keep the two in sync.
            let composed = match session.pose.rotations.get(bone) {
                Some(existing) => quat_normalize(quat_multiply(delta, *existing)),
                None => delta,
            };
            session.set_local_rotation(bone, composed);
        }
    }
}
