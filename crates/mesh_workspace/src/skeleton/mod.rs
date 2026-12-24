//! Skeleton and scope pieces shared by aligner and bone_editor (`ui/aligner/{scope_camera,crosshair_overlay,
//! skeleton_display,skeleton_loader,animation_loader}.py`, the `SkeletonDisplay` half of
//! `ui/bone_editor/viewport_render.py`).
pub mod crosshair;
pub mod display;
pub mod nif_bones;
pub mod pose;
pub mod scope_camera;

pub use display::{BoneMarker, SkeletonDisplay};
pub use pose::{WorldPose, load_sighted_pose};
pub use scope_camera::{CameraMode, ScopeCamera};
