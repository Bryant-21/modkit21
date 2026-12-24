//! `cargo run -p app_voice_changer --example voice_changer_demo -- --screenshot <png> --fixture <voice-recorder|voice-filters|voice-bulk> [--scale 2]`

use std::path::PathBuf;

use app_voice_changer::audio_io::FakeBackend;
use app_voice_changer::workspace::{BULK_LABEL, FILTERS_LABEL, PRESETS_LABEL, RECORDER_LABEL, RECORDINGS_LABEL, VoiceChangerWorkspace};
use dear_implot::PlotContext;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

type Layout = Vec<(&'static str, [f32; 2], [f32; 2])>;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let fixture = arg("--fixture").unwrap_or_else(|| "voice-recorder".into());
    let scale: f32 = arg("--scale").and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let root = std::env::temp_dir().join("modbox21").join("voice_changer_demo");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let tone: Vec<f32> = (0..88_200).map(|i| (i as f32 * 0.03).sin() * (0.3 + 0.6 * (i as f32 / 20_000.0).sin().abs())).collect();
    let backend = FakeBackend { recorded: tone.clone(), capture_rate: 44_100, ..Default::default() };
    let mut ws = VoiceChangerWorkspace::new(Box::new(backend), &root);

    let layout: Layout = match fixture.as_str() {
        "voice-recorder" => {
            let wav = root.join("line.wav");
            app_voice_changer::wav_io::write_pcm16(&wav, &tone, 44_100)?;
            ws.app.add_preset("protectron");
            ws.recorder.load_audio(&mut ws.app, &wav);
            ws.recorder.start_apply(&mut ws.app);
            for _ in 0..500 {
                if ws.recorder.poll_worker(&mut ws.app, &FakeBackend::default()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            ws.recordings.refresh();
            vec![(PRESETS_LABEL, [0.0, 0.0], [260.0, 520.0]), (RECORDER_LABEL, [260.0, 0.0], [760.0, 520.0]), (RECORDINGS_LABEL, [1020.0, 0.0], [300.0, 520.0])]
        }
        "voice-filters" => {
            ws.app.add_preset("vintage");
            ws.app.preview_preset("mr_handy");
            let mut expanded = serde_json::Map::new();
            for key in ["grp_Vintage", "card_5"] {
                expanded.insert(key.into(), true.into());
            }
            ws.filters.restore(&expanded);
            vec![(PRESETS_LABEL, [0.0, 0.0], [300.0, 760.0]), (FILTERS_LABEL, [300.0, 0.0], [1020.0, 760.0])]
        }
        "voice-bulk" => {
            let input = root.join("lines");
            std::fs::create_dir_all(&input)?;
            for name in ["a_line.wav", "b_line.wav"] {
                app_voice_changer::wav_io::write_pcm16(&input.join(name), &tone, 44_100)?;
            }
            std::fs::write(input.join("c_line.fuz"), b"x")?;
            ws.app.add_preset("walkie_talkie");
            ws.app.add_preset("dalek");
            ws.bulk.restore(&mut ws.app, &input.to_string_lossy(), &input.join("processed").to_string_lossy());
            vec![(BULK_LABEL, [0.0, 0.0], [900.0, 460.0])]
        }
        other => return Err(format!("unknown fixture {other}").into()),
    };
    let (w, h) = layout.iter().fold((0.0f32, 0.0f32), |(w, h), (_, p, s)| (w.max(p[0] + s[0]), h.max(p[1] + s[1])));

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    let _fonts = fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_dpi(scale);
    ws.attach_plot_context(PlotContext::try_create(&ctx)?);
    let size = ((w * scale) as u32, (h * scale) as u32);
    screenshot::render_png(&out, &mut ctx, size, 12, theme::tokens().background, |ui| {
        ws.draw(ui).unwrap();
        for (label, pos, sz) in &layout {
            ui.window(*label).position([pos[0] * scale, pos[1] * scale], Condition::Always).size([sz[0] * scale, sz[1] * scale], Condition::Always).build(|| {
                ws.draw_window(ui, label).unwrap();
            });
        }
    })
}
