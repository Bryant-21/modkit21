//! Browser-link intake that runs every frame, also while another workspace is active.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::nexus_reviews::{self, LinkIdentity, Received};
use mod_manager::nxm_instances::{Context, Inbox, Request};

use crate::ctx::Ctx;
use crate::nav::NavRequest;
use crate::nexus::NexusTab;

const FAILED: &str = "Browser-link inbox could not start. Pasted links remain available in Nexus setup.";
const PER_FRAME: usize = 10;

/// This window's routing inbox under `<ini dir>/mod-manager`, started on first use.
#[derive(Default)]
pub struct LinkInbox {
    pub inbox: Option<Inbox>,
    failed: bool,
    directory: Option<PathBuf>,
    /// Received links that start downloading as soon as the controller is idle.
    auto_downloads: VecDeque<LinkIdentity>,
}

/// `nxm_routing.context`: where browser links for this window would land.
pub fn context(ctl: &Controller) -> Context {
    let d = ctl.destination();
    Context {
        library_id: d.library_id,
        library_root: d.library_root,
        profile_id: d.profile_id,
        profile_name: d.profile_name,
        target_id: d.target_id,
        target_name: d.target_name,
        target_root: d.target_root,
        game: d.game,
        ready: d.ready,
    }
}

impl LinkInbox {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory: Some(directory), ..Self::default() }
    }

    fn resolve(&mut self) -> Result<PathBuf> {
        if self.directory.is_none() {
            self.directory = Some(mk_core::paths::AppPaths::discover().ini_dir()?.join("mod-manager"));
        }
        Ok(self.directory.clone().expect("set above"))
    }

    /// Starts the inbox once and republishes this window's destination.
    pub fn ensure(&mut self, ctl: &mut Controller) {
        let current = context(ctl);
        if self.inbox.is_none() && !self.failed {
            match self.resolve().and_then(|directory| Inbox::new(&directory, Some(current.clone()))) {
                Ok(inbox) => self.inbox = Some(inbox),
                Err(_) => {
                    self.failed = true;
                    ctl.state.error = FAILED.into();
                }
            }
        }
        if let Some(inbox) = &self.inbox
            && let Err(error) = inbox.publish(&current, false)
        {
            ctl.state.error = error.to_string();
        }
    }

    pub fn directory(&self) -> Option<&Path> {
        self.inbox.as_ref().and(self.directory.as_deref())
    }

    pub fn instance_id(&self) -> Option<String> {
        self.inbox.as_ref().map(Inbox::instance_id)
    }

    fn take(&self) -> Option<Request> {
        self.inbox.as_ref()?.requests.try_recv().ok()
    }

    pub fn close(&mut self) {
        if let Some(mut inbox) = self.inbox.take() {
            inbox.close();
        }
    }
}

/// `poll_nexus_intake`: takes up to ten routed links, then polls the controller and the update
/// schedule. True when a link arrived, so the shell shows mod_manager.
pub fn poll(nexus: &mut NexusTab, cx: &mut Ctx<'_>) -> bool {
    nexus.inbox.ensure(cx.ctl);
    let mut arrived = false;
    for _ in 0..PER_FRAME {
        let Some(request) = nexus.inbox.take() else { break };
        arrived = true;
        if let Err(error) = receive(nexus, cx, request) {
            cx.ctl.state.error = error.to_string();
        }
    }
    if let Err(error) = cx.ctl.poll() {
        cx.ctl.state.error = error.to_string();
    }
    start_auto_downloads(&mut nexus.inbox, cx.ctl);
    if let Err(error) = cx.ctl.tick_updates(None) {
        cx.ctl.state.error = error.to_string();
    }
    arrived
}

/// MO2-style: a received link downloads without a click; it waits while another operation runs.
fn start_auto_downloads(inbox: &mut LinkInbox, ctl: &mut Controller) {
    while !ctl.busy() && !ctl.runtime_active() {
        let Some(identity) = inbox.auto_downloads.pop_front() else { return };
        if ctl.state.nexus.pending_links.contains_key(&identity)
            && let Err(error) = ctl.download_nxm(&identity)
        {
            ctl.state.error = error.to_string();
        }
    }
}

