//! The YAML fit spec: alignment, named fit points, pivots and part-to-bone assignments. All
//! positions are Weapon space (`new` after the alignment is applied).

use std::collections::BTreeMap;
use std::path::Path;

use glam::{EulerRot, Mat3, Vec3};
use max_core::xform::Tm;
use serde::{Deserialize, Serialize};

use crate::parts::compose;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Align {
    pub translation: [f32; 3],
    /// Degrees; rotate about X, then Y, then Z.
    pub rotation_xyz_degrees: [f32; 3],
    pub scale: f32,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub note: String,
}

impl Default for Align {
    fn default() -> Self {
        Align { translation: [0.0; 3], rotation_xyz_degrees: [0.0; 3], scale: 1.0, confidence: 0.0, note: String::new() }
    }
}

impl Align {
    pub fn matrix(&self) -> Tm {
        let [x, y, z] = self.rotation_xyz_degrees.map(f32::to_radians);
        compose(Mat3::from_euler(EulerRot::ZYX, z, y, x), Vec3::from_array(self.translation), self.scale)
    }

    pub fn set_rotation(&mut self, rotation: Mat3) {
        let (z, y, x) = rotation.to_euler(EulerRot::ZYX);
        self.rotation_xyz_degrees = [x, y, z].map(|a| (a.to_degrees() * 100.0).round() / 100.0 + 0.0);
    }
}

/// A named position on the base weapon and where it lands on the new one. `None` means unknown,
/// and contributes no offset.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Measure {
    pub base: Option<[f32; 3]>,
    pub new: Option<[f32; 3]>,
    /// 0..1 from `propose`; 1 once a person has checked it.
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub source: String,
}

impl Measure {
    pub fn delta(&self) -> Option<Vec3> {
        Some(Vec3::from_array(self.new?) - Vec3::from_array(self.base?))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartBone {
    pub mesh: String,
    pub bone: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FitSpec {
    pub base_nif: String,
    pub new_nif: String,
    pub align: Align,
    #[serde(default)]
    pub points: BTreeMap<String, Measure>,
    /// Keyed by `Weapon*` bone name.
    #[serde(default)]
    pub pivots: BTreeMap<String, Measure>,
    #[serde(default)]
    pub parts: Vec<PartBone>,
}

impl FitSpec {
    pub fn load(path: &Path) -> Result<FitSpec, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_saphyr::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn to_yaml(&self) -> Result<String, String> {
        serde_saphyr::to_string(self).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::point;

    #[test]
    fn align_matrix_applies_scale_rotation_translation_and_round_trips_yaml() {
        let mut spec = FitSpec { align: Align { translation: [1.0, 0.0, 0.0], rotation_xyz_degrees: [0.0, 0.0, 90.0], scale: 2.0, ..Align::default() }, ..FitSpec::default() };
        spec.points.insert("muzzle".into(), Measure { base: Some([0.0, 1.0, 0.0]), new: None, confidence: 0.5, source: "guess".into() });
        let back: FitSpec = serde_saphyr::from_str(&spec.to_yaml().unwrap()).unwrap();
        let moved = point(Vec3::X, &back.align.matrix());
        assert!(moved.abs_diff_eq(Vec3::new(1.0, 2.0, 0.0), 1e-5), "{moved}");
        assert!(back.points["muzzle"].delta().is_none());
    }
}
