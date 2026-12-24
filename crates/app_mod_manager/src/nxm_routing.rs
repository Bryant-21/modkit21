use std::sync::mpsc::{Receiver, TryRecvError, channel};

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::nxm_instances::{self, Destination, Reply, Request};
use mod_manager::process_identity::{ProcessState, process_state};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::inbox::LinkInbox;
use crate::nav::{Dialog, Nav};
use crate::nexus::{button, report, show};

const WAITING_LIMIT: usize = 100;

#[derive(Default)]
pub struct RoutingUi {
    pub request: Option<Request>,
    pub destinations: Vec<Destination>,
    pub selected: String,
    pub message: String,
    pub waiting: Vec<Request>,
    future: Option<Receiver<Reply>>,
    dismissed: bool,
}

fn closed_or_unknown(destination: &Destination) -> bool {
    !matches!(process_state(&destination.process), Ok(ProcessState::Alive))
}

impl RoutingUi {
    pub fn sending(&self) -> bool {
        self.future.is_some()
    }

    pub fn open(&mut self, ctl: &mut Controller, nav: &mut Nav, inbox: &mut LinkInbox, request: Request) -> Result<()> {
        if let Some(current) = &self.request {
            if request.id != current.id && self.waiting.iter().all(|item| item.id != request.id) {
                if self.waiting.len() >= WAITING_LIMIT {
                    return Err(Error::invalid(
                        "Browser routing review queue is full. Review or cancel pending links first.",
                    ));
                }
                self.waiting.push(request);
            }
            return Ok(());
        }
        self.selected = match (&request.destination, request.uncertain) {
            (Some(destination), true) => destination.instance_id.clone(),
            _ => String::new(),
        };
        self.request = Some(request);
        self.message.clear();
        self.dismissed = false;
        show(nav, Dialog::BrowserDownloadDestination);
        if let Err(Error::Io(_) | Error::Invalid(_)) = self.refresh(ctl, inbox) {
            self.destinations.clear();
            self.message = "Destination discovery is unavailable. Refresh after opening a matching profile.".into();
        }
        Ok(())
    }

    fn next(&mut self, ctl: &mut Controller, nav: &mut Nav, inbox: &mut LinkInbox) {
        self.request = None;
        if self.waiting.is_empty() {
            nav.dialog = Dialog::None;
        } else {
            let request = self.waiting.remove(0);
            let opened = self.open(ctl, nav, inbox, request);
            report(ctl, opened);
        }
    }

    pub fn refresh(&mut self, ctl: &mut Controller, inbox: &mut LinkInbox) -> Result<()> {
        inbox.ensure(ctl);
        let Some(request) = &mut self.request else { return Ok(()) };
        self.destinations = match inbox.directory() {
            Some(directory) => nxm_instances::discover(directory, &request.link.game)?,
            None => vec![],
        };
        match &request.destination {
            Some(destination) if request.uncertain && !closed_or_unknown(destination) => {
                self.destinations = vec![destination.clone()];
                self.message = "Delivery outcome is unknown. Check that instance's receipt before choosing another destination.".into();
            }
            _ if request.uncertain => {
                request.uncertain = false;
                request.destination = None;
                self.message = "Previous destination closed. Choose a live destination; cached downloads remain deduplicated within their library.".into();
            }
            _ => {}
        }
        if !self.destinations.iter().any(|d| d.instance_id == self.selected) {
            self.selected.clear();
        }
        Ok(())
    }

    pub fn send(&mut self) -> Result<()> {
        let destination = self
            .destinations
            .iter()
            .find(|d| d.instance_id == self.selected)
            .cloned()
            .ok_or_else(|| Error::invalid("Choose a live destination."))?;
        let Some(request) = &mut self.request else { return Ok(()) };
        request.destination = Some(destination.clone());
        let (request, (sender, receiver)) = (request.clone(), channel());
        std::thread::Builder::new().name("nxm-destination".into()).spawn(move || {
            let _ = sender.send(nxm_instances::send(&destination, &request, request.uncertain));
        })?;
        self.future = Some(receiver);
        Ok(())
    }

