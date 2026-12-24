//! `modkit setup`: writes toolkit_settings.json and .env from a small ImGui window (`setup_window`) over the same form model.

use super::GroupArgs;
use super::setup_window;
use crate::error::CliError;
use crate::output::Ctx;
use clap::Parser;
use clap::error::ErrorKind;
use mk_core::env_sync::{self, ENV_KEY_MAP};
use mk_core::game_profiles::{self, PROFILES};
use mk_core::path_detector::{detect_game_path, validate_game_path};
use mk_core::settings::ToolkitSettings;
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "setup", disable_help_flag = true, disable_version_flag = true)]
struct SetupCli {
    #[arg(long)]
    force: bool,
    /// Render the window headlessly to a PNG instead of opening it (functional smoke check).
    #[arg(long, hide = true)]
    screenshot: Option<PathBuf>,
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <SetupCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, _ctx: &Ctx) -> Result<(), CliError> {
    if args.args.iter().any(|a| a == "--help") {
        return super::stub("setup", &args.args);
    }
    let cli = match SetupCli::try_parse_from(std::iter::once("setup").chain(args.args.iter().map(String::as_str))) {
        Ok(cli) => cli,
        Err(e) if e.kind() == ErrorKind::DisplayHelp => return super::stub("setup", &args.args),
        Err(e) => {
            let rendered = e.render().to_string();
            let first = rendered.lines().next().unwrap_or_default();
            return Err(CliError::usage(first.trim_start_matches("error: ").to_string()));
        }
    };
    let settings = ToolkitSettings::open(Default::default());
    let env_path = env_sync::default_env_path();
    let env = env_sync::parse_env_file(&env_path).map_err(CliError::io)?;
    let form = SetupForm::load(&settings, &env, detect_game_path);
    let confirm_reopen = settings.setup_complete && !cli.force;
    let outcome = match cli.screenshot {
        Some(png) => setup_window::screenshot(settings, form, env_path, confirm_reopen, &png),
        None => setup_window::run(settings, form, env_path, confirm_reopen),
    }
    .map_err(CliError::failed)?;
    if let Some(written) = outcome {
        println!("Saved setup and wrote {}", written.display());
        println!("Setup complete.");
    } else {
        println!("Setup cancelled.");
    }
    Ok(())
}

/// One game row of the window: the Tk `enabled` / `root` / `extracted` variables.
#[derive(Debug, Clone, PartialEq)]
pub struct GameRow {
    pub id: &'static str,
    pub display_name: &'static str,
    pub enabled: bool,
    pub root: String,
    pub extracted: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetupForm {
    pub rows: Vec<GameRow>,
    pub default_game: String,
    pub mod_prefix: String,
}

impl SetupForm {
    /// Rows for every profile that has `.env` path keys (FO76 included); the default game is
    /// restricted to moddable profiles. `.env` values win over saved settings, then auto-detection.
    pub fn load(settings: &ToolkitSettings, env: &[(String, String)], detect: impl Fn(&str) -> Option<String>) -> Self {
        let env_text = |key: &str| env_sync::env_value(env, key).filter(|v| !v.is_empty()).map(str::to_owned);
        let profiles: Vec<_> = PROFILES.iter().filter_map(|p| ENV_KEY_MAP.iter().find(|k| k.0 == p.id).map(|k| (p, k))).collect();
        let default_game = env_text("DEFAULT_GAME").unwrap_or_else(|| settings.get_active_game().to_owned());
        let default_game = if profiles.iter().any(|(p, _)| p.id == default_game && p.is_moddable) { default_game } else { "fo4".to_owned() };
        let mod_prefix = env_text("MOD_PREFIX")
            .or_else(|| Some(settings.mod_prefix.clone()).filter(|p| !p.is_empty()))
            .unwrap_or_else(|| "B21".to_owned());
        let rows = profiles
            .into_iter()
            .map(|(profile, (_, root_key, extracted_key))| {
                let saved = settings.get_game_paths(profile.id);
                let saved_text = |field: &str| saved.get(field).and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_owned);
                let root = env_text(root_key).or_else(|| saved_text("root_dir")).or_else(|| detect(profile.id)).unwrap_or_default();
                let extracted = env_text(extracted_key).or_else(|| saved_text("extracted_dir")).unwrap_or_default();
                GameRow {
                    id: profile.id,
                    display_name: profile.display_name,
                    enabled: !root.is_empty() || profile.id == default_game,
                    root,
                    extracted,
                }
            })
            .collect();
        Self { rows, default_game, mod_prefix }
    }

