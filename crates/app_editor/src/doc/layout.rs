use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};

pub const SCENE_TREE: &str = "Scene Tree##nif";
pub const FILE_BROWSER: &str = "File Browser##nif";
pub const PROPERTIES: &str = "Properties##nif";
pub const TEXTURE_EDITOR: &str = "Texture Set Editor##nif";
pub const ANIMATION_EDITOR: &str = "Animation Editor##nif";
pub const PARTICLE_SYSTEMS: &str = "Particle Systems##nif";
pub const SKELETON_OPS: &str = "Skeleton Tools##nif";
pub const VALIDATION: &str = "Validation##nif";
pub const BATCH_OPERATIONS: &str = "Batch Operations##nif";
pub const VIEWPORT: &str = "Viewport##nif";
pub const HELP: &str = "Help##nif";

pub fn dock_windows() -> Vec<DockWindow> {
    let win = |label: &str, slot, visible_by_default| DockWindow { label: label.into(), slot, visible_by_default };
    vec![
        win(SCENE_TREE, DockSlot::Left, true),
        win(FILE_BROWSER, DockSlot::Left, true),
        win(PROPERTIES, DockSlot::LeftBottom, true),
        win(TEXTURE_EDITOR, DockSlot::LeftBottom, true),
        win(ANIMATION_EDITOR, DockSlot::Right, true),
        win(PARTICLE_SYSTEMS, DockSlot::Right, true),
        win(SKELETON_OPS, DockSlot::Bottom, true),
        win(VALIDATION, DockSlot::Bottom, true),
        win(BATCH_OPERATIONS, DockSlot::Bottom, true),
        win(VIEWPORT, DockSlot::Main, true),
        win(HELP, DockSlot::Right, false),
    ]
}

pub fn settings_defaults() -> Map<String, Value> {
    let Value::Object(map) = json!({
        "nav_style": "3dsmax",
        "fov": 45.0,
        "bg_color": [0.18, 0.18, 0.20],
        "grid_visible": true,
        "panel_visibility": {"animation": true, "validation": false, "skeleton_ops": false},
    }) else {
        unreachable!()
    };
    map
}
