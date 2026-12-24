//! Generate Collision modal, opened from the scene tree
//! context menu ([`super::EditorAction::OpenCollisionDialog`]) and the Tools menu.

use dear_app::imgui::{NumericFormat, StyleColor, Ui, WindowFlags};
use nif_core::operations::access::string_field;
use nif_core::operations::collision::{CollisionParams, ShapeType, generate_collision};
use nif_core::operations::collision_materials::{CollisionMaterial, MaterialOption, default_collision_material, get_collision_material_options};
use ui_kit::widgets::{scaled, semantic_color};

use super::PanelCtx;

pub const SHAPES: [(&str, &str); 10] = [
    ("Convex Hull", "convex_hull"),
    ("Auto Convex Hull", "convex_fit"),
    ("Box", "box"),
    ("Capsule", "capsule"),
    ("Cylinder", "cylinder"),
    ("Sphere", "sphere"),
    ("Auto Best-Fit", "auto"),
    ("Compound (List)", "list"),
    ("MOPP", "mopp"),
    ("Compressed Mesh", "compressed_mesh"),
];
pub const LAYERS: [&str; 6] = ["STATIC", "ANIMSTATIC", "CLUTTER", "WEAPON", "PROJECTILE", "TERRAIN"];
const FALLBACK_MATERIAL: (&str, i64) = ("Generic", 186875565);
const POPUP_TITLE: &str = "Generate Collision";

pub struct CollisionDialog {
    open: bool,
    pending_open: bool,
    pub target_node: usize,
    pub source_blocks: Option<Vec<usize>>,
    pub shape_type: usize,
    pub layer: usize,
    pub material: usize,
    material_options: Vec<(String, i64)>,
    pub mass: f32,
    pub friction: f32,
    pub restitution: f32,
    pub radius: f32,
    pub replace: bool,
    pub include_child_nodes: bool,
    pub log: String,
    pub log_is_error: bool,
}

impl Default for CollisionDialog {
    fn default() -> Self {
        Self {
            open: false,
            pending_open: false,
            target_node: 0,
            source_blocks: None,
            shape_type: 1,
            layer: 0,
            material: 0,
            material_options: Vec::new(),
            mass: 0.0,
            friction: 0.5,
            restitution: 0.4,
            radius: 0.05,
            replace: true,
            include_child_nodes: true,
            log: String::new(),
            log_is_error: false,
        }
    }
}

fn block_label(ctx: &PanelCtx, nif_id: &str, id: usize) -> String {
    match ctx.nif(nif_id).map(|n| n.get_block(id)) {
        None => format!("Block #{id}"),
        Some(None) => format!("Block #{id} (missing)"),
        Some(Some(b)) => {
            let name = string_field(b, "Name");
            if name.is_empty() { format!("[{id}] {}", b.type_name) } else { format!("[{id}] {} \"{name}\"", b.type_name) }
        }
    }
}

impl CollisionDialog {
    /// Opens on the next draw, with the form reset (shape and layer are kept).
    pub fn open(&mut self, node: usize, sources: Option<Vec<usize>>) {
        *self = Self {
            target_node: node,
            source_blocks: sources.filter(|s| !s.is_empty()),
            shape_type: self.shape_type,
            layer: self.layer,
            pending_open: true,
            ..Self::default()
        };
    }

    fn material_options(&mut self, ctx: &PanelCtx, nif_id: &str) -> &[(String, i64)] {
        if self.material_options.is_empty() {
            let profile = ctx.registry.get_session(nif_id).and_then(|s| s.game_profile);
            let options: Vec<MaterialOption> = get_collision_material_options(profile);
            self.material_options = options.into_iter().map(|o| (o.label, o.value)).collect();
            if self.material_options.is_empty() {
                self.material_options.push((FALLBACK_MATERIAL.0.into(), FALLBACK_MATERIAL.1));
            }
            let default = default_collision_material(profile);
            self.material = self.material_options.iter().position(|o| o.1 == default).unwrap_or(0);
        }
        &self.material_options
    }

    pub fn apply(&mut self, ctx: &mut PanelCtx, nif_id: &str) -> bool {
        if ctx.nif(nif_id).is_none() {
            (self.log, self.log_is_error) = ("No NIF loaded".into(), true);
            return false;
        }
        let Some(profile) = ctx.registry.get_session(nif_id).and_then(|s| s.game_profile) else {
            (self.log, self.log_is_error) = ("Error: no game profile resolved for collision generation".into(), true);
            return false;
        };
        self.material_options(ctx, nif_id);
        let material = self.material_options[self.material.min(self.material_options.len() - 1)].1;
        let params = CollisionParams {
            shape_type: SHAPES[self.shape_type].1.parse().unwrap_or(ShapeType::ConvexHull),
            source_block_ids: self.source_blocks.clone(),
            layer: LAYERS[self.layer],
            material: Some(CollisionMaterial::Crc(material)),
            mass: f64::from(self.mass),
            friction: f64::from(self.friction),
            restitution: f64::from(self.restitution),
            radius: f64::from(self.radius),
            replace: self.replace,
            profile: Some(profile),
            include_child_nodes: self.include_child_nodes,
            hull_mass: false,
        };
        let node = self.target_node;
        let r = ctx.run_snapshot(nif_id, "Generate collision", |nif| generate_collision(nif, node, &params), |r| r.success).expect("NIF checked above");
        if r.success {
            self.log = if r.description.is_empty() { "Collision generated.".into() } else { r.description };
        } else {
            self.log = if r.description.is_empty() { "Generate collision failed".into() } else { format!("Error: {}", r.description) };
            for w in &r.warnings {
                self.log.push_str(&format!("\nWarning: {w}"));
            }
        }
        self.log_is_error = !r.success;
        r.success
    }

