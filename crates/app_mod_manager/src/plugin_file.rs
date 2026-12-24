use std::sync::{Arc, Mutex};

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::library_runtime::Library;
use mod_manager::plugin_files::{self, Review};
use mod_manager::plugin_state::{Catalog, Plugin};
use ui_kit::dear_app::imgui::{TreeNodeFlags, Ui};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::nav::{Dialog, NavRequest, Page};
use crate::testing::record;
use crate::toolbar::{button, fill_width, next_button};

/// Where a finished job leaves its result for the next frame.
type Slot<T> = Arc<Mutex<Option<T>>>;

#[derive(Default)]
pub struct PluginFileUi {
    library: Option<Library>,
    catalog: Option<Catalog>,
    plugin: Option<Plugin>,
    pub plan: Option<Review>,
    /// The last applied operation id; Undo restores it.
    pub last: String,
    pub name: String,
    pub new: String,
    pub action: String,
    reviewed: Slot<Review>,
    applied: Slot<String>,
    undone: Slot<()>,
}

fn same_library(ctl: &Controller, library: Option<&Library>) -> bool {
    matches!((&ctl.library, library), (Some(a), Some(b)) if a.id() == b.id() && a.root() == b.root())
}

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}

impl PluginFileUi {
    pub fn open(&mut self, cx: &mut Ctx<'_>, name: &str) -> Result<()> {
        let ctl = &cx.ctl;
        let library = ctl.library.clone().ok_or_else(|| Error::invalid("Open a library first."))?;
        let catalog = ctl.state.indexes.plugin_catalog.clone().unwrap_or_default();
        let plugin = catalog.plugins.iter().find(|p| p.name == name).cloned();
        let reason = plugin_files::unavailable(&library, &catalog, plugin.as_ref())?;
        if !reason.is_empty() {
            return Err(Error::invalid(reason));
        }
        let plugin = plugin.expect("available plugins exist");
        self.action = if plugin.ghosted { "unghost" } else { "rename" }.into();
        (self.name, self.new) = (name.into(), name.into());
        self.plan = None;
        (self.library, self.catalog, self.plugin) = (Some(library), Some(catalog), Some(plugin));
        cx.nav.dialog = Dialog::OwnedPluginFile;
        Ok(())
    }

    pub fn poll(&mut self) {
        if let Some(plan) = take(&self.reviewed) {
            self.plan = Some(plan);
        }
        if let Some(identifier) = take(&self.applied) {
            self.last = identifier;
            self.plan = None;
        }
        if take(&self.undone).is_some() {
            self.last.clear();
        }
    }

    /// The draft still matches the library and catalog it was opened on.
    fn current(&self, ctl: &Controller) -> bool {
        same_library(ctl, self.library.as_ref()) && ctl.state.indexes.plugin_catalog.as_ref() == self.catalog.as_ref()
    }

    pub fn review(&mut self, ctl: &mut Controller) -> Result<()> {
        self.plan = None;
        let (Some(library), Some(catalog)) = (self.library.clone(), self.catalog.clone()) else { return Ok(()) };
        let (plugin, action, new, slot) = (self.plugin.clone(), self.action.clone(), self.new.clone(), self.reviewed.clone());
        ctl.submit(
            "Reviewing owned plugin file",
            false,
            move |op| plugin_files::review(&library, &catalog, plugin.as_ref(), &action, &new, op),
            move |c, plan| {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(plan);
                c.state.status = "Owned plugin file action reviewed. Apply or Cancel.".into();
                Ok(())
            },
        )
    }

    pub fn apply(&mut self, cx: &mut Ctx<'_>) -> Result<()> {
        let (Some(library), Some(plan)) = (self.library.clone(), self.plan.clone()) else { return Ok(()) };
        let slot = self.applied.clone();
        cx.ctl.submit(
            "Applying owned plugin file",
            false,
            move |op| plugin_files::apply(&library, &plan, None, None, op),
            move |c, identifier| {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(identifier);
                c.refresh()?;
                c.state.status = "Owned plugin changed. Its single-file backup supports guarded Undo. Refresh plugin Details before saving activation/order.".into();
                Ok(())
            },
        )?;
        cx.nav.dialog = Dialog::None;
        cx.nav.request = Some(NavRequest::Page(Page::Library));
        Ok(())
    }

