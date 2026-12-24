pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    for name in ["E1Patch.esp", "E1Third.esp"] {
        app.dirty_handles.insert(fx.handle(&app, name));
    }
    app.open_save_popup();
    anyhow::ensure!(app.p.save_entries.len() == 2, "save popup lists the dirty plugins");
    super::render(screenshot, (800, 500), |ui| {
        app.p.save_popup_requested |= !ui.is_popup_open("Save Plugins##esp_save_modal");
        app.draw_save_popup(ui);
    })
}
