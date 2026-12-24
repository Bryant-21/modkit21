use crate::addon_registry::AddonNodeRegistry;
use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mods = tmp.path().join("mods");
    let mut registry = AddonNodeRegistry::new(&mods);
    registry.register(5000, "B21_Plugin", "B21_Plugin_NodeA", "fo4");
    registry.register(5001, "B21_Plugin", "B21_Plugin_NodeB", "fo4");
    registry.save()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    app.selected = app.mods.iter().position(|m| m.name == "B21_Plugin").unwrap_or(0);
    app.on_mod_changed();
    app.open_delete_popup();
    super::render(screenshot, "Mod Builder", |ui| app.draw_main(ui))
}
