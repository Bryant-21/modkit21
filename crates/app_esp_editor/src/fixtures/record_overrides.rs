pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, mut app) = super::selected_app("E1Base.esm", 0x810, "QUST")?;
    anyhow::ensure!(app.selection.documents.len() == 3, "three versions");
    super::render(screenshot, (1000, 500), |ui| app.draw_override_comparison(ui))
}
