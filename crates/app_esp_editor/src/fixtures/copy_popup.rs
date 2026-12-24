use esp_authoring_core::plugin_api::RecordSummary;

use crate::copy_ui::COPY_ID;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    app.selection.plugin_handle = Some(fx.handle(&app, "E1Base.esm"));
    app.selection.record = Some(RecordSummary { form_id: 0x800, signature: "MISC".into(), editor_id: Some("B21_Fixture".into()) });
    app.open_copy_popup();
    anyhow::ensure!(app.p.popup_request == Some(COPY_ID), "a selected record opens the popup");
    super::render(screenshot, (700, 400), |ui| {
        if !ui.is_popup_open(COPY_ID) {
            app.request_popup(COPY_ID);
        }
        app.draw_copy_popup(ui);
    })
}
