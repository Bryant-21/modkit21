//! One global undo stack over every open NIF; each entry remembers its `nif_id` and is
//! applied to that session's file.

use mesh_workspace::NifRegistry;
use nif_core::operations::actions::NifAction;

type Entry = (String, Box<dyn NifAction>);

pub struct UndoManager {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    max_history: usize,
}

impl Default for UndoManager {
    fn default() -> Self {
        Self::new(50)
    }
}

impl UndoManager {
    pub fn new(max_history: usize) -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), max_history }
    }

    /// Records an action that has already been executed and marks its session dirty.
    pub fn push<E>(&mut self, registry: &mut NifRegistry<E>, nif_id: &str, action: Box<dyn NifAction>) {
        log::info!("Pushed: {} [nif={nif_id}]", action.description());
        self.undo.push((nif_id.to_owned(), action));
        if self.undo.len() > self.max_history {
            self.undo.remove(0);
        }
        self.redo.clear();
        if let Some(session) = registry.get_session_mut(nif_id) {
            session.dirty = true;
        }
    }

    /// The entry is dropped (not moved to redo) when its session is gone.
    pub fn undo<E>(&mut self, registry: &mut NifRegistry<E>) -> Option<String> {
        let (nif_id, mut action) = self.undo.pop()?;
        let Some(session) = registry.get_session_mut(&nif_id) else {
            log::warn!("Undo: session {nif_id} no longer exists, skipping");
            return None;
        };
        action.undo(&mut session.nif);
        let description = action.description();
        self.redo.push((nif_id, action));
        Some(description)
    }

    pub fn redo<E>(&mut self, registry: &mut NifRegistry<E>) -> Option<String> {
        let (nif_id, mut action) = self.redo.pop()?;
        let Some(session) = registry.get_session_mut(&nif_id) else {
            log::warn!("Redo: session {nif_id} no longer exists, skipping");
            return None;
        };
        action.execute(&mut session.nif);
        let description = action.description();
        self.undo.push((nif_id, action));
        Some(description)
    }

    pub fn filter_nif(&mut self, nif_id: &str) {
        self.undo.retain(|(n, _)| n != nif_id);
        self.redo.retain(|(n, _)| n != nif_id);
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_description(&self) -> String {
        self.undo.last().map(|(_, a)| a.description()).unwrap_or_default()
    }

    pub fn redo_description(&self) -> String {
        self.redo.last().map(|(_, a)| a.description()).unwrap_or_default()
    }

    /// The NIF the next undo / redo edits (the app rebuilds that session's scene).
    pub fn undo_target(&self) -> Option<&str> {
        self.undo.last().map(|(n, _)| n.as_str())
    }

    pub fn redo_target(&self) -> Option<&str> {
        self.redo.last().map(|(n, _)| n.as_str())
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn undo_nif_ids(&self) -> impl Iterator<Item = &str> {
        self.undo.iter().map(|(n, _)| n.as_str())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use mesh_workspace::NifSession;
    use nif_core::model::NifFile;
    use nif_core::operations::OperationResult;
    use renderer::SceneNode;

    use super::*;

    struct FakeAction {
        desc: String,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl NifAction for FakeAction {
        fn execute(&mut self, _nif: &mut NifFile) -> OperationResult {
            self.log.lock().unwrap().push(format!("exec {}", self.desc));
            OperationResult::default()
        }
        fn undo(&mut self, _nif: &mut NifFile) -> OperationResult {
            self.log.lock().unwrap().push(format!("undo {}", self.desc));
            OperationResult::default()
        }
        fn description(&self) -> String {
            self.desc.clone()
        }
    }

    fn registry() -> NifRegistry {
        let mut reg = NifRegistry::default();
        for (nid, path) in [("main", "weapon.nif"), ("child_0", "scope.nif")] {
            let mut session = NifSession::new(nid, NifFile::new("fo4"), path, SceneNode::new("root", None, nid));
            session.parent_nif_id = (nid != "main").then(|| "main".into());
            reg.add_session(session);
        }
        reg
    }

    fn action(desc: &str, log: &Arc<Mutex<Vec<String>>>) -> Box<dyn NifAction> {
        Box::new(FakeAction { desc: desc.into(), log: log.clone() })
    }

    #[test]
    fn global_stack_order() {
        let (mut reg, log) = (registry(), Arc::default());
        let mut mgr = UndoManager::new(50);
        mgr.push(&mut reg, "main", action("edit main", &log));
        mgr.push(&mut reg, "child_0", action("edit child", &log));
        assert_eq!(mgr.undo(&mut reg).as_deref(), Some("edit child"));
        assert_eq!(mgr.undo(&mut reg).as_deref(), Some("edit main"));
    }

    #[test]
    fn max_history_trims() {
        let (mut reg, log) = (registry(), Arc::default());
        let mut mgr = UndoManager::new(3);
        for i in 0..5 {
            mgr.push(&mut reg, "main", action(&format!("a{i}"), &log));
        }
        assert_eq!(mgr.undo_len(), 3);
        assert_eq!(mgr.undo_description(), "a4");
    }

    #[test]
    fn filter_by_nif_id() {
        let (mut reg, log) = (registry(), Arc::default());
        let mut mgr = UndoManager::new(50);
        mgr.push(&mut reg, "main", action("m1", &log));
        mgr.push(&mut reg, "child_0", action("c1", &log));
        mgr.push(&mut reg, "main", action("m2", &log));
        mgr.filter_nif("child_0");
        assert_eq!(mgr.undo_len(), 2);
        assert!(mgr.undo_nif_ids().all(|n| n == "main"));
    }

    #[test]
    fn redo() {
        let (mut reg, log) = (registry(), Arc::default());
        let mut mgr = UndoManager::new(50);
        mgr.push(&mut reg, "main", action("edit", &log));
        mgr.undo(&mut reg);
        assert!(mgr.can_redo());
        assert_eq!(mgr.redo(&mut reg).as_deref(), Some("edit"));
        assert_eq!(*log.lock().unwrap(), ["undo edit", "exec edit"]);
    }

    #[test]
    fn missing_session_drops_the_entry() {
        let (mut reg, log) = (registry(), Arc::default());
        let mut mgr = UndoManager::new(50);
        mgr.push(&mut reg, "child_0", action("c", &log));
        reg.remove_session("child_0");
        assert_eq!(mgr.undo(&mut reg), None);
        assert!(!mgr.can_undo() && !mgr.can_redo());
    }
}
