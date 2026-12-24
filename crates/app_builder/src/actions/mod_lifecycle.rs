use std::path::{Path, PathBuf};

use log::Level;
use mk_build::git_ops::{GiteaSettings, HttpDelete, gitea_delete_repo, http_delete};
use mk_build::scaffold::{CreateArgs, create_mod};

use crate::addon_registry::AddonNodeRegistry;
use crate::app::ModBuilderApp;
use crate::mod_info::{ModKind, PLUGIN_TYPES};
use crate::settings;

/// What Create Mod forwards to the scaffold; `gitea` is `None` when git is wanted but Gitea is not set up.
pub struct SetupPlan {
    pub name: String,
    pub plugin_type: &'static str,
    pub game: String,
    pub mod_prefix: String,
    pub init_git: bool,
    pub gitea: Option<GiteaSettings>,
    pub project_root: PathBuf,
}

pub struct DeletePlan {
    pub name: String,
    pub mod_dir: PathBuf,
    pub mods_dir: PathBuf,
    pub also_gitea: bool,
    pub also_addon_nodes: bool,
    pub token: String,
}

impl ModBuilderApp {
    /// `None` (with a warning) when no name was entered.
    pub fn setup_plan(&mut self) -> Option<SetupPlan> {
        let suffix = self.new_mod_name.trim().to_string();
        if suffix.is_empty() {
            self.log(Level::Warn, "Enter a mod name first.");
            return None;
        }
        let prefix = self.mod_prefix();
        let name = if suffix.starts_with(&format!("{prefix}_")) { suffix } else { format!("{prefix}_{suffix}") };
        let env = self.gitea_env(self.create_git_repo, None);
        Some(SetupPlan {
            name,
            plugin_type: PLUGIN_TYPES[self.create_plugin_type_idx.min(PLUGIN_TYPES.len() - 1)],
            game: self.active_game(),
            mod_prefix: prefix,
            init_git: self.create_git_repo,
            gitea: env.is_some().then(|| settings::gitea_settings(&env)),
            project_root: self.project_root.clone(),
        })
    }

    pub fn on_setup(&mut self) {
        let Some(plan) = self.setup_plan() else { return };
        let description = format!("Creating mod {}", plan.name);
        self.run_fn(
            Box::new(move |emit| run_setup(plan, emit)),
            Some(Box::new(|app: &mut ModBuilderApp| {
                app.refresh_mods();
                app.new_mod_name.clear();
            })),
            &description,
        );
    }

    pub fn delete_plan(&self) -> Option<DeletePlan> {
        let entry = self.selected_entry()?;
        Some(DeletePlan {
            name: entry.name.clone(),
            mod_dir: self.mods_dir.join(&entry.name),
            mods_dir: self.mods_dir.clone(),
            also_gitea: self.delete_also_gitea,
            also_addon_nodes: self.delete_also_addon_nodes && entry.kind != ModKind::Xse,
            token: settings::gitea_creds(self.toolkit.as_ref()).map(|(_, token)| token).unwrap_or_default(),
        })
    }

    pub fn on_delete_mod(&mut self) {
        let Some(plan) = self.delete_plan() else { return };
        let description = format!("Deleting mod {}", plan.name);
        self.run_fn(
            Box::new(move |emit| run_delete(plan, &http_delete, emit)),
            Some(Box::new(|app: &mut ModBuilderApp| {
                app.refresh_mods();
                app.addon_registry_needs_refresh = true;
            })),
            &description,
        );
    }
}

fn run_setup(plan: SetupPlan, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
    let gitea = plan.gitea.ok_or("Gitea is not configured: set it up in Settings or untick Create Git repo.")?;
    let args = CreateArgs {
        name: &plan.name,
        plugin_type: plan.plugin_type,
        game: &plan.game,
        mod_prefix: &plan.mod_prefix,
        init_git: plan.init_git,
        gitea,
        project_root: &plan.project_root,
    };
    create_mod(&args, &mut |line, _warning| emit(line)).map(|_| ()).map_err(|e| e.to_string())
}

pub fn mod_addon_count(mods_dir: &Path, mod_name: &str) -> usize {
    let mut registry = AddonNodeRegistry::new(mods_dir);
    registry.load();
    registry.get_mod_allocations(mod_name).len()
}

