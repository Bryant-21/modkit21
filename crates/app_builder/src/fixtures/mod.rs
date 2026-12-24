mod main_empty;
mod workspace;
mod help;
mod selector;
mod delete_popup;
mod tab_create;
mod tab_deploy;
mod tab_deploy_fo4;
mod tab_addon_registry;
mod tab_import;
mod tab_migrate;
mod tab_release;
mod tab_utils;
mod shell;

pub const NAMES: &[&str] = &[
    "main-empty",
    "workspace",
    "help",
    "selector",
    "delete-popup",
    "tab-create",
    "tab-deploy",
    "tab-deploy-fo4",
    "tab-addon-registry",
    "tab-import",
    "tab-migrate",
    "tab-release",
    "tab-utils",
    "shell",
    "shell-200",
];

pub(crate) fn sample_mods() -> anyhow::Result<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    let mods = tmp.path().join("mods");
    let write = |rel: &str, body: &str| -> anyhow::Result<()> {
        let path = mods.join(rel);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, body)?;
        Ok(())
    };
    write("B21_Plugin/yaml/plugin.yaml", "plugin: B21_Plugin.esp\ngame: fo4\nheader:\n  flags: [LightPlugin]\n")?;
    write("B21_Plugin/.game", "fo4\n")?;
    write("B21_Plugin/.version", "1.0.0")?;
    write("B21_Plugin/data/Meshes/readme.txt", "x")?;
    write("B21_Native/xmake.lua", "target(\"B21_Native\")\n")?;
    write("B21_Native/src/main.cpp", "int main() {}\n")?;
    write("B21_Combined/xmake.lua", "target(\"B21_Combined\")\n")?;
    write("B21_Combined/src/main.cpp", "int main() {}\n")?;
    write("B21_Combined/yaml/plugin.yaml", "plugin: B21_Combined.esp\ngame: fo4\nheader: {}\n")?;
    Ok(tmp)
}

pub(crate) fn render_tab(screenshot: Option<&std::path::Path>, app: &mut crate::app::ModBuilderApp, tab: &str) -> anyhow::Result<()> {
    use crate::tabs::Tab;
    let tab = match tab {
        "Create" => Tab::Create,
        "Deploy" => Tab::Deploy,
        "Addon Registry" => Tab::AddonRegistry,
        "Import" => Tab::Import,
        "Release" => Tab::Release,
        "Utils" => Tab::Utils,
        "Migrate" => Tab::Migrate,
        other => anyhow::bail!("unknown tab {other}"),
    };
    render(screenshot, "Mod Builder", |ui| {
        ui.text_disabled(&app.info_text);
        ui.separator();
        crate::tabs::draw(tab, app, ui);
        crate::popups::draw(app, ui);
    })
}

static SCALE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

pub fn set_scale(scale: f32) {
    SCALE_BITS.store(scale.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

fn scale() -> f32 {
    f32::from_bits(SCALE_BITS.load(std::sync::atomic::Ordering::Relaxed))
}

/// Draws `draw` inside one full-size window and saves a PNG; without a path nothing is rendered.
pub(crate) fn render(screenshot: Option<&std::path::Path>, title: &str, mut draw: impl FnMut(&ui_kit::dear_app::imgui::Ui)) -> anyhow::Result<()> {
    use ui_kit::dear_app::imgui::{Condition, Context};
    use ui_kit::{fonts, screenshot as shot, theme};
    let Some(path) = screenshot else { return Ok(()) };
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<std::path::PathBuf>).map_err(|e| anyhow::anyhow!("{e}"))?;
    fonts::install(&mut ctx);
    let scale = scale();
    theme::apply(ctx.style_mut(), &theme::get_theme(theme::DEFAULT_THEME_ID), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    shot::render_png(path, &mut ctx, ((1400.0 * scale) as u32, (900.0 * scale) as u32), 8, theme::tokens().background, |ui| {
        let viewport = ui.main_viewport();
        let (origin, size) = (viewport.work_pos(), viewport.work_size());
        ui.window(title).position(origin, Condition::Always).size(size, Condition::Always).build(|| draw(ui));
    })
    .map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn run(name: &str, screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    match name {
        "list" => {
            for name in NAMES {
                println!("{name}");
            }
            Ok(())
        }
        "main-empty" => main_empty::run(screenshot),
        "workspace" => workspace::run(screenshot),
        "help" => help::run(screenshot),
        "selector" => selector::run(screenshot),
        "delete-popup" => delete_popup::run(screenshot),
        "tab-create" => tab_create::run(screenshot),
        "tab-deploy" => tab_deploy::run(screenshot),
        "tab-deploy-fo4" => tab_deploy_fo4::run(screenshot),
        "tab-addon-registry" => tab_addon_registry::run(screenshot),
        "tab-import" => tab_import::run(screenshot),
        "tab-migrate" => tab_migrate::run(screenshot),
        "tab-release" => tab_release::run(screenshot),
        "tab-utils" => tab_utils::run(screenshot),
        "shell" => shell::run(screenshot, scale()),
        "shell-200" => shell::run(screenshot, 2.0),
        other => anyhow::bail!("unknown fixture `{other}`; try `--fixture list`"),
    }
}
