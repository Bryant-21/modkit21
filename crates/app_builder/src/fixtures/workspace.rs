use toolkit_shell::workspace::Workspace;

use crate::ModBuilderWorkspace;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let mut ws = ModBuilderWorkspace::default();
    let settings = serde_json::json!({"transcription_fallback": "none", "archive_max_size_gb": 2.5});
    ws.apply_settings(settings.as_object().unwrap());
    super::render(screenshot, "Settings", |ui| {
        ws.draw_settings(ui);
    })
}
