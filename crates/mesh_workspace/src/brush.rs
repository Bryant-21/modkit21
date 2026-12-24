//! `ui/mesh_workspace/brush.py`.
use glam::Vec3;

#[derive(Debug, Clone, PartialEq)]
pub struct BrushState {
    pub radius: f32,
    pub strength: f32,
    pub falloff: f32,
    /// Held while the mouse paints.
    pub active: bool,
    pub hit_point: Option<Vec3>,
    pub hit_normal: Option<Vec3>,
    pub hit_tri_idx: i64,
}

impl Default for BrushState {
    fn default() -> Self {
        Self {
            radius: 5.0,
            strength: 0.5,
            falloff: 0.5,
            active: false,
            hit_point: None,
            hit_normal: None,
            hit_tri_idx: -1,
        }
    }
}