    /// `show_collision` is the viewport's collision overlay toggle; a successful generate turns it on.
    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx, show_collision: &mut bool) {
        if self.pending_open {
            ui.open_popup(POPUP_TITLE);
            (self.pending_open, self.open) = (false, true);
        }
        if !self.open {
            return;
        }
        let nif_id = ctx.registry.active_id.clone();
        let mut keep_open = true;
        let Some(popup) = ui.begin_modal_popup_config(POPUP_TITLE).opened(&mut keep_open).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
            self.open = false;
            return;
        };
        self.draw_form(ui, ctx, &nif_id, show_collision);
        drop(popup);
        self.open &= keep_open;
    }

    fn draw_form(&mut self, ui: &Ui, ctx: &mut PanelCtx, nif_id: &str, show_collision: &mut bool) {
        let nif_id = nif_id.to_owned();
        let accent = semantic_color(ui, "accent");
        ui.text("Target:");
        ui.same_line();
        ui.text_colored(accent, block_label(ctx, &nif_id, self.target_node));
        if let Some(sources) = &self.source_blocks {
            ui.text("Source:");
            ui.same_line();
            ui.text_colored(accent, sources.iter().map(|&s| block_label(ctx, &nif_id, s)).collect::<Vec<_>>().join(", "));
        }
        ui.separator();
        let shapes: Vec<&str> = SHAPES.iter().map(|s| s.0).collect();
        ui.set_next_item_width(scaled(ui, 220.0));
        ui.combo_simple_string("Shape##coll_dlg", &mut self.shape_type, &shapes);
        ui.set_next_item_width(scaled(ui, 220.0));
        ui.combo_simple_string("Layer##coll_dlg", &mut self.layer, &LAYERS);
        let labels: Vec<String> = self.material_options(ctx, &nif_id).iter().map(|o| o.0.clone()).collect();
        self.material = self.material.min(labels.len() - 1);
        ui.set_next_item_width(scaled(ui, 220.0));
        ui.combo_simple_string("Material##coll_dlg", &mut self.material, &labels);
        for (label, value, lo, hi, format) in [
            ("Mass##coll_dlg", &mut self.mass, 0.0, 1000.0, "%.2f"),
            ("Friction##coll_dlg", &mut self.friction, 0.0, 2.0, "%.3f"),
            ("Restitution##coll_dlg", &mut self.restitution, 0.0, 1.0, "%.3f"),
            ("Radius##coll_dlg", &mut self.radius, 0.001, 5.0, "%.3f"),
        ] {
            ui.set_next_item_width(scaled(ui, 220.0));
            ui.slider_config(label, lo, hi).display_format(NumericFormat::<f32>::new(format).expect("valid format")).build(value);
        }
        ui.checkbox("Replace existing collision", &mut self.replace);
        if self.source_blocks.is_none() {
            ui.checkbox("Use child NiNode meshes", &mut self.include_child_nodes);
        }
        if !self.log.is_empty() {
            ui.separator();
            let _c = ui.push_style_color(StyleColor::Text, semantic_color(ui, if self.log_is_error { "error" } else { "success" }));
            ui.text_wrapped(&self.log);
        }
        ui.separator();
        if ui.button_with_size("Generate", [scaled(ui, 120.0), 0.0]) && self.apply(ctx, &nif_id) {
            *show_collision = true;
        }
        ui.same_line();
        if ui.button_with_size("Close", [scaled(ui, 120.0), 0.0]) {
            self.open = false;
            ui.close_current_popup();
        }
    }
}

#[cfg(test)]
mod tests {
    use nif_core::model::{NifFile, NifValue};

    use super::*;
    use crate::panels::test_support::Harness;

    #[test]
    fn apply_needs_a_profile_and_forwards_the_form() {
        let mut nif = NifFile::new("fo4");
        let shape = nif.add_block("BSTriShape", None);
        nif.blocks[0].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        let mut h = Harness::new(nif);
        let mut dialog = CollisionDialog::default();
        dialog.open(0, Some(vec![shape]));
        assert!(!dialog.apply(&mut h.ctx(), "main"));
        assert!(dialog.log_is_error && dialog.log.to_lowercase().contains("game profile"));
        h.registry.get_session_mut("main").unwrap().game_profile = mk_core::game_profiles::get_profile("fo4");
        dialog.apply(&mut h.ctx(), "main");
        assert_eq!(dialog.source_blocks, Some(vec![shape]));
        let default = default_collision_material(mk_core::game_profiles::get_profile("fo4"));
        assert_eq!(dialog.material_options[dialog.material].1, default);
        assert_eq!(h.undo.undo_len(), usize::from(!dialog.log_is_error));
    }
}
