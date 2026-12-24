//! `ui/mesh_workspace/camera.py`.
use glam::Vec3;
use renderer::OrbitCamera;

/// Targets the box centre at 1.2x the box diagonal (at least 1).
pub fn frame_on_verts(camera: &mut OrbitCamera, verts: &[[f32; 3]]) {
    let Some(first) = verts.first() else { return };
    let (lo, hi) = verts
        .iter()
        .fold((Vec3::from(*first), Vec3::from(*first)), |(lo, hi), v| {
            (lo.min(Vec3::from(*v)), hi.max(Vec3::from(*v)))
        });
    camera.target = (lo + hi) / 2.0;
    camera.distance = ((hi - lo).length() * 1.2).max(1.0);
}
