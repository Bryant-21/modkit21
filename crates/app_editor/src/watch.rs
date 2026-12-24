//! Events are queued by the notify thread and consumed by a per-frame poll after a 0.5 s debounce.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const DEBOUNCE: Duration = Duration::from_millis(500);

fn normalize(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    abs.components().collect()
}

fn signature(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[derive(Default)]
struct NifState {
    watched: HashSet<PathBuf>,
    last_event: HashMap<PathBuf, Instant>,
    /// On-disk state the editor itself wrote; events matching it are not external edits.
    ignored: HashMap<PathBuf, (SystemTime, u64)>,
}

impl NifState {
    fn on_modified(&mut self, path: &Path) {
        let norm = normalize(path);
        if !self.watched.contains(&norm) {
            return;
        }
        if let Some(ignored) = self.ignored.get(&norm) {
            if signature(&norm).as_ref() == Some(ignored) {
                self.last_event.remove(&norm);
                return;
            }
            self.ignored.remove(&norm);
        }
        self.last_event.insert(norm, Instant::now());
    }
}

fn new_watcher<F: Fn(&Path) + Send + 'static>(on_path: F, kinds: fn(&EventKind) -> bool) -> Option<RecommendedWatcher> {
    notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res
            && kinds(&event.kind)
        {
            for path in &event.paths {
                on_path(path);
            }
        }
    })
    .map_err(|e| log::warn!("File watcher unavailable: {e}"))
    .ok()
}

/// One directory watch per distinct parent directory.
pub struct NifFileWatcher {
    state: Arc<Mutex<NifState>>,
    watcher: Option<RecommendedWatcher>,
    dirs: HashSet<PathBuf>,
    pub debounce: Duration,
}

impl Default for NifFileWatcher {
    fn default() -> Self {
        Self { state: Arc::default(), watcher: None, dirs: HashSet::new(), debounce: DEBOUNCE }
    }
}

impl NifFileWatcher {
    pub fn watch_session(&mut self, file_path: &Path) {
        if self.watcher.is_none() {
            let state = self.state.clone();
            self.watcher = new_watcher(move |p| state.lock().unwrap().on_modified(p), |k| matches!(k, EventKind::Modify(_)));
        }
        let path = normalize(file_path);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.state.lock().unwrap().watched.insert(path.clone());
        if self.dirs.insert(dir.clone()) {
            if let Some(w) = self.watcher.as_mut()
                && let Err(e) = w.watch(&dir, RecursiveMode::NonRecursive)
            {
                log::warn!("Cannot watch {}: {e}", dir.display());
            }
            log::info!("Watching directory for NIF changes: {}", dir.display());
        }
        log::info!("Watching NIF file: {}", path.display());
    }

    /// Treats the current on-disk state as editor-owned (call right after saving).
    pub fn mark_saved(&mut self, file_path: &Path) {
        let norm = normalize(file_path);
        let mut state = self.state.lock().unwrap();
        if let Some(sig) = signature(&norm) {
            state.ignored.insert(norm.clone(), sig);
        }
        state.last_event.remove(&norm);
    }

    /// The directory watch stays while another session (`other_session_paths`) lives in it.
    pub fn unwatch_session<'a>(&mut self, file_path: &Path, other_session_paths: impl IntoIterator<Item = &'a str>) {
        let path = normalize(file_path);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        {
            let mut state = self.state.lock().unwrap();
            state.watched.remove(&path);
            state.last_event.remove(&path);
            state.ignored.remove(&path);
        }
        let still_used = other_session_paths
            .into_iter()
            .map(|p| normalize(Path::new(p)))
            .any(|p| p != path && p.parent() == Some(dir.as_path()));
        if !still_used && self.dirs.remove(&dir) {
            if let Some(w) = self.watcher.as_mut() {
                let _ = w.unwatch(&dir);
            }
            log::info!("Unwatched directory: {}", dir.display());
        }
    }

    pub fn stop_watching(&mut self) {
        self.watcher = None;
        self.dirs.clear();
        *self.state.lock().unwrap() = NifState::default();
    }

    /// Per frame: the first watched file whose last external change is older than the debounce.
    pub fn check_reload(&mut self) -> Option<PathBuf> {
        let mut state = self.state.lock().unwrap();
        let ready = state.last_event.iter().find(|(_, t)| t.elapsed() >= self.debounce).map(|(p, _)| p.clone())?;
        state.last_event.remove(&ready);
        Some(ready)
    }

    #[cfg(test)]
    fn simulate_modified(&self, path: &Path) {
        self.state.lock().unwrap().on_modified(path);
    }
}

