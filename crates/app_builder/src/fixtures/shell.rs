use mk_core::settings::ToolkitSettings;
use toolkit_shell::frame::ShellFrame;
use toolkit_shell::host::ToolkitHost;
use toolkit_shell_modding::variants::get_variant;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::Context;
use ui_kit::{fonts, screenshot as shot, theme};

use crate::ModBuilderWorkspace;

/// The workspace in the real shell frame over the sample mods; `scale` 2.0 is the 200% DPI cut-off check.
/// modbox21's fixtures cannot pick a workspace.
pub fn run(screenshot: Option<&std::path::Path>, scale: f32) -> anyhow::Result<()> {
    let Some(path) = screenshot else { return Ok(()) };
    let tmp = super::sample_mods()?;
    let mut settings = ToolkitSettings::from_path(tmp.path().join("settings.json"), tmp.path().join("editor.json"));
    settings.active_workspace = "mod_builder".into();
    let mut workspace = ModBuilderWorkspace::default();
    workspace.app.project_root = tmp.path().to_path_buf();
    workspace.app.mods_dir = tmp.path().join("mods");
    let mut host = ToolkitHost::new(settings, vec![Box::new(workspace) as Box<dyn Workspace>]);

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<std::path::PathBuf>).map_err(|e| anyhow::anyhow!("{e}"))?;
    let ui_fonts = fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme(theme::DEFAULT_THEME_ID), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    toolkit_shell::frame::configure_io(ctx.io_mut());
    host.set_fonts(ui_fonts);
    let mut frame = ShellFrame::new(get_variant("full")?, &host, Some(ui_fonts.body));
    let size = ((1400.0 * scale) as u32, (900.0 * scale) as u32);
    shot::render_png(path, &mut ctx, size, 8, theme::tokens().background, |ui| {
        frame.draw(ui, &mut host, None);
    })
    .map_err(|e| anyhow::anyhow!("{e}"))
}
