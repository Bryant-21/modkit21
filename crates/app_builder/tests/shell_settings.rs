use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;

use app_builder::ModBuilderWorkspace;
use dear_app::imgui::{Context, Ui};
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value};
use toolkit_shell::dock::DockWindow;
use toolkit_shell::frame::{ShellFrame, configure_io};
use toolkit_shell::host::ToolkitHost;
use toolkit_shell_modding::variants::get_variant;
use toolkit_shell::workspace::{InitCx, Workspace};

// One live ImGui context per process.
static LOCK: Mutex<()> = Mutex::new(());

type Shared = Rc<RefCell<ModBuilderWorkspace>>;

/// Lets the test reach the builder the host owns; panels are not drawn.
struct Handle(Shared);

impl Workspace for Handle {
    fn id(&self) -> &str {
        "mod_builder"
    }
    fn name(&self) -> &str {
        "Mod Builder"
    }
    fn icon(&self) -> &str {
        ""
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        Vec::new()
    }
    fn draw_window(&mut self, _: &Ui, _: &str) -> anyhow::Result<()> {
        Ok(())
    }
    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        self.0.borrow_mut().initialize(cx)
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        self.0.borrow().settings_defaults()
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.0.borrow_mut().apply_settings(settings);
    }
    fn collect_settings(&self) -> Map<String, Value> {
        self.0.borrow().collect_settings()
    }
    fn draw_settings(&mut self, ui: &Ui) -> bool {
        self.0.borrow_mut().draw_settings(ui)
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.0.borrow_mut().sync_settings(settings)
    }
}

struct Shell {
    dir: tempfile::TempDir,
    builder: Shared,
    host: ToolkitHost,
    frame: ShellFrame,
    ctx: Context,
}

impl Shell {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = ModBuilderWorkspace::default();
        ws.app.project_root = dir.path().to_path_buf();
        let builder = Rc::new(RefCell::new(ws));
        let mut host = ToolkitHost::new(Self::settings_at(&dir), vec![Box::new(Handle(builder.clone()))]);
        host.switch_workspace("mod_builder", false).unwrap();
        let frame = ShellFrame::new(get_variant("full").unwrap(), &host, None);
        let mut ctx = Context::create();
        ctx.set_ini_filename(None::<std::path::PathBuf>).unwrap();
        ctx.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
        configure_io(ctx.io_mut());
        ctx.io_mut().set_display_size([1400.0, 900.0]);
        ctx.io_mut().set_delta_time(1.0 / 60.0);
        Self { dir, builder, host, frame, ctx }
    }

    fn settings_at(dir: &tempfile::TempDir) -> ToolkitSettings {
        ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"))
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            let ui = self.ctx.frame();
            self.frame.draw(ui, &mut self.host, None);
            let _ = self.ctx.render_legacy();
        }
    }

    fn stored(&self) -> Map<String, Value> {
        self.host.settings().get_workspace_settings("mod_builder")
    }
}

#[test]
fn builder_edit_survives_closing_settings_and_reaches_disk() {
    let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut shell = Shell::new();
    shell.frames(2);
    shell.frame.settings_window.open("ws:mod_builder", shell.host.settings());
    shell.frames(1);

    shell.builder.borrow_mut().app.set_archive_max_size_gb(1.5);
    shell.builder.borrow_mut().app.set_move_archives(true);
    shell.frames(1);
    assert_eq!(shell.stored()["archive_max_size_gb"], 1.5, "written as it changes, not at shutdown");
    assert!(!shell.stored().contains_key("indexes"));
    let on_disk = Shell::settings_at(&shell.dir).get_workspace_settings("mod_builder");
    assert_eq!(on_disk["archive_max_size_gb"], 1.5, "a crash after the edit loses nothing");

    shell.frame.settings_window.save(shell.host.settings_mut());
    shell.frame.settings_window.saved_and_closed = true;
    shell.frames(1);
    let builder = shell.builder.borrow();
    assert_eq!(builder.app.archive_max_size_gb(), 1.5);
    assert!(builder.app.move_archives);
    assert!(!builder.app.ws.contains_key("indexes"));
    drop(builder);
    shell.frames(1);
    assert_eq!(shell.stored()["archive_max_size_gb"], 1.5);
    assert!(!shell.stored().contains_key("indexes"));
}

#[test]
fn builder_follows_the_live_toolkit_settings_after_replace_settings() {
    let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut shell = Shell::new();
    shell.frames(2);
    assert_eq!(shell.builder.borrow().app.mod_prefix(), "");

    let mut replacement = Shell::settings_at(&shell.dir);
    replacement.mod_prefix = "ZZZ".into();
    replacement.paths.insert("fo4".into(), serde_json::json!({"root_dir": "D:/Games/Fallout 4"}));
    shell.host.replace_settings(replacement);
    shell.frames(1);
    let builder = shell.builder.borrow();
    assert_eq!(builder.app.mod_prefix(), "ZZZ");
    assert_eq!(builder.app.resolve_game_dir_path("fo4").unwrap(), std::path::PathBuf::from("D:/Games/Fallout 4"));
    assert_eq!(builder.app.fo4_install_choices[0].root_dir, "D:/Games/Fallout 4");
}

/// A workspace with no `sync_settings`: only `collect_settings` carries its edits to the shell.
struct Counter(Rc<std::cell::Cell<i64>>);

impl Workspace for Counter {
    fn id(&self) -> &str {
        "counter"
    }
    fn name(&self) -> &str {
        "Counter"
    }
    fn icon(&self) -> &str {
        ""
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        Vec::new()
    }
    fn draw_window(&mut self, _: &Ui, _: &str) -> anyhow::Result<()> {
        Ok(())
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        self.0.set(settings.get("value").and_then(Value::as_i64).unwrap_or(0));
    }
    fn collect_settings(&self) -> Map<String, Value> {
        Map::from_iter([("value".to_string(), self.0.get().into())])
    }
}

#[test]
fn closing_settings_keeps_edits_of_workspaces_that_only_collect() {
    let _lock = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let value = Rc::new(std::cell::Cell::new(0));
    let mut host = ToolkitHost::new(Shell::settings_at(&dir), vec![Box::new(Counter(value.clone()))]);
    host.switch_workspace("counter", false).unwrap();
    let mut frame = ShellFrame::new(get_variant("full").unwrap(), &host, None);
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<std::path::PathBuf>).unwrap();
    ctx.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    configure_io(ctx.io_mut());
    ctx.io_mut().set_display_size([1400.0, 900.0]);
    ctx.io_mut().set_delta_time(1.0 / 60.0);

    frame.settings_window.open("general", host.settings());
    value.set(5);
    frame.settings_window.save(host.settings_mut());
    frame.settings_window.saved_and_closed = true;
    let ui = ctx.frame();
    frame.draw(ui, &mut host, None);
    let _ = ctx.render_legacy();
    assert_eq!(value.get(), 5);
}
