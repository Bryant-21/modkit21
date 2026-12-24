// `--screenshot <png> --fixture <name>` renders offscreen with a temp settings dir and no ImGui ini, so the
// user's files stay untouched.

use std::any::Any;
use std::path::Path;
use std::sync::Arc;

use dear_app::imgui::{Context, Ui};
use app_mod_manager::fixtures::{self as mod_fixtures, Fixture};
use app_mod_manager::workspace::ModManagerWorkspace;
use mk_core::settings::ToolkitSettings;
use toolkit_shell_modding::db_builder::NativeBackend;
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::frame::ShellFrame;
use toolkit_shell::host::ToolkitHost;
use toolkit_shell_modding::setup_wizard::{STEP_COUNT, SetupWizard};
use toolkit_shell::variants::AppVariant;
use toolkit_shell_modding::variants::{VARIANTS, get_variant};
use toolkit_shell::workspace::{ExitVote, Workspace};
use ui_kit::{screenshot, theme};

use crate::{configure_context, create_workspaces, new_frame};

const SHELL: [&str; 6] = ["shell-full", "shell-standalone", "menu-workspace", "settings-open", "about", "quit-confirm"];

pub fn print_names() {
    for name in SHELL {
        println!("{name}");
    }
    for step in 0..STEP_COUNT {
        println!("setup-{step}");
    }
    for variant in VARIANTS {
        println!("variant-{}", variant.id);
    }
}

struct UnsavedEdits;

impl Workspace for UnsavedEdits {
    fn id(&self) -> &str {
        "esp_editor"
    }
    fn name(&self) -> &str {
        "ESP Editor"
    }
    fn icon(&self) -> &str {
        ""
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![DockWindow { label: "Records##esp_editor".into(), slot: DockSlot::Main, visible_by_default: true }]
    }
    fn draw_window(&mut self, ui: &Ui, _label: &str) -> anyhow::Result<()> {
        ui.text("Fallout4.esm *");
        Ok(())
    }
    fn exit_state(&self) -> Option<u64> {
        Some(1)
    }
    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        ui.open_popup("Unsaved Changes##quit");
        ui.modal_popup("Unsaved Changes##quit", || {
            ui.text("Fallout4.esm has unsaved changes.");
            ui.spacing();
            ui.button("Save");
            ui.same_line();
            ui.button("Discard");
            ui.same_line();
            ui.button("Cancel");
        });
        ExitVote::Waiting
    }
}

fn temp_settings(dir: &Path, variant: &AppVariant) -> ToolkitSettings {
    let mut settings = ToolkitSettings::from_path(dir.join("variants").join(format!("{}.json", variant.id)), dir.join("editor.json"));
    if variant.is_standalone() {
        settings.active_workspace = variant.default_workspace.to_owned();
    }
    settings
}

enum Scene {
    /// The `Box<dyn Any>` keeps the fixture library's temp dir alive for the render.
    Shell(Box<(ToolkitHost, ShellFrame, Box<dyn Any>)>),
    Wizard(Box<(SetupWizard, ToolkitHost)>),
}

fn scene(name: &str, dir: &Path, ctx: &mut Context, scale: f32) -> Result<Scene, Box<dyn std::error::Error>> {
    if let Some(step) = name.strip_prefix("setup-") {
        let step: usize = step.parse().map_err(|_| format!("unknown fixture {name}"))?;
        let mut host = ToolkitHost::new(temp_settings(dir, get_variant("full")?), Vec::new());
        configure_context(ctx, &mut host, None, scale);
        let backend = Arc::new(NativeBackend::default());
        let mut wizard = SetupWizard::with_detector(host.settings(), dir, dir.join("data"), None, backend, |_| None);
        wizard.set_step(step, host.settings_mut());
        return Ok(Scene::Wizard(Box::new((wizard, host))));
    }
    let variant_id = match name.strip_prefix("variant-") {
        Some(id) => id,
        None if name == "shell-standalone" => "playstation_converter",
        None if SHELL.contains(&name) => "full",
        None => return Err(format!("unknown fixture {name}; --fixture list shows them").into()),
    };
    let variant = get_variant(variant_id)?;
    let settings = temp_settings(dir, variant);
    let mut keep: Box<dyn Any> = Box::new(());
    let workspaces = match name {
        "quit-confirm" => vec![Box::new(UnsavedEdits) as Box<dyn Workspace>],
        _ => {
            let mut workspaces = create_workspaces(&settings, variant);
            // `for_app()` would open the user's real app-data library.
            if let Some(slot) = workspaces.iter_mut().find(|w| w.id() == "mod_manager") {
                let Fixture { dir, controller, .. } = mod_fixtures::seeded();
                *slot = Box::new(ModManagerWorkspace::new(controller));
                keep = Box::new(dir);
            }
            workspaces
        }
    };
    let mut host = ToolkitHost::new(settings, workspaces);
    let fonts = configure_context(ctx, &mut host, None, scale);
    let mut frame = new_frame(variant, &host, fonts, None, (dir, &dir.join("data")));
    match name {
        "menu-workspace" => frame.open_menu("Workspace"),
        "settings-open" => frame.settings_window.open("general", host.settings()),
        "about" => frame.open_about(),
        "quit-confirm" => host.request_quit(),
        _ => {}
    }
    Ok(Scene::Shell(Box::new((host, frame, keep))))
}

pub fn render(name: &str, out: &Path, size: (u32, u32), frames: u32, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("modbox21_fixture_{}", std::process::id()));
    toolkit_shell::logging::install(&dir.join("logs"));
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<std::path::PathBuf>)?;
    let mut scene = scene(name, &dir, &mut ctx, scale)?;
    let result = screenshot::render_png(out, &mut ctx, size, frames, theme::tokens().background, |ui| match &mut scene {
        Scene::Shell(shell) => {
            let (host, frame, _) = &mut **shell;
            frame.draw(ui, host, None);
        }
        Scene::Wizard(wizard) => {
            let (wizard, host) = &mut **wizard;
            wizard.draw(ui, host.settings_mut());
        }
    });
    drop(scene);
    let _ = std::fs::remove_dir_all(&dir);
    result
}
