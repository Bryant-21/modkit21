use crate::app::ModBuilderApp;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let tmp = super::sample_mods()?;
    let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
    app.selected = app.mods.iter().position(|m| m.name == "B21_Plugin").unwrap_or(0);
    app.on_mod_changed();
    app.ms.deploy_to_mo2 = true;
    app.ms.mo2_deploy_dir = tmp.path().join("MO2").join("B21_Plugin").display().to_string();
    app.ms.additional_deploy_dirs = vec![tmp.path().join("Second").display().to_string()];
    app.ms.xbox = true;
    super::render_tab(screenshot, &mut app, "Deploy")
}
