use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mod_manager::browser_links::{self, Registry};
use mod_manager::controller::Controller;
use mod_manager::download_scheduler::Selector;
use mod_manager::error::{Error, Result};
use mod_manager::library::ModRow;
use mod_manager::nexus::{GAMES, NexusClient, NxmLink};
use mod_manager::nexus_reviews::{self, Destination, DestinationPin, LinkIdentity};
use serde_json::{Value, json};
use ui_kit::dear_app::imgui::{InputTextFlags, TreeNodeFlags, Ui};
use ui_kit::widgets::{heading, scaled, section, status_indicator};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::inbox::LinkInbox;
use crate::nav::{Dialog, Nav, NavRequest};
use crate::nexus_account::AccountUi;
use crate::nexus_bulk::BulkUi;
use crate::nxm_routing::RoutingUi;
use crate::testing::record;

const API_PAGE: &str = "https://www.nexusmods.com/users/myaccount?tab=api+access";

/// What the reviews read from the controller, copied so a worker thread can hold it. The copy
/// cannot see the context move during a batch, so only the batch's own result is reported.
pub struct ControllerSession {
    client: Option<NexusClient>,
    rows: Vec<ModRow>,
    context: Value,
    destination: Destination,
    pending: Vec<(LinkIdentity, NxmLink)>,
    pins: BTreeMap<LinkIdentity, Option<DestinationPin>>,
    active: BTreeSet<LinkIdentity>,
    downloads_active: bool,
    rate_blocked: bool,
}

impl ControllerSession {
    pub fn of(ctl: &Controller) -> Self {
        let nexus = &ctl.state.nexus;
        Self {
            client: nexus.nexus_client.as_ref().map(NexusClient::for_transfer),
            rows: ctl.state.rows.clone(),
            context: session_context(ctl),
            destination: ctl.destination(),
            pending: nexus.pending_links.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            pins: nexus.pending_destinations.clone(),
            active: nexus
                .pending_links
                .keys()
                .filter(|identity| ctl.transfer_active(&Selector::Identity(identity)))
                .cloned()
                .collect(),
            downloads_active: ctl.downloads_active(),
            rate_blocked: ctl.now() < ctl.updates.rate_blocked_until,
        }
    }
}

/// `NexusContext` is the crate's opaque "nothing moved" snapshot; its debug text is equal
/// exactly when its fields are.
pub fn session_context(ctl: &Controller) -> Value {
    json!(format!("{:?}", ctl.nexus_context()))
}

impl nexus_reviews::Session for ControllerSession {
    fn client(&self) -> Option<&NexusClient> {
        self.client.as_ref()
    }
    fn row(&self, mod_id: &str) -> Option<nexus_reviews::ModRow> {
        self.rows.iter().find(|row| row.id == mod_id).map(|row| nexus_reviews::ModRow {
            id: row.id.clone(),
            name: row.name.clone(),
            kind: row.kind.clone(),
            version: row.version.clone(),
            nexus_game: row.nexus_game.clone(),
            nexus_mod_id: row.nexus_mod_id.max(0) as u64,
            nexus_file_id: row.nexus_file_id.max(0) as u64,
        })
    }
    fn context(&self) -> Value {
        self.context.clone()
    }
    fn destination(&self) -> Destination {
        self.destination.clone()
    }
    fn pending_links(&self) -> Vec<(LinkIdentity, NxmLink)> {
        self.pending.clone()
    }
    fn pending_destination(&self, identity: &LinkIdentity) -> Option<DestinationPin> {
        self.pins.get(identity).cloned().flatten()
    }
    fn transfer_active(&self, identity: &LinkIdentity) -> bool {
        self.active.contains(identity)
    }
    fn downloads_active(&self) -> bool {
        self.downloads_active
    }
    fn rate_blocked(&self) -> bool {
        self.rate_blocked
    }
    fn schedule_download(&self, _link: &NxmLink) -> Result<()> {
        Err(Error::invalid("Queue reviewed downloads through the controller."))
    }
}

pub(crate) use crate::toolbar::button;

/// `workspace._action`: an error becomes the controller's visible error.
pub(crate) fn report<T>(ctl: &mut Controller, result: Result<T>) -> Option<T> {
    result.map_err(|error| ctl.state.error = error.to_string()).ok()
}

