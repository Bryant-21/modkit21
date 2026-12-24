//! `cargo run -p app_swf_editor --example swf_editor_demo -- --screenshot <png> [--scale 2]`
use std::path::PathBuf;
use std::time::{Duration, Instant};

use app_swf_editor::library::catalog::SHAPES_DDL;
use app_swf_editor::panels::library::LibraryPanel;
use app_swf_editor::scene::{AffineTransform, EditorDisplayEntry};
use app_swf_editor::workspace::{
    DOCUMENT_LABEL, LAYERS_LABEL, LIBRARY_LABEL, PROPERTIES_LABEL, SwfEditorWorkspace, TIMELINE_LABEL, VIEWPORT_LABEL,
};
use swf_native::library_assets::encoded_geometry;
use swf_native::svg_io::svg_to_shapes;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context, WindowFlags};
use ui_kit::{fonts, screenshot, theme};

const ART: [&str; 4] = [
    r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="120" height="80" fill="#2e8b57"/></svg>"##,
    r##"<svg xmlns="http://www.w3.org/2000/svg"><circle cx="50" cy="50" r="50" fill="#ffd166"/></svg>"##,
    r##"<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 60 L40 0 L80 60 Z" fill="#ef476f"/></svg>"##,
    r##"<svg xmlns="http://www.w3.org/2000/svg"><ellipse cx="60" cy="25" rx="60" ry="25" fill="#118ab2"/></svg>"##,
];

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").ok_or("--screenshot <png> is required (the demo has no interactive mode)")?);
    let scale: f32 = arg("--scale").map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let dir = tempfile::tempdir()?;

    let conn = rusqlite::Connection::open(dir.path().join("fo4_swf_shapes.db"))?;
    conn.execute_batch(SHAPES_DDL)?;
    for (i, svg) in ART.iter().enumerate() {
        let geometry = encoded_geometry(&svg_to_shapes(svg)?[0])?.to_json();
        conn.execute(
            "INSERT INTO shapes(name,source_swf,source_tag,shape_data,tags,user_added) VALUES (?,?,?,?,?,0)",
            rusqlite::params![format!("B21_Demo{i}"), "B21_DemoArt.swf", i as i64 + 1, geometry.into_bytes(), "Perk/Demo"],
        )?;
    }
    conn.execute("INSERT INTO shapes_fts(shapes_fts) VALUES ('rebuild')", [])?;
    drop(conn);

    let mut ws = SwfEditorWorkspace::new(dir.path());
    let scene = ws.app.core.scene_mut();
    for (i, svg) in ART.iter().enumerate() {
        let mut shape = svg_to_shapes(svg)?.remove(0);
        let id = i as u16 + 1;
        shape.shape_id = id;
        scene.library_symbols.insert(id, shape);
        let t = AffineTransform { x: 60.0 + 110.0 * i as f64, y: 90.0 + 50.0 * (i % 2) as f64, rotation: 12.0 * i as f64, ..AffineTransform::default() };
        scene.layers[0].keyframes[0].display_list.push(EditorDisplayEntry::new(id, t));
    }
    scene.selection = vec![(0, 1)];

    let mut library = LibraryPanel::new(dir.path());
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        library.controller.poll();
        let assets: Vec<_> = (0..ART.len()).filter_map(|i| library.controller.asset_at(i)).collect();
        library.controller.want_previews(&assets, 96);
        if assets.len() == ART.len() && assets.iter().all(|a| library.controller.pixels.contains_key(&(a.key.clone(), 96))) {
            for a in &assets {
                library.queue_preview_texture(&mut ws.app.textures, &a.key, 96);
            }
            library.controller.select(Some(assets[1].clone()));
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("library previews timed out: {}", library.controller.status).into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    ws.app.library = Some(library);

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    let ui_fonts = fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ws.pre_frame(&mut ctx);
    let (w, h) = (1600.0 * scale, 1000.0 * scale);
    let s = |x: f32| x * scale;
    let layout = [
        (LAYERS_LABEL, [0.0, s(40.0)], [s(260.0), s(560.0)]),
        (VIEWPORT_LABEL, [s(260.0), s(40.0)], [s(900.0), s(560.0)]),
        (PROPERTIES_LABEL, [s(1160.0), s(40.0)], [s(440.0), s(400.0)]),
        (LIBRARY_LABEL, [s(1160.0), s(440.0)], [s(440.0), s(560.0)]),
        (TIMELINE_LABEL, [0.0, s(600.0)], [s(580.0), s(400.0)]),
        (DOCUMENT_LABEL, [s(580.0), s(600.0)], [s(580.0), s(400.0)]),
    ];
    screenshot::render_png(&out, &mut ctx, (w as u32, h as u32), 12, theme::tokens().background, |ui| {
        let _ = ws.draw(ui);
        ui.window("Toolbar##swf_demo").position([0.0, 0.0], Condition::Always).size([w, s(40.0)], Condition::Always).flags(WindowFlags::NO_TITLE_BAR).build(|| {
            ws.toolbar(ui, ui_fonts.body);
        });
        for (label, pos, size) in layout {
            ui.window(label).position(pos, Condition::Always).size(size, Condition::Always).build(|| {
                let _ = ws.draw_window(ui, label);
            });
        }
    })?;
    ws.cleanup();
    Ok(())
}