    pub fn can_undo(&self, ctl: &Controller) -> bool {
        !self.last.is_empty() && same_library(ctl, self.library.as_ref())
    }

    pub fn undo(&mut self, ctl: &mut Controller) -> Result<()> {
        let library = self.library.clone().filter(|_| self.can_undo(ctl));
        let Some(library) = library else {
            return Err(Error::invalid("There is no owned plugin action in this session to undo."));
        };
        let (identifier, slot) = (self.last.clone(), self.undone.clone());
        ctl.submit(
            "Restoring owned plugin file",
            false,
            move |op| plugin_files::undo(&library, &identifier, op),
            move |c, _| {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(());
                c.refresh()?;
                c.state.status = "Owned plugin file and local filename metadata restored. Refresh plugin Details.".into();
                Ok(())
            },
        )
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.poll();
        ui.text_wrapped(format!("Owned plugin: {}", self.name));
        ui.text_wrapped("Review one inactive owned plugin. Apply retains its original file for guarded Undo.");
        let idle = !cx.ctl.busy() && !cx.ctl.runtime_active();
        let enabled = self.current(cx.ctl) && idle;
        {
            let _disabled = ui.begin_disabled_with_cond(!enabled);
            let height = -ui.frame_height_with_spacing() * 3.0;
            ui.child_window("owned_plugin_fields").size([0.0, height]).build(ui, || self.fields(ui));
            if button(ui, "Review owned plugin action", false, true) {
                cx.act(|c| Ok(self.review(c)?));
            }
            if self.plan.is_some() {
                next_button(ui, "Apply owned plugin action");
                if button(ui, "Apply owned plugin action", true, true) {
                    let result = self.apply(cx);
                    cx.act(|_| Ok(result?));
                }
            }
        }
        if self.can_undo(cx.ctl) && button(ui, "Undo last owned plugin file action", false, idle) {
            cx.act(|c| Ok(self.undo(c)?));
        }
        next_button(ui, "Cancel owned plugin action");
        if button(ui, "Cancel owned plugin action", false, !cx.ctl.busy()) {
            self.plan = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    fn fields(&mut self, ui: &Ui) {
        if disclosure(ui, "Action coverage and safety checks", TreeNodeFlags::empty()) {
            ui.text_wrapped("Deactivate in every local profile/target first. Rename preserves the extension, updates local filename lists, and refuses dependent masters and matching INI/archive sidecars. Other enabled profiles require a separate refactoring workflow. Ghosted plugins cannot be activated. Future activation/order needs a fresh Details review.");
        }
        let ghosted = self.plugin.as_ref().is_some_and(|p| p.ghosted);
        let choices: &[&str] = if ghosted { &["unghost"] } else { &["rename", "ghost", "esm", "no-esm"] };
        let mut index = choices.iter().position(|c| *c == self.action).unwrap_or(0);
        if ui.combo_simple_string("Owned file action", &mut index, choices) {
            self.action = choices[index].into();
            self.plan = None;
        }
        record(ui, "Owned file action");
        if self.action == "rename" {
            fill_width(ui, "New plugin filename");
            if ui.input_text("New plugin filename", &mut self.new).build() {
                self.plan = None;
            }
            record(ui, "New plugin filename");
        }
        ui.text_wrapped("Master flag: inspected non-light ESP only. ESL conversion and other flags are unsupported here.");
        if let Some(plan) = &self.plan {
            let size = plan.original["size"].as_u64().unwrap_or_default();
            ui.text_wrapped(format!(
                "{}: {} -> {} | {} bytes. Backup retains just this plugin.",
                plan.action,
                plan.old,
                plan.new,
                crate::download_jobs::thousands(size)
            ));
        }
    }
}
