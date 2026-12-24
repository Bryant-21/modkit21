//! `ui/mesh_workspace/undo.py`: fixed-capacity undo/redo of labelled snapshots.

pub struct UndoStack<T> {
    max: usize,
    undo: Vec<(String, T)>,
    redo: Vec<(String, T)>,
}

impl<T> Default for UndoStack<T> {
    fn default() -> Self {
        Self::new(50)
    }
}

impl<T> UndoStack<T> {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max: max_entries,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Clears redo.
    pub fn push(&mut self, label: impl Into<String>, snapshot: T) {
        self.undo.push((label.into(), snapshot));
        if self.undo.len() > self.max {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Moves the newest entry to redo and returns it.
    pub fn undo(&mut self) -> Option<&(String, T)> {
        let entry = self.undo.pop()?;
        self.redo.push(entry);
        self.redo.last()
    }

    pub fn redo(&mut self) -> Option<&(String, T)> {
        let entry = self.redo.pop()?;
        self.undo.push(entry);
        self.undo.last()
    }

    /// Restores the newest snapshot and parks `current` on redo under the same label.
    pub fn undo_swap(&mut self, current: T) -> Option<T> {
        let (label, snapshot) = self.undo.pop()?;
        self.redo.push((label, current));
        Some(snapshot)
    }

    pub fn redo_swap(&mut self, current: T) -> Option<T> {
        let (label, snapshot) = self.redo.pop()?;
        self.undo.push((label, current));
        Some(snapshot)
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

    pub fn undo_label(&self) -> &str {
        self.undo.last().map_or("", |(label, _)| label)
    }

    pub fn redo_label(&self) -> &str {
        self.redo.last().map_or("", |(label, _)| label)
    }
}
