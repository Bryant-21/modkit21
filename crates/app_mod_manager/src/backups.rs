use std::path::PathBuf;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, Ui};
use ui_kit::widgets::{heading, scaled};

use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::testing::record;

#[derive(Default)]
pub struct BackupsUi {
    pub selected: String,
    pub delete_ack: bool,
    pub restore_ack: bool,
    delete_key: Option<(PathBuf, String, String)>,
    plan_key: Option<(String, String, String)>,
}

fn record_id(record: &serde_json::Value) -> &str {
    record["id"].as_str().unwrap_or("")
}

impl BackupsUi {
    /// Keeps the selection valid (first record by default) and resets the acks on context changes.
    pub fn sync(&mut self, ctl: &Controller) {
        let records = &ctl.state.profile_backups;
        if !records.iter().any(|record| record_id(record) == self.selected) {
            self.selected = records.first().map_or("", record_id).to_owned();
        }
        let root = ctl.scope().map(|scope| scope.root()).unwrap_or_default();
        let key = (root, ctl.state.profile_id.clone(), self.selected.clone());
        if self.delete_key.as_ref() != Some(&key) {
            self.delete_key = Some(key);
            self.delete_ack = false;
        }
        let plan = ctl.state.reviews.profile_restore.as_ref().map(|p| (p.profile_id.clone(), p.backup_id.clone(), p.expected.clone()));
        if plan.is_some() && plan != self.plan_key {
            self.plan_key = plan;
            self.restore_ack = false;
        }
    }

    pub fn select(&mut self, ctl: &mut Controller, id: &str) {
        self.selected = id.into();
        self.delete_ack = false;
        ctl.state.reviews.profile_restore = None;
    }

    pub fn remove(&mut self, ctl: &mut Controller) -> Result<()> {
        if !self.delete_ack || self.selected.is_empty() {
            return Err(Error::invalid("Confirm removing the selected metadata backup."));
        }
        self.delete_ack = false;
        ctl.remove_profile_backup(&self.selected)
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Profile metadata backups", 22.0);
        let Some(profile) = cx.ctl.state.profiles.iter().find(|p| p.id == cx.ctl.state.profile_id) else {
            ui.text_wrapped("Choose a local profile first.");
            return;
        };
        ui.text(&profile.name);
        ui.text_wrapped("Backups contain local activation/order, INIs and mod organization. They reference existing mod identities without copying or inspecting payloads. Restore keeps a backup of the current state.");
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        if button(ui, "Back up current profile##mm_backups", true, true) {
            cx.act(|ctl| Ok(ctl.backup_profile()?));
        }
        self.sync(cx.ctl);
        let records = cx.ctl.state.profile_backups.clone();
        let mut chosen = None;
        ui.child_window("profile_backup_list")
            .size([0.0, scaled(ui, 170.0)])
            .child_flags(ChildFlags::BORDERS)
            .build(ui, || {
                let mut clipper = ListClipper::new(records.len()).begin(ui);
                while clipper.step() {
                    for index in clipper.display_range() {
                        let record = &records[index];
                        let _id = ui.push_id(record_id(record));
                        let label = format!(
                            "{} UTC | {} characters###profile_backup",
                            record["created"].as_str().unwrap_or(""),
                            thousands(record["characters"].as_u64().unwrap_or(0))
                        );
                        if ui.selectable_config(label).selected(self.selected == record_id(record)).build() {
                            chosen = Some(record_id(record).to_owned());
                        }
                    }
                }
            });
        if let Some(id) = chosen {
            self.select(cx.ctl, &id);
        }
        if button(ui, "Review backup restore##mm_backups", false, !self.selected.is_empty()) {
            let id = self.selected.clone();
            cx.act(|ctl| Ok(ctl.review_profile_backup(&id)?));
        }
        if let Some(plan) = cx.ctl.state.reviews.profile_restore.clone() {
            self.sync(cx.ctl);
            let name = plan.name.as_str().map_or_else(|| plan.name.to_string(), str::to_owned);
            ui.text_wrapped(format!(
                "Restore {name}: {} mod entries and {} configuration snapshots. Existing mod folders remain referenced.",
                thousands(plan.entries as u64),
                thousands(plan.files as u64)
            ));
            ui.checkbox("Replace this local profile's configuration and organization##mm_backups", &mut self.restore_ack);
            record(ui, "Replace this local profile's configuration and organization##mm_backups");
            if button(ui, "Restore reviewed profile backup##mm_backups", true, self.restore_ack) {
                cx.act(|ctl| Ok(ctl.restore_profile_backup()?));
            }
            ui.same_line();
            if button(ui, "Cancel backup restore##mm_backups", false, true) {
                cx.ctl.state.reviews.profile_restore = None;
                self.restore_ack = false;
            }
        }
        ui.separator();
        ui.checkbox("Remove the selected metadata backup##mm_backups", &mut self.delete_ack);
        record(ui, "Remove the selected metadata backup##mm_backups");
        if button(ui, "Remove selected backup##mm_backups", false, !self.selected.is_empty() && self.delete_ack) {
            let removed = self.remove(cx.ctl);
            report(cx.ctl, removed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn backup_selection_delete_ack_resets_on_profile_change() {
        let mut fixture = Fixture::new();
        fixture.ctl.backup_profile().unwrap();
        fixture.settle();
        assert_eq!(fixture.ctl.state.profile_backups.len(), 1, "{}", fixture.ctl.state.error);
        let mut backups = BackupsUi::default();
        backups.sync(&fixture.ctl);
        assert_eq!(backups.selected, record_id(&fixture.ctl.state.profile_backups[0]));
        backups.delete_ack = true;
        backups.sync(&fixture.ctl);
        assert!(backups.delete_ack, "same context keeps the ack");
        fixture.ctl.create_profile("Second", false).unwrap();
        fixture.settle();
        backups.sync(&fixture.ctl);
        assert!(!backups.delete_ack, "another profile resets the ack");
    }
}
