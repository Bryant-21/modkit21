use esp_authoring_core::editor::validate::validate;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    let third = fx.handle(&app, "E1Third.esp");
    app.active = Some(third);
    let report = validate(&*app.session().read().map_err(|e| anyhow::anyhow!("{e}"))?, Some(third)).map_err(|e| anyhow::anyhow!("{e}"))?;
    app.p.validation_summary = format!("{} issue(s) in E1Third.esp", report.len());
    app.p.validation_report = Some(std::sync::Arc::new(report));
    app.p.validation_target_handle = Some(third);
    super::render(screenshot, (1000, 500), |ui| app.draw_validation_tab(ui))
}
