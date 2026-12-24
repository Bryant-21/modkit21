use crate::panels::help::HelpPanel;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let help = HelpPanel::default();
    super::render(screenshot, "Help", |ui| help.draw(ui))
}