    /// Applies a finished delivery; nothing happens while it is still running.
    pub fn poll(&mut self, ctl: &mut Controller, nav: &mut Nav, inbox: &mut LinkInbox) {
        let Some(future) = &self.future else { return };
        let reply = match future.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Reply::state("uncertain"),
        };
        self.future = None;
        let state = reply.state.as_str();
        if self.dismissed {
            self.request = None;
            self.dismissed = false;
            ctl.state.status =
                format!("Browser routing review closed. Delivery state: {state}; routing requested no download.");
            if !self.waiting.is_empty() {
                let request = self.waiting.remove(0);
                let opened = self.open(ctl, nav, inbox, request);
                report(ctl, opened);
            }
            return;
        }
        let Some(request) = &mut self.request else { return };
        if matches!(state, "accepted" | "delivered") {
            let target = reply
                .context
                .clone()
                .or_else(|| request.destination.as_ref().map(|d| d.context.clone()))
                .unwrap_or_default();
            ctl.state.status = format!(
                "Browser request delivered to {} in {}. It downloads there once that window is connected to Nexus.",
                target.profile_name, target.library_root
            );
            self.next(ctl, nav, inbox);
            return;
        }
        request.uncertain = state == "uncertain";
        self.message = match state {
            "uncertain" => "Delivery outcome remains unknown. Check the same destination's receipt; no fallback download was started.",
            "unknown" => "That instance has no receipt. Sending again uses the same delivery ID.",
            "delivered_closed" => "This request was already delivered to a now-closed instance. Open that destination library to review its queue; routing will not duplicate it into another library.",
            "stale" => "Destination changed. Refresh and review it again.",
            "full" => "Destination inbox is full. Review its pending requests before retrying.",
            _ => "Destination rejected the request. Refresh and review again.",
        }
        .into();
    }

    pub fn close(&mut self) {
        self.request = None;
        self.waiting.clear();
        self.future = None;
    }

    pub fn dismiss(&mut self, ctl: &mut Controller) {
        self.waiting.clear();
        self.dismissed = self.future.is_some();
        if !self.dismissed {
            self.request = None;
        }
        ctl.state.status = "Browser routing review closed; its in-memory link was discarded. An earlier delivery may already be queued; no download was requested by routing.".into();
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, inbox: &mut LinkInbox) {
        heading(ui, "Choose a destination", 17.0);
        let Some(request) = &self.request else { return };
        let (uncertain, here) = (request.uncertain, inbox.instance_id());
        ui.child_window("nxm_destination_body")
            .size([0.0, -ui.frame_height_with_spacing() * 3.0])
            .build(ui, || {
                ui.text_wrapped(request.link.label());
                if !self.message.is_empty() {
                    ui.text_wrapped(&self.message);
                }
                if self.destinations.is_empty() {
                    ui.text_wrapped("No matching live destination. Open a profile with a known game, then refresh. Closing this review discards the in-memory browser key.");
                }
                let _disabled = ui.begin_disabled_with_cond(self.future.is_some());
                for destination in &self.destinations {
                    let _id = ui.push_id(destination.instance_id.as_str());
                    let prefix = if here.as_deref() == Some(destination.instance_id.as_str()) {
                        "This window: ".to_owned()
                    } else {
                        format!("Window {}: ", destination.process.pid)
                    };
                    let selected = destination.instance_id == self.selected;
                    if ui.selectable_config(format!("{prefix}{}###nxm_destination", destination.label())).selected(selected).build() {
                        self.selected = destination.instance_id.clone();
                    }
                    let context = &destination.context;
                    ui.text_disabled(&context.library_root);
                    ui.set_item_tooltip(format!(
                        "Library: {}\nGame: {}\nTarget folder: {}",
                        context.library_root,
                        context.game,
                        if context.target_root.is_empty() { "None" } else { &context.target_root }
                    ));
                }
                drop(_disabled);
                ui.text_wrapped("Choose the library, profile and game target that should receive this request. This queues a link for review; it does not download or install anything. Payload compatibility across game builds is unverified.");
            });
        let idle = self.future.is_none();
        if button(ui, "Refresh destinations##mm_routing", false, idle) {
            let refreshed = self.refresh(cx.ctl, inbox);
            report(cx.ctl, refreshed);
        }
        let send = if uncertain { "Check delivery receipt##mm_routing" } else { "Send to selected destination##mm_routing" };
        if button(ui, send, true, !self.selected.is_empty() && idle) {
            let sent = self.send();
            report(cx.ctl, sent);
        }
        ui.same_line();
        if button(ui, "Cancel browser routing##mm_routing", false, idle) {
            self.next(cx.ctl, cx.nav, inbox);
            cx.ctl.state.status = "Browser routing cancelled locally. An earlier uncertain delivery may already be queued; no download was requested by routing.".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::nav::NavRequest;
    use crate::nexus::test_support::{Fixture, LINK};
    use mod_manager::nexus::parse_nxm;

    fn request(file: u64) -> Request {
        let mut link = parse_nxm(LINK).unwrap();
        link.file_id = file;
        Request::new(&uuid_like(file), link)
    }

    fn uuid_like(seed: u64) -> String {
        format!("{seed:032x}")
    }

    #[test]
    fn a_second_link_waits_and_cancel_opens_it() {
        let mut fixture = Fixture::new();
        let mut inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        let mut router = RoutingUi::default();
        router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, request(456)).unwrap();
        assert_eq!(fixture.nav.request, Some(NavRequest::Dialog(Dialog::BrowserDownloadDestination)));
        assert_eq!(router.destinations.len(), 1, "this window is the only destination");
        router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, request(456)).unwrap();
        router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, request(457)).unwrap();
        assert_eq!(router.waiting.len(), 1);
        router.next(&mut fixture.ctl, &mut fixture.nav, &mut inbox);
        assert_eq!(router.request.as_ref().unwrap().link.file_id, 457);
        assert!(router.waiting.is_empty());
        fixture.nav.dialog = Dialog::BrowserDownloadDestination;
        router.next(&mut fixture.ctl, &mut fixture.nav, &mut inbox);
        assert!(router.request.is_none() && fixture.nav.dialog == Dialog::None);
        assert!(fixture.ctl.state.nexus.pending_links.is_empty());
    }

    #[test]
    fn waiting_queue_is_bounded() {
        let mut fixture = Fixture::new();
        let mut inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        let mut router = RoutingUi::default();
        router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, request(1)).unwrap();
        for file in 2..102 {
            router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, request(file)).unwrap();
        }
        let error = router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, request(500)).unwrap_err();
        assert!(error.to_string().contains("queue is full"));
    }

    #[test]
    fn sending_to_this_window_delivers_one_reviewable_request() {
        let mut fixture = Fixture::new();
        let mut inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        let mut router = RoutingUi::default();
        router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, request(456)).unwrap();
        router.selected = router.destinations[0].instance_id.clone();
        router.send().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while router.sending() {
            router.poll(&mut fixture.ctl, &mut fixture.nav, &mut inbox);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(fixture.ctl.state.status.contains("downloads there once that window is connected"), "{}", fixture.ctl.state.status);
        assert!(router.request.is_none());
        let delivered = inbox.inbox.as_ref().unwrap().requests.try_recv().unwrap();
        assert_eq!(delivered.link.identity(), ("fallout4", 123, 456));
        assert!(fixture.ctl.state.nexus.pending_links.is_empty(), "routing never queues a download");
    }

    #[test]
    fn uncertain_request_with_a_closed_destination_is_reset() {
        let mut fixture = Fixture::new();
        let mut inbox = LinkInbox::new(fixture.dir.path().join("ipc"));
        inbox.ensure(&mut fixture.ctl);
        let mut gone = inbox.inbox.as_ref().unwrap().destination();
        gone.instance_id = uuid_like(9);
        gone.process.pid = u32::MAX - 1;
        let mut uncertain = request(456);
        uncertain.destination = Some(gone);
        uncertain.uncertain = true;
        let mut router = RoutingUi::default();
        router.open(&mut fixture.ctl, &mut fixture.nav, &mut inbox, uncertain).unwrap();
        let request = router.request.as_ref().unwrap();
        assert!(!request.uncertain && request.destination.is_none());
        assert!(router.message.starts_with("Previous destination closed"));
        assert!(router.selected.is_empty());
    }
}
