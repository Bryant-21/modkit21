use mod_manager::controller::Controller;
use mod_manager::error::Result;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nav::{Dialog, Nav};
use crate::nexus::{button, show};
use crate::testing::record;

#[derive(Default)]
pub struct RetainedDeletion {
    /// The dialog the review was opened from; cancelling returns there.
    pub origin: Dialog,
    key: Option<(String, String, String, String)>,
    pub ack: bool,
}

fn title(kind: &str) -> String {
    let mut chars = kind.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

impl RetainedDeletion {
    pub fn open(&mut self, ctl: &mut Controller, nav: &mut Nav, kind: &str, identifier: &str) -> Result<()> {
        ctl.review_retained_backup(kind, identifier)?;
        self.origin = if kind == "save" { Dialog::SaveBackups } else { Dialog::Overwrite };
        show(nav, Dialog::BackupDeletion);
        Ok(())
    }

    fn track(&mut self, ctl: &Controller) {
        let token = ctl
            .state
            .reviews
            .retained_review
            .as_ref()
            .map(|plan| (plan.kind.clone(), plan.profile_id.clone(), plan.backup_id.clone(), plan.token.clone()));
        if token != self.key {
            self.key = token;
            self.ack = false;
        }
    }

    pub fn cancel(&mut self, ctl: &mut Controller, nav: &mut Nav) {
        ctl.state.reviews.retained_review = None;
        self.ack = false;
        nav.dialog = self.origin;
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Permanently delete one retained backup", 22.0);
        self.track(cx.ctl);
        let busy = cx.busy();
        let state = &cx.ctl.state;
        ui.child_window("retained_delete_details")
            .size([0.0, -ui.frame_height_with_spacing() * 3.0])
            .build(ui, || {
                if let Some(plan) = &state.reviews.retained_review {
                    ui.text_wrapped(format!(
                        "{}\n{} backup: {} files, {} bytes, including its ownership receipt.",
                        plan.name,
                        title(&plan.kind),
                        thousands(plan.files),
                        thousands(plan.bytes)
                    ));
                    ui.text_wrapped("This permanently removes the selected retained bundle. Current saves, runtime output and other backups remain intact. Cancellation before commit restores the bundle; interrupted committed cleanup resumes on reopening the library and preserves changed or unexpected content.");
                    ui.text_disabled(format!("Backup {}", plan.backup_id));
                } else if busy {
                    ui.text_wrapped("Checking the complete owned bundle in the background.");
                } else {
                    ui.text_wrapped(&state.status);
                }
                if !state.error.is_empty() {
                    ui.text_wrapped(&state.error);
                }
            });
        let reviewed = cx.ctl.state.reviews.retained_review.is_some();
        let _disabled = ui.begin_disabled_with_cond(busy || cx.ctl.runtime_active());
        ui.checkbox("Permanently delete this reviewed retained backup##mm_retained", &mut self.ack);
        record(ui, "Permanently delete this reviewed retained backup##mm_retained");
        if button(ui, "Delete reviewed retained backup##mm_retained", true, reviewed && self.ack) {
            cx.act(|ctl| Ok(ctl.remove_retained_backup()?));
            self.ack = false;
        }
        ui.same_line();
        if button(ui, "Cancel retained backup deletion##mm_retained", false, true) {
            self.cancel(cx.ctl, cx.nav);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;
    use mod_manager::backup_prune::Review;

    fn review(token: &str) -> Review {
        Review {
            kind: "save".into(),
            profile_id: "p".into(),
            backup_id: "b".into(),
            name: "Backup".into(),
            token: token.into(),
            files: 1200,
            bytes: 1_048_576,
        }
    }

    #[test]
    fn a_new_review_resets_the_ack_and_cancel_returns_to_its_origin() {
        let mut fixture = Fixture::new();
        let mut deletion = RetainedDeletion { origin: Dialog::SaveBackups, ..Default::default() };
        fixture.ctl.state.reviews.retained_review = Some(review("t1"));
        deletion.track(&fixture.ctl);
        deletion.ack = true;
        deletion.track(&fixture.ctl);
        assert!(deletion.ack);
        fixture.ctl.state.reviews.retained_review = Some(review("t2"));
        deletion.track(&fixture.ctl);
        assert!(!deletion.ack);
        deletion.ack = true;
        deletion.cancel(&mut fixture.ctl, &mut fixture.nav);
        assert!(!deletion.ack && fixture.ctl.state.reviews.retained_review.is_none());
        assert_eq!(fixture.nav.dialog, Dialog::SaveBackups);
        assert_eq!(title("overwrite"), "Overwrite");
    }
}
