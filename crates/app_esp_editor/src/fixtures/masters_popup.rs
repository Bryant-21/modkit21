use crate::master_ops::ADD_MASTERS_ID;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    let target = fx.handle(&app, "E1Loc.esp");
    app.open_add_masters_popup(target);
    let candidates = app.add_master_candidates(target);
    anyhow::ensure!(!candidates.is_empty(), "earlier plugins are not yet masters");
    app.p.add_masters_selected.insert(candidates[0].clone());
    super::render(screenshot, (600, 300), |ui| {
        if !ui.is_popup_open(ADD_MASTERS_ID) {
            app.request_popup(ADD_MASTERS_ID);
        }
        app.draw_master_popups(ui);
    })
}
