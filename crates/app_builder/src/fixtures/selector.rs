use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    anyhow::ensure!(app.mods.len() == 3, "expected 3 sample mods, found {}", app.mods.len());
    app.selected = app.mods.iter().position(|m| m.name == "B21_Plugin").unwrap_or(0);
    app.on_mod_changed();
    app.set_selected_ignored(true);
    super::render(screenshot, "Mods", |ui| crate::selector::draw(&mut app, ui))
}
