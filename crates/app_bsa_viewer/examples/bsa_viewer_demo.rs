//! `cargo run -p app_bsa_viewer --example bsa_viewer_demo -- --screenshot <png> --fixture <name>`

use std::path::PathBuf;

use app_bsa_viewer::archive_io::document_from_listing;
use app_bsa_viewer::archive_model::{ArchiveDocument, FileFilter};
use app_bsa_viewer::panel_files::StatusLine;
use app_bsa_viewer::panel_preview::{AudioPreview, TexturePreview};
use app_bsa_viewer::preview_jobs::{PreviewJobs, TextureImage};
use app_bsa_viewer::{panel_archives, panel_files, panel_preview};
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn archives() -> Vec<ArchiveDocument> {
    let mut misc: Vec<String> = ["Meshes/Weapons/Pistol.nif", "Sound/FX/Shot.wav", "Interface/HUD.swf"].iter().map(|s| s.to_string()).collect();
    misc.extend((0..4_997).map(|i| format!("Meshes/Architecture/Set{:02}/Piece{i:04}.{}", i % 40, ["nif", "bgsm", "hkx"][i % 3])));
    let tex: Vec<String> = ["Textures/Armor/Body_d.dds", "Textures/Armor/Body_n.dds"].iter().map(|s| s.to_string()).collect();
    vec![
        document_from_listing(r"C:\Games\Fallout 4\Data\Fallout4 - Misc.ba2", &misc, Some("fo4_gnrl"), Some(1), 12_345),
        document_from_listing(r"C:\Games\Fallout 4\Data\Fallout4 - Textures1.ba2", &tex, Some("fo4_dx10"), Some(1), 0),
    ]
}

fn checker(size: u32) -> TextureImage {
    let rgba = (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size, i / size);
            let on = (x / 32 + y / 32) % 2 == 0;
            [if on { 200 } else { 60 }, (x * 255 / size) as u8, (y * 255 / size) as u8, 255]
        })
        .collect();
    TextureImage { width: size, height: size, rgba }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let fixture = arg("--fixture").unwrap_or_else(|| "bsa-archives".into());
    let scale: f32 = std::env::args().skip_while(|a| a != "--scale").nth(1).map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    let archives = archives();
    let mut filter = FileFilter::default();
    let mut jobs = PreviewJobs::new();
    let mut texture = TexturePreview::default();
    let mut audio = AudioPreview::default();
    let mut active = 0;
    match fixture.as_str() {
        "bsa-search" => {
            filter.search_text = "set07/piece".into();
            filter.advance(Some(&archives[0]), 1);
            filter.advance(Some(&archives[0]), 1);
        }
        "bsa-dds" => {
            active = 1;
            filter.selected = "textures/armor/body_d.dds".into();
            jobs.texture = Some(checker(256));
            jobs.texture_revision = 1;
            jobs.texture_loaded = Some((archives[1].path.clone(), filter.selected.clone()));
            jobs.texture_result_msg = "Preview ready for body_d.dds.".into();
            texture.sync(&mut ctx, &jobs);
        }
        "bsa-audio" => {
            filter.selected = "sound/fx/shot.wav".into();
            let samples = (0..44_100).map(|i| (i as f32 * 0.03).sin() * (1.0 - i as f32 / 44_100.0)).collect();
            audio.player.load_samples(samples, 44_100, "shot.wav", "shot.wav");
            jobs.audio_loaded = Some((archives[0].path.clone(), filter.selected.clone()));
            jobs.audio_result_msg = "Preview ready for shot.wav.".into();
        }
        _ => {}
    }
    let status = StatusLine { result: "Loaded 12,345 file(s) from Fallout4 - Misc.ba2.", ..StatusLine::default() };
    screenshot::render_png(&out, &mut ctx, ((1400.0 * scale) as u32, (800.0 * scale) as u32), 12, theme::tokens().background, |ui| {
        let archive = archives.get(active);
        ui.window("Archives##bsa_viewer").position([0.0, 0.0], Condition::Always).size([300.0 * scale, 800.0 * scale], Condition::Always).build(|| {
            panel_archives::draw(ui, &archives, Some(active), (fixture == "bsa-archives").then_some("Opening Fallout4 - Meshes.ba2"));
        });
        if fixture == "bsa-archives" {
            return;
        }
        ui.window("Files##bsa_viewer").position([300.0 * scale, 0.0], Condition::Always).size([700.0 * scale, 800.0 * scale], Condition::Always).build(|| {
            let selected = filter.selected.clone();
            panel_files::draw(ui, archive, &mut filter, status, |ui| {
                panel_preview::draw_audio_section(ui, archive, &selected, &jobs, &mut audio);
            });
        });
        ui.window("Preview##bsa_viewer").position([1000.0 * scale, 0.0], Condition::Always).size([400.0 * scale, 800.0 * scale], Condition::Always).build(|| {
            panel_preview::draw(ui, archive, &filter.selected, &jobs, &texture);
        });
    })
}
