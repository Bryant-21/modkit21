//! Editor panels. Panels draw window contents and edit the registry
//! through [`PanelCtx`]; anything the app owns (scene rebuild, file dialogs, attach, collision
//! dialog) goes out as an [`EditorAction`] the app applies after the frame.

pub mod animation_editor;
pub mod batch_ops;
pub mod collision_dialog;
pub mod collision_info;
pub mod command_palette;
pub mod controls_overlay;
pub mod file_browser;
pub mod help;
pub mod particle_builder;
pub mod particle_systems;
pub mod properties;
pub mod properties_header;
pub mod scene_tree;
pub mod settings;
pub mod skeleton_ops;
pub mod texture_editor;
pub mod toolbar;
pub mod toolbar_tbr;
pub mod validation;

use nif_core::model::{NifFile, NifValue};
use nif_core::operations::actions::{NifAction, SetFieldAction, SnapshotAction};

use crate::doc::undo::UndoManager;
use crate::selection::{CollisionShapeSelection, Selection};
use crate::session::EditorRegistry;

/// Requests for the app, applied in order after the panels drew.
#[derive(Debug, Clone, PartialEq)]
pub enum EditorAction {
    /// Select a block (or [`properties_header::HEADER_BLOCK_ID`]) and make its NIF active.
    Select { nif_id: String, block_id: i64 },
    SelectCollisionShape(CollisionShapeSelection),
    SelectConnectPoint { nif_id: String, block_id: usize, index: usize },
    ToggleVisibility { nif_id: String, block_id: usize },
    SaveSession(String),
    DetachNif(String),
    PickBashNif,
    /// Pick a NIF and attach it to `parent`'s connect point `cp`.
    PickAttachNif { parent: String, cp: String },
    AttachNifAuto(String),
    BashNifPath(String),
    OpenNif { path: String, read_only: bool },
    OpenCollisionDialog { node: usize, sources: Vec<usize> },
    PasteBranchIntoNew { nif_id: String, block_id: usize },
    EditAnimation { nif_id: String, block_id: usize },
    /// Pick a .dds for a texture slot, then [`texture_editor::set_texture_slot`].
    BrowseTexture { nif_id: String, set: usize, slot: usize },
    /// Pick a file for a path-like field (filters: [`properties::browse_filters`]).
    BrowseFieldPath { nif_id: String, block_id: usize, field: String },
    /// Live greyscale-to-palette preview on meshes using this shader.
    PaletteScale { nif_id: String, shader_block: usize, value: f32 },
    RebuildScene,
    PlaySoundCue(String),
    Toolbar(toolbar::ToolbarCommand),
    Status(String),
}

pub struct PanelCtx<'a> {
    pub registry: &'a mut EditorRegistry,
    pub undo: &'a mut UndoManager,
    pub selection: &'a Selection,
    pub actions: &'a mut Vec<EditorAction>,
}

impl PanelCtx<'_> {
    pub fn nif(&self, nif_id: &str) -> Option<&NifFile> {
        self.registry.get_session(nif_id).map(|s| &s.nif)
    }

    pub fn nif_mut(&mut self, nif_id: &str) -> Option<&mut NifFile> {
        self.registry.get_session_mut(nif_id).map(|s| &mut s.nif)
    }

    /// Records an already-applied action, marks the NIF dirty and asks for a scene rebuild.
    pub fn push_action(&mut self, nif_id: &str, action: Box<dyn NifAction>) {
        self.undo.push(self.registry, nif_id, action);
        self.actions.push(EditorAction::RebuildScene);
    }

    pub fn push_snapshot(&mut self, nif_id: &str, action: Option<SnapshotAction>) {
        if let Some(action) = action {
            self.push_action(nif_id, Box::new(action));
        }
    }

    /// Runs `op` on the NIF as one undoable snapshot; nothing is recorded when `changed` is false.
    pub fn run_snapshot<R>(&mut self, nif_id: &str, description: &str, op: impl FnOnce(&mut NifFile) -> R, changed: impl FnOnce(&R) -> bool) -> Option<R> {
        let nif = self.nif_mut(nif_id)?;
        let mut action = SnapshotAction::new(description);
        action.capture_before(nif);
        let result = op(nif);
        if changed(&result) {
            action.capture_after(nif);
            self.push_action(nif_id, Box::new(action));
        }
        Some(result)
    }

    /// Undoable discrete edit of one (possibly nested-path) field.
    pub fn set_field(&mut self, nif_id: &str, block_id: usize, name: &str, old: NifValue, new: NifValue) {
        if old == new {
            return;
        }
        let Some(nif) = self.nif_mut(nif_id) else { return };
        let mut action = SetFieldAction::new(block_id, name, old, new);
        action.execute(nif);
        self.push_action(nif_id, Box::new(action));
    }

    /// Live edit during a drag; the panel pushes the undo entry on release.
    pub fn set_field_live(&mut self, nif_id: &str, block_id: usize, name: &str, value: NifValue) {
        let Some(session) = self.registry.get_session_mut(nif_id) else { return };
        if let Some(block) = session.nif.blocks.get_mut(block_id) {
            block.set_field_path(name, value);
            session.dirty = true;
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use mesh_workspace::NifSession;
    use nif_core::model::NifFile;
    use renderer::SceneNode;

    use super::*;

    pub struct Harness {
        pub registry: EditorRegistry,
        pub undo: UndoManager,
        pub selection: Selection,
        pub actions: Vec<EditorAction>,
    }

    impl Harness {
        pub fn new(nif: NifFile) -> Self {
            let mut registry = EditorRegistry::default();
            registry.add_session(NifSession::new("main", nif, "C:/x/main.nif", SceneNode::new("root", None, "main")));
            Self { registry, undo: UndoManager::default(), selection: Selection::default(), actions: Vec::new() }
        }

        pub fn ctx(&mut self) -> PanelCtx<'_> {
            PanelCtx { registry: &mut self.registry, undo: &mut self.undo, selection: &self.selection, actions: &mut self.actions }
        }

        pub fn nif(&self) -> &NifFile {
            &self.registry.get_session("main").unwrap().nif
        }
    }
}
