//! `cargo run -p app_mod_manager --features fixtures --example mod_manager_demo -- --screenshot <png> --fixture <name>
//! [--width W --height H --frames N --scale S]`; `--fixture list` prints the names.
//!
//! Fixtures run against a temp library and never touch user data or launch anything.

#[cfg(not(feature = "fixtures"))]
fn main() {
    eprintln!("mod_manager_demo needs `--features fixtures`.");
    std::process::exit(2);
}

#[cfg(feature = "fixtures")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    demo::main()
}

#[cfg(feature = "fixtures")]
mod demo {
    use std::path::PathBuf;

    use app_mod_manager::backup_prune::RetainedDeletion;
    use app_mod_manager::backups::BackupsUi;
    use app_mod_manager::categories::CategoriesUi;
    use app_mod_manager::download_install::Prepare;
    use app_mod_manager::fixtures::{self, Fixture, Parts, settle};
    use app_mod_manager::import::ImportUi;
    use app_mod_manager::inbox::LinkInbox;
    use app_mod_manager::install::{InstallUi, draw_stage};
    use app_mod_manager::launcher::LauncherUi;
    use app_mod_manager::migration::MigrationUi;
    use app_mod_manager::nexus::NexusTab;
    use app_mod_manager::overwrite::OverwriteUi;
    use app_mod_manager::profile_config::ProfileConfigUi;
    use app_mod_manager::profile_transfers::TransfersUi;
    use app_mod_manager::profiles::ProfilesUi;
    use app_mod_manager::recovery::RecoveryUi;
    use app_mod_manager::saves::SavesUi;
    use app_mod_manager::target_customization::{CustomizationUi, Mode};
    use app_mod_manager::targets::TargetsUi;
    use app_mod_manager::ctx::Ctx;
    use app_mod_manager::download_jobs;
    use app_mod_manager::nav::{Dialog, Page};
    use app_mod_manager::workspace::{LIBRARY, ModManagerWorkspace, SETTINGS};
    use mod_manager::controller::Controller;
    use toolkit_shell::workspace::Workspace;
    use ui_kit::dear_app::imgui::{Condition, Context, Ui};
    use ui_kit::{fonts, screenshot, theme};

    pub const FIXTURES: [&str; 25] = [
        "setup", "profiles", "profile-config", "categories", "import", "migration", "recipe-review",
        "saves", "backups", "overwrite", "recovery", "install", "install-details", "installer-repair",
        "install-mapping", "stage", "download-jobs", "nexus-settings", "nexus-bulk", "nxm-routing",
        "launcher", "executables", "targets", "target-customize", "runtime-setup",
    ];

    #[derive(Default)]
    struct Panels {
        profiles: ProfilesUi,
        config: ProfileConfigUi,
        categories: CategoriesUi,
        import: ImportUi,
        migration: MigrationUi,
        transfers: TransfersUi,
        saves: SavesUi,
        deletion: RetainedDeletion,
        backups: BackupsUi,
        overwrite: OverwriteUi,
        recovery: RecoveryUi,
        install: InstallUi,
        nexus: NexusTab,
        launcher: LauncherUi,
        targets: TargetsUi,
        customization: CustomizationUi,
    }

    fn arg(name: &str) -> Option<String> {
        let args: Vec<String> = std::env::args().collect();
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
    }

    fn number<T: std::str::FromStr>(name: &str, default: T) -> T {
        arg(name).and_then(|value| value.parse().ok()).unwrap_or(default)
    }

