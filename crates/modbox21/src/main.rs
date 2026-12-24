#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod fixtures;
mod registry;

use std::path::{Path, PathBuf};

use dear_app::imgui::{Context, Ui};
use dear_app::{
    AppConfig, Application, EventContext, FrameContext, GpuContext, InitContext, InitializedContext, PrepareFrameContext,
    RunError,
};
use mk_core::paths::AppPaths;
use mk_core::settings::{SettingsOptions, ToolkitSettings};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::frame::{ShellFrame, configure_io};
use toolkit_shell::host::ToolkitHost;
use toolkit_shell_modding::index_host::{ToolkitIndexHost, settings_window_with_index_host};
use toolkit_shell::launch::resolve_launch_target;
use toolkit_shell::platform::{self, ShellEvents, WindowGlue};
use toolkit_shell_modding::settings;
use toolkit_shell_modding::setup_wizard::{SetupWizard, WizardOutcome};
use toolkit_shell::variants::{AppVariant, window_icon_path};
use toolkit_shell_modding::variants::{get_variant, parse_main_args, prepare_first_run, version};
use toolkit_shell::workspace::Workspace;
use ui_kit::theme_editor::overrides_from_settings;
use ui_kit::{fonts, theme};

/// Stand-in for a registry row whose app is not ported yet (`Placeholder` reports one shared id).
pub struct Unported {
    id: &'static str,
    name: String,
}

impl Unported {
    pub fn new(id: &'static str) -> Self {
        let words: Vec<String> = id
            .split('_')
            .map(|word| {
                let mut chars = word.chars();
                chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
            })
            .collect();
        Self { id, name: words.join(" ") }
    }
}

impl Workspace for Unported {
    fn id(&self) -> &str {
        self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn icon(&self) -> &str {
        ""
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![DockWindow { label: format!("{}##{}", self.name, self.id), slot: DockSlot::Main, visible_by_default: true }]
    }
    fn draw_window(&mut self, ui: &Ui, _label: &str) -> anyhow::Result<()> {
        ui.text_disabled(format!("{} is not ported yet.", self.name));
        Ok(())
    }
}

pub fn create_workspaces(settings: &ToolkitSettings, variant: &AppVariant) -> Vec<Box<dyn Workspace>> {
    toolkit_shell::registry::create(registry::WORKSPACES, settings, variant.workspace_ids)
        .into_iter()
        .map(|(id, workspace)| {
            if workspace.id() == id {
                return workspace;
            }
            log::warn!("registry row `{id}` built a workspace with id `{}`; showing it as not ported yet", workspace.id());
            Box::new(Unported::new(id)) as Box<dyn Workspace>
        })
        .collect()
}

fn open_settings(variant: &AppVariant) -> ToolkitSettings {
    let mut settings = ToolkitSettings::open(SettingsOptions { variant_id: variant.id.to_owned(), ..Default::default() });
    if variant.is_standalone() {
        settings.active_workspace = variant.default_workspace.to_owned();
    }
    settings
}

fn launch_resolver(path: &str) -> Option<(String, String)> {
    resolve_launch_target(path).map(|target| (target.workspace_id.to_owned(), target.path))
}

/// Built before the run (also under the wizard) so `configure_imgui` can attach the add-on contexts.
pub fn new_host(variant: &AppVariant, settings: ToolkitSettings, launch: Option<String>) -> ToolkitHost {
    let workspaces = create_workspaces(&settings, variant);
    ToolkitHost::new(settings, workspaces).with_launch(launch, launch_resolver)
}

/// `index_dirs` is `(app_root, db_dir)` for the Indexes page of variants that have it.
pub fn new_frame(
    variant: &'static AppVariant,
    host: &ToolkitHost,
    fonts: fonts::UiFonts,
    env_path: Option<PathBuf>,
    index_dirs: (&Path, &Path),
) -> ShellFrame {
    let settings_window = if variant.include_index_settings {
        settings_window_with_index_host(ToolkitIndexHost::native(index_dirs.0, index_dirs.1), env_path)
    } else {
        settings::settings_window(None, env_path)
    };
    ShellFrame::new(variant, host, Some(fonts.body)).with_settings_window(settings_window).with_version(version())
}

pub fn configure_context(ctx: &mut Context, host: &mut ToolkitHost, ini_dir: Option<&Path>, scale: f32) -> fonts::UiFonts {
    let fonts = fonts::install(ctx);
    let settings = host.settings();
    let overrides = overrides_from_settings(&settings.theme_colors).remove(&settings.theme).unwrap_or_default();
    theme::apply(ctx.style_mut(), &theme::get_theme(&settings.theme), &overrides, scale);
    ctx.style_mut().set_font_scale_main(scale);
    configure_io(ctx.io_mut());
    host.set_fonts(fonts);
    host.attach_addons(ctx, ini_dir);
    fonts
}

struct ModBox {
    variant: &'static AppVariant,
    paths: AppPaths,
    host: Box<ToolkitHost>,
    /// Built in `configure_imgui`, once the fonts exist.
    frame: Option<Box<ShellFrame>>,
    wizard: Option<Box<SetupWizard>>,
    glue: Option<WindowGlue>,
    closed: bool,
}

/// The wizard has no quit transaction: closing the window cancels it.
#[derive(Default)]
struct WizardEvents {
    closed: bool,
}

impl ShellEvents for WizardEvents {
    fn request_quit(&mut self) {
        self.closed = true;
    }
    fn handle_file_drop(&mut self, _paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        false
    }
}

impl Application for ModBox {
    fn configure_imgui(&mut self, context: &mut InitContext<'_>) -> Result<(), RunError> {
        let ini_dir = self.paths.ini_dir().ok();
        let fonts = configure_context(context.imgui(), &mut self.host, ini_dir.as_deref(), 1.0);
        let env = Some(self.paths.app_root().join(".env"));
        let frame = new_frame(self.variant, &self.host, fonts, env, (self.paths.app_root(), &self.paths.db_dir()));
        self.frame = Some(Box::new(frame));
        Ok(())
    }

