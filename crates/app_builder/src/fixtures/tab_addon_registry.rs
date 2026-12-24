use crate::addon_registry::AddonNodeRegistry;
use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mut registry = AddonNodeRegistry::new(&tmp.path().join("mods"));
    registry.register(20000, "B21_Plugin", "B21_Plugin_Node", "fo4");
    registry.register(20001, "B21_Gone", "B21_Gone_Node", "fo4");
    registry.save()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    app.refresh_addon_registry_view();
    anyhow::ensure!(app.addon_registry_status == "2 allocation(s), 1 stale, next=20002", "{}", app.addon_registry_status);
    super::render_tab(screenshot, &mut app, "Addon Registry")
}
