//! Selection is the authoring panel's capsule index.
use glam::{Mat4, Vec2, Vec3, Vec4};
use ui_kit::dear_app::imgui::{Key, Ui};
use ui_kit::gizmo::{GizmoInput, GizmoManager, GizmoOutput};

use crate::app::ClothMakerApp;
use crate::scene::CapsuleData;

pub use dear_imguizmo::Operation;

const PICK_RADIUS_PX: f32 = 12.0;

pub struct CapsuleGizmo {
    pub gizmo: GizmoManager,
    was_using: bool,
}

impl Default for CapsuleGizmo {
    fn default() -> Self {
        Self {
            gizmo: GizmoManager::default(),
            was_using: false,
        }
    }
}

/// Local X along the capsule axis, origin at its midpoint.
pub fn build_target_matrix(cap: &CapsuleData) -> Mat4 {
    let (start, end) = (Vec3::from(cap.start).as_dvec3(), Vec3::from(cap.end).as_dvec3());
    let mid = (start + end) * 0.5;
    let axis = end - start;
    let len = axis.length();
    let x = if len < 1e-6 { glam::DVec3::X } else { axis / len };
    let up = if x.z.abs() < 0.9 { glam::DVec3::Z } else { glam::DVec3::Y };
    let y = up.cross(x);
    let y = if y.length() < 1e-6 { glam::DVec3::Y } else { y.normalize() };
    let z = x.cross(y);
    glam::DMat4::from_cols(x.extend(0.0), y.extend(0.0), z.extend(0.0), mid.extend(1.0)).as_mat4()
}

/// New endpoints keep the capsule's length about the matrix origin along its local X.
pub fn endpoints_from_matrix(cap: &CapsuleData, m: Mat4) -> Option<([f32; 3], [f32; 3])> {
    let half = 0.5 * (Vec3::from(cap.end) - Vec3::from(cap.start)).length();
    let axis = m.x_axis.truncate();
    if half < 1e-6 || axis.length() < 1e-6 {
        return None;
    }
    let (mid, axis) = (m.w_axis.truncate(), axis.normalize());
    Some(((mid - axis * half).to_array(), (mid + axis * half).to_array()))
}

/// `None` behind the camera.
pub fn project(p: [f32; 3], view_proj: Mat4, size: [f32; 2]) -> Option<Vec2> {
    let c = view_proj * Vec4::new(p[0], p[1], p[2], 1.0);
    (c.w > 0.0).then(|| Vec2::new((c.x / c.w * 0.5 + 0.5) * size[0], (1.0 - (c.y / c.w * 0.5 + 0.5)) * size[1]))
}

pub fn point_segment_distance_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 < 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// The capsule whose projected segment is nearest the mouse, within 12 px.
pub fn pick_capsule(capsules: &[CapsuleData], view_proj: Mat4, size: [f32; 2], mouse: Vec2) -> Option<usize> {
    let mut best = (None, PICK_RADIUS_PX);
    for (i, cap) in capsules.iter().enumerate() {
        let (Some(s), Some(e)) = (project(cap.start, view_proj, size), project(cap.end, view_proj, size)) else {
            continue;
        };
        let d = point_segment_distance_2d(mouse, s, e);
        if d < best.1 {
            best = (Some(i), d);
        }
    }
    best.0
}

impl CapsuleGizmo {
    pub fn selected(app: &ClothMakerApp) -> Option<usize> {
        let idx = app.authoring.capsule_idx;
        (idx < app.scene.capsules.len()).then_some(idx)
    }

    pub fn is_using(&self) -> bool {
        self.was_using
    }

    /// W translate, E rotate (with a selection), Esc hides.
    pub fn handle_hotkeys(&mut self, ui: &Ui, app: &ClothMakerApp) {
        if ui.io().want_text_input() {
            return;
        }
        if ui.is_key_pressed_with_repeat(Key::W, false) {
            if Self::selected(app).is_some() {
                self.gizmo.set_operation(Operation::TRANSLATE);
            }
        } else if ui.is_key_pressed_with_repeat(Key::E, false) {
            if Self::selected(app).is_some() {
                self.gizmo.set_operation(Operation::ROTATE);
            }
        } else if ui.is_key_pressed_with_repeat(Key::Escape, false) {
            self.gizmo.deactivate_manipulate();
        }
    }