    /// Display names of enabled rows whose install folder does not validate (the "Save anyway?" prompt).
    pub fn invalid_roots(&self) -> Vec<&'static str> {
        self.rows
            .iter()
            .filter(|r| r.enabled && !r.root.trim().is_empty() && !validate_game_path(r.id, r.root.trim()))
            .map(|r| r.display_name)
            .collect()
    }

    /// Writes the form into `settings`, saves toolkit_settings.json and exports `env_path`.
    pub fn save(&self, settings: &mut ToolkitSettings, env_path: &Path) -> Result<(), String> {
        let moddable = game_profiles::get_profile(&self.default_game).is_some_and(|p| p.is_moddable);
        if !moddable || !self.rows.iter().any(|r| r.id == self.default_game) {
            return Err("Choose a default game.".into());
        }
        for row in &self.rows {
            let game = settings.paths.entry(row.id.to_owned()).or_insert_with(|| json!({}));
            if let Some(map) = game.as_object_mut() {
                map.insert("root_dir".into(), json!(if row.enabled { row.root.trim() } else { "" }));
                map.insert("extracted_dir".into(), json!(if row.enabled { row.extracted.trim() } else { "" }));
            }
        }
        settings.set_active_game(&self.default_game);
        let prefix = self.mod_prefix.trim();
        settings.mod_prefix = if prefix.is_empty() { "B21".into() } else { prefix.into() };
        settings.setup_complete = true;
        settings.save().map_err(|e| e.to_string())?;
        env_sync::export_settings_to_env(settings, env_path).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_in(dir: &Path) -> ToolkitSettings {
        ToolkitSettings::from_path(dir.join("variant.json"), dir.join("editor.json"))
    }

    fn set_path(settings: &mut ToolkitSettings, game: &str, field: &str, value: &str) {
        settings.paths.get_mut(game).unwrap().as_object_mut().unwrap().insert(field.into(), json!(value));
    }

    #[test]
    fn load_prefers_env_then_settings_then_detection() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = settings_in(dir.path());
        set_path(&mut settings, "fo4", "root_dir", "S:\\fo4");
        set_path(&mut settings, "fnv", "extracted_dir", "S:\\fnv_x");
        let env = vec![("FO4_DIR".to_owned(), "E:\\fo4".to_owned()), ("DEFAULT_GAME".to_owned(), "fo76".to_owned())];
        let form = SetupForm::load(&settings, &env, |id| (id == "skyrimse").then(|| "D:\\sky".to_owned()));
        let row = |id: &str| form.rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(form.default_game, "fo4", "fo76 is not moddable");
        assert_eq!(form.mod_prefix, "B21");
        assert_eq!(row("fo4").root, "E:\\fo4");
        assert_eq!(row("skyrimse").root, "D:\\sky");
        assert!(row("skyrimse").enabled && row("fo4").enabled);
        assert_eq!(row("fnv").extracted, "S:\\fnv_x");
        assert!(!row("fnv").enabled && !row("starfield").enabled);
        assert_eq!(form.rows.len(), 6, "oblivion has no .env keys");
    }

    #[test]
    fn save_writes_settings_and_env_and_blanks_disabled_rows() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = settings_in(dir.path());
        let mut form = SetupForm::load(&settings, &[], |_| None);
        form.default_game = "skyrimse".into();
        form.mod_prefix = "  ".into();
        let index = |form: &SetupForm, id: &str| form.rows.iter().position(|r| r.id == id).unwrap();
        let (sky, fnv) = (index(&form, "skyrimse"), index(&form, "fnv"));
        form.rows[sky].enabled = true;
        form.rows[sky].root = " E:\\Skyrim SE ".into();
        form.rows[fnv].root = "F:\\gone".into();
        form.rows[fnv].enabled = false;
        let env_path = dir.path().join(".env");
        std::fs::write(&env_path, "# keep\nFOO=1\n").unwrap();
        form.save(&mut settings, &env_path).unwrap();

        let reloaded = settings_in(dir.path());
        assert!(reloaded.setup_complete);
        assert_eq!(reloaded.get_active_game(), "skyrimse");
        assert_eq!(reloaded.mod_prefix, "B21");
        assert_eq!(reloaded.get_game_paths("skyrimse")["root_dir"], "E:\\Skyrim SE");
        assert_eq!(reloaded.get_game_paths("fnv")["root_dir"], "");
        let env = std::fs::read_to_string(&env_path).unwrap();
        assert!(env.starts_with("# keep\n") || env.starts_with("# keep\r\n"));
        assert!(env.contains("SKYRIMSE_DIR=\"E:\\Skyrim SE\"") && env.contains("DEFAULT_GAME=\"skyrimse\"") && env.contains("FOO=1"));
    }
}
