use std::collections::BTreeMap;
use std::path::PathBuf;

mod support;

use app_behaivor::canvas::{GraphCanvas, compute_tree_layout};
use app_behaivor::graph::GraphModel;
use app_behaivor::palette::{NodePalette, visible_types};
use ui_kit::dear_app::imgui::Context;

#[test]
fn tree_layout_matches_the_baseline() {
    let Some(golden_dir) = support::golden_dir() else { return };
    let goldens: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(golden_dir.join("layout.json")).unwrap()).unwrap();
    for name in ["imported", "built"] {
        let mut g = GraphModel::default();
        g.load_json(&golden_dir.join(format!("{name}.json"))).unwrap();
        let expected: BTreeMap<i64, [f64; 2]> =
            goldens[name].as_object().unwrap().iter().map(|(k, v)| (k.parse().unwrap(), serde_json::from_value(v.clone()).unwrap())).collect();
        assert_eq!(compute_tree_layout(&g.nodes, &g.connections), expected, "{name}");
    }
}

#[test]
fn palette_groups_by_category_and_filters_by_name() {
    let all = visible_types("");
    assert_eq!(all.iter().map(|(_, m)| m.len()).sum::<usize>(), app_behaivor::node_types::all().iter().filter(|t| !t.metadata_only).count());
    assert_eq!(all[0].0, "Root / Misc");
    let clips = visible_types("CLIPGEN");
    assert_eq!(clips.len(), 1);
    assert!(clips[0].1.iter().any(|(id, name)| (*id, *name) == (25, "hkbClipGenerator")));
    assert!(visible_types("no such node").is_empty());
}

#[test]
fn headless_frames_lay_out_create_and_select() {
    let mut context = Context::create();
    context.set_ini_filename(None::<PathBuf>).unwrap();
    let mut canvas = GraphCanvas::default();
    canvas.attach(toolkit_shell::addons::node_editor_context(&context, None, "behaivor").unwrap());
    context.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    context.io_mut().set_display_size([1600.0, 1000.0]);
    context.io_mut().set_delta_time(1.0 / 60.0);
    let mut model = GraphModel::default();
    model.create_initial_nodes();
    let mut palette = NodePalette::default();
    for frame in 0..6 {
        if frame == 2 {
            canvas.request_create_node(25);
        }
        let ui = context.frame();
        ui.window("Palette").build(|| {
            palette.draw(ui);
        });
        ui.window("Canvas").size([1000.0, 800.0], ui_kit::dear_app::imgui::Condition::Always).build(|| {
            canvas.render(ui, &mut model, palette.dragged_type);
        });
        let _ = context.render_legacy();
    }
    assert_eq!(model.nodes.len(), 4);
    assert!(model.nodes.contains_key(&93));
    let runs = canvas.layout_runs();
    canvas.navigate_to_content();
    let ui = context.frame();
    ui.window("Canvas").size([1000.0, 800.0], ui_kit::dear_app::imgui::Condition::Always).build(|| {
        canvas.render(ui, &mut model, None);
    });
    let _ = context.render_legacy();
    assert_eq!(canvas.layout_runs(), runs, "Fit All Nodes must not re-run the auto-layout");
    assert!(canvas.has_editor() && canvas.selected_node_id.is_none());
}
