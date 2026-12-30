//! Each action captures a plan on the UI thread and the job runs it; path errors surface inside the job.

use std::path::{Path, PathBuf};

use log::Level;
use mk_build::deployer::{DeployOptions, DeployResult, deploy_mod};
use mk_build::error::BuildError;
use mk_build::hooks_native::NativeHooks;
use mk_build::ini::{self, IniFlavor};
use mk_build::loose_deploy::{LooseDeployOptions, deploy_loose_assets};
use mk_build::loose_files::{import_loose_assets, undeploy_loose_assets};
use mk_build::undeploy::{UndeployOptions, undeploy_mod};

use crate::actions::xse::{build_for_deploy, command_runner, parse_build_env};
use crate::app::ModBuilderApp;
use crate::mod_info::{ModKind, creation_only_masters};
use crate::settings::PC_RES_VALUES;

pub type DeployFn<'a> = &'a dyn Fn(&DeployOptions, &mut dyn FnMut(&str)) -> Result<DeployResult, BuildError>;
pub type UndeployFn<'a> = &'a dyn Fn(&UndeployOptions, &mut dyn FnMut(&str)) -> Result<Vec<String>, BuildError>;

fn res(idx: usize) -> u32 {
    PC_RES_VALUES.get(idx).copied().unwrap_or(0)
}

pub struct DeployPlan {
    pub mod_name: String,
    pub game: String,
    pub game_data: Result<PathBuf, String>,
    pub targets: Result<Vec<PathBuf>, String>,
    pub project_root: PathBuf,
    pub is_xse_only: bool,
    pub skip_build: bool,
    pub skip_pack: bool,
    pub skip_papyrus_compile: bool,
    pub skip_validation: bool,
    pub esp_only: bool,
    pub xbox: bool,
    pub ps: bool,
    pub preserve_xse_inis: bool,
    pub expanded_archives: bool,
    pub include_patches: bool,
    pub pc_res: (u32, u32),
    pub xbox_res: (u32, u32),
    pub ps_res: (u32, u32),
    pub archive_max_size_gb: f64,
    pub archive_workers: usize,
    pub move_archives: bool,
    pub update_fo4_archive_ini: bool,
    pub lz4: bool,
    pub faster_archives: Option<bool>,
    pub custom_ini: PathBuf,
    pub base_ini: PathBuf,
}

impl DeployPlan {
    /// Only target 0 builds, packs and compiles; archives are moved straight into the target only with a single target.
    pub fn options(&self, index: usize, target: &Path, count: usize) -> Result<DeployOptions<'static>, String> {
        let first = index == 0;
        Ok(DeployOptions {
            game: self.game.clone(),
            game_data_dir: self.game_data.clone()?,
            deploy_data_dir: Some(target.to_path_buf()),
            skip_build: self.skip_build || !first,
            skip_pack: self.skip_pack || !first,
            skip_papyrus_compile: self.skip_papyrus_compile || !first,
            esp_only: self.esp_only,
            no_esp: self.is_xse_only,
            xbox: self.xbox,
            ps: self.ps,
            preserve_xse_inis: self.preserve_xse_inis,
            pc_max_res: self.pc_res.0,
            pc_effects_max_res: Some(self.pc_res.1),
            xbox_max_res: self.xbox_res.0,
            xbox_effects_max_res: Some(self.xbox_res.1),
            ps_max_res: self.ps_res.0,
            ps_effects_max_res: Some(self.ps_res.1),
            skip_validation: self.skip_validation,
            patches: (!self.is_xse_only && self.include_patches).then(|| vec!["all".to_string()]),
            project_root: Some(self.project_root.clone()),
            resource_dir: Some(self.project_root.join("resource")),
            archive_max_bytes: Some(mk_build::archive_plan::gib_to_bytes(self.archive_max_size_gb).map_err(|e| e.to_string())?),
            expanded_archives: self.expanded_archives,
            lz4: self.lz4,
            faster_archives: self.faster_archives,
            archive_workers: self.archive_workers,
            archive_transfer_mode: if self.move_archives && count == 1 { "move" } else { "copy" }.into(),
            pack_archives_to_deploy_target: self.move_archives && count == 1,
            ..DeployOptions::default()
        })
    }

    pub fn run(&self, deploy: DeployFn, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
        let targets = self.targets.clone()?;
        for (index, target) in targets.iter().enumerate() {
            emit(&format!("Destination {}/{}: {}", index + 1, targets.len(), target.display()));
            let result = deploy(&self.options(index, target, targets.len())?, emit).map_err(|e| e.to_string())?;
            if self.update_fo4_archive_ini && self.game == "fo4" && !self.is_xse_only {
                let names = &result.archives_deployed;
                let registered = ini::register_runtime_archives(names, &self.custom_ini, &self.base_ini, IniFlavor::Builder)
                    .map_err(|e| e.to_string())?;
                if !registered.is_empty() {
                    emit(&format!("Updated Fallout4Custom.ini archive entries: {}", registered.join(", ")));
                } else if !names.is_empty() {
                    emit("Fallout4Custom.ini archive entries already current");
                }
            }
        }
        Ok(())
    }
}

