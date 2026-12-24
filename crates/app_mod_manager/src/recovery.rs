use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::library_runtime::RecoveryEntry;
use mod_manager::transactions::OwnedReview;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::{heading, scaled, section, status_indicator};

use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::testing::record;

#[derive(Default)]
pub struct RecoveryUi {
    pub prune_ack: bool,
    pub restore_ack: bool,
    prune_key: Option<(String, String)>,
    restore_id: String,
}

fn title(kind: &str) -> String {
    let mut chars = kind.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
}

pub fn show_owned_review(ui: &Ui, review: &OwnedReview) {
    let shown: Vec<&str> = review.profiles.iter().take(20).map(String::as_str).collect();
    ui.text_wrapped(format!(
        "{} files, {} bytes. Affected profiles ({}): {}",
        thousands(review.file_count),
        thousands(review.bytes),
        review.profiles.len(),
        shown.join(", ")
    ));
    if review.profiles.len() > 20 {
        ui.text_wrapped("Only the first 20 names are shown. This operation affects every listed profile reference in the review.");
    }
    if review.changed.is_empty() {
        ui.text_wrapped("Current files match their recorded installation hashes.");
        return;
    }
    status_indicator(ui, &format!("{} changes or baseline warnings", thousands(review.changed.len() as u64)), "warning");
    for change in review.changed.iter().take(30) {
        ui.text_wrapped(change);
    }
    if review.changed.len() > 30 {
        ui.text_disabled("Additional changes are retained in the service review result.");
    }
}

impl RecoveryUi {
    pub fn sync(&mut self, ctl: &Controller) {
        let reviews = &ctl.state.reviews;
        if let Some(plan) = &reviews.prune_review {
            let key = (plan.operation_id.clone(), plan.token.clone());
            if self.prune_key.as_ref() != Some(&key) {
                self.prune_key = Some(key);
                self.prune_ack = false;
            }
        }
        if let Some((entry, _)) = &reviews.restore_preview
            && self.restore_id != entry.id
        {
            self.restore_id = entry.id.clone();
            self.restore_ack = false;
        }
    }

    pub fn prune(&mut self, ctl: &mut Controller) -> Result<()> {
        if !self.prune_ack {
            return Err(Error::invalid("Confirm the reviewed recovery backup deletion first."));
        }
        ctl.prune_backup()
    }

    pub fn restore(&mut self, ctl: &mut Controller) -> Result<()> {
        if !self.restore_ack {
            return Err(Error::invalid("Confirm restoring this owned content first."));
        }
        ctl.restore()
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Recover owned content", 22.0);
        ui.text_wrapped("Reinstall and uninstall retain previous folders here. Restore keeps backups. Permanent deletion requires review of one retained payload; installed mods stay intact. Interrupted new/partial files in .history require manual review.");
        if cx.ctl.library.is_none() {
            ui.text_wrapped("Open a library to inspect recovery history.");
            return;
        }
        for entry in &cx.ctl.recovery_report {
            match entry {
                RecoveryEntry::Message(message) => ui.text_wrapped(message),
                RecoveryEntry::Record(value) => ui.text_wrapped(value.to_string()),
            }
        }
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        let history = cx.ctl.state.recovery_history.clone();
        let height = scaled(ui, 90.0).max(ui.content_region_avail()[1] * 0.30);
        ui.child_window("recovery_backup_list").size([0.0, height]).build(ui, || {
            for entry in &history {
                let _id = ui.push_id(entry.id.as_str());
                section(ui, "recovery_entry", &entry.name, || {
                    ui.text_wrapped(format!("{} backup\n{}", title(&entry.kind), entry.path));
                    if button(ui, "Review restoration##mm_recovery", false, true) {
                        cx.act(|ctl| Ok(ctl.review_restore(&entry.id)?));
                    }
                    if button(ui, "Review permanent backup deletion##mm_recovery", false, true) {
                        cx.act(|ctl| Ok(ctl.review_prune(&entry.id)?));
                    }
                });
            }
        });
        self.sync(cx.ctl);
        if let Some(plan) = cx.ctl.state.reviews.prune_review.clone() {
            let details = scaled(ui, 60.0).max(ui.content_region_avail()[1] - ui.frame_height_with_spacing() * 3.0 - scaled(ui, 12.0));
            ui.child_window("backup_delete_details").size([0.0, details]).build(ui, || {
                heading(ui, "Permanently delete one recovery backup", 17.0);
                ui.text_wrapped(format!(
                    "{}\n{} backup: {} files, {} bytes. This removes this retained payload and its restoration entry. Installed content and other retained folders remain intact.",
                    plan.name,
                    title(&plan.kind),
                    thousands(plan.files),
                    thousands(plan.bytes)
                ));
            });
            ui.checkbox("Permanently delete this reviewed recovery backup##mm_recovery", &mut self.prune_ack);
            record(ui, "Permanently delete this reviewed recovery backup##mm_recovery");
            if button(ui, "Delete reviewed recovery backup##mm_recovery", true, self.prune_ack) {
                let pruned = self.prune(cx.ctl);
                report(cx.ctl, pruned);
            }
            if button(ui, "Cancel backup deletion##mm_recovery", false, true) {
                cx.ctl.state.reviews.prune_review = None;
                self.prune_ack = false;
            }
        }
        if let Some((entry, lifecycle)) = cx.ctl.state.reviews.restore_preview.clone() {
            section(ui, "restore_review", &format!("Restore {}", entry.name), || {
                ui.text_wrapped(format!(
                    "Recovery payload: {} files, {} bytes. Changes after this review require another review.",
                    thousands(entry.file_count),
                    thousands(entry.bytes)
                ));
                match &lifecycle {
                    Some(review) => {
                        show_owned_review(ui, review);
                        ui.text_wrapped("Current content will also be backed up. Existing profile organization is preserved.");
                    }
                    None => ui.text_wrapped("Restore the removed mod and its references in profiles that still exist. Other profile entries keep their relative order."),
                }
                ui.checkbox("Restore this owned content and retain backups##mm_recovery", &mut self.restore_ack);
                record(ui, "Restore this owned content and retain backups##mm_recovery");
                if button(ui, "Restore into library##mm_recovery", true, self.restore_ack) {
                    let restored = self.restore(cx.ctl);
                    report(cx.ctl, restored);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;
    use mod_manager::history_prune::Review;

    fn review(token: &str) -> Review {
        Review {
            operation_id: "op".into(),
            mod_id: "m".into(),
            name: "Mod".into(),
            kind: "uninstall".into(),
            token: token.into(),
            files: 3,
            bytes: 2048,
        }
    }

    #[test]
    fn a_new_prune_review_resets_the_ack_and_actions_need_it() {
        let mut fixture = Fixture::new();
        let mut recovery = RecoveryUi::default();
        fixture.ctl.state.reviews.prune_review = Some(review("t1"));
        recovery.sync(&fixture.ctl);
        recovery.prune_ack = true;
        recovery.sync(&fixture.ctl);
        assert!(recovery.prune_ack);
        fixture.ctl.state.reviews.prune_review = Some(review("t2"));
        recovery.sync(&fixture.ctl);
        assert!(!recovery.prune_ack);
        assert!(recovery.prune(&mut fixture.ctl).is_err());
        assert!(recovery.restore(&mut fixture.ctl).is_err());
        assert!(!fixture.ctl.busy());
        assert_eq!(title("uninstall"), "Uninstall");
    }
}
