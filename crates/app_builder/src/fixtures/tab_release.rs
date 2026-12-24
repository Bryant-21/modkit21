use log::Level;

use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    app.selected = app.mods.iter().position(|m| m.name == "B21_Plugin").unwrap_or(0);
    app.on_mod_changed();
    app.ms.release_xbox = true;
    app.ms.release_expanded_archives = true;
    app.release_version = "1.1.0".into();
    app.release_notes = "Fixed the plasma caster sights.".into();
    app.release_log = vec![
        (Level::Info, "=== Release started for B21_Plugin ===".into()),
        (Level::Warn, "WARNING: No transcript for 0001.wav — skipping LIP/FUZ".into()),
        (Level::Error, "ERROR: 1 validation error(s)".into()),
    ];
    super::render_tab(screenshot, &mut app, "Release")
}
