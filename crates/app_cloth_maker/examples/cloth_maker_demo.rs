//! `cargo run -p app_cloth_maker --example cloth_maker_demo -- --screenshot <png> [--scale 2] [--nif <cloth.nif>]
//! [--steps 3] [--wireframe] [--stale-normals] [--mesh-only]`
//! Writes the panels to `<png>` and an offscreen viewport render to `<png stem>_viewport.png`;
//! `--stale-normals` restores the bind-pose normals after stepping.
use std::path::{Path, PathBuf};

use app_cloth_maker::app::RecentFiles;
use app_cloth_maker::overlays::particle::{mass_color, particle_rows, point_size};
use app_cloth_maker::viewport::{apply_settings, fill_overlays, install_overlays};
use app_cloth_maker::workspace::{
    AUTHORING, CLOTH_AREA, CLOTH_TREE, ClothMakerWorkspace, PARAMETERS, PREVIEW, REGION, TEMPLATES, VIEWER,
};
use glam::Vec4;
use renderer::{Gpu, LightingSetup, SceneRenderer};
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn flag(name: &str) -> bool {
    std::env::args().any(|a| a == name)
}

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

/// GL point sprites rasterised onto the render (the live viewport draws them with ImGui).
fn draw_sprites(img: &mut image::RgbaImage, ws: &ClothMakerWorkspace) {
    let app = &ws.app;
    let Some(pd) = &app.scene.particle_data else { return };
    let (w, h) = (img.width() as f32, img.height() as f32);
    let vp = app.camera.projection_matrix(w / h) * app.camera.view_matrix();
    for row in particle_rows(pd) {
        let c = vp * Vec4::new(row[0], row[1], row[2], 1.0);
        if c.w <= 0.0 {
            continue;
        }
        let (cx, cy) = ((c.x / c.w * 0.5 + 0.5) * w, (0.5 - c.y / c.w * 0.5) * h);
        let r = point_size(&row, app.scene.show_pins, false) / 2.0;
        for y in (cy - r).floor() as i32..=(cy + r).ceil() as i32 {
            for x in (cx - r).floor() as i32..=(cx + r).ceil() as i32 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)) / (r * r);
                if d > 1.0 || x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                    continue;
                }
                let col = if row[5] > 0.5 {
                    if d < 0.35 { [1.0, 0.15, 0.15] } else if d < 0.75 { [1.0, 0.95, 0.1] } else { [0.05; 3] }
                } else {
                    mass_color(row[3])
                };
                let [r, g, b] = col.map(|v| (v * 255.0) as u8);
                img.put_pixel(x as u32, y as u32, image::Rgba([r, g, b, 255]));
            }
        }
    }
}

fn render_viewport(ws: &mut ClothMakerWorkspace, out: &Path, size: (u32, u32)) -> anyhow::Result<()> {
    let gpu = Gpu::headless()?;
    let mut renderer = SceneRenderer::new(&gpu);
    renderer.init_grid(0.0);
    let handles = install_overlays(&mut renderer);
    if let Some(root) = ws.viewport.load_scene(&gpu, &mut ws.app) {
        renderer.scene_root = root;
    }
    // Stepped after the load so the cloth vertices follow the particles.
    if ws.app.preview.ensure_solver(&ws.app.scene) {
        let steps: usize = arg("--steps").map_or(3, |s| s.parse().expect("--steps <n>"));
        for _ in 0..steps {
            ws.app.step_preview();
        }
    }
    if flag("--stale-normals")
        && let (Some(normals), Some(sd)) = (ws.app.original_normals.clone(), ws.app.skin_data.as_mut())
    {
        sd.normals = normals;
    }
    ws.viewport.sync_mesh(&gpu, &mut ws.app);
    let mut lighting = LightingSetup::default();
    apply_settings(&mut ws.app, &mut renderer, &mut lighting);
    let eye = ws.app.camera.eye_position();
    fill_overlays(&ws.app, None, &handles, eye);
    renderer.ensure_fbo(&gpu, size.0, size.1);
    renderer.render(&gpu, &ws.app.camera, &lighting);
    let texture = renderer.color_texture().ok_or_else(|| anyhow::anyhow!("no colour target"))?;
    let mut img = renderer::offscreen::read_rgba(&gpu, texture)?;
    if !flag("--mesh-only") {
        draw_sprites(&mut img, ws);
    }
    img.save(out)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let scale: f32 = arg("--scale").map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let nif = arg("--nif").unwrap_or_else(|| {
        let parity = std::env::var("MK_PARITY_DIR").expect("MK_PARITY_DIR is not set");
        format!("{parity}/a1/3d/cloth_maker/fixtures/vanilla_cape_outfitm.nif")
    });
    let mut ws = ClothMakerWorkspace::new();
    ws.app.recent = RecentFiles { path: std::env::temp_dir().join("cloth_maker_demo_recent.json") };
    ws.app.import_nif(&nif);
    ws.app.preview.show_velocities = true;
    ws.app.preview.velocity_scale = 0.5;
    ws.app.wireframe = flag("--wireframe");
    if flag("--mesh-only") {
        let s = &mut ws.app.scene;
        (s.show_particles, s.show_constraints, s.show_capsules, s.show_pins) = (false, false, false, false);
        ws.app.preview.show_velocities = false;
    }
    let stem = out.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let viewport_png = out.with_file_name(format!("{stem}_viewport.png"));
    render_viewport(&mut ws, &viewport_png, ((900.0 * scale) as u32, (700.0 * scale) as u32))?;

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    let (cw, ch) = (400.0 * scale, 640.0 * scale);
    let layout = [[CLOTH_TREE, TEMPLATES, CLOTH_AREA, REGION], [VIEWER, PARAMETERS, PREVIEW, AUTHORING]];
    screenshot::render_png(
        &out,
        &mut ctx,
        ((cw * 4.0) as u32, (ch * 2.0) as u32),
        8,
        theme::tokens().background,
        |ui| {
            for (r, row) in layout.iter().enumerate() {
                for (c, label) in row.iter().enumerate() {
                    ui.window(*label)
                        .position([c as f32 * cw, r as f32 * ch], Condition::Always)
                        .size([cw, ch], Condition::Always)
                        .build(|| {
                            let _ = ws.draw_window(ui, label);
                        });
                }
            }
        },
    )?;
    println!("{}\n{}", out.display(), viewport_png.display());
    Ok(())
}
