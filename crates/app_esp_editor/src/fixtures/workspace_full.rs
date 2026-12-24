use toolkit_shell::workspace::Workspace;

use crate::workspace::EspEditorWorkspace;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, mut app) = super::selected_app("E1Patch.esp", 0x800, "MISC")?;
    app.patch = app.plugins().iter().find(|p| p.plugin_name == "E1Third.esp").map(|p| p.handle);
    let mut ws = EspEditorWorkspace::with_app(app);
    super::render(screenshot, (1500, 820), |ui| {
        if let Some(font) = ui_kit::fonts::ui_fonts() {
            ws.toolbar(ui, font.body);
        }
        ui.separator();
        let height = ui.content_region_avail()[1];
        for (i, (label, width)) in [(crate::workspace::PLUGINS, 360.0), (crate::workspace::RECORD, 640.0), (crate::workspace::INFO, 0.0)].into_iter().enumerate() {
            if i > 0 {
                ui.same_line();
            }
            ui.child_window(format!("##dock_{label}")).size([width, height]).border(true).build(ui, || {
                let _ = ws.draw_window(ui, label);
            });
        }
    })
}
