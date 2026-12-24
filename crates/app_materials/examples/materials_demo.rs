//! `cargo run -p app_materials --example materials_demo -- --screenshot <png> [--scale 2] [--open <bgsm|bgem>]`
use std::path::PathBuf;

use app_materials::workspace::{EDITOR_LABEL, MaterialWorkspace};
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
    let scale: f32 = arg("--scale").map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ws = MaterialWorkspace::default();
    if let Some(path) = arg("--open") {
        ws.open_file(&PathBuf::from(path))?;
    }

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(
        ctx.style_mut(),
        &theme::get_theme("fo4"),
        &theme::ColorOverrides::new(),
        scale,
    );
    let size = (900.0 * scale, 720.0 * scale);
    screenshot::render_png(
        &out,
        &mut ctx,
        (size.0 as u32, size.1 as u32),
        6,
        theme::tokens().background,
        |ui| {
            ui.window(EDITOR_LABEL)
                .position([0.0, 0.0], Condition::Always)
                .size([size.0, size.1], Condition::Always)
                .build(|| {
                    let _ = ws.draw_window(ui, EDITOR_LABEL);
                });
        },
    )
}
