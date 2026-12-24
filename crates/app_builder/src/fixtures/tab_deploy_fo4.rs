use mk_core::settings::ToolkitSettings;
use serde_json::json;

use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let t = tmp.path();
    let mut settings = ToolkitSettings::from_path(t.join("s.json"), t.join("e.json"));
    let installs = json!([{"label": "NextGen", "root_dir": t.join("FO4NG").display().to_string()}]);
    settings.paths.insert("fo4".into(), json!({"root_dir": t.join("FO4").display().to_string(), "installs": installs}));
    let mut app = ModBuilderApp::new(t.to_path_buf(), Some(settings));
    anyhow::ensure!(app.fo4_install_choices.len() == 2, "expected two FO4 installs");
    app.fo4_install_idx = 1;
    app.selected = app.mods.iter().position(|m| m.name == "B21_Combined").unwrap_or(0);
    app.on_mod_changed();
    super::render_tab(screenshot, &mut app, "Deploy")
}
