pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, mut app) = super::selected_app("E1Patch.esp", 0x800, "MISC")?;
    anyhow::ensure!(app.selection.documents.len() == 2, "base and patch versions");
    super::render(screenshot, (900, 700), |ui| app.draw_record_view(ui))
}
