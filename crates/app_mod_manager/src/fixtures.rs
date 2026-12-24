//! Seeded temp libraries for tests and the demo: never touches the user's settings, library,
//! credentials or the network.
#![cfg(any(test, feature = "fixtures"))]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::host::HostPaths;
use mod_manager::library::Library;
use mod_manager::mo2_inspection::inspect;
use mod_manager::nexus::NexusClient;
use mod_manager::nexus_auth::Credentials;
use mod_manager::nexus_transport::{NexusRequest, NexusResponse, NexusTransport};
use mod_manager::op::{CancelToken, Op};

pub const FOMOD_XML: &str = r#"<config xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
 <moduleName>Fixture texture pack</moduleName>
 <requiredInstallFiles><file source="base.txt" destination="textures/shared.txt"/></requiredInstallFiles>
 <installSteps order="Explicit"><installStep name="Choose resolution"><optionalFileGroups order="Explicit">
  <group name="Resolution" type="SelectExactlyOne"><plugins order="Explicit">
   <plugin name="Standard"><description>A small texture set.</description>
    <files><folder source="standard" destination="textures" priority="1"/></files>
    <typeDescriptor><type name="Recommended"/></typeDescriptor></plugin>
   <plugin name="High"><description>A larger texture set.</description>
    <files><folder source="high" destination="textures" priority="2"/></files>
    <typeDescriptor><type name="Optional"/></typeDescriptor></plugin>
  </plugins></group></optionalFileGroups></installStep></installSteps>
</config>"#;

#[derive(Default)]
pub struct MemoryCredentials(pub Mutex<String>);

impl Credentials for MemoryCredentials {
    fn read(&self) -> Result<String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn write(&self, key: &str) -> Result<()> {
        *self.0.lock().unwrap() = key.into();
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        self.0.lock().unwrap().clear();
        Ok(())
    }
}

/// Answers key validation with a fixture account and everything else with 404.
pub struct FakeTransport;

impl NexusTransport for FakeTransport {
    fn send(&self, request: NexusRequest) -> Result<NexusResponse> {
        if request.url.contains("users/validate.json") {
            let body = br#"{"user_id": 42, "name": "Fixture account", "is_premium": false}"#;
            return Ok(NexusResponse::from_bytes(200, &[], body));
        }
        Ok(NexusResponse::from_bytes(404, &[], b"{}"))
    }
}

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub controller: Controller,
    /// A zipped FOMOD package beside the library (not installed).
    pub package: PathBuf,
}

impl Fixture {
    pub fn root(&self) -> &Path {
        self.dir.path()
    }
}

pub fn empty() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let package = make_package(dir.path());
    let controller = controller(dir.path());
    Fixture { dir, controller, package }
}

/// A library imported from a generated MO2 instance: profiles `Default`/`Alternate`, mods
/// `Base`/`Override`/`Disabled`, the separator group `Visual`, plugins `Fixture.esp` (active)
/// and `Disabled.esp`, one category.
pub fn seeded() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let package = make_package(dir.path());
    let instance = make_mo2(dir.path());
    let library = Library::open(dir.path().join("library"), true).unwrap().0;
    let preview = inspect(&instance, &CancelToken::new(), &Default::default()).unwrap();
    library.import_mo2(&preview, None, false, &Op::none()).unwrap();
    let mut controller = controller(dir.path());
    controller.library = Some(library);
    controller.refresh().unwrap();
    settle(&mut controller);
    Fixture { dir, controller, package }
}

/// An existing library on disk behind a temp app-data folder; settings, credentials, network and
/// launching stay fixture-only.
pub fn existing(library: &Path) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let package = make_package(dir.path());
    let mut controller = controller(dir.path());
    controller.library = Some(Library::open(library, false).unwrap().0);
    controller.refresh().unwrap();
    settle(&mut controller);
    Fixture { dir, controller, package }
}

