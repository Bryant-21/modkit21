use crate::master_ops::CHANGE_FID_ID;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    app.open_change_form_id_popup(fx.handle(&app, "E1Patch.esp"), 0x800);
    anyhow::ensure!(app.p.change_fid_text == "00000800", "prefilled with the old FormID");
    super::render(screenshot, (600, 300), |ui| {
        if !ui.is_popup_open(CHANGE_FID_ID) {
            app.request_popup(CHANGE_FID_ID);
        }
        app.draw_master_popups(ui);
    })
}
