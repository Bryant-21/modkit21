use std::path::{Path, PathBuf};

use ck_native::anim_text_data::emit::generate_anim_text_data_from_plugin;
use ck_native::automation::{AnimDataOptions, CkJob, ProcessRunner, export_dialogue, generate_anim_data, run_previs};
use ck_native::native_steps::{NativePrevisMerger, check_plugin_errors_before_animdata};
use mk_build::deployer::{DeployOptions, deploy_mod};
use mk_build::hooks_native::NativeHooks;
use serde_json::Value;

use crate::app::ModBuilderApp;
use crate::mod_info::plugin_ext;

type Emit<'a> = &'a mut (dyn FnMut(&str) + Send);

/// What a CK job needs, captured on the UI thread; `game_dir` errors surface inside the job.
pub struct CkTarget {
    pub mod_name: String,
    pub game: String,
    pub game_dir: Result<PathBuf, String>,
    pub mod_dir: PathBuf,
    pub plugin_ext: String,
}

impl CkTarget {
    fn with_job<T>(&self, f: impl FnOnce(&CkJob) -> Result<T, String>) -> Result<T, String> {
        let game_dir = self.game_dir.clone()?;
        let data = game_dir.join("Data");
        let job = CkJob {
            mod_name: &self.mod_name,
            game: &self.game,
            game_dir: &game_dir,
            game_data_dir: &data,
            mod_dir: &self.mod_dir,
            plugin_ext: &self.plugin_ext,
        };
        f(&job)
    }

    pub fn previs(&self, emit: Emit) -> Result<(), String> {
        self.with_job(|job| {
            let mut warnings = Vec::new();
            let mut on_warning = |line: &str| warnings.push(line.to_string());
            let mut merger = NativePrevisMerger { job, on_warning: &mut on_warning };
            let result = run_previs(job, true, &mut ProcessRunner, &mut merger, emit).map_err(|e| e.to_string());
            for warning in &warnings {
                emit(warning);
            }
            result
        })
    }

    pub fn anim_data(&self, deploy_loose_data: bool, emit: Emit) -> Result<Option<PathBuf>, String> {
        self.with_job(|job| {
            let options = AnimDataOptions { deploy_loose_data, ..AnimDataOptions::default() };
            generate_anim_data(job, &options, &mut ProcessRunner, emit).map_err(|e| e.to_string())
        })
    }

    pub fn export_dialogue(&self, emit: Emit) -> Result<(), String> {
        self.with_job(|job| export_dialogue(job, &mut ProcessRunner, emit).map(|_| ()).map_err(|e| e.to_string()))
    }

    /// Release step: clear stale AnimTextData, deploy to the game, check the plugin, then regenerate it
    /// without deploying loose data.
    pub fn release_anim_data(&self, project_root: &Path, preserve_xse_inis: bool, emit: Emit) -> Result<(), String> {
        let game_dir = self.game_dir.clone()?;
        let data = game_dir.join("Data");
        let animtext = self.mod_dir.join("data").join("meshes").join("AnimTextData");
        if animtext.exists() {
            std::fs::remove_dir_all(&animtext).map_err(|e| e.to_string())?;
            emit(&format!("Cleared stale AnimTextData: {}", animtext.display()));
        }
        let options = DeployOptions {
            game: self.game.clone(),
            game_data_dir: data.clone(),
            preserve_xse_inis,
            project_root: Some(project_root.to_path_buf()),
            resource_dir: Some(project_root.join("resource")),
            ..DeployOptions::default()
        };
        deploy_mod(&self.mod_name, &options, &NativeHooks, emit).map_err(|e| e.to_string())?;
        let plugin = self.mod_dir.join(format!("{}.esp", self.mod_name));
        check_plugin_errors_before_animdata(&plugin, &self.game, vec![self.mod_dir.clone(), data], &mut |_, line| emit(line))
            .map_err(|e| e.to_string())?;
        emit("ESP error check passed before AnimTextData generation.");
        match self.anim_data(false, emit)? {
            Some(path) => emit(&format!("Output: {}", path.display())),
            None => emit("No AnimTextData was generated."),
        }
        Ok(())
    }
}

