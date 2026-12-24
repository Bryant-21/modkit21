mod nav_tree;
mod plugins_loaded;
mod save_popup;
mod close_popup;
mod overview;
mod context_record;
mod copy_popup;
mod formid_popup;
mod masters_popup;
mod record_fields;
mod record_overrides;
mod field_widgets;
mod info_validation;
mod info_tab;
mod info_conflicts;
mod workspace_full;
mod workspace_menu;
mod shell_variant;

static SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

/// UI scale for the `shell-variant` fixture (`--scale 2` is the 200% DPI check).
pub fn set_scale(scale: f32) {
    SCALE.store(scale.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

fn scale() -> f32 {
    f32::from_bits(SCALE.load(std::sync::atomic::Ordering::Relaxed))
}

pub const NAMES: &[&str] = &[
    "nav-tree",
    "plugins-loaded",
    "save-popup",
    "close-popup",
    "overview",
    "context-record",
    "copy-popup",
    "formid-popup",
    "masters-popup",
    "record-fields",
    "record-overrides",
    "field-widgets",
    "info-validation",
    "info-tab",
    "info-conflicts",
    "workspace-full",
    "workspace-menu",
    "shell-variant",
];

pub fn run(name: &str, screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    match name {
        "list" => {
            for name in NAMES {
                println!("{name}");
            }
            Ok(())
        }
        "nav-tree" => nav_tree::run(screenshot),
        "plugins-loaded" => plugins_loaded::run(screenshot),
        "save-popup" => save_popup::run(screenshot),
        "close-popup" => close_popup::run(screenshot),
        "overview" => overview::run(screenshot),
        "context-record" => context_record::run(screenshot),
        "copy-popup" => copy_popup::run(screenshot),
        "formid-popup" => formid_popup::run(screenshot),
        "masters-popup" => masters_popup::run(screenshot),
        "record-fields" => record_fields::run(screenshot),
        "record-overrides" => record_overrides::run(screenshot),
        "field-widgets" => field_widgets::run(screenshot),
        "info-validation" => info_validation::run(screenshot),
        "info-tab" => info_tab::run(screenshot),
        "info-conflicts" => info_conflicts::run(screenshot),
        "workspace-full" => workspace_full::run(screenshot),
        "workspace-menu" => workspace_menu::run(screenshot),
        "shell-variant" => shell_variant::run(screenshot),
        other => anyhow::bail!("unknown fixture `{other}`; try `--fixture list`"),
    }
}

/// The fixture plugins built into a temp dir and loaded; the dir lives as long as the app.
pub(crate) fn fixture_app() -> (crate::test_support::FixtureSession, crate::state::EspEditorApp) {
    let fx = crate::test_support::FixtureSession::new();
    let app = fx.app();
    (fx, app)
}

pub(crate) fn selected_app(plugin: &str, form_id: u32, signature: &str) -> anyhow::Result<(crate::test_support::FixtureSession, crate::state::EspEditorApp)> {
    let (fx, mut app) = fixture_app();
    let handle = fx.handle(&app, plugin);
    app.select_record(handle, esp_authoring_core::plugin_api::RecordSummary { form_id, signature: signature.into(), editor_id: Some("B21_Fixture".into()) });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while app.p.selection_job.is_some() {
        anyhow::ensure!(std::time::Instant::now() < deadline, "record load timed out");
        std::thread::sleep(std::time::Duration::from_millis(2));
        app.poll();
    }
    anyhow::ensure!(app.selection.document().is_some(), "record loaded: {:?}", app.selection.error);
    Ok((fx, app))
}

/// Renders `frames` of `draw` inside a full-size window to `screenshot`; without a path it only
/// runs the setup the caller already did (the unit test path, no GPU).
pub(crate) fn render(screenshot: Option<&std::path::Path>, size: (u32, u32), mut draw: impl FnMut(&dear_app::imgui::Ui)) -> anyhow::Result<()> {
    use dear_app::imgui::{Condition, Context};
    use ui_kit::{fonts, screenshot as shot, theme};
    let Some(path) = screenshot else { return Ok(()) };
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<std::path::PathBuf>).map_err(|e| anyhow::anyhow!("{e}"))?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme(theme::DEFAULT_THEME_ID), &theme::ColorOverrides::new(), 1.0);
    let (w, h) = (size.0 as f32, size.1 as f32);
    shot::render_png(path, &mut ctx, size, 12, theme::tokens().background, |ui| {
        ui.window("ESP Editor fixture").position([0.0, 0.0], Condition::Always).size([w, h], Condition::Always).build(|| draw(ui));
    })
    .map_err(|e| anyhow::anyhow!("screenshot failed: {e}"))
}
