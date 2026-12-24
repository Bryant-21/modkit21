//! `cargo run -p app_palette --example palette_demo -- --screenshot <png> [--scale 2]`
//! Generates a palette from a synthetic source, then draws the workspace window once settled.
use std::path::PathBuf;
use std::time::Duration;

use app_palette::workspace::{PALETTE_LABEL, PaletteWorkspace};
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let scale: f32 = arg("--scale").map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let dir = std::env::temp_dir().join("app_palette_demo");
    std::fs::create_dir_all(&dir)?;
    let src = dir.join("armor_d.png");
    image::RgbaImage::from_fn(96, 64, |x, y| {
        let shade = (y / 8) as u8 * 10;
        match x / 32 {
            0 => image::Rgba([210 - shade, 40, 40, 255]),
            1 => image::Rgba([40, 170 - shade, 60, 255]),
            _ => image::Rgba([50, 60, 220 - shade, 255]),
        }
    })
    .save(&src)?;

    let mut ws = PaletteWorkspace::default();
    ws.app.n_zones = 3;
    ws.app.set_source(src.to_string_lossy().into_owned());
    ws.app.run_auto();
    while ws.app.job.is_some() {
        ws.app.poll_job();
        std::thread::sleep(Duration::from_millis(5));
    }
    ws.app.refresh_textures();
    ws.app.compute_applied();

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ws.pre_frame(&mut ctx);
    let size = (1000.0 * scale, 720.0 * scale);
    screenshot::render_png(&out, &mut ctx, (size.0 as u32, size.1 as u32), 12, theme::tokens().background, |ui| {
        ui.window(PALETTE_LABEL).position([0.0, 0.0], Condition::Always).size([size.0, size.1], Condition::Always).build(
            || {
                let _ = ws.draw_window(ui, PALETTE_LABEL);
            },
        );
    })
}
