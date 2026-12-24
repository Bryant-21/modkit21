//! Behaviour the `--help`-only goldens of the `git` and `manager` groups cannot cover: git runs only inside a temp
//! repo and manager only against a temp library.

use std::path::Path;
use std::process::Command;

fn modkit(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .args(args)
        .current_dir(dir)
        .env("MOD_ROOT", dir)
        .env("HOME", dir)
        .env("USERPROFILE", dir)
        .env("GIT_AUTHOR_NAME", "k3")
        .env("GIT_AUTHOR_EMAIL", "k3@example.invalid")
        .env("GIT_COMMITTER_NAME", "k3")
        .env("GIT_COMMITTER_EMAIL", "k3@example.invalid")
        .env_remove("FO4_DIR")
        .env_remove("GITEA_USER")
        .env_remove("GITEA_TOKEN")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run modkit");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A workspace that `find_project_root` accepts (Cargo.toml + crates/) with mods/T as a git repo.
fn workspace_with_mod() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::create_dir_all(root.path().join("crates")).unwrap();
    let mod_dir = root.path().join("mods").join("T");
    std::fs::create_dir_all(&mod_dir).unwrap();
    git(&mod_dir, &["init", "-q"]);
    root
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git").args(args).current_dir(dir).status().expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn manager_runs_against_temp_library_only() {
    let root = workspace_with_mod();
    let db = root.path().join("db");
    let game = root.path().join("game");
    std::fs::create_dir_all(game.join("Data")).unwrap();
    std::fs::write(game.join("Fallout4.exe"), b"MZ").unwrap();
    let library = root.path().join("lib").to_string_lossy().into_owned();
    let run = |args: &[&str]| {
        let mut full = vec!["--db-dir", db.to_str().unwrap(), "manager"];
        full.extend_from_slice(args);
        modkit(root.path(), &full)
    };

    let (code, stdout, stderr) = run(&["actions"]);
    assert_eq!(code, 0, "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(value["actions"].as_array().is_some_and(|a| a.len() > 10), "{stdout}");

    let ini_dir = root.path().join("mo2").join("Inst");
    std::fs::create_dir_all(&ini_dir).unwrap();
    std::fs::write(ini_dir.join("ModOrganizer.ini"), "[General]\ngameName=Fallout 4\n").unwrap();
    let (code, stdout, stderr) = run(&["instances", "--root", root.path().join("mo2").to_str().unwrap()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("\"Inst\""), "{stdout}");

    let (code, stdout, stderr) =
        run(&["create-instance", "--library", &library, "--game-root", game.to_str().unwrap()]);
    assert_eq!(code, 0, "{stderr}");
    let created: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let profile = created["profile_id"].as_str().unwrap().to_string();

    let (code, stdout, stderr) = run(&["create-mod", "--library", &library, "--profile", &profile, "My Mod"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("My Mod"), "{stdout}");

    let (code, stdout, stderr) = run(&["mods", "--library", &library, "--profile", &profile]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("My Mod"), "{stdout}");

    let (code, _, stderr) = run(&["downloads", "--library", &library, "--profile", &profile]);
    assert_eq!(code, 0, "{stderr}");

    let (code, _, stderr) = run(&["mods", "disable", "--library", &library, "--profile", &profile, "--mod", "x"]);
    assert_eq!(code, 1, "mutation without --apply must fail: {stderr}");
    assert!(stderr.contains("Pass --apply"), "{stderr}");
}

#[test]
fn git_commit_all_in_temp_repo() {
    let root = workspace_with_mod();
    let mod_dir = root.path().join("mods").join("T");
    std::fs::write(mod_dir.join("a.txt"), "hello\n").unwrap();
    let (code, stdout, stderr) = modkit(root.path(), &["git", "commit", "T", "--all", "--no-push", "-m", "first"]);
    assert_eq!(code, 0, "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("commit output is JSON");
    assert!(value["commit"].as_str().is_some_and(|sha| sha.len() == 40), "{stdout}");
    assert_eq!(value["pushed"], false);
    assert!(value["paths"].is_null());

    let (code, stdout, _) = modkit(root.path(), &["git", "commit", "T", "--all", "--no-push"]);
    assert_eq!(code, 0);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(value["commit"].is_null(), "no changes must commit nothing: {stdout}");
}

#[test]
fn git_commit_usage_and_paths() {
    let root = workspace_with_mod();
    let (code, _, stderr) = modkit(root.path(), &["git", "commit", "T"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("Select one or more mod-relative paths, or --all (not both)."), "{stderr}");

    let (code, _, stderr) = modkit(root.path(), &["git", "commit", "T", "../escape.txt"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("Commit path is outside the mod directory: ../escape.txt"), "{stderr}");
}
