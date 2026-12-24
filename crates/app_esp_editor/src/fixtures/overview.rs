pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, mut app) = super::fixture_app();
    let session = app.session().clone();
    let scan = esp_authoring_core::editor::ConflictScanner
        .scan(&*session.read().map_err(|e| anyhow::anyhow!("{e}"))?, None, None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    anyhow::ensure!(!scan.is_empty(), "fixture plugins override each other");
    app.p.conflict_scan = Some(std::sync::Arc::new(scan));
    app.p.scan_complete = true;
    app.p.show_overview = true;
    super::render(screenshot, (1100, 600), |ui| app.draw_override_overview(ui))
}