    fn setup(name: &str, panels: &mut Panels) -> (Fixture, Parts) {
        let mut fixture = if name == "setup" { fixtures::empty() } else { fixtures::seeded() };
        let mut parts = Parts::new(&mut fixture.controller);
        let root = fixture.root().to_path_buf();
        let package = fixture.package.clone();
        let ctl: &mut Controller = &mut fixture.controller;
        match name {
            "import" => {
                panels.import.mo2_path = root.join("fixture-mo2").display().to_string();
                let previewed = panels.import.preview(ctl, &parts.shared);
                report(ctl, previewed);
            }
            "backups" => { let r = ctl.backup_profile(); report(ctl, r) },
            "overwrite" => {
                let folder = ctl.overwrite_root().expect("overwrite folder");
                let source = PathBuf::from(&ctl.state.rows.iter().find(|r| r.enabled && r.kind != "separator").expect("an enabled mod").source);
                std::fs::create_dir_all(folder.join("F4SE/Plugins")).expect("overwrite folder");
                for name in ["Shared.esl", "Shared - Main.ba2", "F4SE/Plugins/Settings.toml"] {
                    std::fs::write(folder.join(name), vec![0; 40_000]).expect("overwrite file");
                    if !name.contains('/') {
                        std::fs::write(source.join(name), b"newer").expect("mod file");
                    }
                }
                for (id, status) in [("1", r#"{"state":"completed"}"#), ("2", r#"{"state":"failed","error":"Shared.esl has no readable TES4 header: file is too short"}"#)] {
                    let session = folder.ancestors().nth(3).expect("runtime folder").join("sessions").join(id);
                    std::fs::create_dir_all(&session).expect("session folder");
                    std::fs::write(session.join("status.json"), status).expect("session status");
                }
                let r = ctl.inspect_overwrite();
                report(ctl, r)
            }
            "install-details" | "installer-repair" | "install-mapping" => {
                panels.install.prepare(ctl, &mut parts.nav, Prepare { path: package, ..Default::default() });
                settle(ctl);
                if name == "install-mapping" {
                    { let r = ctl.review_install(""); report(ctl, r) };
                }
            }
            "stage" => { let r = ctl.preview_export(); report(ctl, r) },
            "nxm-routing" => panels.nexus.inbox = LinkInbox::new(root.join("nxm-inbox")),
            "executables" => {
                let opened = panels.launcher.editor.open(ctl, None);
                report(ctl, opened);
            }
            "target-customize" => {
                let opened = panels.customization.open(ctl, &mut parts.nav, Mode::Remove, "");
                report(ctl, opened);
            }
            _ => {}
        }
        settle(ctl);
        (fixture, parts)
    }

    fn report<T>(ctl: &mut Controller, result: mod_manager::error::Result<T>) {
        if let Err(error) = result {
            eprintln!("fixture setup: {error}");
            ctl.state.error = error.to_string();
        }
    }

    fn draw(name: &str, ui: &Ui, panels: &mut Panels, cx: &mut app_mod_manager::ctx::Ctx<'_>) {
        match name {
            "setup" => panels.profiles.draw_setup(ui, cx),
            "profiles" => panels.profiles.draw_selector(ui, cx),
            "profile-config" => panels.config.draw(ui, cx),
            "categories" => panels.categories.draw(ui, cx),
            "import" => panels.import.draw(ui, cx),
            "migration" => panels.migration.draw(ui, cx),
            "recipe-review" => panels.transfers.draw(ui, cx),
            "saves" => panels.saves.draw_backups(ui, cx, &mut panels.deletion),
            "backups" => panels.backups.draw(ui, cx),
            "overwrite" => panels.overwrite.draw(ui, cx, &mut panels.deletion),
            "recovery" => panels.recovery.draw(ui, cx),
            "install" | "install-details" | "installer-repair" | "install-mapping" => panels.install.draw(ui, cx),
            "stage" => draw_stage(ui, cx),
            "download-jobs" => download_jobs::draw(ui, cx),
            "nexus-settings" => panels.nexus.draw_tab(ui, cx),
            "nexus-bulk" => panels.nexus.draw_bulk(ui, cx),
            "nxm-routing" => panels.nexus.draw_router(ui, cx),
            "launcher" => {
                panels.launcher.draw_controls(ui, cx, &mut panels.targets);
                panels.launcher.draw_settings(ui, cx, false);
            }
            "executables" => panels.launcher.draw_editor(ui, cx),
            "targets" => panels.targets.draw(ui, cx, &mut panels.customization),
            "target-customize" => panels.customization.draw(ui, cx, &mut panels.config),
            "runtime-setup" => panels.launcher.draw_setup(ui, cx),
            _ => unreachable!(),
        }
    }

    pub const PAGES: [&str; 13] = [
        "library-populated", "library-empty", "pane-plugins", "pane-data", "pane-archives", "pane-saves",
        "pane-downloads", "details", "files", "sources", "settings", "settings-columns", "settings-shortcuts",
    ];

    fn page_setup(name: &str) -> (tempfile::TempDir, ModManagerWorkspace) {
        let Fixture { dir, controller, .. } = if name == "library-empty" { fixtures::empty() } else { fixtures::seeded() };
        let mut ws = ModManagerWorkspace::new(controller);
        ws.page.nexus.inbox = LinkInbox::new(dir.path().join("nxm-inbox"));
        let external = ws.ctl.state.rows.iter().find(|r| r.kind == "external").map(|r| r.id.clone()).unwrap_or_default();
        ws.ctl.state.selected_id = external;
        if name == "library-populated" {
            use mod_manager::conflicts::{FileEntry, FileIndex, Provider};
            let selected = ws.ctl.state.selected_id.clone();
            let mut others = ws.ctl.state.rows.iter().map(|r| r.id.clone()).filter(|id| *id != selected);
            let order = [others.next(), Some(selected.clone()), others.next()];
            let providers = order
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(i, id)| Provider { name: id.clone(), mod_id: id, priority: i as i64, enabled: true, hidden: false, path: String::new(), size: 0, modified: 0 })
                .collect();
            let files = vec![FileEntry { path: "meshes/demo.nif".into(), providers }];
            ws.ctl.state.indexes.file_index = Some(std::sync::Arc::new(FileIndex::new("p".into(), "p".into(), files, vec![], vec![], vec![], None)));
            let library = ws.ctl.library.as_ref().expect("fixture library");
            let root = mod_manager::overwrite::root(library, &ws.ctl.state.profile_id).expect("overwrite root");
            std::fs::create_dir_all(root.join("meshes")).expect("overwrite dir");
            std::fs::write(root.join("meshes").join("demo.nif"), b"x").expect("overwrite file");
        }
        let scan = match name {
            "pane-data" | "files" => ws.ctl.inspect_files(name == "files"),
            "pane-archives" => ws.ctl.inspect_archives(),
            "pane-saves" => ws.ctl.inspect_saves(),
            _ => Ok(()),
        };
        report(&mut ws.ctl, scan);
        ws.shared.right_pane = match name {
            "pane-plugins" => "Plugins",
            "pane-data" => "Data",
            "pane-archives" => "Archives",
            "pane-saves" => "Saves",
            "pane-downloads" => "Downloads",
            _ => "Information",
        }
        .into();
        if name.starts_with("settings") {
            ws.nav.page = Page::Settings;
        }
        let ModManagerWorkspace { ctl, nav, shared, prefs, keys, page, .. } = &mut ws;
        let mut cx = Ctx { ctl, nav, shared, prefs, keys };
        match name {
            "files" => cx.nav.dialog = Dialog::Files,
            "sources" => {
                let reviewed = page.sources.open(&mut cx).and_then(|()| {
                    let (id, path) = (page.sources.mod_id.clone(), page.sources.path.clone());
                    Ok(cx.ctl.review_reference_source(&id, &path)?)
                });
                if let Err(error) = reviewed {
                    cx.ctl.state.error = error.to_string();
                }
            }
            "settings-columns" => page.columns.open(&mut cx),
            "settings-shortcuts" => page.shortcuts.open(&mut cx),
            _ => {}
        }
        settle(&mut ws.ctl);
        (dir, ws)
    }