fn controller(dir: &Path) -> Controller {
    let host = HostPaths::new(dir.join("app-data"), dir.join("app-code"), dir.join("app").join("ModBox21.exe"));
    let mut controller = Controller::new(host);
    controller.credentials = Arc::new(MemoryCredentials::default());
    controller.nexus_factory = Arc::new(|key| NexusClient::new(key, Arc::new(FakeTransport)));
    controller.spawn = Arc::new(|_| Err(std::io::Error::other("fixture: launching is disabled")));
    controller
}

/// Polls until the controller is idle; panics after a minute.
pub fn settle(controller: &mut Controller) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while controller.busy() {
        controller.poll().unwrap();
        assert!(Instant::now() < deadline, "job did not finish");
        std::thread::sleep(Duration::from_millis(2));
    }
    controller.poll().unwrap();
}

/// `FixtureMod.zip`: a FOMOD with one required file and a two-option step.
pub fn make_package(dir: &Path) -> PathBuf {
    let path = dir.join("FixtureMod.zip");
    let mut archive = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in [
        ("fomod/ModuleConfig.xml", FOMOD_XML.as_bytes()),
        ("base.txt", b"base"),
        ("standard/shared.txt", b"standard"),
        ("high/shared.txt", b"high"),
    ] {
        archive.start_file(name, options).unwrap();
        archive.write_all(data).unwrap();
    }
    archive.finish().unwrap();
    path
}

pub fn make_mo2(dir: &Path) -> PathBuf {
    let root = dir.join("fixture-mo2");
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        root.join("ModOrganizer.ini"),
        &format!(
            "[General]\ngameName=Fallout 4\n[Settings]\nbase_directory={}\nmod_directory=%BASE_DIR%/mods\nprofiles_directory=%BASE_DIR%/profiles\n",
            root.display()
        ),
    );
    write(root.join("categories.dat"), "1|Visuals||0\n");
    for name in ["Base", "Override", "Disabled"] {
        let folder = root.join("mods").join(name);
        write(folder.join("textures/shared.txt"), &name.to_lowercase());
        write(folder.join("meta.ini"), "[General]\nversion=1.2\ncategory=1\nnotes=fixture\n");
        write(folder.join("Fixture.esp"), "synthetic fixture; not a game plugin");
    }
    write(root.join("mods/Base/Disabled.esp"), "synthetic fixture; not a game plugin");
    std::fs::create_dir_all(root.join("mods/Visual_separator")).unwrap();
    for name in ["Default", "Alternate"] {
        let profile = root.join("profiles").join(name);
        write(profile.join("modlist.txt"), "# MO2 reverse order\n-Visual_separator\n-Disabled\n+Override\n+Base\n");
        write(profile.join("plugins.txt"), "*Fixture.esp\nDisabled.esp\n");
        write(profile.join("loadorder.txt"), "Fixture.esp\nDisabled.esp\n");
        write(profile.join("Fallout4.ini"), "[Fixture]\nvalue=unchanged\n");
    }
    root
}

/// The workspace-owned state a `Ctx` borrows, for tests that drive one panel.
#[derive(Default)]
pub struct Parts {
    pub nav: crate::nav::Nav,
    pub shared: crate::shared::Shared,
    pub prefs: crate::prefs::Prefs,
    pub keys: crate::shortcuts::Shortcuts,
}

impl Parts {
    /// Parts with the default settings applied (as the workspace does at startup).
    pub fn new(ctl: &mut Controller) -> Self {
        let mut parts = Self::default();
        parts.prefs.apply(&crate::prefs::defaults(), &mut parts.shared, &mut parts.keys, ctl);
        parts
    }

    pub fn cx<'a>(&'a mut self, ctl: &'a mut Controller) -> crate::ctx::Ctx<'a> {
        crate::ctx::Ctx { ctl, nav: &mut self.nav, shared: &mut self.shared, prefs: &mut self.prefs, keys: &self.keys }
    }
}

pub fn message<T>(result: Result<T>) -> String {
    result.err().map(|e: Error| e.to_string()).expect("expected an error")
}
