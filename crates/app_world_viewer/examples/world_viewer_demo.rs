//! `cargo run -p app_world_viewer --example world_viewer_demo -- --screenshot <png>`
use std::path::PathBuf;

use app_world_viewer::workspace::{LAYERS, RENDER, SELECTION, STATS, VIEWPORT, WORLD, WorldViewerWorkspace};
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let out = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).expect("--screenshot <png>");
    let mut ws = WorldViewerWorkspace::default();
    ws.app.state.worldspace = "Commonwealth".into();
    ws.app.load_scene();
    let id = ws.app.scene.as_ref().and_then(|s| s.instances.first()).map(|i| i.instance_id);
    ws.app.select_instance(id);

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), 1.0);
    let layout = [
        (WORLD, [0.0, 0.0], [300.0, 520.0]),
        (VIEWPORT, [300.0, 0.0], [500.0, 520.0]),
        (LAYERS, [800.0, 0.0], [300.0, 260.0]),
        (SELECTION, [800.0, 260.0], [300.0, 260.0]),
        (RENDER, [0.0, 520.0], [550.0, 230.0]),
        (STATS, [550.0, 520.0], [550.0, 230.0]),
    ];
    screenshot::render_png(&PathBuf::from(out), &mut ctx, (1100, 750), 12, theme::tokens().background, |ui| {
        for (label, pos, size) in layout {
            ui.window(label).position(pos, Condition::Always).size(size, Condition::Always).build(|| {
                let _ = ws.draw_window(ui, label);
            });
        }
    })
}
