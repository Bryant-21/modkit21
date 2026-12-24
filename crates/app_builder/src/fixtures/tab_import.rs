use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    app.selected = app.mods.iter().position(|m| m.name == "B21_Plugin").unwrap_or(0);
    app.on_mod_changed();
    super::render_tab(screenshot, &mut app, "Import")
}