    fn render_page(name: &str, out: &std::path::Path, size: (u32, u32), frames: u32, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, mut ws) = page_setup(name);
        ws.shared.row_height = number("--row-height", ws.shared.row_height);
        let mut ctx = Context::create();
        ctx.set_ini_filename(None::<PathBuf>)?;
        fonts::install(&mut ctx);
        theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
        ctx.style_mut().set_font_scale_main(scale);
        ws.pre_frame(&mut ctx);
        let label = if ws.nav.page == Page::Settings { SETTINGS } else { LIBRARY };
        let full = [size.0 as f32, size.1 as f32];
        screenshot::render_png(out, &mut ctx, size, frames, theme::tokens().background, |ui| {
            ui.window(label).position([0.0, 0.0], Condition::Always).size(full, Condition::Always).build(|| {
                ws.draw_window(ui, label).expect("page draws");
            });
            ws.draw(ui).expect("workspace draws");
        })?;
        if !ws.ctl.state.error.is_empty() {
            eprintln!("controller error: {}", ws.ctl.state.error);
        }
        Ok(())
    }

    fn library_draw(ws: &mut ModManagerWorkspace, ui: &Ui, full: [f32; 2]) {
        ui.window(LIBRARY).position([0.0, 0.0], Condition::Always).size(full, Condition::Always).build(|| {
            ws.draw_window(ui, LIBRARY).expect("page draws");
        });
        ws.draw(ui).expect("workspace draws");
    }

    fn wait_ready(ws: &mut ModManagerWorkspace, start: std::time::Instant, marks: &mut [bool; 2]) {
        let deadline = start + std::time::Duration::from_secs(600);
        loop {
            ws.ctl.poll().expect("controller polls");
            let indexes = &ws.ctl.state.indexes;
            let scanned = matches!(indexes.conflict_scan_state.as_str(), "ready" | "partial" | "error");
            if scanned && !marks[0] {
                marks[0] = true;
                eprintln!("conflict scan {} after {:.2?} ({} loose paths)", indexes.conflict_scan_state, start.elapsed(),
                    indexes.file_index.as_ref().map_or(0, |i| i.files.len()));
                eprintln!("scan error: {}", indexes.conflict_scan_error.lines().take(5).collect::<Vec<_>>().join(" | "));
                eprintln!("rows without source: {}", ws.ctl.state.rows.iter().filter(|r| r.source.is_empty()).count());
            }
            let catalog = indexes.plugin_catalog.is_some();
            if catalog && !marks[1] && !ws.ctl.busy() {
                marks[1] = true;
                eprintln!("plugin catalog after {:.2?}", start.elapsed());
            }
            if !ws.ctl.busy() && scanned && (ws.shared.right_pane != "Plugins" || catalog) {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "library did not settle");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// `--library <dir> [--profile <name>] [--tab mods|plugins|archives|data|saves|downloads|modinfo]
    /// [--select <mod>|Overwrite|first|middle|last] [--dirty] [--install <archive>] [--size WxH]`.
    fn render_library(library: &str, out: &std::path::Path, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
        let start = std::time::Instant::now();
        let Fixture { dir: _dir, controller, .. } = fixtures::existing(std::path::Path::new(library));
        eprintln!("library open + refresh {:.2?} ({} rows)", start.elapsed(), controller.state.rows.len());
        let mut ws = ModManagerWorkspace::new(controller);
        if let Some(profile) = arg("--profile") {
            let id = ws.ctl.state.profiles.iter().find(|p| p.name == profile).map(|p| p.id.clone()).ok_or("unknown profile")?;
            ws.ctl.select_profile(&id)?;
            settle(&mut ws.ctl);
        }
        ws.shared.right_pane = match arg("--tab").as_deref().unwrap_or("modinfo") {
            "plugins" => "Plugins",
            "archives" => "Archives",
            "data" => "Data",
            "saves" => "Saves",
            "downloads" => "Downloads",
            _ => "Information",
        }
        .into();
        if let Some(select) = arg("--select") {
            let rows = &ws.ctl.state.rows;
            let mods: Vec<_> = rows.iter().filter(|r| r.kind != "separator").collect();
            let row = match select.as_str() {
                "first" => mods.first().copied(),
                "middle" => mods.get(mods.len() / 2).copied(),
                "last" => mods.last().copied(),
                name => rows.iter().find(|r| r.name.eq_ignore_ascii_case(name) || r.kind.eq_ignore_ascii_case(name)),
            };
            let id = row.map(|r| r.id.clone()).ok_or("no such mod")?;
            ws.ctl.state.selected_id = id.clone();
            ws.shared.selected_mods = [id].into();
            ws.page.mod_list.tree.scroll_selected = true;
        }
        let (w, h) = arg("--size").and_then(|s| s.split_once('x').map(|(w, h)| (w.parse().ok(), h.parse().ok()))).and_then(|(w, h)| w.zip(h)).unwrap_or((1920u32, 1080u32));
        let full = [w as f32, h as f32];
        let mut ctx = Context::create();
        ctx.set_ini_filename(None::<PathBuf>)?;
        fonts::install(&mut ctx);
        theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
        ctx.style_mut().set_font_scale_main(scale);
        ws.pre_frame(&mut ctx);
        // One renderer per context, so the waits happen inside frames: draw (which starts the
        // pane's jobs), then poll until settled; the last frames draw the settled state.
        let (dirty, install) = (std::env::args().any(|a| a == "--dirty"), arg("--install"));
        let (frames, mut frame, mut marks) = (number("--frames", 16u32), 0u32, [false; 2]);
        screenshot::render_png(out, &mut ctx, (w, h), frames, theme::tokens().background, |ui| {
            library_draw(&mut ws, ui, full);
            if frame == 4 {
                if dirty {
                    let plugins = &mut ws.page.plugins.plugins;
                    let name = plugins.panes.catalog.as_ref().and_then(|c| c.plugins.iter().rev().find(|p| !p.forced).map(|p| p.name.clone()));
                    plugins.selected = name.expect("a plugin to toggle");
                    plugins.toggle();
                }
                if let Some(archive) = &install {
                    let ModManagerWorkspace { ctl, nav, shared, prefs, keys, page, .. } = &mut ws;
                    page.prepare(&mut Ctx { ctl, nav, shared, prefs, keys }, archive.into(), "");
                }
                ws.page.mod_list.tree.scroll_selected = true;
            }
            if frame + 4 < frames {
                wait_ready(&mut ws, start, &mut marks);
            }
            frame += 1;
        })?;
        if !ws.ctl.state.error.is_empty() {
            eprintln!("controller error: {}", ws.ctl.state.error);
        }
        Ok(())
    }

    pub fn main() -> Result<(), Box<dyn std::error::Error>> {
        if let Some(library) = arg("--library") {
            let out = PathBuf::from(arg("--screenshot").ok_or("--screenshot <png>")?);
            return render_library(&library, &out, number("--scale", 1.0f32));
        }
        let name = arg("--fixture").unwrap_or_else(|| "install-details".into());
        if name == "list" {
            println!("{}", FIXTURES.iter().chain(&PAGES).copied().collect::<Vec<_>>().join("\n"));
            return Ok(());
        }
        if PAGES.contains(&name.as_str()) {
            let out = PathBuf::from(arg("--screenshot").ok_or("--screenshot <png>")?);
            let size = (number("--width", 1024u32), number("--height", 720u32));
            return render_page(&name, &out, size, number("--frames", 12u32), number("--scale", 1.0f32));
        }
        if !FIXTURES.contains(&name.as_str()) {
            return Err(format!("unknown fixture {name:?}; `--fixture list` prints the names").into());
        }
        let out = PathBuf::from(arg("--screenshot").ok_or("--screenshot <png>")?);
        let (width, height) = (number("--width", 1024u32), number("--height", 720u32));
        let (frames, scale) = (number("--frames", 12u32), number("--scale", 1.0f32));
        let mut panels = Panels::default();
        let (mut fixture, mut parts) = setup(&name, &mut panels);
        let mut ctx = Context::create();
        ctx.set_ini_filename(None::<PathBuf>)?;
        fonts::install(&mut ctx);
        theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
        ctx.style_mut().set_font_scale_main(scale);
        // Textures are registered before rendering: the window's pre-frame hook does this live.
        panels.install.pre_frame(&mut ctx, &fixture.controller);
        let size = [width as f32, height as f32];
        screenshot::render_png(&out, &mut ctx, (width, height), frames, theme::tokens().background, |ui| {
            let mut cx = parts.cx(&mut fixture.controller);
            ui.window(format!("{name}##mm_demo")).position([0.0, 0.0], Condition::Always).size(size, Condition::Always).build(|| {
                draw(&name, ui, &mut panels, &mut cx);
            });
        })?;
        if !fixture.controller.state.error.is_empty() {
            eprintln!("controller error: {}", fixture.controller.state.error);
        }
        Ok(())
    }
}
