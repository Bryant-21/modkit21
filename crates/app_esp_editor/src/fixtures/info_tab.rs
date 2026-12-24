pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    let third = fx.handle(&app, "E1Third.esp");
    app.active = Some(third);
    let header = app.session().read().map_err(|e| anyhow::anyhow!("{e}"))?.get_by_handle(third).map(|p| p.plugin().header());
    let header = header.ok_or_else(|| anyhow::anyhow!("E1Third.esp loaded"))?.map_err(|e| anyhow::anyhow!("{e}"))?;
    anyhow::ensure!(header.masters.len() == 2, "two masters");
    app.p.header_cache.insert(third, header);
    super::render(screenshot, (700, 680), |ui| app.draw_info_tabs(ui))
}
