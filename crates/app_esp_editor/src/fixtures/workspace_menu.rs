use crate::workspace::MENUS;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, app) = super::fixture_app();
    anyhow::ensure!(MENUS.len() == 4, "Plugin, Edit, Tools, Patch");
    super::render(screenshot, (1100, 360), |ui| {
        for (i, (menu, entries)) in MENUS.iter().enumerate() {
            if i > 0 {
                ui.same_line();
            }
            ui.child_window(format!("##menu_{menu}")).size([260.0, 0.0]).border(true).build(ui, || {
                ui.text(*menu);
                ui.separator();
                for entry in *entries {
                    match entry {
                        None => ui.separator(),
                        Some((label, shortcut, action)) => {
                            let shortcut = (!shortcut.is_empty()).then_some(*shortcut);
                            ui.menu_item_enabled_selected(label, shortcut, false, app.menu_enabled(*action));
                        }
                    }
                }
            });
        }
    })
}
