//! `ui/editor/nif_session.py`: one session per open NIF, and the registry of main + attached child NIFs.
use std::collections::{BTreeSet, HashMap};

use mk_core::game_profiles::GameProfile;
use nif_core::model::NifFile;
use renderer::SceneNode;

/// `extra` holds the app's per-NIF state kept beside the file (animation manager, particles).
pub struct NifSession<E = ()> {
    pub nif_id: String,
    pub nif: NifFile,
    pub file_path: String,
    pub scene_root: SceneNode,
    pub dirty: bool,
    pub parent_nif_id: Option<String>,
    pub attachment_point: Option<String>,
    pub attachment_node: Option<AttachmentNode>,
    pub hidden_block_ids: BTreeSet<u32>,
    pub game_profile: Option<&'static GameProfile>,
    /// Child game differs from its parent's; flagged, not blocked.
    pub cross_game_mismatch: bool,
    pub read_only: bool,
    pub extra: E,
}

impl<E: Default> NifSession<E> {
    pub fn new(
        nif_id: impl Into<String>,
        nif: NifFile,
        file_path: impl Into<String>,
        scene_root: SceneNode,
    ) -> Self {
        Self {
            nif_id: nif_id.into(),
            nif,
            file_path: file_path.into(),
            scene_root,
            dirty: false,
            parent_nif_id: None,
            attachment_point: None,
            attachment_node: None,
            hidden_block_ids: BTreeSet::new(),
            game_profile: None,
            cross_game_mismatch: false,
            read_only: false,
            extra: E::default(),
        }
    }
}

/// Synthetic node bridging a parent connect point to a child NIF subtree; never serialized, not drawn,
/// its transform applies to the children.
#[derive(Debug, Clone)]
pub struct AttachmentNode {
    pub node: SceneNode,
    pub parent_nif_id: String,
    pub child_nif_id: String,
    pub connect_point_name: String,
}

pub struct NifRegistry<E = ()> {
    sessions: HashMap<String, NifSession<E>>,
    /// Insertion order of `sessions` (dict order).
    order: Vec<String>,
    pub main_id: String,
    pub active_id: String,
}

impl<E> Default for NifRegistry<E> {
    fn default() -> Self {
        Self {
            sessions: HashMap::new(),
            order: Vec::new(),
            main_id: "main".into(),
            active_id: "main".into(),
        }
    }
}

impl<E> NifRegistry<E> {
    pub fn active_session(&self) -> Option<&NifSession<E>> {
        self.sessions.get(&self.active_id)
    }

    pub fn active_session_mut(&mut self) -> Option<&mut NifSession<E>> {
        self.sessions.get_mut(&self.active_id)
    }

    pub fn has_multiple_nifs(&self) -> bool {
        self.sessions.len() > 1
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Replaces a session with the same id in place (keeps its order slot).
    pub fn add_session(&mut self, mut session: NifSession<E>) {
        if let Some(parent) = session
            .parent_nif_id
            .as_ref()
            .and_then(|id| self.sessions.get(id))
            && let (Some(pg), Some(cg)) = (parent.game_profile, session.game_profile)
            && pg.id != cg.id
        {
            log::warn!(
                "Cross-game attachment: parent={} ({}), child={} ({})",
                pg.display_name,
                parent.nif_id,
                cg.display_name,
                session.nif_id
            );
            session.cross_game_mismatch = true;
        }
        if !self.sessions.contains_key(&session.nif_id) {
            self.order.push(session.nif_id.clone());
        }
        self.sessions.insert(session.nif_id.clone(), session);
    }

    pub fn remove_session(&mut self, nif_id: &str) -> Option<NifSession<E>> {
        let removed = self.sessions.remove(nif_id)?;
        self.order.retain(|id| id != nif_id);
        if self.active_id == nif_id {
            self.active_id = self.main_id.clone();
        }
        Some(removed)
    }

    pub fn get_session(&self, nif_id: &str) -> Option<&NifSession<E>> {
        self.sessions.get(nif_id)
    }

    pub fn get_session_mut(&mut self, nif_id: &str) -> Option<&mut NifSession<E>> {
        self.sessions.get_mut(nif_id)
    }

    pub fn get_children(&self, nif_id: &str) -> Vec<&NifSession<E>> {
        self.iter_ordered()
            .filter(|s| s.parent_nif_id.as_deref() == Some(nif_id))
            .collect()
    }

    /// Main first, then the others in insertion order.
    pub fn all_sessions(&self) -> Vec<&NifSession<E>> {
        let main = self.sessions.get(&self.main_id);
        main.into_iter()
            .chain(self.iter_ordered().filter(|s| s.nif_id != self.main_id))
            .collect()
    }

    pub fn next_child_id(&self) -> String {
        (0..)
            .map(|i| format!("child_{i}"))
            .find(|id| !self.sessions.contains_key(id))
            .expect("unbounded")
    }

    /// Used when loading a new main NIF.
    pub fn clear(&mut self) {
        self.sessions.clear();
        self.order.clear();
        self.active_id = self.main_id.clone();
    }

    fn iter_ordered(&self) -> impl Iterator<Item = &NifSession<E>> {
        self.order.iter().filter_map(|id| self.sessions.get(id))
    }
}