/// `<mod>.esm/.esp/.esl`, else the first non-hidden plugin in the folder by name.
fn native_plugin(mod_dir: &Path, mod_name: &str) -> Option<PathBuf> {
    if let Some(found) = ["esm", "esp", "esl"].iter().map(|ext| mod_dir.join(format!("{mod_name}.{ext}"))).find(|p| p.is_file()) {
        return Some(found);
    }
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(mod_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            p.is_file() && !name.starts_with('.') && [".esm", ".esp", ".esl"].iter().any(|ext| name.ends_with(ext))
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

/// CK-free AnimTextData: writes bucket files next to the mod's loose meshes.
pub fn run_native_anim_data(mod_dir: &Path, mod_name: &str, game: &str, extracted_dir: Option<PathBuf>, emit: Emit) -> Result<(), String> {
    let Some(plugin) = native_plugin(mod_dir, mod_name) else {
        emit(&format!("No .esm/.esp/.esl found in {}", mod_dir.display()));
        return Ok(());
    };
    let mut meshes = mod_dir.join("data").join("Meshes");
    if !meshes.is_dir() && mod_dir.join("data").join("meshes").is_dir() {
        meshes = mod_dir.join("data").join("meshes");
    }
    if !meshes.is_dir() {
        emit(&format!("No loose meshes at {}", mod_dir.join("data").join("Meshes").display()));
        return Ok(());
    }
    let base = extracted_dir.map(|d| d.join("Meshes")).filter(|d| d.is_dir());
    if base.is_none() {
        emit("WARNING: no base meshes (set extracted_dir in Settings → Paths); weapon/character subgraphs will be skipped");
    }
    let base_text = base.as_ref().map_or("None".to_string(), |b| b.display().to_string());
    emit(&format!("CK-free AnimTextData from {} (base={base_text})", plugin.file_name().unwrap_or_default().to_string_lossy()));
    let count = generate_anim_text_data_from_plugin(&plugin, game, &meshes, &meshes, base.as_deref(), &[], None, None, emit)?;
    emit(&format!("Wrote {count} AnimTextData bucket file(s) → {}", meshes.join("AnimTextData").display()));
    Ok(())
}

impl ModBuilderApp {
    pub fn ck_target(&self) -> Option<CkTarget> {
        let mod_dir = self.selected_mod_dir()?;
        let game = self.mod_game();
        Some(CkTarget {
            mod_name: self.selected_mod().to_string(),
            game_dir: self.resolve_game_dir_path(&game),
            plugin_ext: plugin_ext(&mod_dir).to_string(),
            mod_dir,
            game,
        })
    }

    pub fn on_utils_previs(&mut self) {
        let Some(target) = self.ck_target() else { return };
        let description = format!("Generating previs for {}", target.mod_name);
        self.run_fn(Box::new(move |emit| target.previs(emit)), None, &description);
    }

    pub fn on_utils_anim_data(&mut self) {
        let Some(target) = self.ck_target() else { return };
        let description = format!("Generating anim data for {}", target.mod_name);
        self.run_fn(Box::new(move |emit| target.anim_data(true, emit).map(|_| ())), None, &description);
    }

    pub fn on_utils_export_dialogue(&mut self) {
        let Some(target) = self.ck_target() else { return };
        let description = format!("Exporting dialogue for {}", target.mod_name);
        self.run_fn(Box::new(move |emit| target.export_dialogue(emit)), None, &description);
    }

    pub fn on_utils_native_anim_data(&mut self) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let name = self.selected_mod().to_string();
        let game = self.mod_game();
        let extracted = self
            .toolkit
            .as_ref()
            .and_then(|s| s.get_game_paths(&game).get("extracted_dir").and_then(Value::as_str).map(str::to_string))
            .filter(|d| !d.is_empty())
            .map(PathBuf::from);
        let description = format!("Generating native anim data for {name}");
        self.run_fn(Box::new(move |emit| run_native_anim_data(&mod_dir, &name, &game, extracted, emit)), None, &description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn native_plugin_prefers_the_mod_name_and_skips_hidden_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join(".regen_land_cache.esm"), b"x").unwrap();
        fs::write(dir.join("Zeta.esp"), b"x").unwrap();
        assert_eq!(native_plugin(dir, "B21_A"), Some(dir.join("Zeta.esp")));
        fs::write(dir.join("B21_A.esl"), b"x").unwrap();
        assert_eq!(native_plugin(dir, "B21_A"), Some(dir.join("B21_A.esl")));
    }

    #[test]
    fn native_anim_data_reports_missing_inputs_without_failing() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lines = Vec::new();
        run_native_anim_data(tmp.path(), "B21_A", "fo4", None, &mut |l| lines.push(l.to_string())).unwrap();
        assert!(lines[0].starts_with("No .esm/.esp/.esl found in"));
        fs::write(tmp.path().join("B21_A.esp"), b"x").unwrap();
        run_native_anim_data(tmp.path(), "B21_A", "fo4", None, &mut |l| lines.push(l.to_string())).unwrap();
        assert!(lines[1].starts_with("No loose meshes at"));
    }
}
