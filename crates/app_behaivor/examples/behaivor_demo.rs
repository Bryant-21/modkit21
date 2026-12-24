//! `cargo run -p app_behaivor --example behaivor_demo -- --screenshot <png> [--scale 2]`
use std::path::{Path, PathBuf};

use app_behaivor::workspace::{BehaviorWorkspace, CANVAS_LABEL, PALETTE_LABEL, PROPERTIES_LABEL};
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context, WindowFlags};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").ok_or("--screenshot <png> is required (the demo has no interactive mode)")?);
    let scale: f32 = arg("--scale").map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ws = BehaviorWorkspace::new();
    ws.import_xml_path(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/idle_behavior.xml"));
    ws.add_common_events();
    ws.palette.filter = "state".into();
    ws.properties.selected_node_id = Some(3);

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    let ui_fonts = fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ws.attach_node_editor(toolkit_shell::addons::node_editor_context(&ctx, None, "behavior")?);
    let (w, h) = (1600.0 * scale, 1000.0 * scale);
    let s = |x: f32| x * scale;
    let layout = [
        (PALETTE_LABEL, [0.0, s(40.0)], [s(300.0), s(480.0)]),
        (PROPERTIES_LABEL, [0.0, s(520.0)], [s(300.0), s(480.0)]),
        (CANVAS_LABEL, [s(300.0), s(40.0)], [s(1300.0), s(960.0)]),
    ];
    screenshot::render_png(&out, &mut ctx, (w as u32, h as u32), 12, theme::tokens().background, |ui| {
        ui.window("Toolbar##behavior_demo").position([0.0, 0.0], Condition::Always).size([w, s(40.0)], Condition::Always).flags(WindowFlags::NO_TITLE_BAR).build(|| {
            ws.toolbar(ui, ui_fonts.body);
            ui.same_line();
            ui.text_disabled(&ws.status);
        });
        for (label, pos, size) in layout {
            let flags = if label == CANVAS_LABEL { WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE } else { WindowFlags::empty() };
            ui.window(label).position(pos, Condition::Always).size(size, Condition::Always).flags(flags).build(|| {
                let _ = ws.draw_window(ui, label);
            });
        }
    })?;
    ws.cleanup();
    Ok(())
}
