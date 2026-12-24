use std::fs;
use std::path::{Path, PathBuf};

use log::Level;
use mk_build::git_ops::GiteaSettings;
use mk_build::scaffold::{MigrateArgs, migrate_mod, serialize_plugin};
use mk_core::game_profiles::PROFILES;

use crate::addon_registry::AddonNodeRegistry;
use crate::app::ModBuilderApp;
use crate::mod_info::plugin_ext;
use crate::settings;

pub struct MigratePlan {
    pub source_dir: String,
    pub name: String,
    pub game: String,
    /// Empty when the prefix is not added (then the name is not checked against it).
    pub mod_prefix: String,
    pub init_git: bool,
    pub gitea: Option<GiteaSettings>,
    pub project_root: PathBuf,
}

pub fn run_migrate(plan: MigratePlan, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
    let gitea = plan.gitea.ok_or("Gitea is not configured: set it up in Settings or untick Create Git repo.")?;
    let args = MigrateArgs {
        source_dir: &plan.source_dir,
        name: Some(&plan.name),
        game: &plan.game,
        mod_prefix: &plan.mod_prefix,
        init_git: plan.init_git,
        gitea,
        project_root: &plan.project_root,
    };
    migrate_mod(&args, &mut |line, _| emit(line)).map(|_| ()).map_err(|e| e.to_string())
}

/// Import CK Changes: serialize the plugin into `_import_tmp`, then swap it in as `yaml/`.
pub fn run_import(mod_dir: &Path, plugin: Result<PathBuf, String>, game: &str, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
    let plugin = plugin?;
    if !plugin.is_file() {
        return Err(format!("{} not found", plugin.display()));
    }
    let temp = mod_dir.join("_import_tmp");
    if temp.is_dir() {
        fs::remove_dir_all(&temp).map_err(|e| e.to_string())?;
    }
    let result = (|| {
        serialize_plugin(&plugin, &temp, game, emit)?;
        let yaml = mod_dir.join("yaml");
        if yaml.is_dir() {
            fs::remove_dir_all(&yaml).map_err(|e| e.to_string())?;
        }
        fs::rename(&temp, &yaml).map_err(|e| e.to_string())?;
        emit(&format!("Imported CK changes to: {}", yaml.display()));
        Ok(())
    })();
    if temp.is_dir() {
        let _ = fs::remove_dir_all(&temp);
    }
    result
}

impl ModBuilderApp {
    pub fn migrate_plan(&self) -> Option<MigratePlan> {
        let source_dir = self.migrate_src_dir.trim().to_string();
        if source_dir.is_empty() {
            return None;
        }
        let base = Path::new(source_dir.trim_end_matches(['/', '\\'])).file_name().map(|n| n.to_string_lossy().into_owned());
        let mut name = match self.migrate_name_override.trim() {
            "" => base.unwrap_or_default(),
            name => name.to_string(),
        };
        let prefix = format!("{}_", self.mod_prefix());
        if self.migrate_add_prefix && !name.starts_with(&prefix) {
            name = prefix + &name;
        }
        let game = PROFILES.get(self.migrate_game_idx).map_or("fo4", |p| p.id).to_string();
        let env = self.gitea_env(self.migrate_git_repo, Some(&game));
        Some(MigratePlan {
            source_dir,
            name,
            mod_prefix: if self.migrate_add_prefix { self.mod_prefix() } else { String::new() },
            init_git: self.migrate_git_repo,
            gitea: env.is_some().then(|| settings::gitea_settings(&env)),
            project_root: self.project_root.clone(),
            game,
        })
    }

    pub fn on_migrate(&mut self) {
        let Some(plan) = self.migrate_plan() else { return };
        let description = format!("Migrating {}", plan.name);
        self.run_fn(Box::new(move |emit| run_migrate(plan, emit)), Some(Box::new(|app: &mut ModBuilderApp| app.refresh_mods())), &description);
    }

