use std::path::PathBuf;

use mk_build::git_ops::{self, GiteaSettings};

use crate::app::ModBuilderApp;
use crate::mod_info::ModKind;
use crate::runner::Work;
use crate::settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitAction {
    Create,
    Commit,
    Pull,
    Checkout,
    PruneLfs,
}

fn err(e: git_ops::GitError) -> String {
    e.to_string()
}

impl ModBuilderApp {
    pub fn git_job(&self, action: GitAction) -> Option<(String, Work)> {
        let entry = self.selected_entry()?.clone();
        let (name, dir): (String, PathBuf) = (entry.name.clone(), self.mods_dir.join(&entry.name));
        let creds = settings::gitea_creds(self.toolkit.as_ref());
        Some(match action {
            GitAction::Create => {
                let game = self.mod_game();
                let gitea: GiteaSettings = settings::gitea_settings(&self.gitea_env(true, Some(&game)));
                let combined = entry.kind == ModKind::Combined;
                (
                    format!("Git init {name}"),
                    Box::new(move |emit: &mut (dyn FnMut(&str) + Send)| {
                        git_ops::gitea_init(&dir, &name, &game, &gitea, &mut |line, _| emit(line)).map_err(err)?;
                        emit("Git repo created (mod).");
                        if combined {
                            // The second `<mod>-src` repo lives in the same folder.
                            git_ops::gitea_init(&dir, &format!("{name}-src"), &game, &gitea, &mut |line, _| emit(line)).map_err(err)?;
                            emit("Git repo created (XSE src).");
                        }
                        Ok(())
                    }),
                )
            }
            GitAction::Commit => (
                format!("Git commit {name}"),
                Box::new(move |emit: &mut (dyn FnMut(&str) + Send)| {
                    let sha = git_ops::git_commit(&dir, &name, None, None, true, &creds).map_err(err)?;
                    if sha.is_empty() {
                        emit("No changes to commit.");
                    } else {
                        emit(&format!("Committed: {}", &sha[..sha.len().min(8)]));
                    }
                    Ok(())
                }),
            ),
            GitAction::Pull => (
                format!("Git pull {name}"),
                Box::new(move |emit: &mut (dyn FnMut(&str) + Send)| {
                    git_ops::git_pull(&dir, &creds).map_err(err)?;
                    emit("Pull complete.");
                    Ok(())
                }),
            ),
            GitAction::Checkout => (
                format!("Git checkout {name}"),
                Box::new(move |emit: &mut (dyn FnMut(&str) + Send)| {
                    git_ops::git_checkout(&dir).map_err(err)?;
                    emit("Local repository reset to HEAD.");
                    Ok(())
                }),
            ),
            GitAction::PruneLfs => (
                format!("Git LFS prune {name}"),
                Box::new(move |emit: &mut (dyn FnMut(&str) + Send)| {
                    for line in git_ops::git_lfs_prune(&dir, &creds).map_err(err)?.lines() {
                        emit(line);
                    }
                    Ok(())
                }),
            ),
        })
    }

    pub fn on_git(&mut self, action: GitAction) {
        if let Some((description, work)) = self.git_job(action) {
            self.run_fn(work, None, &description);
        }
    }

    pub fn on_git_commit(&mut self) {
        self.on_git(GitAction::Commit);
    }

    pub fn on_git_pull(&mut self) {
        self.on_git(GitAction::Pull);
    }

    pub fn on_git_checkout(&mut self) {
        self.on_git(GitAction::Checkout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ModEntry;
    use std::fs;
    use std::process::Command;

    fn app(root: &std::path::Path) -> ModBuilderApp {
        let mut app = ModBuilderApp::blank(root.to_path_buf(), None);
        app.mods = vec![ModEntry { name: "B21_TestMod".into(), kind: ModKind::Mod, deployed: false }];
        app
    }

    #[test]
    fn checkout_resets_a_temp_repo_and_errors_name_the_problem() {
        let tmp = tempfile::tempdir().unwrap();
        let app = app(tmp.path());
        let dir = tmp.path().join("mods").join("B21_TestMod");
        fs::create_dir_all(&dir).unwrap();
        let mut lines = Vec::new();
        let (_, work) = app.git_job(GitAction::Checkout).unwrap();
        assert!(work(&mut |l| lines.push(l.to_string())).is_err());
        let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&dir).output().unwrap().status.success());
        git(&["init", "-q"]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
        fs::write(dir.join("stray.txt"), "x").unwrap();
        let (_, work) = app.git_job(GitAction::Checkout).unwrap();
        work(&mut |l| lines.push(l.to_string())).unwrap();
        assert!(!dir.join("stray.txt").exists());
        assert_eq!(lines.last().unwrap(), "Local repository reset to HEAD.");
    }
}
