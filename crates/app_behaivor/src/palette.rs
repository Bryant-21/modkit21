use ui_kit::dear_app::imgui::Ui;

use crate::canvas::DRAG_PAYLOAD;
use crate::node_types::{self, CATEGORY_ORDER, category_label};

#[derive(Default)]
pub struct NodePalette {
    pub filter: String,
    /// The type being dragged to the canvas; it stays set until the next drag starts.
    pub dragged_type: Option<i64>,
}

/// `(category label, [(type_id, class_name)])` for the categories with a match, entries sorted by name.
pub fn visible_types(filter: &str) -> Vec<(&'static str, Vec<(i64, &'static str)>)> {
    let filter = filter.to_lowercase();
    CATEGORY_ORDER
        .iter()
        .filter_map(|cat| {
            let mut members: Vec<(i64, &'static str)> = node_types::all()
                .iter()
                .filter(|t| !t.metadata_only && t.category == *cat)
                .filter(|t| filter.is_empty() || t.class_name.to_lowercase().contains(&filter))
                .map(|t| (t.type_id, t.class_name.as_str()))
                .collect();
            members.sort_by_key(|m| m.1);
            (!members.is_empty()).then(|| (category_label(cat), members))
        })
        .collect()
}

impl NodePalette {
    /// Draws the palette; returns the type clicked this frame.
    pub fn draw(&mut self, ui: &Ui) -> Option<i64> {
        let mut clicked = None;
        ui.input_text("##palette_filter", &mut self.filter).hint("Search nodes...").build();
        ui.separator();
        let filtering = !self.filter.is_empty();
        for (label, members) in visible_types(&self.filter) {
            let Some(_node) = ui.tree_node_config(label).default_open(filtering).push() else { continue };
            for (type_id, class_name) in members {
                if ui.selectable(format!("  {class_name}##pal_{type_id}")) {
                    clicked = Some(type_id);
                }
                if let Some(_source) = ui.drag_drop_source_config(DRAG_PAYLOAD).begin() {
                    self.dragged_type = Some(type_id);
                    ui.text(format!("  {class_name}"));
                }
            }
        }
        clicked
    }
}