pub(crate) fn show(nav: &mut Nav, dialog: Dialog) {
    nav.request = Some(NavRequest::Dialog(dialog));
}

#[derive(Default)]
pub struct NexusTab {
    pub account: AccountUi,
    pub bulk: BulkUi,
    pub router: RoutingUi,
    pub installer: crate::download_install::DownloadInstaller,
    pub inbox: LinkInbox,
    api_key: String,
    remember: bool,
    nxm_input: String,
    protocol_confirmed: bool,
    previous_handler: String,
}

impl NexusTab {
    /// `handle_nxm`: a browser link for this window opens the destination review.
    pub fn handle_nxm(&mut self, ctl: &mut Controller, nav: &mut Nav, link: &NxmLink) -> Result<()> {
        let request = mod_manager::nxm_instances::take_startup(link);
        self.router.open(ctl, nav, &mut self.inbox, request)
    }

    pub fn close_workflow(&mut self, cx: &mut Ctx<'_>) {
        match cx.nav.dialog {
            Dialog::BrowserDownloadDestination => self.router.dismiss(cx.ctl),
            Dialog::NexusBatchReview if !cx.busy() => self.bulk.reset(),
            _ => {}
        }
    }

    pub fn poll(&mut self, cx: &mut Ctx<'_>) {
        self.router.poll(cx.ctl, cx.nav, &mut self.inbox);
        self.bulk.poll();
    }

    pub fn cleanup(&mut self) {
        self.router.close();
        self.inbox.close();
    }

    pub fn draw_account(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.account.draw(ui, cx);
    }

    pub fn draw_bulk(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.bulk.draw(ui, cx);
    }

    pub fn draw_router(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.router.draw(ui, cx, &mut self.inbox);
    }

    pub fn register(&mut self, ctl: &mut Controller, registry: &dyn Registry, exe: &Path) -> Result<()> {
        self.previous_handler = browser_links::register_handler(self.protocol_confirmed, registry, exe)?;
        ctl.state.status = "Registered ModBox21 for nxm links. Approve the browser prompt; if Windows retains another default, select ModBox21 in Default apps.".into();
        Ok(())
    }

