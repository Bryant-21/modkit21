//! `cargo run -p app_tools --example tools_demo -- --screenshot <png> --fixture <group>`

use std::path::PathBuf;

use app_texture_tools::{bulk_copier::BulkCopier, texture_upgrader::TextureUpgraderTool, v22_upgrader::V22Upgrader};
use app_tools::workspaces::WORKSPACES;
use app_tools::{assets, audio, dds, havok, image_tools, nif_tools, nif_validator, playstation, subgraph, verified_creations, worldspace_export};
use serde_json::json;
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn group(name: &str) -> Vec<(&'static str, Box<dyn ToolWindow>)> {
    match name {
        "textures" => vec![
            ("dds_inspector", Box::new(dds::DdsInspectorTool::default())),
            ("dds_png", Box::new(dds::DdsPngExporterTool::default())),
            ("dds_resizer", Box::new(dds::DdsResizerTool::default())),
            ("color_report", Box::new(image_tools::ColorReportTool::default())),
            ("image_utils", Box::new(image_tools::ImageUtilsTool::default())),
            ("img_upscaler", Box::new(image_tools::ImageUpscalerTool::default())),
            ("mat_copier", Box::new(BulkCopier::new(&json!({})))),
            ("mat_v22_upgrader", Box::new(V22Upgrader::new(&json!({})))),
            ("texture_upgrader", Box::new(TextureUpgraderTool::new(None))),
            ("img_quantizer", Box::new(image_tools::ImageQuantizerTool::default())),
        ],
        "textures-wide" => vec![
            ("mat_v22_upgrader", Box::new(V22Upgrader::new(&json!({})))),
            ("texture_upgrader", Box::new(TextureUpgraderTool::new(None))),
        ],
        "audio" => vec![
            ("audio_extractor", Box::new(audio::AudioExtractorTool::default())),
            ("gun_fire", Box::new(audio::GunFireTool::default())),
            ("laser_beam", Box::new(audio::LaserBeamTool::default())),
        ],
        "havok" => vec![
            ("annotation_extract", Box::new(havok::AnnotationExtractorTool::default())),
            ("hkx_packer", Box::new(havok::HkxPackerTool::default())),
            ("hkx_viewer", Box::new(havok::HkxViewerTool::default())),
            ("hkx_converter", Box::new(havok::HavokConverterTool::default())),
            ("subgraph_maker", Box::new(subgraph::SubGraphMakerTool::default())),
        ],
        "nif" => vec![
            ("nif_validation_report", Box::new(nif_validator::tool::NifValidatorTool::default())),
            ("nif_collision", Box::new(nif_tools::CollisionGeneratorTool::default())),
            ("nif_fbx", Box::new(nif_tools::NifToFbxTool::default())),
        ],
        "assets" => vec![
            ("bsa_extractor", Box::new(assets::BsaExtractorTool::default())),
            ("mass_bsa", Box::new(assets::MassBsaTool::default())),
            ("archlist_creator", Box::new(assets::ArchlistCreatorTool::default())),
            ("folder_renamer", Box::new(assets::FolderRenamerTool::default())),
            ("modlist_merger", Box::new(assets::ModlistMergerTool::default())),
            ("verified_creations", Box::new(verified_creations::VerifiedCreationsTool::default())),
        ],
        "export" => vec![
            ("worldspace_export", Box::new(worldspace_export::WorldspaceExportTool::default())),
            ("playstation_converter", Box::new(playstation::PlayStationConverterTool::default())),
        ],
        other => panic!("unknown fixture `{other}`"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let fixture = arg("--fixture").unwrap_or_else(|| "textures".into());
    let mut tools = group(&fixture);
    let scale: f32 = std::env::args().skip_while(|a| a != "--scale").nth(1).map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    let (width, height) = ((1800.0 * scale) as u32, (1000.0 * scale) as u32);
    let columns = tools.len().min(if tools.len() > 6 { 5 } else { 3 });
    let rows = tools.len().div_ceil(columns);
    let cell = [width as f32 / columns as f32, height as f32 / rows as f32];
    screenshot::render_png(&out, &mut ctx, (width, height), 12, theme::tokens().background, |ui| {
        for (i, (ws_id, tool)) in tools.iter_mut().enumerate() {
            let name = WORKSPACES.iter().find(|w| w.0 == *ws_id).map_or(*ws_id, |w| w.1);
            let pos = [(i % columns) as f32 * cell[0], (i / columns) as f32 * cell[1]];
            ui.window(format!("{name}##{ws_id}")).position(pos, Condition::Always).size(cell, Condition::Always).build(|| {
                tool.draw_content(ui);
                tool.draw_footer(ui);
            });
        }
    })
}
