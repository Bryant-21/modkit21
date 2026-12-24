use dear_app::imgui::Context;
use mk_core::settings::ToolkitSettings;
use toolkit_shell::frame::{ShellFrame, configure_io};
use toolkit_shell::host::ToolkitHost;
use toolkit_shell_modding::variants::get_variant;
use ui_kit::{fonts, screenshot as shot, theme};

use crate::workspace::EspEditorWorkspace;

/// Set up like modbox21's `configure_context`. modbox21's own `variant-esp_editor` fixture draws
/// stand-ins, so this is where the real workspace is seen in the shell.
pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, app) = super::selected_app("E1Patch.esp", 0x800, "MISC")?;
    let Some(path) = screenshot else { return Ok(()) };
    let scale = super::scale();
    let variant = get_variant("esp_editor").map_err(|e| anyhow::anyhow!("{e}"))?;
    let dir = tempfile::tempdir()?;
    let mut settings = ToolkitSettings::from_path(dir.path().join("esp_editor.json"), dir.path().join("editor.json"));
    if variant.is_standalone() {
        settings.active_workspace = variant.default_workspace.to_owned();
    }
    let mut host = ToolkitHost::new(settings, vec![Box::new(EspEditorWorkspace::with_app(app))]);
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<std::path::PathBuf>).map_err(|e| anyhow::anyhow!("{e}"))?;
    let ui_fonts = fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme(theme::DEFAULT_THEME_ID), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    configure_io(ctx.io_mut());
    host.set_fonts(ui_fonts);
    let mut frame = ShellFrame::new(variant, &host, Some(ui_fonts.body));
    let size = ((1600.0 * scale) as u32, (900.0 * scale) as u32);
    shot::render_png(path, &mut ctx, size, 30, theme::tokens().background, |ui| {
        frame.draw(ui, &mut host, None);
    })
    .map_err(|e| anyhow::anyhow!("screenshot failed: {e}"))
}
