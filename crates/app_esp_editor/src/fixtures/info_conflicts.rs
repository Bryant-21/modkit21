pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    let patch = fx.handle(&app, "E1Patch.esp");
    app.active = Some(patch);
    let scan = esp_authoring_core::editor::ConflictScanner
        .scan(&*app.session().read().map_err(|e| anyhow::anyhow!("{e}"))?, None, None)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let first = scan.reports().first().map(|r| (r.winner().plugin_handle, r.winner().form_id)).ok_or_else(|| anyhow::anyhow!("conflicts found"))?;
    app.p.conflict_selected.insert(first);
    app.p.conflict_scan = Some(std::sync::Arc::new(scan));
    app.p.scan_complete = true;
    super::render(screenshot, (900, 760), |ui| app.draw_conflicts_tab(ui))
}
