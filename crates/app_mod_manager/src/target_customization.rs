use std::sync::{Arc, Mutex};

use mod_manager::controller::{Controller, atomically};
use mod_manager::error::{Error, Result};
use mod_manager::library_runtime::Library;
use mod_manager::op::Op;
use mod_manager::target_removal::{self, RemovalReview};
use mod_manager::target_settings::{self, OptionsReview, PreferencesReview};
use mod_manager::target_sources::{self, SourceReview};
use serde_json::{Value, json};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::dialogs::pick_folder;
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nav::{Dialog, Nav};
use crate::nexus::{button, report};
use crate::profile_config::ProfileConfigUi;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Arguments,
    Source,
    Preferences,
    Remove,
}

#[derive(Debug, Clone)]
pub enum Plan {
    Options(OptionsReview),
    Source(Box<SourceReview>),
    Preferences(PreferencesReview),
    Removal(RemovalReview),
}

const ENABLED: [&str; 3] = ["Use logical profile", "Enabled for target", "Disabled for target"];
const SCOPES: [&str; 2] = ["target", "shared"];

/// Library, target, profile and selected mod the customization was opened for.
type Context = (String, String, String, String);

fn context(ctl: &Controller) -> Option<Context> {
    let state = &ctl.state;
    ctl.library.as_ref().map(|library| (library.id().to_owned(), state.target_id.clone(), state.profile_id.clone(), state.selected_id.clone()))
}

fn library(ctl: &Controller) -> Result<Library> {
    ctl.library.clone().ok_or_else(|| Error::invalid("Open a library first."))
}

/// Blank inherits the shared file id; otherwise up to 12 ASCII digits.
pub fn file_id(raw: &str) -> Result<Option<u64>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > 12 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::invalid("Enter a numeric Nexus file ID, 0 for unknown, or leave it blank."));
    }
    Ok(raw.parse().ok())
}

#[derive(Default)]
pub struct CustomizationUi {
    pub mode: Mode,
    pub plan: Option<Plan>,
    context: Option<Context>,
    pub arguments: String,
    pub source: String,
    pub version: String,
    pub file_id: String,
    /// Index into `ENABLED`.
    pub enabled: usize,
    pub ack: bool,
    pub reset: bool,
    pub restore_id: String,
    pub ini_scope: usize,
    pub save_scope: usize,
    /// Bumped by `open`; results from an earlier session are dropped.
    epoch: u64,
    reviewed: Arc<Mutex<Option<(u64, Plan)>>>,
    applied: Arc<Mutex<Option<u64>>>,
}

