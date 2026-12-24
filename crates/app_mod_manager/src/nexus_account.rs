use mod_manager::controller::Controller;
use mod_manager::error::Result;
use mod_manager::nexus::nexus_error;
use mod_manager::nexus_reviews::{self, Review};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::nav::{Dialog, Nav};
use crate::nexus::{ControllerSession, button, report, show};
use crate::testing::record;

#[derive(Default)]
pub struct AccountUi {
    pub plan: Option<Review>,
    pub ack: bool,
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
}

fn unknown(value: impl ToString, missing: bool) -> String {
    if missing { "Unknown".into() } else { value.to_string() }
}

impl AccountUi {
    pub fn open(&mut self, ctl: &Controller, nav: &mut Nav, mod_id: &str, action: &str) -> Result<()> {
        self.plan = Some(nexus_reviews::review(&ControllerSession::of(ctl), mod_id, action)?);
        self.ack = false;
        show(nav, Dialog::NexusAccountRequest);
        Ok(())
    }

    pub fn send(&mut self, ctl: &mut Controller, nav: &mut Nav) -> Result<()> {
        if !self.ack {
            return Err(nexus_error("Confirm the reviewed account request before sending."));
        }
        let Some(plan) = &self.plan else { return Ok(()) };
        nexus_reviews::review_validate(&ControllerSession::of(ctl), plan)?;
        ctl.nexus_account_action(&plan.mod_id, &plan.action)?;
        self.plan = None;
        nav.dialog = Dialog::None;
        Ok(())
    }

    pub fn cancel(&mut self, nav: &mut Nav) {
        self.plan = None;
        nav.dialog = Dialog::None;
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Review Nexus account request", 17.0);
        let Some(plan) = &self.plan else { return };
        ui.child_window("nexus_account_review_body")
            .size([0.0, -ui.frame_height_with_spacing() * 3.0])
            .build(ui, || {
                ui.text_wrapped(format!(
                    "{}: {}\nAccount: {}\n{} / mod {} / installed file {}\nInstalled version: {}",
                    capitalize(&plan.action),
                    plan.name,
                    plan.account_name,
                    plan.game,
                    plan.nexus_mod_id,
                    unknown(plan.file_id, plan.file_id == 0),
                    unknown(&plan.version, plan.version.is_empty()),
                ));
                ui.text_wrapped("This sends a request to the connected Nexus account. Eligibility is decided by Nexus. A timeout, failure or cancellation may leave the remote outcome unknown; refresh account state before retrying.");
                ui.text_wrapped("Unendorse requests the Nexus abstained state. It does not delete this mod or download another file.");
                ui.text_wrapped("The version is installed metadata supplied locally. Check that it corresponds to a published version on this mod's Nexus page.");
            });
        ui.checkbox("Send this request to the shown Nexus account##mm_account", &mut self.ack);
        record(ui, "Send this request to the shown Nexus account##mm_account");
        let busy = cx.busy();
        if button(ui, "Send reviewed account request##mm_account", true, self.ack && !busy) {
            let sent = self.send(cx.ctl, cx.nav);
            report(cx.ctl, sent);
        }
        ui.same_line();
        if button(ui, "Cancel account request##mm_account", false, !busy) {
            self.cancel(cx.nav);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::NavRequest;
    use crate::nexus::test_support::{A, Fixture};

    #[test]
    fn review_requires_ack_then_sends_one_unendorse_request() {
        let mut fixture = Fixture::new();
        let transport = fixture.mapped();
        let mut account = AccountUi::default();
        account.open(&fixture.ctl, &mut fixture.nav, A, "unendorse").unwrap();
        assert_eq!(fixture.nav.request, Some(NavRequest::Dialog(Dialog::NexusAccountRequest)));
        let plan = account.plan.clone().unwrap();
        assert_eq!((plan.nexus_mod_id, plan.version.as_str(), plan.account_name.as_str()), (123, "1.2", "Fixture account"));
        let refused = account.send(&mut fixture.ctl, &mut fixture.nav).unwrap_err().to_string();
        assert_eq!(refused, "Confirm the reviewed account request before sending.");
        assert!(transport.urls().is_empty());
        account.cancel(&mut fixture.nav);
        assert!(account.plan.is_none() && transport.urls().is_empty());

        account.open(&fixture.ctl, &mut fixture.nav, A, "unendorse").unwrap();
        fixture.nav.dialog = Dialog::NexusAccountRequest;
        account.ack = true;
        account.send(&mut fixture.ctl, &mut fixture.nav).unwrap();
        assert_eq!(fixture.nav.dialog, Dialog::None);
        fixture.settle();
        let urls = transport.urls();
        assert_eq!(urls.len(), 1);
        assert!(urls[0].ends_with("/abstain.json"), "{urls:?}");
        assert!(fixture.ctl.state.status.contains("verify"), "{}", fixture.ctl.state.status);
    }

    #[test]
    fn changed_metadata_invalidates_the_reviewed_request() {
        let mut fixture = Fixture::new();
        let transport = fixture.mapped();
        let mut account = AccountUi::default();
        account.open(&fixture.ctl, &mut fixture.nav, A, "track").unwrap();
        account.ack = true;
        fixture.ctl.state.target_id = "moved".into();
        let error = account.send(&mut fixture.ctl, &mut fixture.nav).unwrap_err().to_string();
        assert!(error.contains("Review the account request again"), "{error}");
        assert!(transport.urls().is_empty() && account.plan.is_some());
    }
}