    fn initialized(&mut self, context: &mut InitializedContext<'_>, _gpu: &mut GpuContext<'_>) -> Result<(), RunError> {
        let window = context.window();
        platform::set_dark_title_bar(window);
        if let Some(icon) = window_icon_path(&self.paths.resource_dir(), Some(self.variant)) {
            platform::set_window_icon(window, &icon);
        }
        platform::apply_window_geometry(window, self.variant.minimum_window_size, self.variant.start_centered);
        self.glue = WindowGlue::install(window, context.wake_handle());
        platform::signal_ready_file();
        Ok(())
    }

    fn event(&mut self, context: &mut EventContext<'_>) -> Result<(), RunError> {
        if let Some(glue) = &mut self.glue {
            glue.on_event(context.event());
        }
        ui_kit::dpi::event(context);
        Ok(())
    }

    fn prepare_frame(&mut self, context: &mut PrepareFrameContext<'_>) -> Result<(), RunError> {
        ui_kit::dpi::prepare_frame(context);
        if self.wizard.is_none() {
            self.host.pre_frame(context);
        }
        Ok(())
    }

    fn frame(&mut self, context: &mut FrameContext<'_>) -> Result<(), RunError> {
        let ui = context.ui();
        if let Some(wizard) = &mut self.wizard {
            let mut events = WizardEvents::default();
            if let Some(glue) = &mut self.glue {
                glue.pump(&mut events);
            }
            match wizard.draw(ui, self.host.settings_mut()) {
                Some(WizardOutcome::Completed) => {
                    self.wizard = None;
                    self.host.replace_settings(open_settings(self.variant));
                }
                Some(WizardOutcome::Cancelled) => self.closed = true,
                None => self.closed |= events.closed,
            }
        } else if let Some(frame) = &mut self.frame {
            if let Some(glue) = &mut self.glue {
                glue.pump(self.host.as_mut());
            }
            if frame.draw(ui, &mut self.host, Some(context.gpu())).exit {
                if let Err(error) = self.host.shutdown() {
                    log::error!("Shutdown failed: {error:#}");
                }
                self.closed = true;
            }
        }
        if self.closed {
            context.request_exit();
        }
        Ok(())
    }
}

struct Args {
    screenshot: Option<PathBuf>,
    fixture: Option<String>,
    width: u32,
    height: u32,
    frames: u32,
    scale: f32,
    rest: Vec<String>,
}

fn parse_args() -> Args {
    let mut args = Args { screenshot: None, fixture: None, width: 1600, height: 900, frames: 12, scale: 1.0, rest: Vec::new() };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let mut value = || iter.next().unwrap_or_else(|| panic!("{flag} needs a value"));
        match flag.as_str() {
            "--screenshot" => args.screenshot = Some(PathBuf::from(value())),
            "--fixture" => args.fixture = Some(value()),
            "--width" => args.width = value().parse().expect("--width is an integer"),
            "--height" => args.height = value().parse().expect("--height is an integer"),
            "--frames" => args.frames = value().parse().expect("--frames is an integer"),
            "--scale" => args.scale = value().parse().expect("--scale is a number"),
            _ => args.rest.push(flag),
        }
    }
    args
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    {
        let paths = AppPaths::discover();
        let exe = std::env::current_exe().unwrap_or_default();
        let host = mod_manager::host::HostPaths::new(paths.db_dir(), paths.code_root(), exe);
        if let Some(code) = host.dispatch_runtime_helper() {
            std::process::exit(code);
        }
    }
    #[cfg(not(debug_assertions))]
    platform::attach_parent_console();
    let args = parse_args();
    if args.fixture.as_deref() == Some("list") {
        fixtures::print_names();
        return Ok(());
    }
    if let Some(name) = &args.fixture {
        let out = args.screenshot.as_deref().ok_or("--fixture needs --screenshot <png>")?;
        return fixtures::render(name, out, (args.width, args.height), args.frames, args.scale);
    }

