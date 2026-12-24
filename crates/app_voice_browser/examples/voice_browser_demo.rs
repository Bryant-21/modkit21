//! `cargo run -p app_voice_browser --example voice_browser_demo -- --screenshot <png> [--scale 2] [--fixture browse|loading|empty]`

use std::path::PathBuf;

use app_voice_browser::panels::{LINES, PREVIEW, VOICES};
use app_voice_browser::state::VoiceBrowser;
use app_voice_browser::workspace::VoiceBrowserWorkspace;
use audio_native::voice_reference::{VoiceLine, VoiceReferenceIndex};
use toolkit_shell::workspace::Workspace;
use ui_kit::audio_player::InlineAudioPlayer;
use ui_kit::dear_app::imgui::{Condition, Context, WindowFlags};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn line(i: usize, voice: &str, text: &str, plugin: &str, available: bool) -> VoiceLine {
    let file = format!("{:08X}_1.fuz", 0x0016_0000 + i);
    VoiceLine {
        game: "fo4".into(),
        plugin: plugin.into(),
        info_form_id: format!("{:08X}", 0x0016_0000 + i),
        response_number: 1,
        response_text: text.into(),
        voice_type: voice.into(),
        archive_path: if available { "C:/Fallout 4/Data/Fallout4 - Voices.ba2".into() } else { String::new() },
        member_path: if available { format!("sound/voice/{}/{}/{file}", plugin.to_lowercase(), voice.to_lowercase()) } else { String::new() },
        response_filename: file,
        ..VoiceLine::default()
    }
}

fn index() -> VoiceReferenceIndex {
    let rows = [
        ("CompanionNickValentine", "The missing person was here. I can smell it.", "Fallout4.esm", true),
        ("CompanionNickValentine", "The case is closed, kid.", "Fallout4.esm", true),
        ("CompanionPiper", "Valentine is waiting outside.", "Fallout4.esm", true),
        ("CompanionPiper", "Publick Occurrences, hot off the press!", "Fallout4.esm", true),
        ("RobotMrHandy", "Mum, the CASE!", "DLCRobot.esm", true),
        ("DLC04GageVoice", "Welcome to Nuka-World, boss.", "DLCNukaWorld.esm", true),
        ("", "", "DLCNukaWorld.esm", false),
        ("MaleEvenToned", "Hey, you look like you could use a drink.", "Fallout4.esm", false),
    ];
    let lines = rows.iter().enumerate().map(|(i, (v, t, p, a))| line(i, v, t, p, *a)).collect();
    VoiceReferenceIndex { game: "fo4".into(), language: "English".into(), lines, ..VoiceReferenceIndex::default() }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let scale: f32 = arg("--scale").map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let fixture = arg("--fixture").unwrap_or_else(|| "browse".into());
    let mut browser = VoiceBrowser::new(PathBuf::from("DB"), InlineAudioPlayer::default());
    match fixture.as_str() {
        "loading" => {
            browser.busy = true;
            browser.job_label = "Loading voice reference...".into();
        }
        "empty" => browser.maybe_start_cached_index_load(),
        _ => {
            browser.set_index(index());
            browser.selected_group = "CompanionNickValentine".into();
            browser.dirty_filter = true;
            browser.ensure_filtered();
            browser.selected_line_idx = Some(0);
        }
    }
    let mut ws = VoiceBrowserWorkspace { browser };

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    let (w, h) = (1400.0 * scale, 760.0 * scale);
    let (left, right) = (330.0 * scale, 360.0 * scale);
    let layout = [(VOICES, 0.0, left), (LINES, left, w - left - right), (PREVIEW, w - right, right)];
    screenshot::render_png(&out, &mut ctx, (w as u32, h as u32), 8, theme::tokens().background, |ui| {
        for (label, x, width) in layout {
            let flags: WindowFlags = ws.window_flags(label);
            ui.window(label).position([x, 0.0], Condition::Always).size([width, h], Condition::Always).flags(flags).build(|| {
                let _ = ws.draw_window(ui, label);
            });
        }
    })?;
    println!("{}", out.display());
    Ok(())
}