impl CustomizationUi {
    pub fn open(&mut self, ctl: &mut Controller, nav: &mut Nav, mode: Mode, restore_id: &str) -> Result<()> {
        let library = library(ctl)?;
        let target = ctl.state.target_id.clone();
        self.epoch += 1;
        *self.reviewed.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.applied.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.mode = mode;
        self.plan = None;
        self.ack = false;
        self.reset = false;
        self.restore_id = restore_id.into();
        self.context = context(ctl);
        match mode {
            Mode::Arguments => {
                let options = library.db(|db| target_settings::options(db.conn(), &target))?;
                self.arguments = options["arguments"].as_str().unwrap_or("").into();
            }
            Mode::Source => {
                let records = library.db(|db| target_sources::sources(db.conn(), &target))?;
                let record = &records[&ctl.state.selected_id];
                self.source = record["source"].as_str().unwrap_or("").into();
                self.version = record["version"].as_str().unwrap_or("").into();
                self.file_id = record["nexus_file_id"].as_u64().map_or_else(String::new, |id| id.to_string());
                self.enabled = match record["enabled"].as_bool() {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
            }
            Mode::Preferences => {
                let preferences = library.db(|db| target_settings::preferences(db.conn(), &target))?;
                self.ini_scope = usize::from(preferences["ini"] == "shared");
                self.save_scope = usize::from(preferences["saves"] == "shared");
            }
            Mode::Remove => {}
        }
        nav.dialog = Dialog::Customize;
        Ok(())
    }

    pub fn review(&mut self, ctl: &mut Controller) -> Result<()> {
        let library = library(ctl)?;
        let state = &ctl.state;
        let (target, profile, mod_id) = (state.target_id.clone(), state.profile_id.clone(), state.selected_id.clone());
        let file = if self.mode == Mode::Source { file_id(&self.file_id)? } else { None };
        let (mode, arguments, restore_id) = (self.mode, self.arguments.clone(), self.restore_id.clone());
        let enabled = [Value::Null, json!(true), json!(false)][self.enabled].clone();
        let request = json!({"source": self.source, "version": self.version, "enabled": enabled, "reset": self.reset, "nexus_file_id": file});
        let record = json!({"ini": SCOPES[self.ini_scope], "saves": SCOPES[self.save_scope]});
        self.plan = None;
        self.ack = false;
        let (slot, epoch) = (self.reviewed.clone(), self.epoch);
        ctl.submit(
            "Reviewing target customization",
            false,
            move |op| {
                library.db(|db| {
                    let connection = db.conn();
                    Ok(match mode {
                        Mode::Arguments => Plan::Options(target_settings::review_options(connection, &library, &target, &arguments, op)?),
                        Mode::Source => Plan::Source(Box::new(target_sources::review(connection, &library, &target, &profile, &mod_id, &request, op)?)),
                        Mode::Preferences => Plan::Preferences(target_settings::review_preferences(connection, &library, &target, &profile, &record, op)?),
                        Mode::Remove => {
                            let id = if restore_id.is_empty() { &target } else { &restore_id };
                            Plan::Removal(target_removal::review(&library, id, !restore_id.is_empty(), op)?)
                        }
                    })
                })
            },
            move |_, plan| {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((epoch, plan));
                Ok(())
            },
        )
    }

    /// Source variants and removals need the acknowledgement.
    pub fn required(&self) -> bool {
        match &self.plan {
            Some(Plan::Removal(_)) => true,
            Some(Plan::Source(plan)) => plan.record["source"].as_str().is_some_and(|source| !source.is_empty()),
            _ => false,
        }
    }

    pub fn apply(&self, ctl: &mut Controller) -> Result<()> {
        let library = library(ctl)?;
        let plan = self.plan.clone().ok_or_else(|| Error::invalid("Review the target customization first."))?;
        if self.required() && !self.ack {
            return Err(Error::invalid("Confirm the reviewed target customization first."));
        }
        let (accept, applied, epoch) = (self.ack, self.applied.clone(), self.epoch);
        ctl.submit(
            "Applying reviewed target customization",
            false,
            move |op: &Op| {
                let _lease = library.lock(false)?;
                match &plan {
                    Plan::Options(plan) => atomically(&library, |c| target_settings::apply_options(c, &library, plan, op)),
                    Plan::Source(plan) => atomically(&library, |c| target_sources::apply(c, &library, plan, accept, op)),
                    Plan::Preferences(plan) => atomically(&library, |c| target_settings::apply_preferences(c, &library, plan, op)),
                    Plan::Removal(plan) => target_removal::apply(&library, plan, op),
                }
            },
            move |ctl, _| {
                ctl.refresh()?;
                *applied.lock().unwrap_or_else(|e| e.into_inner()) = Some(epoch);
                ctl.state.status = "Target customization saved. Shared mod payloads and retained state are unchanged; native boot remains unverified.".into();
                Ok(())
            },
        )
    }

    fn receive(&mut self, nav: &mut Nav) {
        if let Some((epoch, plan)) = self.reviewed.lock().unwrap_or_else(|e| e.into_inner()).take()
            && epoch == self.epoch
        {
            self.plan = Some(plan);
        }
        if self.applied.lock().unwrap_or_else(|e| e.into_inner()).take() == Some(self.epoch) {
            self.plan = None;
            nav.dialog = Dialog::None;
        }
    }

    fn stale(&mut self) {
        self.plan = None;
        self.ack = false;
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, config: &mut ProfileConfigUi) {
        self.receive(cx.nav);
        if context(cx.ctl) != self.context {
            self.stale();
            ui.text_wrapped("Target/profile/selection changed. Reopen customization for the current selection.");
            return;
        }
        let title = match self.mode {
            _ if !self.restore_id.is_empty() => "Restore launch target",
            Mode::Arguments => "Target arguments",
            Mode::Source => "Target source",
            Mode::Preferences => "Target preferences",
            Mode::Remove => "Target remove",
        };
        heading(ui, title, 22.0);
        let idle = !cx.busy() && !cx.ctl.runtime_active();
        let footer = ui.frame_height_with_spacing() * 3.0;
        ui.child_window("target_customization_details").size([0.0, -footer]).build(ui, || {
            {
                let _disabled = ui.begin_disabled_with_cond(!idle);
                self.draw_inputs(ui, cx, config);
            }
            if let Some(plan) = &self.plan {
                ui.separator();
                draw_plan(ui, plan);
            }
        });
        if button(ui, "Review target customization##mm_customize", self.plan.is_none(), idle) {
            let reviewed = self.review(cx.ctl);
            report(cx.ctl, reviewed);
        }
        if self.required() {
            let label = if self.mode == Mode::Source {
                "This folder is the intended version of the same mod##mm_customize"
            } else {
                "Archive or restore this target metadata; retain all files##mm_customize"
            };
            ui.checkbox(label, &mut self.ack);
        }
        if self.plan.is_some() && button(ui, "Apply target customization##mm_customize", true, idle && (!self.required() || self.ack)) {
            let applied = self.apply(cx.ctl);
            report(cx.ctl, applied);
        }
        ui.same_line();
        if button(ui, "Cancel target customization##mm_customize", false, !cx.busy()) {
            self.plan = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    fn draw_inputs(&mut self, ui: &Ui, cx: &mut Ctx<'_>, config: &mut ProfileConfigUi) {
        match self.mode {
            Mode::Arguments => {
                ui.text_wrapped("F4SE options: -v, -waitforclose, -priority above_normal/below_normal/normal/idle/high, -affinity <positive mask>. Other bootstrap/Steam/editor/debugger modes are blocked. Empty clears optional arguments.");
                ui.text("Target arguments");
                ui.set_next_item_width(-1.0);
                if ui.input_text("##target_arguments", &mut self.arguments).build() {
                    self.plan = None;
                }
            }
            Mode::Source => {
                let state = &cx.ctl.state;
                let name = state.rows_by_id.get(&state.selected_id).map_or("the selected mod", |&index| state.rows[index].name.as_str());
                ui.text_wrapped(format!("Choose another version of {name} for this FO4 target. Mod order and organization stay shared. Enable policy applies across this target's logical profiles. Launched programs can modify referenced files."));
                for (label, id) in [
                    ("Variant source folder", "source"),
                    ("Variant version label", "version"),
                    ("Target Nexus file ID (blank: inherit shared source; 0: unknown)", "file_id"),
                ] {
                    ui.text(label);
                    ui.set_next_item_width(-1.0);
                    let value = match id {
                        "source" => &mut self.source,
                        "version" => &mut self.version,
                        _ => &mut self.file_id,
                    };
                    if ui.input_text(format!("##target_{id}"), value).build() {
                        self.plan = None;
                        self.ack = false;
                    }
                }
                if button(ui, "Browse target mod source##mm_customize", false, true)
                    && let Some(path) = pick_folder("Choose ordinary local version of this same mod", &self.source)
                {
                    self.source = path.display().to_string();
                    self.file_id = "0".into();
                    self.stale();
                }
                ui.text_wrapped("A variant folder never inherits the shared file ID. A positive ID is your declared association with this mod's Nexus page; it does not verify the folder's payload.");
                let changed = ui.combo_simple_string("Enable policy##target_enabled", &mut self.enabled, &ENABLED);
                if changed | ui.checkbox("Reset source/version/enable to shared defaults##mm_customize", &mut self.reset) {
                    self.stale();
                }
            }
            Mode::Preferences => {
                ui.text_wrapped("Use INIs and saves from this target or the shared manager profile. Switching leaves both folders intact. Shared INIs can be edited from Original executables. Plugins, output and logs stay local to the target.");
                let ini = ui.combo_simple_string("INI scope##target_ini_scope", &mut self.ini_scope, &["Target-local INIs", "Shared manager profile INIs"]);
                let saves = ui.combo_simple_string("Save scope##target_save_scope", &mut self.save_scope, &["Target-local saves", "Shared manager profile saves"]);
                if ini || saves {
                    self.plan = None;
                }
                ui.text_wrapped("Edit target-local Fallout4Prefs.ini for display settings.");
                if button(ui, "Edit local display INI##mm_customize", false, cx.ctl.state.target_scopes.ini == "target") {
                    config.filename = "Fallout4Prefs.ini".into();
                    cx.nav.dialog = Dialog::ProfileConfiguration;
                }
            }
            Mode::Remove => {
                ui.text_wrapped(if self.restore_id.is_empty() {
                    "Removal archives only target metadata. All target INIs, saves, output, F4SE stages and external game/source files remain retained. Restore managed game-root setup first. Removed targets can be restored below FO4 folders; no permanent state cleanup is performed."
                } else {
                    "Restore retained target metadata, then revalidate its game/runtime before Run. No owned/external files are replaced."
                });
            }
        }
    }
}

fn draw_plan(ui: &Ui, plan: &Plan) {
    match plan {
        Plan::Options(plan) => {
            let arguments = if plan.arguments.is_empty() { "(none)" } else { &plan.arguments };
            ui.text_wrapped(format!("Reviewed arguments: {arguments}"));
        }
        Plan::Source(plan) => {
            let record = &plan.record;
            let text = |value: &Value| value.as_str().map_or_else(|| value.to_string(), str::to_owned);
            let field = |key: &str, empty: &str| record[key].as_str().filter(|value| !value.is_empty()).unwrap_or(empty).to_owned();
            let policy = ENABLED[match record["enabled"].as_bool() {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            }];
            ui.text_wrapped(format!(
                "{}\nShared source: {}\nTarget source: {}\nVersion: {}\nEnable: {policy}\n{} files / {} bytes. Identity/size/time inventory is checked again; content equivalence is not certified.",
                text(&plan.name),
                text(&plan.shared_source),
                field("source", "Shared source"),
                field("version", "Shared metadata"),
                thousands(plan.files as u64),
                thousands(plan.bytes)
            ));
            let file = record["nexus_file_id"].as_u64().map_or_else(|| "Unknown for variant; inherited for shared source".into(), |id| id.to_string());
            ui.text_wrapped(format!("Target Nexus file ID: {file}"));
            if record.as_object().is_none_or(|map| map.is_empty()) {
                ui.text("Reset to shared source, version and logical enable defaults.");
            }
        }
        Plan::Preferences(plan) => {
            let scope = |key: &str, local: &str| if plan.record[key] == "target" { local.to_owned() } else { "Shared manager profile".into() };
            ui.text_wrapped(format!("INIs: {}\nSaves: {}", scope("ini", "Target-local"), scope("saves", "Target-local")));
        }
        Plan::Removal(plan) => ui.text_wrapped(format!("{}\nRetained state: {}", plan.name, plan.retained_root)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn file_ids_are_blank_or_bounded_digits() {
        assert_eq!(file_id(" ").unwrap(), None);
        assert_eq!(file_id("0").unwrap(), Some(0));
        assert_eq!(file_id("123456789012").unwrap(), Some(123456789012));
        assert!(file_id("1234567890123").is_err() && file_id("12a").is_err() && file_id("١٢").is_err());
    }

    #[test]
    fn opening_needs_a_library_and_a_changed_context_drops_the_plan() {
        let mut fixture = Fixture::new();
        let mut customization = CustomizationUi::default();
        customization.open(&mut fixture.ctl, &mut fixture.nav, Mode::Remove, "").unwrap();
        assert_eq!(fixture.nav.dialog, Dialog::Customize);
        customization.plan = Some(Plan::Removal(RemovalReview {
            library_id: String::new(),
            target_id: String::new(),
            name: "T".into(),
            retained_root: String::new(),
            expected: String::new(),
            restore: false,
            root_history: String::new(),
        }));
        assert!(customization.required());
        assert!(customization.apply(&mut fixture.ctl).is_err(), "removal needs the acknowledgement");
        fixture.ctl.state.selected_id = "elsewhere".into();
        assert_ne!(context(&fixture.ctl), customization.context);
    }

    #[test]
    fn results_from_an_earlier_session_are_dropped() {
        let mut fixture = Fixture::new();
        let mut customization = CustomizationUi::default();
        customization.open(&mut fixture.ctl, &mut fixture.nav, Mode::Remove, "").unwrap();
        let stale_epoch = customization.epoch;
        customization.open(&mut fixture.ctl, &mut fixture.nav, Mode::Remove, "").unwrap();
        let review = RemovalReview {
            library_id: String::new(),
            target_id: String::new(),
            name: "T".into(),
            retained_root: String::new(),
            expected: String::new(),
            restore: false,
            root_history: String::new(),
        };
        *customization.reviewed.lock().unwrap() = Some((stale_epoch, Plan::Removal(review)));
        *customization.applied.lock().unwrap() = Some(stale_epoch);
        fixture.nav.dialog = Dialog::Customize;
        customization.receive(&mut fixture.nav);
        assert!(customization.plan.is_none());
        assert_eq!(fixture.nav.dialog, Dialog::Customize);
        customization.open(&mut fixture.ctl, &mut fixture.nav, Mode::Remove, "").unwrap();
        assert!(customization.reviewed.lock().unwrap().is_none() && customization.applied.lock().unwrap().is_none());
    }
}
