use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use mod_manager::controller::Controller;
use mod_manager::download_scheduler::Selector;
use mod_manager::error::{Error, Result};
use mod_manager::nexus::NexusClient;
use mod_manager::nexus_reviews::{self, BulkResult, BulkReview, Item, ItemKey};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::{heading, scaled};

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::nexus::{ControllerSession, button, report};

const ACTIONS: [&str; 4] = ["endorse", "unendorse", "track", "untrack"];
const ACTION_LABELS: [&str; 4] = ["Endorse", "Unendorse", "Track", "Untrack"];

#[derive(Default)]
pub struct BulkUi {
    pub plan: Option<BulkReview>,
    pub result: Option<BulkResult>,
    pub selected: BTreeSet<ItemKey>,
    pub ack: bool,
    action: usize,
    mods: Vec<String>,
    /// Where the account batch's completion leaves its result for the next `poll`.
    finished: Arc<Mutex<Option<BulkResult>>>,
}

fn take<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

impl BulkUi {
    pub fn open_account(&mut self, ctl: &Controller, ids: &[String]) -> Result<()> {
        self.mods = ids.to_vec();
        self.action = 2;
        self.plan = Some(nexus_reviews::bulk_account(&ControllerSession::of(ctl), &self.mods, "track")?);
        self.reopen();
        Ok(())
    }

    pub fn open_downloads(&mut self, ctl: &Controller) -> Result<()> {
        self.plan = Some(nexus_reviews::bulk_downloads(&ControllerSession::of(ctl))?);
        self.reopen();
        Ok(())
    }

    fn reopen(&mut self) {
        self.select_available();
        self.ack = false;
        self.result = None;
    }

    fn select_available(&mut self) {
        let items = self.plan.as_ref().map_or(&[][..], |plan| &plan.items[..]);
        self.selected = items.iter().filter(|item| item.issue.is_empty()).map(|item| item.id.clone()).collect();
    }

    pub fn reset(&mut self) {
        self.plan = None;
        self.result = None;
        self.ack = false;
    }

    pub fn change_action(&mut self, ctl: &Controller, action: usize) -> Result<()> {
        self.action = action;
        self.plan = Some(nexus_reviews::bulk_account(&ControllerSession::of(ctl), &self.mods, ACTIONS[action])?);
        self.select_available();
        self.ack = false;
        Ok(())
    }

    pub fn poll(&mut self) {
        if let Some(result) = take(&self.finished) {
            self.result = Some(result);
        }
    }

