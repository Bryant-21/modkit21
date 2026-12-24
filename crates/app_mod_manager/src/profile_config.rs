use std::path::PathBuf;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::library::Profile;
use mod_manager::profile_state::effective_ini;
use serde_json::Value;
use ui_kit::dear_app::imgui::{TreeNodeFlags, Ui};
use ui_kit::widgets::{heading, scaled};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::nexus::{button, report};
use crate::testing::record;

type IniKey = (PathBuf, String, String, Value);

#[derive(Default)]
pub struct ProfileConfigUi {
    pub filename: String,
    pub ini_text: String,
    ini_key: Option<IniKey>,
    ini_expected: Value,
}

fn ini_backups(profile: &Profile) -> Value {
    match &profile.files["_modbox_ini_backup"] {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    }
}

fn title(section: &str) -> String {
    section
        .replace('_', " ")
        .split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

impl ProfileConfigUi {
    /// Root-level profile files, `_` metadata excluded.
    pub fn filenames(profile: &Profile) -> Vec<String> {
        let mut names: Vec<String> = profile
            .files
            .as_object()
            .map(|files| files.keys().filter(|name| !name.starts_with('_')).cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Reloads the editor text when the library, profile, file or stored content moved; edits
    /// survive frames otherwise.
    pub fn sync_ini(&mut self, ctl: &Controller, profile: &Profile) -> Result<()> {
        let scope = ctl.scope().ok_or_else(|| Error::invalid("Open a library first."))?;
        let stored = profile.files[&self.filename].clone();
        let key = (scope.root(), profile.id.clone(), self.filename.clone(), stored.clone());
        if self.ini_key.as_ref() == Some(&key) {
            return Ok(());
        }
        self.ini_text = effective_ini(&scope.root(), &profile.id, &scope.target_id(), &self.filename, &profile.files)?;
        self.ini_key = Some(key);
        self.ini_expected = stored;
        Ok(())
    }

    pub fn save(&self, ctl: &mut Controller) -> Result<()> {
        ctl.save_profile_ini(&self.filename, &self.ini_text, self.ini_expected.clone())
    }

    pub fn reload(&mut self) {
        self.ini_key = None;
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let profile = cx.ctl.state.profiles.iter().find(|p| p.id == cx.ctl.state.profile_id).cloned();
        heading(ui, "Profile configuration", 22.0);
        let Some(profile) = profile else {
            ui.text_wrapped("Import or create a profile, then select it in Profiles.");
            return;
        };
        ui.text(&profile.name);
        ui.text_wrapped("Profile INIs can be edited locally. Activation and load order use the Plugins pane. Native launch maps local configuration without writing global game or MO2 profile files.");
        let filenames = Self::filenames(&profile);
        let _id = ui.push_id(profile.id.as_str());
        if filenames.is_empty() {
            ui.text_wrapped("This local profile has no imported configuration files.");
        } else {
            if !filenames.contains(&self.filename) {
                self.filename = filenames[0].clone();
            }
            let mut index = filenames.iter().position(|name| *name == self.filename).unwrap_or(0);
            let names: Vec<&str> = filenames.iter().map(String::as_str).collect();
            if ui.combo_simple_string("Profile file##mm_profile_config", &mut index, &names) {
                self.filename = filenames[index].clone();
            }
            let _file = ui.push_id(self.filename.as_str());
            if self.filename.to_lowercase().ends_with(".ini") {
                self.draw_ini(ui, cx, &profile);
            } else {
                let mut snapshot = text_of(&profile.files[&self.filename]);
                ui.input_text_multiline("##profile_snapshot", &mut snapshot, [-1.0, scaled(ui, 280.0)])
                    .read_only(true)
                    .build();
            }
        }
        if disclosure(ui, "Instance configuration (review only)##mm_profile_config", TreeNodeFlags::NONE) {
            show_instance_configuration(ui, &cx.ctl.state.instance_configuration);
        }
    }

    fn draw_ini(&mut self, ui: &Ui, cx: &mut Ctx<'_>, profile: &Profile) {
        let synced = self.sync_ini(cx.ctl, profile);
        report(cx.ctl, synced);
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        ui.input_text_multiline("##profile_ini_editor", &mut self.ini_text, [-1.0, scaled(ui, 280.0)]).build();
        record(ui, "##profile_ini_editor");
        if button(ui, "Save local INI##mm_profile_config", true, true) {
            let saved = self.save(cx.ctl);
            report(cx.ctl, saved);
        }
        ui.same_line();
        if button(ui, "Reload INI##mm_profile_config", false, true) {
            self.reload();
        }
        ui.same_line();
        let restorable = ini_backups(profile).get(&self.filename).is_some();
        if button(ui, "Restore previous INI##mm_profile_config", false, restorable) {
            let (name, expected) = (self.filename.clone(), self.ini_expected.clone());
            cx.act(|ctl| Ok(ctl.restore_profile_ini(&name, expected)?));
        }
        drop(_disabled);
        ui.text_wrapped("Edits retain a previous local snapshot. Game-edited runtime settings are shown while their baseline matches this profile; save routing is reasserted by the native helper.");
    }
}

pub fn show_instance_configuration(ui: &Ui, configuration: &Value) {
    let sections = configuration.as_object().filter(|map| !map.is_empty());
    let Some(sections) = sections else {
        ui.text_wrapped("This profile has no imported instance configuration.");
        ui.text_wrapped(FOOTER);
        return;
    };
    for (name, values) in sections {
        heading(ui, &title(name), 17.0);
        match values {
            Value::Object(values) => {
                for (key, value) in values {
                    ui.text_wrapped(format!("{key}: {}", text_of(value)));
                }
            }
            Value::Array(executables) => {
                for executable in executables {
                    let field = |key: &str| executable[key].as_str().unwrap_or("").to_owned();
                    let title = executable["title"].as_str().unwrap_or("Executable");
                    ui.text_wrapped(format!("{title}: {}", field("binary")));
                    ui.text_wrapped(format!("Arguments: {}\nWorking directory: {}", field("arguments"), field("workingdirectory")));
                }
            }
            _ => {}
        }
    }
    ui.text_wrapped(FOOTER);
}

const FOOTER: &str = "Executable definitions are available in the launcher and Executables editor. Import never runs commands; game paths remain local to this manager unless configured separately in toolkit Settings.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    fn with_ini(fixture: &mut Fixture, text: &str) -> Profile {
        let profile = fixture.profile.clone();
        let mut files = fixture.ctl.state.profiles.iter().find(|p| p.id == profile).unwrap().files.clone();
        files["Fallout4.ini"] = Value::String(text.into());
        files["plugins.txt"] = Value::String("*A.esp".into());
        fixture
            .ctl
            .library
            .as_ref()
            .unwrap()
            .db(|db| {
                db.conn().execute("UPDATE profiles SET files=?1 WHERE id=?2", (files.to_string(), &profile))?;
                Ok(())
            })
            .unwrap();
        fixture.ctl.refresh().unwrap();
        fixture.ctl.state.profiles.iter().find(|p| p.id == profile).unwrap().clone()
    }

    #[test]
    fn editor_keeps_edits_until_the_stored_ini_changes() {
        let mut fixture = Fixture::new();
        let profile = with_ini(&mut fixture, "[General]\nsA=1\n");
        let names = ProfileConfigUi::filenames(&profile);
        assert!(names.contains(&"Fallout4.ini".to_owned()) && names.iter().all(|name| !name.starts_with('_')));
        let mut config = ProfileConfigUi { filename: "Fallout4.ini".into(), ..Default::default() };
        config.sync_ini(&fixture.ctl, &profile).unwrap();
        assert_eq!(config.ini_text, "[General]\nsA=1\n");
        config.ini_text.push_str("sB=2\n");
        config.sync_ini(&fixture.ctl, &profile).unwrap();
        assert!(config.ini_text.ends_with("sB=2\n"), "edits survive frames");
        let changed = with_ini(&mut fixture, "[General]\nsA=3\n");
        config.sync_ini(&fixture.ctl, &changed).unwrap();
        assert_eq!(config.ini_text, "[General]\nsA=3\n");
        config.ini_text = "edited".into();
        config.reload();
        config.sync_ini(&fixture.ctl, &changed).unwrap();
        assert_eq!(config.ini_text, "[General]\nsA=3\n");
    }

    #[test]
    fn saving_a_stale_editor_is_refused() {
        let mut fixture = Fixture::new();
        let profile = with_ini(&mut fixture, "[General]\nsA=1\n");
        let mut config = ProfileConfigUi { filename: "Fallout4.ini".into(), ..Default::default() };
        config.sync_ini(&fixture.ctl, &profile).unwrap();
        with_ini(&mut fixture, "[General]\nsA=2\n");
        config.ini_text = "[General]\nsA=9\n".into();
        config.save(&mut fixture.ctl).unwrap();
        fixture.settle();
        assert!(!fixture.ctl.state.error.is_empty(), "a stale expected value must fail the save");
    }
}
