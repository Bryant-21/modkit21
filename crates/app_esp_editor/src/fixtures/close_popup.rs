pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    let patch = fx.handle(&app, "E1Patch.esp");
    app.dirty_handles.insert(patch);
    app.active = Some(patch);
    app.close_active();
    anyhow::ensure!(app.p.close_popup_requested, "dirty close asks first");
    super::render(screenshot, (800, 400), |ui| {
        app.p.close_popup_requested |= !ui.is_popup_open("Unsaved changes##esp_close");
        app.draw_close_popup(ui);
    })
}
