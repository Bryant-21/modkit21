//! Shared base of the mesh workspaces (`ui/mesh_workspace`, `ui/editor/nif_session.py`, `texture_dirs.py`).
pub mod brush;
pub mod camera;
pub mod lines;
pub mod nif_session;
pub mod scene_settings;
pub mod skeleton;
pub mod skinned;
pub mod texture_dirs;
pub mod texture_loader;
pub mod undo;
pub mod viewport;

pub use brush::BrushState;
pub use nif_session::{AttachmentNode, NifRegistry, NifSession};
pub use scene_settings::SceneSettings;
pub use undo::UndoStack;
pub use viewport::MeshViewport;
