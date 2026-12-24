//! Recently opened NIFs, most recent first, in `~/.nif_editor_recent.json`.
//! Read and write errors are ignored.

use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 10;

pub struct RecentFiles {
    store: PathBuf,
}

impl Default for RecentFiles {
    fn default() -> Self {
        Self::at(std::env::home_dir().unwrap_or_default().join(".nif_editor_recent.json"))
    }
}

impl RecentFiles {
    pub fn at(store: impl Into<PathBuf>) -> Self {
        Self { store: store.into() }
    }

    pub fn list(&self) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(&self.store) else { return Vec::new() };
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Array(items)) => {
                items.into_iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn add(&self, path: &Path) {
        let path = resolve(path);
        let mut entries: Vec<String> = self.list().into_iter().filter(|p| *p != path).collect();
        entries.insert(0, path);
        entries.truncate(MAX_ENTRIES);
        self.save(&entries);
    }

    pub fn remove(&self, path: &Path) {
        let path = resolve(path);
        let entries: Vec<String> = self.list().into_iter().filter(|p| *p != path).collect();
        self.save(&entries);
    }

    pub fn clear(&self) {
        self.save(&[]);
    }

    fn save(&self, entries: &[String]) {
        if let Ok(text) = serde_json::to_string_pretty(entries) {
            let _ = std::fs::write(&self.store, text);
        }
    }
}

fn resolve(path: &Path) -> String {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_dedupes_caps_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let recent = RecentFiles::at(dir.path().join("r.json"));
        assert!(recent.list().is_empty());
        for i in 0..12 {
            recent.add(&dir.path().join(format!("{i}.nif")));
        }
        recent.add(&dir.path().join("5.nif"));
        let list = recent.list();
        assert_eq!(list.len(), 10);
        assert!(list[0].ends_with("5.nif"));
        assert_eq!(list.iter().filter(|p| p.ends_with("5.nif")).count(), 1);
        assert!(list[1].ends_with("11.nif"));
        recent.remove(&dir.path().join("5.nif"));
        assert_eq!(recent.list().len(), 9);
        recent.clear();
        assert!(recent.list().is_empty());
    }

    #[test]
    fn non_list_or_non_string_entries_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("r.json");
        std::fs::write(&store, r#"{"a": 1}"#).unwrap();
        assert!(RecentFiles::at(&store).list().is_empty());
        std::fs::write(&store, r#"["a.nif", 3, null]"#).unwrap();
        assert_eq!(RecentFiles::at(&store).list(), ["a.nif"]);
    }
}
