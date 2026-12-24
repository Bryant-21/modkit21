use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    app.new_mod_name = "NewThing".into();
    super::render(screenshot, "Mod Builder", |ui| app.draw_main(ui))
}
