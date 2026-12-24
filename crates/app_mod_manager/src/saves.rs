//! Every transfer is review, acknowledge, apply or cancel.

use std::path::Path;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, Ui};
use ui_kit::dialogs::pick_folder;
use ui_kit::widgets::{heading, scaled};

use crate::backup_prune::RetainedDeletion;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nav::Dialog;
use crate::nexus::{button, report};
use crate::testing::record;

#[derive(Default)]
pub struct SavesUi {
    pub copy_path: String,
    /// Destination profile id; empty keeps an owned backup bundle.
    pub copy_target: String,
    pub copy_ack: bool,
    pub source_path: String,
    pub backup_selected: String,
    pub backup_ack: bool,
}

/// Copy destinations: a new owned bundle, then the other local profiles (every profile for an
/// external source save).
pub fn destinations(ctl: &Controller, external: bool) -> (Vec<String>, Vec<String>) {
    let mut ids = vec![String::new()];
    let mut labels = vec!["New owned backup bundle".to_owned()];
    for profile in ctl.state.profiles.iter().filter(|p| external || p.id != ctl.state.profile_id) {
        ids.push(profile.id.clone());
        labels.push(profile.name.clone());
    }
    (ids, labels)
}

fn external(ctl: &Controller) -> bool {
    ctl.state.indexes.save_index.as_ref().is_some_and(|index| index.external)
}

impl SavesUi {
    pub fn open_copy(&mut self, ctl: &mut Controller, path: &str) {
        self.copy_path = path.into();
        self.copy_ack = false;
        ctl.state.reviews.save_transfer_plan = None;
    }

    pub fn choose_target(&mut self, ctl: &mut Controller, target: &str) {
        self.copy_target = target.into();
        ctl.state.reviews.save_transfer_plan = None;
        self.copy_ack = false;
    }

    pub fn review_copy(&mut self, ctl: &mut Controller) -> Result<()> {
        self.copy_ack = false;
        ctl.review_save_copy(&self.copy_path, &self.copy_target)
    }

    pub fn apply(&mut self, ctl: &mut Controller, ack: bool) -> Result<()> {
        if !ack {
            return Err(Error::invalid("Confirm the reviewed save copy first."));
        }
        self.copy_ack = false;
        self.backup_ack = false;
        ctl.apply_save_copy()
    }

    pub fn cancel(&mut self, ctl: &mut Controller) {
        ctl.state.reviews.save_transfer_plan = None;
        self.copy_ack = false;
        self.backup_ack = false;
    }

    fn draw_plan_files(ui: &Ui, ctl: &Controller) {
        if let Some(plan) = &ctl.state.reviews.save_transfer_plan {
            for item in &plan.files {
                ui.text(format!("{} | {} bytes", item.name, thousands(item.size)));
                ui.set_item_tooltip(&item.checksum);
            }
        }
    }

    pub fn draw_copy(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let external = external(cx.ctl);
        heading(ui, if external { "Copy source save into library" } else { "Copy an owned save" }, 22.0);
        ui.text_wrapped("Copies this save with its existing extender companion. Source files remain intact. Profile destinations must use the same game and have no matching filenames; save compatibility is unverified.");
        ui.text(Path::new(&self.copy_path).file_name().unwrap_or_default().to_string_lossy());
        let (ids, labels) = destinations(cx.ctl, external);
        if !ids.contains(&self.copy_target) {
            self.copy_target.clear();
        }
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        let mut index = ids.iter().position(|id| *id == self.copy_target).unwrap_or(0);
        if ui.combo_simple_string("Destination##mm_save_copy", &mut index, &labels) {
            self.choose_target(cx.ctl, &ids[index]);
        }
        if button(ui, "Review save copy##mm_save_copy", false, !self.copy_path.is_empty()) {
            let reviewed = self.review_copy(cx.ctl);
            report(cx.ctl, reviewed);
        }
        if cx.ctl.state.reviews.save_transfer_plan.is_none() {
            return;
        }
        Self::draw_plan_files(ui, cx.ctl);
        ui.text_wrapped("The file names, source sizes, timestamps and SHA-256 checksums are checked again during staging. An interrupted placement retains a journal and finishes the pair on reopen.");
        ui.checkbox("Create these reviewed owned copies##mm_save_copy", &mut self.copy_ack);
        record(ui, "Create these reviewed owned copies##mm_save_copy");
        if button(ui, "Copy reviewed save pair##mm_save_copy", true, self.copy_ack) {
            let applied = self.apply(cx.ctl, self.copy_ack);
            report(cx.ctl, applied);
        }
        ui.same_line();
        if button(ui, "Cancel save copy##mm_save_copy", false, true) {
            self.cancel(cx.ctl);
        }
    }

    pub fn draw_source(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Browse source / global saves", 22.0);
        ui.text_wrapped("Choose a save folder explicitly. This browser reads its files; copying a reviewed pair creates owned library files. Source/global saves remain intact. The selected local profile supplies game context; header/body compatibility is unverified.");
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        ui.set_next_item_width(-1.0);
        ui.input_text("##save_source_folder", &mut self.source_path)
            .hint("Source MO2 profile/saves or another ordinary save folder")
            .build();
        if button(ui, "Choose save folder##mm_source_saves", false, true)
            && let Some(folder) = pick_folder("Choose source/global save folder", &self.source_path)
        {
            self.source_path = folder.to_string_lossy().into_owned();
        }
        ui.same_line();
        if button(ui, "Read selected save folder##mm_source_saves", true, !self.source_path.is_empty()) {
            let folder = self.source_path.clone();
            cx.act(|ctl| Ok(ctl.inspect_source_saves(folder)?));
        }
        if let Some(index) = cx.ctl.state.indexes.save_index.as_ref().filter(|index| index.external) {
            ui.text_wrapped(format!("{} source saves | {}", thousands(index.files.len() as u64), index.root));
            if button(ui, "Show source saves##mm_source_saves", false, true) {
                cx.shared.right_pane = "Saves".into();
                cx.nav.dialog = Dialog::None;
            }
        }
    }