/// Deploy DLL Only: the staged extender tree (and compiled scripts), nothing built or packed.
pub struct XseDeployPlan {
    pub mod_name: String,
    pub game: String,
    pub game_data: Result<PathBuf, String>,
    pub targets: Result<Vec<PathBuf>, String>,
    pub project_root: PathBuf,
    pub skip_papyrus_compile: bool,
    pub preserve_xse_inis: bool,
}

impl XseDeployPlan {
    pub fn options(&self, index: usize, target: &Path) -> Result<DeployOptions<'static>, String> {
        Ok(DeployOptions {
            game: self.game.clone(),
            game_data_dir: self.game_data.clone()?,
            deploy_data_dir: Some(target.to_path_buf()),
            skip_build: true,
            skip_pack: true,
            no_esp: true,
            skip_papyrus_compile: self.skip_papyrus_compile || index > 0,
            preserve_xse_inis: self.preserve_xse_inis,
            pc_effects_max_res: Some(0),
            xbox_effects_max_res: Some(0),
            ps_effects_max_res: Some(0),
            project_root: Some(self.project_root.clone()),
            resource_dir: Some(self.project_root.join("resource")),
            ..DeployOptions::default()
        })
    }

    pub fn run(&self, deploy: DeployFn, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
        let targets = self.targets.clone()?;
        for (index, target) in targets.iter().enumerate() {
            emit(&format!("Destination {}/{}: {}", index + 1, targets.len(), target.display()));
            deploy(&self.options(index, target)?, emit).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

pub struct UndeployPlan {
    pub mod_name: String,
    pub game: String,
    pub targets: Result<Vec<PathBuf>, String>,
    pub project_root: PathBuf,
    pub no_esp: bool,
    pub include_patches: bool,
    /// FO4, not in folder mode, not extender-only: drop the mod's BA2s from Fallout4Custom.ini.
    pub cleanup_fo4_archive_ini: bool,
    pub custom_ini: PathBuf,
}

impl UndeployPlan {
    pub fn options(&self, target: &Path) -> UndeployOptions {
        UndeployOptions {
            game: self.game.clone(),
            game_data_dir: target.to_path_buf(),
            no_esp: self.no_esp,
            dry_run: false,
            source: None,
            patches: (!self.no_esp && self.include_patches).then(|| vec!["all".to_string()]),
            project_root: Some(self.project_root.clone()),
        }
    }

    pub fn run(&self, undeploy: UndeployFn, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
        let targets = self.targets.clone()?;
        for (index, target) in targets.iter().enumerate() {
            emit(&format!("Destination {}/{}: {}", index + 1, targets.len(), target.display()));
            let removed = undeploy(&self.options(target), emit).map_err(|e| e.to_string())?;
            if self.cleanup_fo4_archive_ini {
                let mut names: Vec<String> = removed
                    .iter()
                    .map(Path::new)
                    .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ba2")))
                    .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .collect();
                names.extend(
                    ini::archive_names_for_plugins(&[self.mod_name.as_str()], &self.custom_ini, IniFlavor::Builder)
                        .map_err(|e| e.to_string())?,
                );
                let removed = ini::remove_archives(&ini::unique_archive_names(&names), &self.custom_ini).map_err(|e| e.to_string())?;
                if !removed.is_empty() {
                    emit(&format!("Removed Fallout4Custom.ini archive entries: {}", removed.join(", ")));
                }
            }
        }
        Ok(())
    }
}

pub struct LoosePlan {
    pub mod_name: String,
    pub game: String,
    pub game_data: Result<PathBuf, String>,
    pub targets: Result<Vec<PathBuf>, String>,
    pub project_root: PathBuf,
    pub skip_build: bool,
    pub skip_validation: bool,
    pub skip_papyrus_compile: bool,
    pub preserve_xse_inis: bool,
    pub pc_res: (u32, u32),
    pub workers: usize,
}

impl LoosePlan {
    pub fn options<'a>(&'a self, index: usize, game_data: &'a Path, target: &'a Path) -> LooseDeployOptions<'a> {
        let mut options = LooseDeployOptions::new(&self.game, game_data, &self.project_root);
        options.deploy_data_dir = Some(target);
        options.skip_build = self.skip_build || index > 0;
        options.skip_validation = self.skip_validation;
        options.skip_papyrus_compile = self.skip_papyrus_compile || index > 0;
        options.preserve_xse_inis = self.preserve_xse_inis;
        options.pc_max_res = self.pc_res.0;
        options.pc_effects_max_res = Some(self.pc_res.1);
        options.workers = self.workers;
        options
    }

    pub fn run(&self, emit: &mut dyn FnMut(&str)) -> Result<(), String> {
        let game_data = self.game_data.clone()?;
        let targets = self.targets.clone()?;
        for (index, target) in targets.iter().enumerate() {
            emit(&format!("Destination {}/{}: {}", index + 1, targets.len(), target.display()));
            deploy_loose_assets(&self.mod_name, &self.options(index, &game_data, target), &NativeHooks, emit)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Undeploy Loose: the manifest is kept until the last target.
pub fn run_undeploy_loose(
    mod_name: &str,
    targets: Result<Vec<PathBuf>, String>,
    project_root: &Path,
    emit: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let targets = targets?;
    for (index, target) in targets.iter().enumerate() {
        emit(&format!("Destination {}/{}: {}", index + 1, targets.len(), target.display()));
        undeploy_loose_assets(mod_name, Some(target), project_root, false, index + 1 < targets.len(), emit)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn deploy_with(mod_name: String) -> impl Fn(&DeployOptions, &mut dyn FnMut(&str)) -> Result<DeployResult, BuildError> {
    move |options, emit| deploy_mod(&mod_name, options, &NativeHooks, emit)
}

pub fn undeploy_with(mod_name: String) -> impl Fn(&UndeployOptions, &mut dyn FnMut(&str)) -> Result<Vec<String>, BuildError> {
    move |options, emit| undeploy_mod(&mod_name, options, &NativeHooks, emit)
}

impl ModBuilderApp {
    /// An unverified mod that masters DLC or Creation Club plugins gets a warning (the build still runs).
    pub fn warn_creation_only_masters(&mut self) {
        if self.ms.verified_creation {
            return;
        }
        let Some(dir) = self.selected_mod_dir() else { return };
        let restricted = creation_only_masters(&dir, &self.mod_game());
        if !restricted.is_empty() {
            self.log(
                Level::Warn,
                format!(
                    "{} masters {} — only a verified Bethesda Creation may depend on DLC or Creation Club plugins. \
                     Tick 'Verified Creation' if this mod is one.",
                    self.selected_mod(),
                    restricted.join(", ")
                ),
            );
        }
    }

    fn pc_res_pair(&self) -> (u32, u32) {
        let ms = &self.ms;
        (res(ms.pc_max_res_idx), res(ms.pc_effects_max_res_idx.unwrap_or(ms.pc_max_res_idx)))
    }

    pub fn deploy_plan(&self) -> Option<DeployPlan> {
        let mod_name = self.selected_mod().to_string();
        if mod_name.is_empty() {
            return None;
        }
        let game = self.mod_game();
        let ms = &self.ms;
        let pair = |on: bool, max: usize, effects: Option<usize>| {
            if on { (res(max), res(effects.unwrap_or(max))) } else { (0, 0) }
        };
        Some(DeployPlan {
            game_data: self.resolve_game_data_path(&game),
            targets: self.resolve_deploy_data_paths(&game),
            project_root: self.project_root.clone(),
            is_xse_only: self.selected_kind() == ModKind::Xse,
            skip_build: ms.skip_build,
            skip_pack: ms.skip_pack,
            skip_papyrus_compile: ms.skip_papyrus_compile,
            skip_validation: ms.skip_validation,
            esp_only: ms.esp_only,
            xbox: ms.xbox,
            ps: ms.ps,
            preserve_xse_inis: ms.preserve_xse_inis,
            expanded_archives: ms.expanded_archives,
            include_patches: ms.deploy_patches,
            pc_res: self.pc_res_pair(),
            xbox_res: pair(ms.xbox, ms.xbox_max_res_idx, ms.xbox_effects_max_res_idx),
            ps_res: pair(ms.ps, ms.ps_max_res_idx, ms.ps_effects_max_res_idx),
            archive_max_size_gb: self.archive_max_size_gb(),
            archive_workers: self.asset_workers(),
            move_archives: self.move_archives,
            update_fo4_archive_ini: ms.update_fo4_archive_ini && !ms.deploy_to_mo2,
            lz4: ms.lz4_archives && game == "fo4",
            faster_archives: if game == "fo4" { ms.faster_archives_choice() } else { None },
            custom_ini: ini::default_custom_ini(),
            base_ini: ini::default_game_ini(),
            mod_name,
            game,
        })
    }

    pub fn on_deploy(&mut self) {
        let Some(plan) = self.deploy_plan() else { return };
        if !plan.is_xse_only {
            self.warn_creation_only_masters();
        }
        let description = format!("Deploying {}", plan.mod_name);
        let build_dir = self.selected_xse_src_dir().filter(|d| plan.is_xse_only && !plan.skip_build && d.join("xmake.lua").is_file());
        let env = parse_build_env(&self.ms.build_env);
        self.run_fn(
            Box::new(move |emit| {
                if let Some(dir) = &build_dir {
                    build_for_deploy(dir, &command_runner(env), emit)?;
                }
                plan.run(&deploy_with(plan.mod_name.clone()), emit)
            }),
            None,
            &description,
        );
    }

    pub fn xse_deploy_plan(&self) -> Option<XseDeployPlan> {
        let mod_name = self.selected_mod().to_string();
        if mod_name.is_empty() {
            return None;
        }
        let game = self.mod_game();
        Some(XseDeployPlan {
            game_data: self.resolve_game_data_path(&game),
            targets: self.resolve_deploy_data_paths(&game),
            project_root: self.project_root.clone(),
            skip_papyrus_compile: self.ms.skip_papyrus_compile,
            preserve_xse_inis: self.ms.preserve_xse_inis,
            mod_name,
            game,
        })
    }

    pub fn on_xse_deploy(&mut self) {
        let Some(plan) = self.xse_deploy_plan() else { return };
        let xse = crate::mod_info::xse_name_for(&self.mods_dir.join(&plan.mod_name));
        let description = format!("Deploying {xse} plugin {}", plan.mod_name);
        self.run_fn(Box::new(move |emit| plan.run(&deploy_with(plan.mod_name.clone()), emit)), None, &description);
    }

    pub fn undeploy_plan(&self, no_esp_only: bool) -> Option<UndeployPlan> {
        let mod_name = self.selected_mod().to_string();
        if mod_name.is_empty() {
            return None;
        }
        let game = self.mod_game();
        let is_xse_only = self.selected_kind() == ModKind::Xse;
        let no_esp = is_xse_only || no_esp_only;
        Some(UndeployPlan {
            targets: self.resolve_deploy_data_paths(&game),
            project_root: self.project_root.clone(),
            no_esp,
            include_patches: !no_esp_only && self.ms.deploy_patches,
            cleanup_fo4_archive_ini: !no_esp_only && game == "fo4" && !self.ms.deploy_to_mo2 && !is_xse_only,
            custom_ini: ini::default_custom_ini(),
            mod_name,
            game,
        })
    }

    pub fn on_undeploy(&mut self) {
        let Some(plan) = self.undeploy_plan(false) else { return };
        let description = format!("Undeploying {}", plan.mod_name);
        self.run_fn(Box::new(move |emit| plan.run(&undeploy_with(plan.mod_name.clone()), emit)), None, &description);
    }

    pub fn on_xse_undeploy(&mut self) {
        let Some(plan) = self.undeploy_plan(true) else { return };
        let xse = crate::mod_info::xse_name_for(&self.mods_dir.join(&plan.mod_name));
        let description = format!("Undeploying {xse} plugin {}", plan.mod_name);
        self.run_fn(Box::new(move |emit| plan.run(&undeploy_with(plan.mod_name.clone()), emit)), None, &description);
    }

    pub fn loose_plan(&self) -> Option<LoosePlan> {
        let mod_name = self.selected_mod().to_string();
        if mod_name.is_empty() {
            return None;
        }
        let game = self.mod_game();
        Some(LoosePlan {
            game_data: self.resolve_game_data_path(&game),
            targets: self.resolve_deploy_data_paths(&game),
            project_root: self.project_root.clone(),
            skip_build: self.ms.skip_build,
            skip_validation: self.ms.skip_validation,
            skip_papyrus_compile: self.ms.skip_papyrus_compile,
            preserve_xse_inis: self.ms.preserve_xse_inis,
            pc_res: self.pc_res_pair(),
            workers: self.asset_workers(),
            mod_name,
            game,
        })
    }

    pub fn on_deploy_loose(&mut self) {
        let Some(plan) = self.loose_plan() else { return };
        let description = format!("Deploying {} (loose)", plan.mod_name);
        self.run_fn(Box::new(move |emit| plan.run(emit)), None, &description);
    }

    pub fn on_undeploy_loose(&mut self) {
        let mod_name = self.selected_mod().to_string();
        if mod_name.is_empty() {
            return;
        }
        let targets = self.resolve_deploy_data_paths(&self.mod_game());
        let root = self.project_root.clone();
        let description = format!("Undeploying {mod_name} (loose)");
        self.run_fn(Box::new(move |emit| run_undeploy_loose(&mod_name, targets, &root, emit)), None, &description);
    }

    pub fn on_import_loose(&mut self) {
        let mod_name = self.selected_mod().to_string();
        if mod_name.is_empty() {
            return;
        }
        let target = self.resolve_deploy_data_path(&self.mod_game());
        let root = self.project_root.clone();
        let description = format!("Importing loose assets for {mod_name}");
        self.run_fn(
            Box::new(move |emit| {
                import_loose_assets(&mod_name, Some(&target?), &root, emit).map(|_| ()).map_err(|e| e.to_string())
            }),
            None,
            &description,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ModEntry;
    use mk_core::settings::ToolkitSettings;
    use serde_json::json;
    use std::cell::RefCell;
    use std::fs;

    fn app(t: &Path, kind: ModKind) -> ModBuilderApp {
        let mut settings = ToolkitSettings::from_path(t.join("s.json"), t.join("e.json"));
        settings.paths.insert("fo4".into(), json!({"root_dir": t.join("Game").display().to_string()}));
        let mut app = ModBuilderApp::blank(t.to_path_buf(), Some(settings));
        fs::create_dir_all(t.join("mods").join("B21_Test")).unwrap();
        app.mods = vec![ModEntry { name: "B21_Test".into(), kind, deployed: false }];
        app
    }

    fn two_folders(app: &mut ModBuilderApp, t: &Path) {
        app.ms.deploy_to_mo2 = true;
        app.ms.mo2_deploy_dir = t.join("First").display().to_string();
        app.ms.additional_deploy_dirs = vec![t.join("Second").display().to_string()];
    }

    fn fake_deploy(calls: &RefCell<Vec<String>>, archives: &[&str]) -> impl Fn(&DeployOptions, &mut dyn FnMut(&str)) -> Result<DeployResult, BuildError> {
        let archives: Vec<String> = archives.iter().map(|s| s.to_string()).collect();
        move |o, _| {
            calls.borrow_mut().push(format!(
                "{}|build={}|pack={}|compile={}|mode={}|to_target={}|ini={}",
                o.deploy_data_dir.as_ref().unwrap().display(),
                !o.skip_build,
                !o.skip_pack,
                !o.skip_papyrus_compile,
                o.archive_transfer_mode,
                o.pack_archives_to_deploy_target,
                o.preserve_xse_inis
            ));
            Ok(DeployResult { archives_deployed: archives.clone(), ..Default::default() })
        }
    }

    #[test]
    fn deploy_uses_all_folders_and_builds_only_once() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = app(t, ModKind::Mod);
        two_folders(&mut app, t);
        app.move_archives = true;
        app.ms.preserve_xse_inis = true;
        let calls = RefCell::new(Vec::new());
        app.deploy_plan().unwrap().run(&fake_deploy(&calls, &[]), &mut |_| {}).unwrap();
        let first = format!("{}|build=true|pack=true|compile=true|mode=copy|to_target=false|ini=true", t.join("First").display());
        let second = format!("{}|build=false|pack=false|compile=false|mode=copy|to_target=false|ini=true", t.join("Second").display());
        assert_eq!(*calls.borrow(), [first, second]);
    }

    #[test]
    fn deploy_forwards_archive_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = app(t, ModKind::Mod);
        app.ws = json!({"archive_max_size_gb": 2.5, "asset_workers": 6}).as_object().unwrap().clone();
        let plan = app.deploy_plan().unwrap();
        let options = plan.options(0, &t.join("Game").join("Data"), 1).unwrap();
        assert_eq!(options.archive_max_bytes, Some((2.5 * 1024f64.powi(3)) as u64));
        assert!(!options.expanded_archives);
        assert_eq!(options.archive_workers, 6);
        assert_eq!(options.game_data_dir, t.join("Game").join("Data"));
        assert_eq!((options.archive_transfer_mode.as_str(), options.pack_archives_to_deploy_target), ("copy", false));

        app.set_move_archives(true);
        app.ms.expanded_archives = true;
        app.ms.xbox = true;
        app.ms.xbox_max_res_idx = 2;
        app.ms.pc_max_res_idx = 1;
        app.ms.pc_effects_max_res_idx = Some(3);
        let options = app.deploy_plan().unwrap().options(0, &t.join("Game").join("Data"), 1).unwrap();
        assert_eq!((options.archive_transfer_mode.as_str(), options.pack_archives_to_deploy_target), ("move", true));
        assert!(options.expanded_archives);
        assert_eq!((options.pc_max_res, options.pc_effects_max_res), (4096, Some(1024)));
        assert_eq!((options.xbox_max_res, options.xbox_effects_max_res), (2048, Some(2048)));
        assert_eq!((options.ps_max_res, options.ps_effects_max_res), (0, Some(0)));
        assert_eq!(options.patches, None);
        app.ms.deploy_patches = true;
        assert_eq!(app.deploy_plan().unwrap().options(0, t, 1).unwrap().patches, Some(vec!["all".to_string()]));
    }

    #[test]
    fn deploy_registers_fo4_archive_ini_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = app(t, ModKind::Mod);
        app.ms.update_fo4_archive_ini = true;
        let mut plan = app.deploy_plan().unwrap();
        plan.custom_ini = t.join("Fallout4Custom.ini");
        plan.base_ini = t.join("Fallout4.ini");
        let calls = RefCell::new(Vec::new());
        let mut progress = Vec::new();
        plan.run(&fake_deploy(&calls, &["B21_Test - Main.ba2", "B21_Test - Textures.ba2"]), &mut |l| progress.push(l.to_string()))
            .unwrap();
        assert_eq!(progress.last().unwrap(), "Updated Fallout4Custom.ini archive entries: B21_Test - Main.ba2, B21_Test - Textures.ba2");
        plan.run(&fake_deploy(&calls, &["B21_Test - Main.ba2"]), &mut |l| progress.push(l.to_string())).unwrap();
        assert_eq!(progress.last().unwrap(), "Fallout4Custom.ini archive entries already current");
        app.ms.deploy_to_mo2 = true;
        app.ms.mo2_deploy_dir = "X".into();
        assert!(!app.deploy_plan().unwrap().update_fo4_archive_ini);
    }

    fn custom_ini(t: &Path, archives: &str) -> PathBuf {
        let path = t.join("Fallout4Custom.ini");
        fs::write(&path, format!("[Archive]\nSResourceArchiveList=Fallout4 - Main.ba2, {archives}\nsResourceIndexFileList=B21_Test - Textures.ba2\n")).unwrap();
        path
    }

    #[test]
    fn undeploy_removes_expanded_ini_entries_even_with_the_checkbox_off() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let app = app(t, ModKind::Mod);
        let mut plan = app.undeploy_plan(false).unwrap();
        plan.custom_ini = custom_ini(
            t,
            "B21_Test - Meshes.ba2, B21_Test - Misc.ba2, B21_Test - Materials.ba2, B21_Test - Interface.ba2, B21_Test - LOD1.ba2",
        );
        let mut progress = Vec::new();
        plan.run(&|_, _| Ok(vec!["B21_Test.esp".into()]), &mut |l| progress.push(l.to_string())).unwrap();
        let text = fs::read_to_string(&plan.custom_ini).unwrap();
        assert!(!text.contains("B21_Test") && text.contains("Fallout4 - Main.ba2"));
        assert_eq!(
            progress.last().unwrap(),
            "Removed Fallout4Custom.ini archive entries: B21_Test - Meshes.ba2, B21_Test - Misc.ba2, \
             B21_Test - Materials.ba2, B21_Test - Interface.ba2, B21_Test - LOD1.ba2, B21_Test - Textures.ba2"
        );
    }

    #[test]
    fn undeploy_uses_all_folders_and_skips_ini_in_folder_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = app(t, ModKind::Mod);
        two_folders(&mut app, t);
        let plan = app.undeploy_plan(false).unwrap();
        assert!(!plan.cleanup_fo4_archive_ini);
        let seen = RefCell::new(Vec::new());
        plan.run(&|o, _| {
            seen.borrow_mut().push(o.game_data_dir.clone());
            Ok(Vec::new())
        }, &mut |_| {})
        .unwrap();
        assert_eq!(*seen.borrow(), [t.join("First"), t.join("Second")]);
        let xse = app.undeploy_plan(true).unwrap();
        assert!(xse.no_esp && xse.options(t).patches.is_none());
    }

    #[test]
    fn loose_plan_and_xse_plan_forward_per_target_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = app(t, ModKind::Mod);
        two_folders(&mut app, t);
        app.ws = json!({"asset_workers": 6}).as_object().unwrap().clone();
        app.ms.preserve_xse_inis = true;
        let plan = app.loose_plan().unwrap();
        let (data, target) = (t.join("Game").join("Data"), t.join("Second"));
        let second = plan.options(1, &data, &target);
        assert!(second.skip_build && second.skip_papyrus_compile && second.preserve_xse_inis);
        assert_eq!(second.workers, 6);
        assert!(!plan.options(0, &data, &target).skip_build);
        let xse = app.xse_deploy_plan().unwrap();
        let first = xse.options(0, &target).unwrap();
        assert!(first.no_esp && first.skip_build && first.skip_pack && !first.skip_papyrus_compile && first.preserve_xse_inis);
        assert!(xse.options(1, &target).unwrap().skip_papyrus_compile);
    }

    #[test]
    fn loose_deploy_and_undeploy_into_two_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let mut app = app(t, ModKind::Mod);
        let mod_dir = t.join("mods").join("B21_Test");
        fs::create_dir_all(mod_dir.join("data").join("Scripts")).unwrap();
        fs::write(mod_dir.join("data").join("Scripts").join("B21_Test.pex"), b"script").unwrap();
        fs::write(mod_dir.join("B21_Test.esp"), b"plugin").unwrap();
        two_folders(&mut app, t);
        app.ms.skip_build = true;
        app.ms.skip_papyrus_compile = true;
        app.loose_plan().unwrap().run(&mut |_| {}).unwrap();
        let targets = app.resolve_deploy_data_paths("fo4").unwrap();
        for target in &targets {
            assert_eq!(fs::read(target.join("Scripts").join("B21_Test.pex")).unwrap(), b"script");
            assert_eq!(fs::read(target.join("B21_Test.esp")).unwrap(), b"plugin");
            fs::write(target.join("unrelated.txt"), "keep").unwrap();
        }
        run_undeploy_loose("B21_Test", Ok(targets.clone()), t, &mut |_| {}).unwrap();
        for target in &targets {
            assert!(!target.join("Scripts").join("B21_Test.pex").exists());
            assert!(!target.join("B21_Test.esp").exists());
            assert!(target.join("unrelated.txt").is_file());
        }
        assert!(!mod_dir.join(".loose_manifest.json").exists());
    }

    #[test]
    fn xse_deploy_copies_the_staged_tree_and_shipped_scripts_without_touching_game_data() {
        for xse_only_button in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let t = tmp.path();
            let mod_dir = t.join("mods").join("fusion-map-fo4");
            for (rel, body) in [
                ("F4SE/Plugins/FusionMap.dll", "dll"),
                ("F4SE/Plugins/B21_TalesFromAppalachia_en.txt", "updated translations"),
                ("data/Scripts/FusionMap.pex", "shipped interface"),
            ] {
                fs::create_dir_all(mod_dir.join(rel).parent().unwrap()).unwrap();
                fs::write(mod_dir.join(rel), body).unwrap();
            }
            let target = t.join("MO2").join("fusion-map-fo4");
            let old_table = target.join("F4SE/Plugins/B21_TalesFromAppalachia_en.txt");
            fs::create_dir_all(old_table.parent().unwrap()).unwrap();
            fs::write(&old_table, "stale translations").unwrap();
            let mut app = ModBuilderApp::blank(t.to_path_buf(), None);
            app.mods = vec![ModEntry { name: "fusion-map-fo4".into(), kind: ModKind::Xse, deployed: false }];
            app.ms.deploy_to_mo2 = true;
            app.ms.mo2_deploy_dir = target.display().to_string();
            app.ms.skip_papyrus_compile = true;
            let game_data = t.join("Game").join("Data");
            let deploy = deploy_with("fusion-map-fo4".into());
            if xse_only_button {
                let mut plan = app.xse_deploy_plan().unwrap();
                plan.game_data = Ok(game_data.clone());
                plan.run(&deploy, &mut |_| {}).unwrap();
            } else {
                let mut plan = app.deploy_plan().unwrap();
                plan.game_data = Ok(game_data.clone());
                plan.run(&deploy, &mut |_| {}).unwrap();
            }
            assert_eq!(fs::read_to_string(target.join("Scripts/FusionMap.pex")).unwrap(), "shipped interface");
            assert!(target.join("F4SE/Plugins/FusionMap.dll").is_file());
            assert_eq!(fs::read_to_string(&old_table).unwrap(), "updated translations");
            assert!(!game_data.exists());
        }
    }
}
