use std::fs;
use std::time::{Duration, Instant};

use app_papyrus::editor_app::normalize;
use app_papyrus::panel_tree::{FileTree, TreeNode, scan_dir};

fn names(nodes: &[TreeNode]) -> Vec<String> {
    nodes
        .iter()
        .map(|n| match n {
            TreeNode::Dir { name, .. } => format!("{name}/"),
            TreeNode::File { name, .. } => name.clone(),
        })
        .collect()
}

#[test]
fn panel_tree_scan_and_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    let user = r.join("mods/ModB/Scripts/Source/User");
    fs::create_dir_all(user.join("sub")).unwrap();
    fs::create_dir_all(r.join("mods/ModA/Scripts/Source/User")).unwrap();
    fs::create_dir_all(r.join("mods/NoScripts")).unwrap();
    fs::create_dir_all(r.join("game/Data/Scripts")).unwrap();
    for f in ["b.psc", "A.psc", "notes.txt", "sub/c.psc"] {
        fs::write(user.join(f), "").unwrap();
    }
    assert_eq!(names(&scan_dir(&user)), ["sub/", "A.psc", "b.psc"]);

    let extra = vec![
        (None, r.join("game/Data/Scripts")),
        (Some("Named".to_string()), r.join("game")),
        (None, r.join("missing")),
        (None, user.clone()),
    ];
    let mut tree = FileTree::new(r.to_path_buf(), extra);
    let roots = tree.root_dirs();
    let labels: Vec<&str> = roots.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["ModA", "ModB", "game/Data/Scripts", "Named"]);

    assert!(tree.needs_rescan());
    tree.rescan();
    assert!(!tree.needs_rescan());
    assert_eq!(tree.roots[1].path, normalize(&user));
    assert_eq!(names(&tree.roots[1].children), ["sub/", "A.psc", "b.psc"]);

    let mut state = std::collections::HashMap::new();
    state.insert(normalize(&user).display().to_string(), true);
    tree.set_tree_state(state.clone());
    assert_eq!(tree.tree_state(), state);
}

#[test]
fn panel_tree_watcher_flags_rescan_on_new_psc() {
    let tmp = tempfile::tempdir().unwrap();
    let user = tmp.path().join("mods/M/Scripts/Source/User");
    fs::create_dir_all(&user).unwrap();
    let mut tree = FileTree::new(tmp.path().to_path_buf(), vec![]);
    tree.rescan();
    tree.start_watching();
    fs::write(user.join("New.psc"), "ScriptName New\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !tree.needs_rescan() {
        assert!(Instant::now() < deadline, "no rescan after creating a .psc");
        std::thread::sleep(Duration::from_millis(20));
    }
    tree.rescan();
    assert_eq!(names(&tree.roots[0].children), ["New.psc"]);
    tree.stop_watching();
}
