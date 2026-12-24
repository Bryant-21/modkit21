use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    app.migrate_src_dir = "C:/Mods/PlasmaCaster".into();
    super::render_tab(screenshot, &mut app, "Migrate")
}
