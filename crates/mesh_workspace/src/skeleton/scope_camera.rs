//! `scope_camera.py`: orbit inspection, or the view from the skeleton's Camera bone down the aim axis.
use glam::Vec3;
use renderer::OrbitCamera;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraMode {
    Orbit,
    ScopeView,
}

#[derive(Debug, Clone)]
pub struct ScopeCamera {
    pub orbit: OrbitCamera,
    pub mode: CameraMode,
    pub camera_bone_pos: Vec3,
    pub aim_direction: Vec3,
    pub offset: Vec3,
    /// FO4 first-person base FOV (65-105).
    pub fov_deg: f32,
    /// Scope zoom: higher narrows the FOV.
    pub fov_mult: f32,
    pub near: f32,
    pub far: f32,
}

pub const DEFAULT_FOV_DEG: f32 = 75.0;

impl Default for ScopeCamera {
    fn default() -> Self {
        Self {
            orbit: OrbitCamera::default(),
            mode: CameraMode::Orbit,
            camera_bone_pos: Vec3::new(0.0, 0.0, 120.48),
            aim_direction: Vec3::Y,
            offset: Vec3::ZERO,
            fov_deg: DEFAULT_FOV_DEG,
            fov_mult: 1.0,
            near: 0.1,
            far: 10000.0,
        }
    }
}

impl ScopeCamera {
    pub fn eye_position(&self) -> Vec3 {
        match self.mode {
            CameraMode::Orbit => self.orbit.eye_position(),
            CameraMode::ScopeView => self.camera_bone_pos + self.offset,
        }
    }

    /// The camera the renderer draws with. Scope view is an orbit camera one unit behind its target
    /// along the aim axis, which gives `lookAt(eye, eye + aim, +Z)` and its perspective.
    pub fn render_camera(&self) -> OrbitCamera {
        if self.mode == CameraMode::Orbit {
            return self.orbit.clone();
        }
        let aim = self.aim_direction.normalize_or(Vec3::Y);
        let mut cam = self.orbit.clone();
        cam.target = self.eye_position() + aim;
        cam.distance = 1.0;
        cam.azimuth = (-aim.y).atan2(-aim.x).to_degrees();
        cam.elevation = (-aim.z).asin().to_degrees();
        cam.fov = self.fov_deg / self.fov_mult;
        cam.near = self.near;
        cam.far = self.far;
        cam
    }

    pub fn set_from_skeleton(&mut self, camera_pos: Vec3, aim_direction: Vec3) {
        self.camera_bone_pos = camera_pos;
        self.aim_direction = aim_direction;
    }

    pub fn reset_offsets(&mut self) {
        self.offset = Vec3::ZERO;
        self.fov_deg = DEFAULT_FOV_DEG;
        self.fov_mult = 1.0;
    }
}