pub fn run_delete(plan: DeletePlan, delete: HttpDelete, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
    if plan.also_gitea {
        emit(&format!("Deleting remote Gitea repo for {}...", plan.name));
        emit(&gitea_delete_repo(&plan.mod_dir, &plan.token, delete).map_err(|e| e.to_string())?);
    }
    if plan.also_addon_nodes {
        emit("Removing AddonNode allocations from global registry...");
        let mut registry = AddonNodeRegistry::new(&plan.mods_dir);
        registry.load();
        let removed = registry.release_mod(&plan.name);
        if removed > 0 {
            emit(&format!("Removed {removed} AddonNode allocation(s)."));
        }
    }
    emit(&format!("Deleting local directory: {}", plan.mod_dir.display()));
    remove_tree(&plan.mod_dir).map_err(|e| format!("{}: {e}", plan.mod_dir.display()))?;
    emit(&format!("Deleted {}.", plan.name));
    Ok(())
}

/// `rmtree` that clears read-only attributes (git object files) and retries.
fn remove_tree(dir: &Path) -> std::io::Result<()> {
    if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
        return Ok(());
    }
    for file in mk_build::undeploy::rglob_files(dir) {
        if let Ok(meta) = std::fs::metadata(&file) {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(&file, perms);
        }
    }
    std::fs::remove_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ModEntry;
    use mk_core::settings::ToolkitSettings;
    use serde_json::json;
    use std::fs;

    #[test]
    fn setup_plan_adds_prefix_and_forwards_gitea() {
        let tmp = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(tmp.path().join("s.json"), tmp.path().join("e.json"));
        settings.mod_prefix = "B21".into();
        settings.gitea = json!({"url": "https://g", "username": "me", "orgs": {"fo4": "Org"}}).as_object().unwrap().clone();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), Some(settings));
        assert!(app.setup_plan().is_none());
        app.new_mod_name = " Thing ".into();
        let plan = app.setup_plan().unwrap();
        assert_eq!((plan.name.as_str(), plan.plugin_type, plan.init_git), ("B21_Thing", "esl", true));
        assert_eq!(plan.gitea.unwrap().org, "Org");
        app.new_mod_name = "B21_Other".into();
        app.create_git_repo = false;
        app.create_plugin_type_idx = 0;
        let plan = app.setup_plan().unwrap();
        assert_eq!((plan.name.as_str(), plan.plugin_type), ("B21_Other", "esp"));
        assert_eq!(plan.gitea.unwrap().url, "");
    }

    #[test]
    fn setup_without_gitea_fails_before_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        app.new_mod_name = "X".into();
        let plan = app.setup_plan().unwrap();
        assert!(plan.gitea.is_none());
        assert!(run_setup(plan, &mut |_| {}).unwrap_err().contains("Gitea is not configured"));
        assert!(!tmp.path().join("mods").exists());
    }

    #[test]
    fn setup_creates_the_mod_without_git() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        app.new_mod_name = "_New".into();
        app.create_git_repo = false;
        let plan = app.setup_plan().unwrap();
        assert_eq!(plan.name, "_New");
        run_setup(plan, &mut |_| {}).unwrap();
        assert!(tmp.path().join("mods").join("_New").join("yaml").is_dir());
    }

    #[test]
    fn delete_removes_folder_read_only_files_and_registry_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let mods = tmp.path().join("mods");
        let mod_dir = mods.join("B21_Gone");
        fs::create_dir_all(mod_dir.join(".git").join("objects")).unwrap();
        let locked = mod_dir.join(".git").join("objects").join("ab");
        fs::write(&locked, "x").unwrap();
        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&locked, perms).unwrap();
        let mut registry = AddonNodeRegistry::new(&mods);
        registry.register(5000, "B21_Gone", "Gone_Node", "fo4");
        registry.register(5001, "B21_Kept", "Kept_Node", "fo4");
        registry.save().unwrap();
        assert_eq!(mod_addon_count(&mods, "B21_Gone"), 1);

        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        app.mods = vec![ModEntry { name: "B21_Gone".into(), kind: ModKind::Mod, deployed: false }];
        let plan = app.delete_plan().unwrap();
        assert!(plan.also_addon_nodes && !plan.also_gitea);
        let mut lines = Vec::new();
        run_delete(plan, &|_, _| unreachable!(), &mut |l| lines.push(l.to_string())).unwrap();
        assert!(!mod_dir.exists());
        assert_eq!(mod_addon_count(&mods, "B21_Gone"), 0);
        assert_eq!(mod_addon_count(&mods, "B21_Kept"), 1);
        assert_eq!(lines[1], "Removed 1 AddonNode allocation(s).");
        assert_eq!(lines.last().unwrap(), "Deleted B21_Gone.");
    }
}