    pub fn on_import(&mut self) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let name = self.selected_mod().to_string();
        let game = self.mod_game();
        let file = format!("{name}.{}", plugin_ext(&mod_dir));
        let plugin = if self.import_src_idx == 1 {
            Ok(mod_dir.join(&file))
        } else {
            self.resolve_game_data_path(&game).map(|data| data.join(&file))
        };
        let description = format!("Importing CK changes for {name}");
        self.run_fn(Box::new(move |emit| run_import(&mod_dir, plugin, &game, emit)), None, &description);
    }

    pub fn refresh_addon_registry_view(&mut self) {
        let mut registry = AddonNodeRegistry::new(&self.mods_dir);
        registry.load();
        let entries = registry.items();
        let selected = self.addon_registry_selected.filter(|s| entries.iter().any(|(i, _)| i == s)).or(entries.first().map(|(i, _)| *i));
        let stale = entries.iter().filter(|(_, info)| AddonNodeRegistry::is_stale(&self.mods_dir, info)).count();
        self.addon_registry_status = format!("{} allocation(s), {stale} stale, next={}", entries.len(), registry.next_index());
        self.addon_registry_entries = entries;
        self.addon_registry_selected = selected;
        self.addon_registry_needs_refresh = false;
    }

    pub fn on_addon_registry_remove_selected(&mut self) {
        let Some(index) = self.addon_registry_selected else { return };
        let mut registry = AddonNodeRegistry::new(&self.mods_dir);
        if !registry.remove(index) {
            self.log(Level::Error, format!("Failed to remove addon registry entry {index}"));
        }
        self.refresh_addon_registry_view();
    }

    pub fn on_addon_registry_prune_stale(&mut self) {
        AddonNodeRegistry::new(&self.mods_dir).release_stale();
        self.refresh_addon_registry_view();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::mod_lifecycle::mod_addon_count;
    use mk_core::settings::ToolkitSettings;

    #[test]
    fn registry_view_loads_status_and_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let mods = tmp.path().join("mods");
        fs::create_dir_all(mods.join("B21_Test")).unwrap();
        fs::write(
            mods.join(".addon_registry.json"),
            r#"{"version": 1, "allocations": {"20000": {"mod": "B21_Test", "editor_id": "B21_Test_Node", "game": "fo4"},
                "20005": {"mod": "B21_Gone", "editor_id": "B21_Gone_Node", "game": "fo4"}}, "next_index": 20006}"#,
        )
        .unwrap();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        app.refresh_addon_registry_view();
        assert_eq!(app.addon_registry_status, "2 allocation(s), 1 stale, next=20006");
        assert_eq!(app.addon_registry_selected, Some(20000));
        assert_eq!(app.addon_registry_entries[0].1["editor_id"], "B21_Test_Node");
        assert_eq!(mod_addon_count(&mods, "B21_Test"), 1);

        app.on_addon_registry_prune_stale();
        assert!(app.addon_registry_status.starts_with("1 allocation(s), 0 stale, next="), "{}", app.addon_registry_status);
        app.on_addon_registry_remove_selected();
        assert!(app.addon_registry_status.starts_with("0 allocation(s), 0 stale, next="), "{}", app.addon_registry_status);
        assert_eq!(app.addon_registry_selected, None);
    }

    #[test]
    fn migrate_plan_names_prefix_and_game() {
        let tmp = tempfile::tempdir().unwrap();
        let mut settings = ToolkitSettings::from_path(tmp.path().join("s.json"), tmp.path().join("e.json"));
        settings.mod_prefix = "B21".into();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), Some(settings));
        assert!(app.migrate_plan().is_none());
        app.migrate_src_dir = "C:/Mods/PlasmaCaster/".into();
        app.migrate_git_repo = false;
        app.migrate_game_idx = 1;
        let plan = app.migrate_plan().unwrap();
        assert_eq!((plan.name.as_str(), plan.game.as_str(), plan.mod_prefix.as_str()), ("B21_PlasmaCaster", "skyrimse", "B21"));
        app.migrate_add_prefix = false;
        app.migrate_name_override = "Other".into();
        let plan = app.migrate_plan().unwrap();
        assert_eq!((plan.name.as_str(), plan.mod_prefix.as_str()), ("Other", ""));
    }
}