/// Watches a fixed set of texture or material files (modify, create and rename-into events).
pub struct AssetWatcher {
    label: &'static str,
    watched: Arc<Mutex<HashSet<PathBuf>>>,
    pending: Arc<Mutex<HashMap<PathBuf, Instant>>>,
    watcher: Option<RecommendedWatcher>,
}

impl AssetWatcher {
    pub fn new(label: &'static str) -> Self {
        Self { label, watched: Arc::default(), pending: Arc::default(), watcher: None }
    }

    pub fn start<P: AsRef<Path>>(&mut self, paths: impl IntoIterator<Item = P>) {
        self.stop();
        let watched: HashSet<PathBuf> = paths.into_iter().map(|p| normalize(p.as_ref())).collect();
        if watched.is_empty() {
            return;
        }
        let dirs: HashSet<PathBuf> = watched.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
        *self.watched.lock().unwrap() = watched;
        let (set, pending) = (self.watched.clone(), self.pending.clone());
        self.watcher = new_watcher(
            move |p| {
                let norm = normalize(p);
                if set.lock().unwrap().contains(&norm) {
                    pending.lock().unwrap().insert(norm, Instant::now());
                }
            },
            |k| matches!(k, EventKind::Modify(_) | EventKind::Create(_)),
        );
        if let Some(w) = self.watcher.as_mut() {
            for dir in dirs.iter().filter(|d| d.is_dir()) {
                let _ = w.watch(dir, RecursiveMode::NonRecursive);
            }
        }
    }

    pub fn check_reloads(&mut self) -> Vec<PathBuf> {
        let mut pending = self.pending.lock().unwrap();
        let watched = self.watched.lock().unwrap();
        let ready: Vec<PathBuf> = pending.iter().filter(|(_, t)| t.elapsed() >= DEBOUNCE).map(|(p, _)| p.clone()).collect();
        for path in &ready {
            pending.remove(path);
        }
        ready
            .into_iter()
            .filter(|p| watched.contains(p))
            .inspect(|p| log::info!("{} changed: {}", self.label, p.display()))
            .collect()
    }

    pub fn stop(&mut self) {
        self.watcher = None;
        self.watched.lock().unwrap().clear();
        self.pending.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use std::thread::sleep;

    use super::*;

    #[test]
    fn mark_saved_consumes_pending_save_event() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saved.nif");
        std::fs::write(&path, b"before").unwrap();
        let mut watcher = NifFileWatcher { debounce: Duration::ZERO, ..Default::default() };
        watcher.watch_session(&path);
        std::fs::write(&path, b"after").unwrap();
        watcher.simulate_modified(&path);
        watcher.mark_saved(&path);
        assert_eq!(watcher.check_reload(), None);
    }

    #[test]
    fn mark_saved_ignores_late_events_from_same_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saved.nif");
        std::fs::write(&path, b"saved").unwrap();
        let mut watcher = NifFileWatcher { debounce: Duration::ZERO, ..Default::default() };
        watcher.watch_session(&path);
        watcher.mark_saved(&path);
        watcher.simulate_modified(&path);
        assert_eq!(watcher.check_reload(), None);
        std::fs::write(&path, b"external!").unwrap();
        watcher.simulate_modified(&path);
        assert_eq!(watcher.check_reload(), Some(normalize(&path)));
        watcher.unwatch_session(&path, []);
        assert!(watcher.dirs.is_empty());
    }

    #[test]
    fn asset_watcher_reports_real_change_after_debounce() {
        let dir = tempfile::tempdir().unwrap();
        let tex = dir.path().join("a_d.dds");
        std::fs::write(&tex, b"1").unwrap();
        let mut watcher = AssetWatcher::new("Texture");
        watcher.start([&tex]);
        sleep(Duration::from_millis(100));
        std::fs::write(&tex, b"22").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut reloaded = Vec::new();
        while reloaded.is_empty() && Instant::now() < deadline {
            sleep(Duration::from_millis(100));
            reloaded = watcher.check_reloads();
        }
        assert_eq!(reloaded, [normalize(&tex)]);
        watcher.stop();
        assert!(watcher.check_reloads().is_empty());
    }
}
