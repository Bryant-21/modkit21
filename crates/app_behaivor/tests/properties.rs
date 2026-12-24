//! The properties panel draws every node type headlessly without editing the graph.

use std::path::PathBuf;

mod support;

use app_behaivor::graph::GraphModel;
use app_behaivor::properties::PropertyEditor;
use ui_kit::dear_app::imgui::Context;

#[test]
fn every_node_type_draws_without_changing_the_graph() {
    let Some(golden_dir) = support::golden_dir() else { return };
    let mut model = GraphModel::default();
    model.load_json(&golden_dir.join("built.json")).unwrap();
    let before = model.to_json_string();
    let mut context = Context::create();
    context.set_ini_filename(None::<PathBuf>).unwrap();
    context.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    context.io_mut().set_display_size([1600.0, 1000.0]);
    context.io_mut().set_delta_time(1.0 / 60.0);
    let mut editor = PropertyEditor::default();
    let ids: Vec<Option<i64>> = std::iter::once(None).chain(model.nodes.keys().copied().map(Some)).collect();
    for id in ids {
        editor.selected_node_id = id;
        let ui = context.frame();
        ui.window("Properties##behavior").build(|| editor.draw(ui, &mut model));
        let _ = context.render_legacy();
    }
    // Showing a BSAssignVariablesModifier pads its fixed arrays to 20 and 4 entries.
    let assign = &model.nodes[&102];
    assert_eq!(assign["floatVariable"].as_array().unwrap().len(), 20);
    assert_eq!(assign["intValue"], serde_json::json!([3, 0, 0, 0]));
    let mut expected = GraphModel::default();
    expected.load_json_str(&before).unwrap();
    for (k, v) in [("floatVariable", assign["floatVariable"].clone()), ("intValue", assign["intValue"].clone())] {
        expected.set_node_property(102, k, v);
    }
    assert_eq!(model.to_json_string(), expected.to_json_string());
}