    pub fn draw(&mut self, ui: &Ui, app: &mut ClothMakerApp, mut input: GizmoInput) -> GizmoOutput {
        let Some(idx) = Self::selected(app).filter(|_| app.scene.show_capsules) else {
            self.was_using = false;
            return GizmoOutput::default();
        };
        if !self.gizmo.manipulate_active {
            return GizmoOutput::default();
        }
        input.selected_world = Some(build_target_matrix(&app.scene.capsules[idx]));
        let out = self.gizmo.draw(ui, &input);
        if out.using && !self.was_using {
            app.push_undo("Transform capsule");
        }
        self.was_using = out.using;
        if let Some(m) = out.manipulated {
            apply_matrix(app, idx, m);
        }
        out
    }

    pub fn pick(&mut self, app: &mut ClothMakerApp, view_proj: Mat4, size: [f32; 2], mouse: Vec2) -> bool {
        if app.scene.capsules.is_empty() || !app.scene.show_capsules {
            return false;
        }
        let Some(i) = pick_capsule(&app.scene.capsules, view_proj, size, mouse) else {
            return false;
        };
        app.authoring.capsule_idx = i;
        app.authoring.capsule_tool_active = false;
        self.gizmo.manipulate_active = true;
        true
    }
}

pub fn apply_matrix(app: &mut ClothMakerApp, idx: usize, m: Mat4) {
    let Some(cap) = app.scene.capsules.get(idx).cloned() else { return };
    let Some((s, e)) = endpoints_from_matrix(&cap, m) else { return };
    let (ls, le) = app.scene.world_segment_to_bone_local(&cap.bone_name, s, e);
    let four = |p: [f64; 3]| [p[0] as f32, p[1] as f32, p[2] as f32, 0.0];
    let blob = app.scene.blob.clone().unwrap_or_default();
    let result = havok::api::cloth_set_capsule_endpoints(&blob, cap.collidable_index, four(ls), four(le), app.scene.selected_sim_cloth_idx)
        .map_err(anyhow::Error::from)
        .and_then(|b| app.scene.refresh_from_blob(b));
    if let Err(err) = result {
        log::error!("Gizmo: failed to write capsule endpoints: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_round_trips_endpoints() {
        let cap = CapsuleData { start: [1.0, 2.0, 3.0], end: [4.0, 6.0, 3.0], radius: 1.0, bone_name: "b".into(), collidable_index: 0 };
        let m = build_target_matrix(&cap);
        let (s, e) = endpoints_from_matrix(&cap, m).unwrap();
        for k in 0..3 {
            assert!((s[k] - cap.start[k]).abs() < 1e-5 && (e[k] - cap.end[k]).abs() < 1e-5);
        }
        assert!((m.x_axis.truncate() - Vec3::new(0.6, 0.8, 0.0)).length() < 1e-6);
    }

    #[test]
    fn pick_takes_nearest_within_radius() {
        let cap = |x: f32| CapsuleData { start: [x, 0.0, -1.0], end: [x, 0.0, 1.0], radius: 1.0, bone_name: String::new(), collidable_index: 0 };
        let caps = [cap(-0.5), cap(0.5)];
        // Orthographic view from -Y: screen x = world x, screen up = world z.
        let vp = Mat4::from_cols(Vec4::X, Vec4::new(0.0, 0.0, 0.1, 0.0), Vec4::Y, Vec4::W);
        assert_eq!(pick_capsule(&caps, vp, [200.0, 200.0], Vec2::new(152.0, 100.0)), Some(1));
        assert_eq!(pick_capsule(&caps, vp, [200.0, 200.0], Vec2::new(100.0, 100.0)), None);
    }
}
