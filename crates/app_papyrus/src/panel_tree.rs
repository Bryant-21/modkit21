use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use ui_kit::dear_app::imgui::{Condition, TreeNodeToken, Ui};

use crate::editor_app::{PapyrusEditorApp, normalize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeNode {
    Dir { name: String, path: PathBuf, children: Vec<TreeNode> },
    File { name: String, path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRoot {
    pub label: String,
    pub path: PathBuf,
    pub children: Vec<TreeNode>,
}

pub fn scan_dir(dir: &Path) -> Vec<TreeNode> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<(bool, String, PathBuf)> = rd
        .flatten()
        .map(|e| (e.path().is_dir(), e.file_name().to_string_lossy().into_owned(), normalize(&e.path())))
        .filter(|(is_dir, name, _)| *is_dir || name.ends_with(".psc"))
        .collect();
    entries.sort_by_key(|(is_dir, name, _)| (!is_dir, name.to_lowercase()));
    entries
        .into_iter()
        .map(|(is_dir, name, path)| {
            if is_dir {
                TreeNode::Dir { name, children: scan_dir(&path), path }
            } else {
                TreeNode::File { name, path }
            }
        })
        .collect()
}

fn state_key(path: &Path) -> String {
    normalize(path).display().to_string()
}

pub struct FileTree {
    pub project_root: PathBuf,
    /// `(label, path)`; no label shows the last three path parts.
    pub extra_roots: Vec<(Option<String>, PathBuf)>,
    pub roots: Vec<TreeRoot>,
    needs_rescan: Arc<AtomicBool>,
    expanded: HashMap<String, bool>,
    state_applied: HashSet<String>,
    watcher: Option<RecommendedWatcher>,
}

impl FileTree {
    pub fn new(project_root: PathBuf, extra_roots: Vec<(Option<String>, PathBuf)>) -> Self {
        Self {
            project_root,
            extra_roots,
            roots: Vec::new(),
            needs_rescan: Arc::new(AtomicBool::new(true)),
            expanded: HashMap::new(),
            state_applied: HashSet::new(),
            watcher: None,
        }
    }

    /// `mods/*/Scripts/Source/User` (labelled by mod), then existing extra roots, without duplicates.
    pub fn root_dirs(&self) -> Vec<(String, PathBuf)> {
        let mut roots: Vec<(String, PathBuf)> = Vec::new();
        let mut mods: Vec<PathBuf> =
            std::fs::read_dir(self.project_root.join("mods")).into_iter().flatten().flatten().map(|e| e.path()).collect();
        mods.sort();
        for m in mods {
            let dir = normalize(&m.join("Scripts/Source/User"));
            if dir.is_dir() && !roots.iter().any(|(_, p)| *p == dir) {
                roots.push((m.file_name().unwrap_or_default().to_string_lossy().into_owned(), dir));
            }
        }
        for (label, path) in &self.extra_roots {
            let dir = normalize(path);
            if !dir.is_dir() || roots.iter().any(|(_, p)| *p == dir) {
                continue;
            }
            let label = label.clone().unwrap_or_else(|| {
                let parts: Vec<String> = dir.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                if parts.len() >= 3 { parts[parts.len() - 3..].join("/") } else { parts.last().cloned().unwrap_or_default() }
            });
            roots.push((label, dir));
        }
        roots
    }

    pub fn needs_rescan(&self) -> bool {
        self.needs_rescan.load(Ordering::Relaxed)
    }

    pub fn rescan(&mut self) {
        self.roots = self.root_dirs().into_iter().map(|(label, path)| TreeRoot { children: scan_dir(&path), label, path }).collect();
        self.state_applied.clear();
        self.needs_rescan.store(false, Ordering::Relaxed);
    }

    /// Recursive watcher over every root; a created, removed or renamed `.psc` flags a rescan.
    pub fn start_watching(&mut self) {
        let roots = self.root_dirs();
        if roots.is_empty() {
            return;
        }
        let flag = self.needs_rescan.clone();
        let made = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            let Ok(ev) = ev else { return };
            let structural = matches!(ev.kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)));
            if structural && ev.paths.iter().any(|p| p.extension().is_some_and(|e| e == "psc")) {
                flag.store(true, Ordering::Relaxed);
            }
        });
        match made {
            Ok(mut w) => {
                for (_, root) in &roots {
                    if let Err(e) = w.watch(root, RecursiveMode::Recursive) {
                        log::warn!("cannot watch {}: {e}", root.display());
                    }
                }
                self.watcher = Some(w);
            }
            Err(e) => log::warn!("file tree watcher: {e}"),
        }
    }

    pub fn stop_watching(&mut self) {
        self.watcher = None;
    }

    pub fn tree_state(&self) -> HashMap<String, bool> {
        self.expanded.clone()
    }

    pub fn set_tree_state(&mut self, state: HashMap<String, bool>) {
        self.expanded = state;
        self.state_applied.clear();
    }

    /// Returns the `.psc` the user clicked, if any.
    pub fn draw(&mut self, ui: &Ui, app: &PapyrusEditorApp) -> Option<PathBuf> {
        if self.needs_rescan() {
            self.rescan();
        }
        let roots = std::mem::take(&mut self.roots);
        let mut clicked = None;
        for root in &roots {
            let open = self.node(ui, &root.label, &root.path);
            if let Some(_t) = open {
                self.draw_children(ui, app, &root.children, &mut clicked);
            }
        }
        self.roots = roots;
        clicked
    }

    fn node<'u>(&mut self, ui: &'u Ui, label: &str, path: &Path) -> Option<TreeNodeToken<'u>> {
        let key = state_key(path);
        let mut cfg = ui.tree_node_config(format!("{label}##{key}"));
        if self.state_applied.insert(key.clone()) {
            cfg = cfg.opened(self.expanded.get(&key).copied().unwrap_or(false), Condition::Once);
        }
        let token = cfg.push();
        self.expanded.insert(key, token.is_some());
        token
    }

    fn draw_children(&mut self, ui: &Ui, app: &PapyrusEditorApp, nodes: &[TreeNode], clicked: &mut Option<PathBuf>) {
        for n in nodes {
            match n {
                TreeNode::Dir { name, path, children } => {
                    if let Some(_t) = self.node(ui, &format!("{name}/"), path) {
                        self.draw_children(ui, app, children, clicked);
                    }
                }
                TreeNode::File { name, path } => {
                    let dirty = app.buffer(path).is_some_and(|b| b.is_dirty());
                    let label = format!("{name}{}##{}", if dirty { " \u{25cf}" } else { "" }, path.display());
                    let selected = app.active_path.as_deref() == Some(path.as_path());
                    if ui.selectable_config(label).selected(selected).build() {
                        *clicked = Some(path.clone());
                    }
                }
            }
        }
    }
}
