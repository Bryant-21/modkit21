//! `cargo run -p app_previs --example previs_demo -- --screenshot <png> --fixture <name>`
//! Fixtures: `previs-idle`, `previs-plugin`, `previs-modbox`, `previs-report`, `previs-building`.

use std::path::{Path, PathBuf};

use app_previs::app::PrevisApp;
use app_previs::state::BuildSummary;
use app_previs::{panel_details, panel_findings, panel_source};
use previs_native::detect::{Action, CellReport, CheckReport, CheckSummary, ClusterReport, Finding};
use ui_kit::dear_app::imgui::{Condition, Context};
use ui_kit::{fonts, screenshot, theme};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn finding(action: Action, code: &'static str, message: &str, blamed: &str) -> Finding {
    Finding { action, code, message: message.into(), blamed: Some(blamed.into()), record: Some("0012AB:MyMod.esp".into()) }
}

fn report() -> CheckReport {
    let cell = |key: &str, eid: Option<&str>, grid: Option<(i32, i32)>, action: Option<Action>, findings: Vec<Finding>| CellReport {
        form_key: key.into(),
        editor_id: eid.map(Into::into),
        world: grid.map(|_| "Commonwealth".into()),
        grid,
        interior: grid.is_none(),
        winning_plugin: "MyMod.esp".into(),
        overridden_by_mod: true,
        cluster: grid.map(|_| "00D0A1:Fallout4.esm".into()).or(Some(key.into())),
        action,
        findings,
    };
    CheckReport {
        summary: CheckSummary {
            plugins: 212,
            cells: 14_872,
            skipped_esl_origin: 3,
            overridden_by_mod: 1_204,
            actions: vec![(Action::RebuildPrecombines, 2), (Action::Warn, 1)],
            clusters_to_rebuild: 2,
            loose_previsbines: true,
            seconds: 12.4,
        },
        cells: vec![
            cell("00D0A3:Fallout4.esm", None, Some((3, -2)), Some(Action::RebuildPrecombines),
                 vec![finding(Action::RebuildPrecombines, "reference_moved", "A precombined reference was moved.", "MyMod.esp")]),
            cell("0001F669:Fallout4.esm", Some("DinerInterior"), None, Some(Action::Warn),
                 vec![finding(Action::Warn, "previs_disabled", "Previs is disabled in this cell.", "Other.esp")]),
            cell("00D0A4:Fallout4.esm", None, Some((4, -2)), None, vec![]),
        ],
        clusters: vec![ClusterReport {
            form_key: "00D0A1:Fallout4.esm".into(),
            world: Some("Commonwealth".into()),
            grid: Some((3, -3)),
            members: vec!["00D0A3:Fallout4.esm".into(), "00D0A4:Fallout4.esm".into()],
            previs_owner: Some("Fallout4.esm".into()),
            action: Some(Action::RebuildPrevis),
            findings: vec![finding(Action::RebuildPrevis, "member_rebuilt", "A member cell gets new precombines.", "MyMod.esp")],
        }],
    }
}

fn fixture_app(fixture: &str) -> PrevisApp {
    let mut app = PrevisApp::new(None, Path::new("DBDIR"));
    let s = &mut app.state;
    match fixture {
        "previs-plugin" => {
            s.source_kind = "plugin".into();
            s.plugin_path = "C:/Games/Fallout 4/Data/MyMod.esp".into();
            s.against = vec!["C:/Games/Fallout 4/Data/PPF.esm".into()];
            s.unprecombined_enabled = true;
        }
        "previs-modbox" => {
            s.source_kind = "modbox".into();
            s.modbox_profiles = vec![("p1".into(), "Default".into()), ("p2".into(), "Survival".into())];
            s.modbox_profile_id = "p1".into();
        }
        "previs-report" | "previs-building" => {
            s.mo2_profile_dir = "C:/MO2/profiles/Default".into();
            s.report = Some(report());
            s.load_order_label = "MO2 MO2 / Default".into();
            s.plugins = vec!["Fallout4.esm".into(), "DLCRobot.esm".into(), "MyMod.esp".into()];
            s.selected_cell = "00D0A3:Fallout4.esm".into();
            s.selected_cluster = "00D0A1:Fallout4.esm".into();
            s.output_dir = "C:/Mods/Previs Patch".into();
            if fixture == "previs-building" {
                s.running = true;
                s.progress_msg = "building patch".into();
                s.progress_frac = 0.4;
                s.build_log = vec!["seeding 3 cells".into(), "precombining 1 cell".into()];
            } else {
                s.progress_msg = "done".into();
                s.progress_frac = 1.0;
                s.build_result = Some(BuildSummary {
                    patch: "C:/Mods/Previs Patch/ModBox21 Previs Repair.esp".into(),
                    cells: vec!["00D0A3:Fallout4.esm".into()],
                    unchanged: vec!["0001F669:Fallout4.esm".into()],
                    after: Some(CheckSummary::default()),
                    ..BuildSummary::default()
                });
            }
        }
        _ => s.mo2_profile_dir = "C:/MO2/profiles/Default".into(),
    }
    app
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(arg("--screenshot").expect("--screenshot <png>"));
    let fixture = arg("--fixture").unwrap_or_else(|| "previs-idle".into());
    let scale: f32 = std::env::args().skip_while(|a| a != "--scale").nth(1).map_or(1.0, |s| s.parse().expect("--scale <f32>"));
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>)?;
    fonts::install(&mut ctx);
    theme::apply(ctx.style_mut(), &theme::get_theme("fo4"), &theme::ColorOverrides::new(), scale);
    ctx.style_mut().set_font_scale_main(scale);
    let mut app = fixture_app(&fixture);
    screenshot::render_png(&out, &mut ctx, ((1400.0 * scale) as u32, (800.0 * scale) as u32), 12, theme::tokens().background, |ui| {
        let at = |x: f32, w: f32| ([x * scale, 0.0], [w * scale, 800.0 * scale]);
        let (pos, size) = at(0.0, 400.0);
        ui.window("Load Order##previs").position(pos, Condition::Always).size(size, Condition::Always).build(|| panel_source::draw(ui, &mut app));
        let (pos, size) = at(400.0, 650.0);
        ui.window("Findings##previs").position(pos, Condition::Always).size(size, Condition::Always).build(|| panel_findings::draw(ui, &mut app));
        let (pos, size) = at(1050.0, 350.0);
        ui.window("Details##previs").position(pos, Condition::Always).size(size, Condition::Always).build(|| panel_details::draw(ui, &mut app));
    })
}
