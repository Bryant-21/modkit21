pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, mut app) = super::fixture_app();
    anyhow::ensure!(app.plugins().len() == 4, "fixture loads four plugins");
    super::render(screenshot, (520, 700), |ui| app.draw_nav_tree(ui))
}
