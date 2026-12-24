//! `cargo run -p app_aligner --example aligner_demo -- --screenshot <png> [--hkx <sighted.hkx>]`
//! Draws the Setup, Offsets and Output windows (the viewport needs a GPU and is not drawn).
use std::path::PathBuf;

use app_aligner::workspace::{AlignerWorkspace, OFFSETS, OUTPUT, SETUP};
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
    let mut ws = AlignerWorkspace::default();
    ws.app.resource_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resource");
    ws.app.load_skeleton();
    if let Some(hkx) = arg("--hkx") {
        ws.setup.anim_path = hkx.clone();
        ws.app.load_sighted_animation(&PathBuf::from(hkx))?;
        ws.setup.anim_loaded = true;
    }
    ws.app.camera.offset.x = 1.25;

    let scale: f32 = std::env::args().skip_while(|a| a != "--scale").nth(1).map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(
        ctx.style_mut(),
        &theme::get_theme("fo4"),
        &theme::ColorOverrides::new(),
        scale,
    );
    ctx.style_mut().set_font_scale_main(scale);
    screenshot::render_png(
        &out,
        &mut ctx,
        (1200, 640),
        8,
        theme::tokens().background,
        |ui| {
            for (i, label) in [SETUP, OFFSETS, OUTPUT].into_iter().enumerate() {
                ui.window(label)
                    .position([i as f32 * 400.0 * scale, 0.0], Condition::Always)
                    .size([400.0 * scale, 640.0 * scale], Condition::Always)
                    .build(|| {
                        let _ = ws.draw_window(ui, label);
                    });
            }
        },
    )
}
