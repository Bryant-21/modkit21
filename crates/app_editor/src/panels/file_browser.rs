//! File Browser panel: NIF-like files in the main NIF's folder, three levels deep. Right-click attaches, bashes or detaches.

use std::path::{Component, Path, PathBuf};

use dear_app::imgui::{StyleColor, Ui};
use ui_kit::widgets::semantic_color;

use super::{EditorAction, PanelCtx};
use crate::doc::file_types::is_nif_like_path;
use crate::session::EditorRegistry;

pub const WINDOW_NAME: &str = "File Browser";
const MAX_DEPTH: usize = 3;

/// `(is_dir, name, path)`: subdirectories then NIF-like files, case-insensitive alphabetical
/// within each group; empty on any I/O error.
pub fn scan_dir(dir: &Path) -> Vec<(bool, String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            (is_dir || is_nif_like_path(Path::new(&name))).then(|| (is_dir, name, e.path()))
        })
        .collect();
    out.sort_by_key(|(is_dir, name, _)| (!is_dir, name.to_lowercase()));
    out
}

/// `os.path.normcase(os.path.normpath(p))`.
fn norm(path: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut prefix = String::new();
    for c in Path::new(&path.replace('\\', "/")).components() {
        match c {
            Component::Prefix(p) => prefix = p.as_os_str().to_string_lossy().into_owned(),
            Component::RootDir => prefix.push('/'),
            Component::CurDir => {}
            Component::ParentDir if parts.last().is_some_and(|p| p != "..") => {
                parts.pop();
            }
            other => parts.push(other.as_os_str().to_string_lossy().into_owned()),
        }
    }
    let joined = format!("{prefix}{}", parts.join("/"));
    if cfg!(windows) { joined.to_lowercase() } else { joined }
}

fn session_for_path<'a>(registry: &'a EditorRegistry, path: &Path) -> Option<&'a str> {
    let target = norm(&path.to_string_lossy());
    registry.all_sessions().into_iter().find(|s| norm(&s.file_path) == target).map(|s| s.nif_id.as_str())
}

pub fn is_attached(registry: &EditorRegistry, path: &Path) -> bool {
    session_for_path(registry, path).is_some()
}

pub fn draw_file_browser(ui: &Ui, ctx: &mut PanelCtx) {
    let Some(main) = ctx.registry.get_session("main") else {
        ui.text_disabled("Open a NIF to browse its folder");
        return;
    };
    let root = PathBuf::from(norm_dir(&main.file_path));
    let folder = root.file_name().map_or_else(|| root.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
    if let Some(_node) = ui.tree_node_config(&folder).default_open(true).push() {
        draw_dir(ui, ctx, &root, 0);
    }
}

fn norm_dir(file_path: &str) -> String {
    Path::new(file_path).parent().map_or_else(String::new, |p| p.to_string_lossy().into_owned())
}

fn draw_dir(ui: &Ui, ctx: &mut PanelCtx, dir: &Path, depth: usize) {
    if depth >= MAX_DEPTH {
        return;
    }
    for (is_dir, name, path) in scan_dir(dir) {
        if is_dir {
            if let Some(_node) = ui.tree_node(&name) {
                draw_dir(ui, ctx, &path, depth + 1);
            }
            continue;
        }
        let attached = session_for_path(ctx.registry, &path).map(str::to_owned);
        let label = if attached.is_some() { format!("{name} [attached]") } else { name };
        {
            let _color = attached.is_some().then(|| ui.push_style_color(StyleColor::Text, semantic_color(ui, "accent")));
            ui.selectable(&label);
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some(format!("##ctx_{}", path.display()).as_str())) {
            let path_text = path.to_string_lossy().into_owned();
            match attached {
                None => {
                    if ui.menu_item("Attach") {
                        ctx.actions.push(EditorAction::AttachNifAuto(path_text.clone()));
                    }
                    if ui.menu_item("Bash") {
                        ctx.actions.push(EditorAction::BashNifPath(path_text));
                    }
                }
                Some(nif_id) => {
                    if ui.menu_item("Detach") {
                        ctx.actions.push(EditorAction::DetachNif(nif_id));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mesh_workspace::NifSession;
    use nif_core::model::NifFile;
    use renderer::SceneNode;

    use super::*;

    fn touch(dir: &Path, names: &[&str]) {
        for n in names {
            std::fs::write(dir.join(n), "").unwrap();
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        scan_dir(dir).into_iter().map(|(_, n, _)| n).collect()
    }

    #[test]
    fn returns_only_nif_like_files() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), &["weapon.nif", "terrain.bto", "landscape.btr", "texture.dds", "readme.txt"]);
        let n = names(tmp.path());
        assert!(n.contains(&"weapon.nif".into()) && n.contains(&"terrain.bto".into()) && n.contains(&"landscape.btr".into()));
        assert!(!n.contains(&"texture.dds".into()) && !n.contains(&"readme.txt".into()));
    }

    #[test]
    fn includes_subdirectories_and_dirs_sort_first() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("zzz")).unwrap();
        std::fs::create_dir(tmp.path().join("parts")).unwrap();
        touch(tmp.path(), &["aaa.nif", "weapon.nif"]);
        let entries = scan_dir(tmp.path());
        let n: Vec<_> = entries.iter().map(|(_, n, _)| n.as_str()).collect();
        assert_eq!(n, ["parts", "zzz", "aaa.nif", "weapon.nif"]);
        assert!(entries.windows(2).all(|w| w[0].0 >= w[1].0));
    }

    #[test]
    fn alphabetical_within_group_case_insensitive() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), &["Zebra.nif", "apple.nif", "Mango.nif"]);
        assert_eq!(names(tmp.path()), ["apple.nif", "Mango.nif", "Zebra.nif"]);
    }

    fn registry(path: &str) -> EditorRegistry {
        let mut r = EditorRegistry::default();
        r.add_session(NifSession::new("main", NifFile::default(), path, SceneNode::new("root", None, "main")));
        r
    }

    #[test]
    fn path_comparison_normalizes_separators() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("weapon.nif").to_string_lossy().into_owned();
        assert!(!is_attached(&registry(&tmp.path().join("other.nif").to_string_lossy()), Path::new(&p)));
        let r = registry(&p.replace('\\', "/"));
        assert!(is_attached(&r, Path::new(&p.replace('/', "\\"))));
        assert!(is_attached(&r, &tmp.path().join("x").join("..").join("weapon.nif")));
    }
}