    pub fn select_backup(&mut self, ctl: &mut Controller, id: &str) {
        self.backup_selected = id.into();
        ctl.state.reviews.save_transfer_plan = None;
        self.backup_ack = false;
    }

    pub fn draw_backups(&mut self, ui: &Ui, cx: &mut Ctx<'_>, deletion: &mut RetainedDeletion) {
        heading(ui, "Retained save backups", 22.0);
        ui.text_wrapped("Restore a reviewed save and extender companion into this local profile. Matching destination names block restoration. The retained bundle stays intact; compatibility remains unverified.");
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        let backups = cx.ctl.state.saves.save_backups.clone();
        if !backups.iter().any(|item| item.id == self.backup_selected) {
            self.backup_selected.clear();
        }
        let restoring = cx.ctl.state.reviews.save_transfer_plan.as_ref().filter(|plan| !plan.source_backup.is_empty()).map(|plan| plan.files.len());
        let mut chosen = None;
        ui.child_window("save_backup_details")
            .size([0.0, -ui.frame_height_with_spacing() * 3.0])
            .build(ui, || {
                if button(ui, "Refresh save backups##mm_save_backups", false, true) {
                    self.backup_ack = false;
                    cx.act(|ctl| Ok(ctl.inspect_save_backups()?));
                }
                ui.text_disabled(format!("{} retained bundles", thousands(backups.len() as u64)));
                let detail = restoring.unwrap_or(0) as f32 * ui.text_line_height_with_spacing();
                let spacing = ui.clone_style().item_spacing()[1];
                let list = scaled(ui, 140.0).min(scaled(ui, 60.0).max(ui.content_region_avail()[1] - detail - spacing * 2.0));
                ui.child_window("save_backup_list").size([0.0, list]).child_flags(ChildFlags::BORDERS).build(ui, || {
                    let mut clipper = ListClipper::new(backups.len()).items_height(ui.frame_height_with_spacing()).begin(ui);
                    while clipper.step() {
                        for index in clipper.display_range() {
                            let backup = &backups[index];
                            let _id = ui.push_id(backup.id.as_str());
                            let first = backup.names.first().map_or("", String::as_str);
                            let short: String = backup.id.chars().take(8).collect();
                            let label = format!("{first} | {short}###save_backup");
                            if ui.selectable_config(label).selected(self.backup_selected == backup.id).build() {
                                chosen = Some(backup.id.clone());
                            }
                            ui.set_item_tooltip(format!(
                                "{} bytes\n{}",
                                thousands(backup.sizes.iter().sum()),
                                backup.names.join("\n")
                            ));
                        }
                    }
                });
                if restoring.is_some() {
                    Self::draw_plan_files(ui, cx.ctl);
                }
            });
        if let Some(id) = chosen {
            self.select_backup(cx.ctl, &id);
        }
        let selected = !self.backup_selected.is_empty();
        if button(ui, "Review save backup restore##mm_save_backups", false, selected) {
            self.backup_ack = false;
            let id = self.backup_selected.clone();
            cx.act(|ctl| Ok(ctl.review_save_backup(&id)?));
        }
        ui.same_line();
        if button(ui, "Review save backup deletion##mm_save_backups", false, selected) {
            let opened = deletion.open(cx.ctl, cx.nav, "save", &self.backup_selected);
            report(cx.ctl, opened);
        }
        if restoring.is_some() {
            ui.checkbox("Restore these reviewed copies into this profile##mm_save_backups", &mut self.backup_ack);
            record(ui, "Restore these reviewed copies into this profile##mm_save_backups");
            if button(ui, "Restore reviewed save pair##mm_save_backups", true, self.backup_ack) {
                let applied = self.apply(cx.ctl, self.backup_ack);
                report(cx.ctl, applied);
            }
            ui.same_line();
            if button(ui, "Cancel save restore##mm_save_backups", false, true) {
                self.cancel(cx.ctl);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn destinations_exclude_the_current_profile_for_owned_saves() {
        let mut fixture = Fixture::new();
        fixture.ctl.create_profile("Second", false).unwrap();
        fixture.settle();
        fixture.ctl.select_profile(&fixture.profile.clone()).unwrap();
        let (ids, labels) = destinations(&fixture.ctl, false);
        assert_eq!(labels, ["New owned backup bundle", "Second"]);
        assert!(ids[0].is_empty() && !ids.contains(&fixture.profile));
        let (ids, _) = destinations(&fixture.ctl, true);
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn changing_the_destination_drops_the_review_and_ack() {
        let mut fixture = Fixture::new();
        let mut saves = SavesUi { copy_ack: true, ..Default::default() };
        saves.choose_target(&mut fixture.ctl, "other");
        assert!(!saves.copy_ack && saves.copy_target == "other");
        assert!(saves.apply(&mut fixture.ctl, false).is_err());
        assert!(!fixture.ctl.busy());
    }
}
