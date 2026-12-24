//! `cargo run -p app_weight_painter --example weight_painter_demo -- --screenshot <png> --mesh <nif>`
//! Draws the Bones, Brush and Segments windows (the viewport needs a GPU and is not drawn).
use std::path::PathBuf;

use app_weight_painter::workspace::{BONES, BRUSH, SEGMENTS, WeightPainterWorkspace};
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let mut ws = WeightPainterWorkspace::default();
    if let Some(mesh) = arg("--mesh") {
        ws.app.import_mesh(&PathBuf::from(mesh));
        ws.app.select_bone(1);
    }

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(
        ctx.style_mut(),
        &theme::get_theme("fo4"),
        &theme::ColorOverrides::new(),
        1.0,
    );
    screenshot::render_png(
        &out,
        &mut ctx,
        (1200, 640),
        8,
        theme::tokens().background,
        |ui| {
            for (i, label) in [BONES, BRUSH, SEGMENTS].into_iter().enumerate() {
                ui.window(label)
                    .position([i as f32 * 400.0, 0.0], Condition::Always)
                    .size([400.0, 640.0], Condition::Always)
                    .build(|| {
                        let _ = ws.draw_window(ui, label);
                    });
            }
        },
    )
}
