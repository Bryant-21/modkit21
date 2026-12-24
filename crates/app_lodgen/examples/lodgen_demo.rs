//! `cargo run -p app_lodgen --example lodgen_demo -- --screenshot <png> --fixture <name>`
//! Fixtures: `lodgen-world`, `lodgen-terrain`, `lodgen-running`.

use std::path::PathBuf;

use app_lodgen::app::LodgenApp;
use app_lodgen::{panel_generate, panel_object, panel_terrain, panel_tree, panel_world};
use serde_json::json;
use ui_kit::dear_app::imgui::{Condition, Context, Ui};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn window(ui: &Ui, scale: f32, title: &str, x: f32, w: f32, body: impl FnOnce()) {
    ui.window(title).position([x * scale, 0.0], Condition::Always).size([w * scale, 760.0 * scale], Condition::Always).build(body);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let fixture = arg("--fixture").unwrap_or_else(|| "lodgen-world".into());
    let scale: f32 = std::env::args().skip_while(|a| a != "--scale").nth(1).map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    let mut app = LodgenApp::new(None);
    app.state.worldspace = "DLC03FarHarbor".into();
    app.state.output_dir = "C:/Mods/FarHarborLOD".into();
    app.state.worldspaces = vec!["Commonwealth".into(), "DLC03FarHarbor".into(), "NukaWorld".into()];
    app.state.settings["global"]["chunk"] = json!({"level": 8, "w": -12, "s": -8, "e": 12, "n": 8});
    if fixture == "lodgen-running" {
        app.state.running = true;
        app.state.progress_frac = 0.42;
        app.state.progress_msg = "terrain LOD8 12/40".into();
        app.state.log_lines = (0..240).map(|i| format!("{}% terrain quad {i}", i * 100 / 240)).collect();
    }
    let main_panel = match fixture.as_str() {
        "lodgen-terrain" => "terrain",
        _ => "object",
    };
    screenshot::render_png(&out, &mut ctx, ((1400.0 * scale) as u32, (760.0 * scale) as u32), 12, theme::tokens().background, |ui| {
        window(ui, scale, "World##lodgen", 0.0, 380.0, || panel_world::draw(ui, &mut app));
        window(ui, scale, "Main##lodgen", 380.0, 560.0, || match main_panel {
            "terrain" => panel_terrain::draw(ui, &mut app),
            _ => {
                panel_object::draw(ui, &mut app);
                ui.separator();
                panel_tree::draw(ui, &mut app);
            }
        });
        window(ui, scale, "Generate##lodgen", 940.0, 460.0, || panel_generate::draw(ui, &mut app));
    })
}