    pub fn draw_tab(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Nexus connection", 22.0);
        ui.text_wrapped("Connect with a personal API key. Remembered keys stay in Windows Credential Manager and reconnect at startup. Browser sign-in is unavailable until Nexus registers ModBox21.");
        let _disabled = ui.begin_disabled_with_cond(cx.busy());
        match cx.ctl.state.nexus.nexus_client.as_ref() {
            Some(client) => {
                let name = client.user.as_ref().map_or("", |user| user.name.as_str());
                status_indicator(ui, &format!("Connected: {name}"), "success");
                if button(ui, "Disconnect and forget key##mm_nexus", false, true) {
                    cx.act(|ctl| Ok(ctl.disconnect_nexus()?));
                }
            }
            None => {
                ui.set_next_item_width(-1.0);
                ui.input_text("##nexus_key", &mut self.api_key)
                    .hint("Personal API key")
                    .flags(InputTextFlags::PASSWORD)
                    .build();
                ui.checkbox("Remember securely and reconnect at startup##mm_nexus", &mut self.remember);
                record(ui, "Remember securely and reconnect at startup##mm_nexus");
                if button(ui, "Connect to Nexus##mm_nexus", true, !self.api_key.is_empty()) {
                    let (key, remember) = (std::mem::take(&mut self.api_key), self.remember);
                    cx.act(|ctl| Ok(ctl.connect_nexus(&key, remember)?));
                }
                if button(ui, "Reconnect saved account##mm_nexus", false, true) {
                    cx.act(|ctl| Ok(ctl.connect_nexus("", false)?));
                }
                ui.same_line();
                if button(ui, "Open API access page##mm_nexus", false, true) {
                    cx.act(|_| Ok(mod_manager::nexus_links::browse(API_PAGE, &mod_manager::nexus_links::shell_open)?));
                }
            }
        }
        let nexus = &mut cx.ctl.state.nexus;
        let mut domains: Vec<&str> = GAMES.to_vec();
        domains.sort_unstable();
        if !domains.contains(&nexus.nexus_game.as_str()) {
            nexus.nexus_game = "fallout4".into();
        }
        let mut index = domains.iter().position(|d| *d == nexus.nexus_game).unwrap_or(0);
        ui.set_next_item_width(scaled(ui, 260.0));
        if ui.combo_simple_string("Library game##mm_nexus", &mut index, &domains) {
            nexus.nexus_game = domains[index].into();
        }
        ui.checkbox("Check mapped Nexus mod versions automatically##mm_nexus", &mut nexus.auto_updates);
        record(ui, "Check mapped Nexus mod versions automatically##mm_nexus");
        ui.checkbox("Include published files and account state in automatic checks##mm_nexus", &mut nexus.auto_file_checks);
        record(ui, "Include published files and account state in automatic checks##mm_nexus");
        let mut hours = nexus.update_hours.round() as i32;
        if ui.slider("Interval (hours)##mm_nexus", 1, 24, &mut hours) {
            nexus.update_hours = f64::from(hours);
        }
        ui.text_wrapped("Checks resume in batches of 20, at least a minute apart. The interval controls when each mod is checked again. Progress and rate-limit delays survive restarts.");
        let connected = cx.ctl.state.nexus.nexus_client.is_some();
        if button(ui, "Check versions now##mm_nexus", false, connected) {
            cx.act(|ctl| Ok(ctl.check_updates(true)?));
        }
        if button(ui, "Check files, versions and account (next 20)##mm_nexus", false, connected) {
            cx.act(|ctl| Ok(ctl.check_nexus_batch(true)?));
        }
        section(ui, "nexus_incoming", "Download requests", || self.draw_requests(ui, cx));
        crate::download_jobs::draw(ui, cx);
        if disclosure(ui, "Browser protocol setup (opt in)##mm_nexus", TreeNodeFlags::NONE) {
            ui.text_wrapped("This changes the current user's nxm handler to ModBox21. Existing MO2/Vortex browser handling may be replaced. Windows Default apps or the browser may also require confirmation. Registration is never automatic.");
            ui.checkbox("Use ModBox21 instead of my current nxm handler##mm_nexus", &mut self.protocol_confirmed);
            record(ui, "Use ModBox21 instead of my current nxm handler##mm_nexus");
            if button(ui, "Register browser handler##mm_nexus", true, self.protocol_confirmed) {
                let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("ModBox21.exe"));
                cx.act(|ctl| Ok(self.register(ctl, &browser_links::WindowsRegistry::system(), &exe)?));
            }
            if !self.previous_handler.is_empty() {
                ui.text_wrapped(format!("Previous handler (for manual restoration): {}", self.previous_handler));
            }
        }
    }

    fn draw_requests(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if self.router.request.is_some() && button(ui, "Review pending browser destination##mm_nexus", false, true) {
            show(cx.nav, Dialog::BrowserDownloadDestination);
        }
        ui.checkbox("Ask before downloading from Nexus links##mm_nexus", &mut cx.prefs.ask_nexus_downloads);
        record(ui, "Ask before downloading from Nexus links##mm_nexus");
        let ready = {
            let ctl = &*cx.ctl;
            !ctl.state.nexus.pending_links.is_empty() && ctl.state.nexus.nexus_client.is_some() && ctl.library.is_some()
        };
        if button(ui, "Review pending downloads (next 20)##mm_nexus", false, ready) {
            cx.act(|ctl| Ok(self.bulk.open_downloads(ctl)?));
            if self.bulk.plan.is_some() {
                show(cx.nav, Dialog::NexusBatchReview);
            }
        }
        ui.set_next_item_width(-1.0);
        ui.input_text("##nxm_paste", &mut self.nxm_input)
            .hint("Paste nxm:// link (tokens hidden)")
            .flags(InputTextFlags::PASSWORD)
            .build();
        if button(ui, "Queue pasted link##mm_nexus", false, !self.nxm_input.is_empty()) {
            let value = std::mem::take(&mut self.nxm_input);
            cx.act(|ctl| Ok(ctl.accept_nxm(&value, None).map(drop)?));
        }
        let usable = cx.ctl.library.is_some() && cx.ctl.state.nexus.nexus_client.is_some();
        let pending: Vec<(LinkIdentity, String)> =
            cx.ctl.state.nexus.pending_links.iter().map(|(k, link)| (k.clone(), link.label())).collect();
        for (identity, label) in pending {
            let _id = ui.push_id(label.as_str());
            ui.text(&label);
            let active = cx.ctl.transfer_active(&Selector::Identity(&identity));
            if button(ui, "Download##mm_nexus", true, usable && !active) {
                cx.act(|ctl| Ok(ctl.download_nxm(&identity)?));
            }
            ui.same_line();
            if active && button(ui, "Pause request##mm_nexus", false, true) {
                cx.ctl.pause_download(&Selector::Identity(&identity));
            }
            if button(ui, "Remove request##mm_nexus", false, !active) {
                cx.ctl.state.nexus.pending_links.remove(&identity);
            }
        }
        let has_profile = !cx.ctl.state.profile_id.is_empty();
        let records: Vec<String> = cx.ctl.state.nexus.download_records.iter().map(|record| record.path.clone()).collect();
        for path in records {
            let _id = ui.push_id(path.as_str());
            ui.text(Path::new(&path).file_name().unwrap_or_default().to_string_lossy());
            if button(ui, "Review for install##mm_nexus", false, has_profile) {
                let opened = self.installer.open(cx.ctl, cx.nav, Path::new(&path), false);
                report(cx.ctl, opened);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! A controller over a seeded temp library and a fake Nexus transport (never the network).
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use mod_manager::controller::Controller;
    use mod_manager::error::Result;
    use mod_manager::host::HostPaths;
    use mod_manager::nexus::{NexusClient, NexusUser};
    use mod_manager::nexus_transport::{NexusRequest, NexusResponse, NexusTransport};

    use crate::ctx::Ctx;
    use crate::nav::Nav;
    use crate::prefs::Prefs;
    use crate::shared::Shared;
    use crate::shortcuts::Shortcuts;

    pub const A: &str = "0000000000000000000000000000000a";
    pub const B: &str = "0000000000000000000000000000000b";
    pub const LINK: &str = "nxm://fallout4/mods/123/files/456?key=fixture-key&expires=4000000000&user_id=42";

    /// Records request URLs and answers every call with an empty JSON object.
    #[derive(Clone, Default)]
    pub struct Transport(pub Arc<Mutex<Vec<String>>>);

    impl Transport {
        pub fn urls(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl NexusTransport for Transport {
        fn send(&self, request: NexusRequest) -> Result<NexusResponse> {
            self.0.lock().unwrap().push(request.url.clone());
            Ok(NexusResponse::from_bytes(200, &[], b"{}"))
        }
    }

    pub struct Fixture {
        pub ctl: Controller,
        pub nav: Nav,
        pub shared: Shared,
        pub prefs: Prefs,
        pub keys: Shortcuts,
        pub dir: tempfile::TempDir,
        pub profile: String,
    }

    impl Fixture {
        /// A standalone fo4 instance (fake game folder) whose profile also holds external mods `A`
        /// and `B` (named "a" and "b").
        #[allow(clippy::default_constructed_unit_structs)]
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut ctl = Controller::new(HostPaths::new(
                dir.path().join("app-data"),
                dir.path().join("app-code"),
                dir.path().join("app").join("ModBox21.exe"),
            ));
            let game = dir.path().join("game");
            std::fs::create_dir_all(game.join("Data")).unwrap();
            std::fs::write(game.join("Fallout4.exe"), b"fixture").unwrap();
            ctl.create_instance("fo4", &game, &dir.path().join("library").to_string_lossy(), "Fixture profile").unwrap();
            let mut fixture = Self { ctl, nav: Nav::default(), shared: Shared::default(), prefs: Prefs::default(), keys: Shortcuts::default(), dir, profile: String::new() };
            fixture.settle();
            assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
            let (dir, profile) = (fixture.dir.path().to_owned(), fixture.ctl.state.profile_id.clone());
            fixture
                .ctl
                .library
                .as_ref()
                .unwrap()
                .db(|db| {
                    let conn = db.conn();
                    for (index, id) in [A, B].iter().enumerate() {
                        let source = dir.join("sources").join(id);
                        std::fs::create_dir_all(&source)?;
                        conn.execute(
                            "INSERT INTO mods(id,name,source,kind,category,categories_json) VALUES (?1,?2,?3,'external','','')",
                            (id, ["a", "b"][index], source.to_string_lossy()),
                        )?;
                        conn.execute(
                            "INSERT INTO entries(profile_id,mod_id,priority,enabled,group_name) VALUES (?1,?2,?3,1,'')",
                            (&profile, id, 100 + index as i64),
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
            fixture.ctl.refresh().unwrap();
            fixture.profile = profile;
            fixture
        }

        pub fn cx(&mut self) -> Ctx<'_> {
            Ctx { ctl: &mut self.ctl, nav: &mut self.nav, shared: &mut self.shared, prefs: &mut self.prefs, keys: &self.keys }
        }

        /// Maps mods `A`/`B` to Nexus mods 123/124 and connects a fake free account.
        pub fn mapped(&mut self) -> Transport {
            self.ctl
                .library
                .as_ref()
                .unwrap()
                .db(|db| {
                    for (index, id) in [A, B].iter().enumerate() {
                        db.conn().execute(
                            "UPDATE mods SET nexus_game='fallout4',nexus_mod_id=?1,nexus_file_id=1,version='1.2' WHERE id=?2",
                            (123 + index as i64, id),
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
            self.ctl.refresh().unwrap();
            let transport = Transport::default();
            let mut client = NexusClient::new("fixture-session", Arc::new(transport.clone())).unwrap();
            client.user = Some(NexusUser { user_id: 42, name: "Fixture account".into(), premium: false });
            self.ctl.state.nexus.nexus_client = Some(client);
            transport
        }

        pub fn settle(&mut self) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while self.ctl.busy() {
                self.ctl.poll().unwrap();
                assert!(Instant::now() < deadline, "job did not finish");
                std::thread::sleep(Duration::from_millis(2));
            }
            self.ctl.poll().unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::test_support::{Fixture, LINK};
    use super::*;
    use mod_manager::nexus_reviews::Session;

    #[derive(Default)]
    struct FakeRegistry(RefCell<Vec<String>>);

    impl Registry for FakeRegistry {
        fn current_handler(&self) -> Result<String> {
            Ok("\"FixtureMO2.exe\" \"%1\"".into())
        }
        fn set_values(&self, path: &str, _values: &[(&str, &str)]) -> Result<()> {
            self.0.borrow_mut().push(path.into());
            Ok(())
        }
    }

    #[test]
    fn registry_handler_requires_opt_in_and_keeps_the_previous_handler() {
        let mut fixture = Fixture::new();
        let (mut tab, registry) = (NexusTab::default(), FakeRegistry::default());
        let exe = Path::new("C:/ModBox21/ModBox21.exe");
        let refused = tab.register(&mut fixture.ctl, &registry, exe).unwrap_err().to_string();
        assert!(refused.contains("Confirm") && registry.0.borrow().is_empty());
        tab.protocol_confirmed = true;
        tab.register(&mut fixture.ctl, &registry, exe).unwrap();
        assert!(tab.previous_handler.contains("FixtureMO2"));
        assert!(registry.0.borrow().iter().any(|path| path.contains("ModBox21.nxm")));
        assert!(fixture.ctl.state.status.starts_with("Registered ModBox21"));
    }

    #[test]
    fn session_snapshot_reads_rows_destination_and_pending_links() {
        let mut fixture = Fixture::new();
        fixture.mapped();
        fixture.ctl.accept_nxm(LINK, None).unwrap();
        let session = ControllerSession::of(&fixture.ctl);
        let row = session.row(test_support::A).unwrap();
        assert_eq!((row.nexus_game.as_str(), row.nexus_mod_id, row.version.as_str()), ("fallout4", 123, "1.2"));
        assert!(session.destination().ready && session.destination().game == "fallout4");
        assert_eq!(session.pending_links().len(), 1);
        assert_eq!(session.context(), session_context(&fixture.ctl));
        fixture.ctl.state.profile_id = "other".into();
        assert_ne!(session.context(), session_context(&fixture.ctl));
    }
}
