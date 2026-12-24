//! `cargo run -p app_editor --example editor_demo -- --screenshot <png> [nif]`
//! Draws every NIF Editor window in its dock slot without a GPU viewport; settings go to a temp dir.
use std::path::{Path, PathBuf};

use app_editor::app::{AppPaths, EditorApp, MAIN_ID};
use app_editor::workspace::{
    ANIMATION_EDITOR, BATCH_OPERATIONS, FILE_BROWSER, NifWorkspace, PARTICLE_SYSTEMS, PROPERTIES, SCENE_TREE, TEXTURE_SET_EDITOR, VALIDATION, VIEWPORT,
};
use dear_implot::PlotContext;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context, WindowFlags};
use ui_kit::{fonts, screenshot, theme};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let out = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).expect("--screenshot <png> [nif]");
    let nif = args.iter().skip(1).find(|a| a.to_lowercase().ends_with(".nif")).cloned().unwrap_or_else(|| format!("{}/u2/fixture/fo4/meshes/weapons/10mmpistol/10mmpistol.nif", std::env::var("MK_PARITY_DIR").expect("MK_PARITY_DIR is not set")));

    let dir = std::env::temp_dir().join("modkit_editor_demo");
    std::fs::create_dir_all(&dir)?;
    let paths = AppPaths { editor_settings: dir.join("editor_settings.json"), recent: dir.join("recent.json"), mods_root: None };
    let mut app = EditorApp::new(paths, None);
    if Path::new(&nif).is_file() {
        app.load_nif(Path::new(&nif));
        app.wait_for_background();
    } else {
        app.new_blank_nif(Some("fo4"));
    }
    let first_shape = app.registry.get_session(MAIN_ID).and_then(|s| s.nif.blocks.iter().position(|b| b.type_name == "BSTriShape")).or(Some(0));
    if let Some(block) = first_shape {
        app.selection.select(MAIN_ID, block as i64);
    }

    let scale: f32 = std::env::args().skip_while(|a| a != "--scale").nth(1).map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    let ui_fonts = fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    let mut ws = NifWorkspace::with_app(app);
    ws.plot = Some(PlotContext::try_create(&ctx)?);
    let layout = [
        (SCENE_TREE, [0.0, 40.0 * scale], [300.0 * scale, 330.0 * scale]),
        (FILE_BROWSER, [0.0, 370.0 * scale], [300.0 * scale, 180.0 * scale]),
        (PROPERTIES, [0.0, 550.0 * scale], [300.0 * scale, 350.0 * scale]),
        (VIEWPORT, [300.0 * scale, 40.0 * scale], [700.0 * scale, 560.0 * scale]),
        (ANIMATION_EDITOR, [1000.0 * scale, 40.0 * scale], [400.0 * scale, 330.0 * scale]),
        (PARTICLE_SYSTEMS, [1000.0 * scale, 370.0 * scale], [400.0 * scale, 230.0 * scale]),
        (TEXTURE_SET_EDITOR, [300.0 * scale, 600.0 * scale], [350.0 * scale, 300.0 * scale]),
        (BATCH_OPERATIONS, [650.0 * scale, 600.0 * scale], [375.0 * scale, 300.0 * scale]),
        (VALIDATION, [1025.0 * scale, 600.0 * scale], [375.0 * scale, 300.0 * scale]),
    ];
    screenshot::render_png(&PathBuf::from(out), &mut ctx, ((1400.0 * scale) as u32, (900.0 * scale) as u32), 12, theme::tokens().background, |ui| {
        ui.window("Toolbar##nif_demo").position([0.0, 0.0], Condition::Always).size([1400.0 * scale, 40.0 * scale], Condition::Always).flags(WindowFlags::NO_TITLE_BAR).build(|| {
            ws.toolbar(ui, ui_fonts.body);
        });
        for (label, pos, size) in layout {
            ui.window(label).position(pos, Condition::Always).size(size, Condition::Always).build(|| {
                let _ = ws.draw_window(ui, label);
            });
        }
        let _ = ws.draw(ui);
    })
}
