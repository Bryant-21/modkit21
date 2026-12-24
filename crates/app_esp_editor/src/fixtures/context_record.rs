use esp_authoring_core::plugin_api::RecordSummary;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    let base = fx.handle(&app, "E1Base.esm");
    let item = RecordSummary { form_id: 0x800, signature: "MISC".into(), editor_id: Some("B21_Fixture".into()) };
    anyhow::ensure!(app.copy_targets(base, false).len() == 3, "three plugins load after the master");
    let popup_id = format!("##rec_ctx_{base}_{}", item.form_id);
    super::render(screenshot, (700, 460), |ui| {
        ui.selectable("00000800  B21_Fixture");
        if !ui.is_popup_open(&popup_id) {
            ui.open_popup(&popup_id);
        }
        app.draw_record_context_menu(ui, base, &item);
    })
}
