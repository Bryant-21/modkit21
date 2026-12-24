//! `cargo run -p app_papyrus --example papyrus_demo -- --screenshot <png> --fixture <papyrus-editor|papyrus-diagnostics|papyrus-hover|papyrus-pex> [--scale 2]`

use std::path::PathBuf;
use std::time::Duration;

use app_papyrus::lsp_service::{RECOVERY_MAX_ITERATIONS, RECOVERY_TIME_BUDGET, assemble_diagnostics, parse_error_recovery};
use app_papyrus::panel_tree::FileTree;
use app_papyrus::workspace::{DIAGNOSTICS_LABEL, EDITOR_LABEL, FILES_LABEL, PapyrusWorkspace};
use dear_imgui_cte::{Position, Selection};
use toolkit_shell::workspace::{Workspace, text_editor_factory};
use ui_kit::dear_app::imgui::{Condition, Context, WindowFlags};
use ui_kit::{fonts, screenshot, theme};

const QUEST: &str = "Scriptname DemoQuestScript extends Quest\n\n{ Counts activations. }\nInt Property Count Auto ; shown in the CK\n\nEvent OnInit()\n    Int x = (1 + [2])\n    If x > 0\n        Debug.Trace(\"started \\\"\" + Count)\n    EndIf\nEndEvent\n\n;/ Adds amount\n   to Count. /;\nFunction Bump(Int amount)\n    Count += amount\nEndFunction\n";
const BROKEN: &str = "Scriptname DemoBroken extends ObjectReference\n\nEvent OnActivate(ObjectReference akActionRef)\n    @@ not papyrus\n    Debug.Notification(\"hi\")\nEndEvent\n";

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let fixture = arg("--fixture").unwrap_or_else(|| "papyrus-editor".into());
    let scale: f32 = arg("--scale").map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let root = std::env::temp_dir().join("modbox21").join("papyrus_demo");
    let user = root.join("mods/Demo/Scripts/Source/User");
    std::fs::create_dir_all(&user)?;
    std::fs::write(user.join("DemoQuestScript.psc"), QUEST)?;
    std::fs::write(user.join("DemoBroken.psc"), BROKEN)?;

    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    let ui_fonts = fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);

    let mut ws = PapyrusWorkspace::new(root.clone());
    ws.attach_text_editors(text_editor_factory(&ctx));
    let mut tree = FileTree::new(root.clone(), vec![]);
    tree.rescan();
    ws.tree = Some(tree);
    match fixture.as_str() {
        "papyrus-editor" => {
            ws.open_file(&user.join("DemoBroken.psc"))?;
            ws.open_file(&user.join("DemoQuestScript.psc"))?;
            let buf = ws.app.active_mut().unwrap();
            let end = Position::new(1, 0);
            buf.editor.replace_section(Selection::new(end, end), "Import Debug\n")?;
            buf.editor.select_region(Selection::new(Position::new(7, 4), Position::new(7, 21)))?;
            buf.editor.open_find_replace();
        }
        "papyrus-diagnostics" => {
            ws.open_file(&user.join("DemoBroken.psc"))?;
            let buf = ws.app.active_mut().unwrap();
            buf.set_diagnostics(assemble_diagnostics(&buf.text(), None));
            buf.editor.set_cursor(Position::new(3, 6))?;
        }
        "papyrus-hover" => {
            ws.open_file(&user.join("DemoQuestScript.psc"))?;
            let path = ws.app.active().unwrap().path.clone();
            let (_, ast) = parse_error_recovery(QUEST, RECOVERY_MAX_ITERATIONS, RECOVERY_TIME_BUDGET);
            let db = papyrus_core::script_db::ScriptDB::empty();
            let markdown = papyrus_core::lsp::get_hover(QUEST, 14, 9, ast.as_ref(), &db).expect("hover for Bump");
            ws.tabs.hover_cache.insert((path, 14, 9), Some(markdown));
            ws.tabs.hover_delay = Duration::ZERO;
            // Over "Bump" in `Function Bump(Int amount)`.
            ctx.io_mut().add_mouse_pos_event([396.0 * scale, 389.0 * scale]);
        }
        "papyrus-pex" => {
            let parity = std::env::var("MK_PARITY_DIR").expect("MK_PARITY_DIR is not set");
            ws.open_file(&PathBuf::from(parity).join("a1/papyrus/pex/AOAliasBailOutScript.pex"))?;
        }
        other => return Err(format!("unknown fixture {other}").into()),
    }

    let s = |x: f32| x * scale;
    let layout = [
        (FILES_LABEL, [0.0, s(40.0)], [s(260.0), s(660.0)]),
        (EDITOR_LABEL, [s(260.0), s(40.0)], [s(940.0), s(480.0)]),
        (DIAGNOSTICS_LABEL, [s(260.0), s(520.0)], [s(940.0), s(180.0)]),
    ];
    let size = ((1200.0 * scale) as u32, (700.0 * scale) as u32);
    screenshot::render_png(&out, &mut ctx, size, 12, theme::tokens().background, |ui| {
        ui.window("Toolbar##papyrus").position([0.0, 0.0], Condition::Always).size([s(1200.0), s(40.0)], Condition::Always).flags(WindowFlags::NO_DECORATION).build(|| {
            ws.toolbar(ui, ui_fonts.body);
        });
        for (label, pos, size) in layout {
            ui.window(label).position(pos, Condition::Always).size(size, Condition::Always).build(|| {
                ws.draw_window(ui, label).unwrap();
            });
        }
    })?;
    drop(ws);
    Ok(())
}
