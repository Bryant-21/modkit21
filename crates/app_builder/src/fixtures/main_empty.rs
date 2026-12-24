use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    anyhow::ensure!(app.info_text == "No mod selected", "unexpected info line `{}`", app.info_text);
    super::render(screenshot, "Mod Builder", |ui| app.draw_main(ui))
}