    let paths = AppPaths::discover();
    toolkit_shell::logging::install(&paths.logs_dir());
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let (mut variant_id, launch) = parse_main_args(&args.rest, &exe);
    if let Some(link) = launch.as_deref().filter(|l| l.to_lowercase().starts_with("nxm:")) {
        if mod_manager::nxm_instances::forward_link(&paths.ini_dir()?.join("mod-manager"), link).map_err(|e| e.to_string())? {
            return Ok(());
        }
        if variant_id != "mod_manager" {
            variant_id = "full".to_owned();
        }
    }
    let variant = get_variant(&variant_id)?;
    platform::set_app_user_model_id(variant.id);

    let mut settings = open_settings(variant);
    let wizard = !settings.setup_complete && !prepare_first_run(&mut settings, variant)?;
    let (width, height) = platform::initial_window_size(settings.window_width, settings.window_height, variant.minimum_window_size);
    let ini = platform::ini_path(&paths.ini_dir()?, None, variant.id);
    let wizard = wizard.then(|| {
        let env = Some(paths.app_root().join(".env"));
        Box::new(SetupWizard::new(&settings, paths.app_root(), paths.db_dir(), env))
    });
    let host = Box::new(new_host(variant, settings, launch));
    let app = ModBox { variant, paths, host, frame: None, wizard, glue: None, closed: false };
    let config = AppConfig {
        window_title: variant.window_title.to_owned(),
        window_size: (f64::from(width), f64::from(height)),
        clear_color: theme::tokens().background,
        ini_filename: Some(ini),
        ..AppConfig::default()
    };
    Ok(dear_app::run(config, app)?)
}