    pub fn apply(&mut self, ctl: &mut Controller) -> Result<()> {
        if !self.ack {
            return Err(Error::invalid("Confirm the shown batch before applying it."));
        }
        let Some(plan) = self.plan.clone() else { return Ok(()) };
        let selected: Vec<ItemKey> = self.selected.iter().cloned().collect();
        let session = ControllerSession::of(ctl);
        let items = nexus_reviews::bulk_validate(&session, &plan, &selected)?;
        if plan.kind == "downloads" {
            let result = queue(ctl, items)?;
            ctl.state.status = format!("Reviewed download batch: {} outcomes. No archive was installed.", result.rows.len());
            self.result = Some(result);
            return Ok(());
        }
        for item in &items {
            if let ItemKey::Nexus(game, id) = &item.identity {
                ctl.updates.states.remove(&(game.clone(), *id));
            }
        }
        ctl.updates.status_revision += 1;
        let finished = self.finished.clone();
        ctl.submit(
            "Sending reviewed Nexus account batch",
            false,
            move |op| nexus_reviews::bulk_run(&session, &plan, &items, op.cancel, op.progress),
            move |ctl, result| {
                if result.retry_after > 0 {
                    ctl.updates.rate_blocked_until = ctl.now() + result.retry_after as f64;
                }
                ctl.state.status = format!(
                    "Account batch {}: {} reviewed items. Remote state requires refresh.",
                    if result.stopped { "stopped with partial outcomes" } else { "finished" },
                    result.rows.len()
                );
                *finished.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
                Ok(())
            },
        )?;
        ctl.cancel_status = "Stopping account batch between requests. Requests already sent cannot be undone; remote outcomes require refresh.".into();
        Ok(())
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.poll();
        heading(ui, "Review Nexus batch", 17.0);
        if self.plan.is_none() {
            return;
        }
        let busy = cx.busy();
        ui.child_window("nexus_batch_body")
            .size([0.0, -ui.frame_height_with_spacing() * 3.0])
            .build(ui, || self.draw_body(ui, cx, busy));
        let plan_kind = self.plan.as_ref().map_or("", |plan| plan.kind.as_str()).to_owned();
        if busy {
            if button(ui, "Stop account batch##mm_bulk", false, true) {
                cx.ctl.cancel();
            }
        } else if self.result.is_none() {
            ui.checkbox(format!("Confirm {} selected requests##mm_bulk", self.selected.len()), &mut self.ack);
            let enabled = self.ack && !self.selected.is_empty() && !cx.ctl.runtime_active();
            if button(ui, "Apply reviewed batch##mm_bulk", true, enabled) {
                let applied = self.apply(cx.ctl);
                report(cx.ctl, applied);
            }
        } else if plan_kind == "downloads" && button(ui, "Pause this download batch##mm_bulk", false, true) {
            for (id, _) in &self.result.as_ref().expect("checked").rows {
                if let ItemKey::Link(game, mod_id, file_id) = id {
                    cx.ctl.pause_download(&Selector::Identity(&(game.clone(), *mod_id, *file_id)));
                }
            }
        }
        let close = if self.result.is_some() { "Close batch results##mm_bulk" } else { "Cancel batch review##mm_bulk" };
        if button(ui, close, false, !busy) {
            self.plan = None;
            self.result = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    fn draw_body(&mut self, ui: &Ui, cx: &mut Ctx<'_>, busy: bool) {
        if self.plan.as_ref().is_some_and(|plan| plan.kind == "account") && self.result.is_none() {
            let changed = {
                let _disabled = ui.begin_disabled_with_cond(busy);
                ui.set_next_item_width(scaled(ui, 240.0).min(ui.content_region_avail()[0] * 0.4));
                ui.combo_simple_string("Account action##mm_bulk", &mut self.action, &ACTION_LABELS)
            };
            ui.same_line();
            if changed {
                let action = self.action;
                let changed = self.change_action(cx.ctl, action);
                report(cx.ctl, changed);
            }
        }
        let Some(plan) = &self.plan else { return };
        ui.text_wrapped(format!("Account: {}", plan.account));
        let destination = &plan.destination;
        ui.text_wrapped(format!(
            "Profile: {} | Game: {} | Target: {}",
            if destination.profile_name.is_empty() { &cx.ctl.state.profile_id } else { &destination.profile_name },
            if destination.game.is_empty() { &cx.ctl.state.nexus.nexus_game } else { &destination.game },
            if destination.target_name.is_empty() { "None" } else { &destination.target_name },
        ));
        let results: BTreeMap<&ItemKey, &str> =
            self.result.iter().flat_map(|result| result.rows.iter().map(|(id, text)| (id, text.as_str()))).collect();
        let downloads = plan.kind == "downloads" && self.result.is_some();
        {
            let _disabled = ui.begin_disabled_with_cond(busy || self.result.is_some());
            for item in &plan.items {
                let _id = ui.push_id(format!("{:?}", item.id).as_str());
                let mut selected = self.selected.contains(&item.id);
                let changed = {
                    let _issue = ui.begin_disabled_with_cond(!item.issue.is_empty());
                    ui.checkbox(format!("{}###nexus_batch_item", item.name), &mut selected)
                };
                if changed {
                    if selected {
                        self.selected.insert(item.id.clone());
                    } else {
                        self.selected.remove(&item.id);
                    }
                    self.ack = false;
                }
                ui.text_wrapped(identity_line(item));
                if !item.issue.is_empty() {
                    ui.text_wrapped(&item.issue);
                } else if let Some(text) = results.get(&item.id) {
                    ui.text_wrapped(text);
                }
                if downloads
                    && let ItemKey::Link(game, mod_id, file_id) = &item.identity
                    && let Some(job) = cx.ctl.state.nexus.download_jobs.iter().find(|job| {
                        (&job.game, job.mod_id, job.file_id) == (game, *mod_id, *file_id)
                    })
                {
                    ui.text_wrapped(format!("Queue state: {}", job.state));
                }
            }
        }
        ui.separator();
        ui.text_wrapped(&plan.destination.library_root);
        ui.text_wrapped(if plan.kind == "account" {
            "Versions are local declared metadata. Nexus decides eligibility. Failed or cancelled writes may have an unconfirmed remote outcome; refresh before retrying. Requests already sent cannot be undone."
        } else {
            "Downloads use current entitlements and the existing bounded queue. Each archive requires separate installer review. Payload compatibility across game builds is unverified."
        });
    }
}

fn identity_line(item: &Item) -> String {
    let (game, mod_id, file) = match &item.identity {
        ItemKey::Link(game, mod_id, file_id) => (game.as_str(), *mod_id, file_id.to_string()),
        ItemKey::Nexus(game, mod_id) => (
            game.as_str(),
            *mod_id,
            if item.file_id == 0 { "Unknown".into() } else { item.file_id.to_string() },
        ),
        ItemKey::Mod(id) => (id.as_str(), 0, "Unknown".into()),
    };
    let version = if item.version.is_empty() { "Unknown" } else { &item.version };
    format!("{game} / mod {mod_id} / file {file} | Version: {version}")
}

/// `nexus_reviews::bulk_queue` with the controller's own scheduler (the review session is a
/// read-only copy).
fn queue(ctl: &mut Controller, items: Vec<Item>) -> Result<BulkResult> {
    let mut result = BulkResult::default();
    for item in items {
        let link = item.link.clone().ok_or_else(|| Error::invalid("Reviewed download items carry their request."))?;
        let client = ctl.state.nexus.nexus_client.as_ref().map(NexusClient::for_transfer);
        let status = match ctl.schedule_download(client, Some(link), "") {
            Ok(()) => "Queued for owned download; installation requires review".to_owned(),
            Err(Error::Invalid(message)) | Err(Error::Nexus { message, .. }) => format!("Not queued: {message}"),
            Err(error) => return Err(error),
        };
        result.rows.push((item.id, status));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::{A, B, Fixture, LINK};

    fn ids() -> Vec<String> {
        vec![A.into(), B.into()]
    }

    #[test]
    fn account_batch_needs_ack_then_sends_each_selected_request() {
        let mut fixture = Fixture::new();
        let transport = fixture.mapped();
        let mut bulk = BulkUi::default();
        bulk.open_account(&fixture.ctl, &ids()).unwrap();
        assert_eq!(bulk.selected.len(), 2);
        let refused = bulk.apply(&mut fixture.ctl).unwrap_err().to_string();
        assert_eq!(refused, "Confirm the shown batch before applying it.");
        assert!(transport.urls().is_empty());
        bulk.ack = true;
        bulk.apply(&mut fixture.ctl).unwrap();
        fixture.settle();
        bulk.poll();
        let result = bulk.result.as_ref().unwrap();
        assert_eq!(result.rows.len(), 2);
        assert_eq!(transport.urls().len(), 2);
        assert!(fixture.ctl.updates.states.is_empty());
        assert!(fixture.ctl.state.status.contains("requires refresh"), "{}", fixture.ctl.state.status);
    }

    #[test]
    fn changing_the_action_re_reviews_and_clears_the_ack() {
        let mut fixture = Fixture::new();
        fixture.mapped();
        let mut bulk = BulkUi::default();
        bulk.open_account(&fixture.ctl, &ids()).unwrap();
        bulk.ack = true;
        bulk.change_action(&fixture.ctl, 0).unwrap();
        assert_eq!(bulk.plan.as_ref().unwrap().action, "endorse");
        assert!(!bulk.ack && bulk.selected.len() == 2);
    }

    #[test]
    fn download_review_cancel_keeps_pending_links_without_transfers() {
        let mut fixture = Fixture::new();
        fixture.mapped();
        fixture.ctl.accept_nxm(LINK, None).unwrap();
        fixture.ctl.accept_nxm(&LINK.replace("/456?", "/457?"), None).unwrap();
        let mut bulk = BulkUi::default();
        bulk.open_downloads(&fixture.ctl).unwrap();
        let plan = bulk.plan.as_ref().unwrap();
        assert_eq!((plan.kind.as_str(), plan.items.len()), ("downloads", 2));
        bulk.reset();
        assert!(bulk.plan.is_none() && !fixture.ctl.downloads_active());
        assert_eq!(fixture.ctl.state.nexus.pending_links.len(), 2);
    }
}