fn receive(nexus: &mut NexusTab, cx: &mut Ctx<'_>, request: Request) -> Result<()> {
    let inbox = nexus.inbox.inbox.as_ref().ok_or_else(|| Error::invalid(FAILED))?;
    match nexus_reviews::receive(cx.ctl, inbox, &request)? {
        Received::Delivered => {
            cx.nav.request = Some(NavRequest::Nexus);
            if !cx.prefs.ask_nexus_downloads && cx.ctl.state.nexus.nexus_client.is_some() {
                let (game, mod_id, file_id) = request.link.identity();
                let identity = (game.to_owned(), mod_id, file_id);
                if !nexus.inbox.auto_downloads.contains(&identity) {
                    nexus.inbox.auto_downloads.push_back(identity);
                }
            }
        }
        Received::Stale => {
            let fresh = Request::new(&request.id, request.link);
            nexus.router.open(cx.ctl, cx.nav, &mut nexus.inbox, fresh)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::Dialog;
    use crate::nexus::test_support::{Fixture, LINK};
    use mod_manager::nexus::parse_nxm;
    use mod_manager::nxm_instances::{discover, send};

    /// Another window routes LINK here; the reply comes after the inbox queued it.
    fn deliver(fixture: &Fixture) {
        let destination = discover(&fixture.dir.path().join("ipc"), "fallout4").unwrap().remove(0);
        let request = Request::new(&format!("{:032x}", 7), parse_nxm(LINK).unwrap());
        assert_eq!(send(&destination, &request, false).state, "accepted");
    }

    #[test]
    fn ensure_publishes_this_window_and_survives_a_failed_start() {
        let mut fixture = Fixture::new();
        let mut inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        inbox.ensure(&mut fixture.ctl);
        let published = discover(&fixture.dir.path().join("ipc"), "fallout4").unwrap();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].context.profile_name, "Fixture profile");
        assert_eq!(Some(published[0].instance_id.clone()), inbox.instance_id());

        let blocker = fixture.dir.path().join("blocked");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let mut failing = LinkInbox::new(blocker);
        failing.ensure(&mut fixture.ctl);
        assert!(failing.inbox.is_none());
        assert_eq!(fixture.ctl.state.error, FAILED);
        fixture.ctl.state.error.clear();
        failing.ensure(&mut fixture.ctl);
        assert!(fixture.ctl.state.error.is_empty(), "a failed inbox is not retried every frame");
    }

    #[test]
    fn a_routed_link_switches_to_nexus_and_queues_for_review() {
        let mut fixture = Fixture::new();
        let mut tab = NexusTab::default();
        tab.inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        assert!(!poll(&mut tab, &mut fixture.cx()));
        deliver(&fixture);
        assert!(poll(&mut tab, &mut fixture.cx()));
        assert_eq!(fixture.nav.request, Some(NavRequest::Nexus));
        assert_eq!(fixture.ctl.state.nexus.pending_links.len(), 1);
        assert!(fixture.ctl.state.status.starts_with("Received Nexus request"), "{}", fixture.ctl.state.status);
    }

    fn jobs(fixture: &Fixture) -> Vec<(u64, u64)> {
        let queue = mod_manager::downloads::DownloadQueue::new(fixture.ctl.library.as_ref().unwrap());
        queue.records().unwrap().iter().map(|job| (job.mod_id, job.file_id)).collect()
    }

    #[test]
    fn a_routed_link_downloads_at_once_when_connected() {
        let mut fixture = Fixture::new();
        fixture.mapped();
        let mut tab = NexusTab::default();
        tab.inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        poll(&mut tab, &mut fixture.cx());
        deliver(&fixture);
        assert!(poll(&mut tab, &mut fixture.cx()));
        fixture.settle();
        // The startup update check held the controller; the link starts once it is idle.
        poll(&mut tab, &mut fixture.cx());
        fixture.settle();
        assert_eq!(jobs(&fixture), [(123, 456)], "the scheduler took the link without a click");
    }

    #[test]
    fn ask_before_downloading_keeps_the_link_queued() {
        let mut fixture = Fixture::new();
        fixture.mapped();
        fixture.prefs.ask_nexus_downloads = true;
        let mut tab = NexusTab::default();
        tab.inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        poll(&mut tab, &mut fixture.cx());
        deliver(&fixture);
        assert!(poll(&mut tab, &mut fixture.cx()));
        fixture.settle();
        assert!(jobs(&fixture).is_empty());
        assert_eq!(fixture.ctl.state.nexus.pending_links.len(), 1);
    }

    #[test]
    fn a_stale_routed_link_reopens_the_destination_review() {
        let mut fixture = Fixture::new();
        let mut tab = NexusTab::default();
        tab.inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        poll(&mut tab, &mut fixture.cx());
        deliver(&fixture);
        fixture.ctl.state.target_id = "moved".into();
        fixture.ctl.state.targets.clear();
        fixture.ctl.state.profile_id = "gone".into();
        assert!(poll(&mut tab, &mut fixture.cx()));
        assert!(fixture.ctl.state.nexus.pending_links.is_empty());
        assert!(tab.router.request.is_some());
        assert_eq!(fixture.nav.request, Some(NavRequest::Dialog(Dialog::BrowserDownloadDestination)));
    }
}
