use std::collections::BTreeSet;

use dear_app::imgui::Ui;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::{array, field, ref_id, string_field, structure, vec3, vec3_value};
use nif_core::schema::SCHEMA;
use ui_kit::widgets::scaled;

use super::{EditorAction, PanelCtx};

/// Every block referenced as a bone by a BSSkin::Instance or NiSkinInstance, sorted.
pub fn scan_bones(nif: &NifFile) -> Vec<usize> {
    let bones: BTreeSet<usize> = nif
        .blocks
        .iter()
        .filter(|b| matches!(b.type_name.as_str(), "BSSkin::Instance" | "NiSkinInstance"))
        .flat_map(|b| array(b.get_field("Bones")).iter().filter_map(|r| usize::try_from(ref_id(r)).ok()))
        .collect();
    bones.into_iter().collect()
}

/// Bounding sphere (vertex mean, farthest vertex) of every skinned shape; returns how many changed.
///
/// Writes the shape's `Bounding Sphere`; the writer never reads top-level `Center`/`Radius`.
pub fn fix_skinned_bounds(nif: &mut NifFile) -> usize {
    let mut count = 0;
    for block in nif.blocks.iter_mut().filter(|b| SCHEMA.is_subtype_of(&b.type_name, "BSTriShape")) {
        if block.get_field("Skin").is_none_or(|s| ref_id(s) < 0) {
            continue;
        }
        let points: Vec<[f64; 3]> =
            array(block.get_field("Vertex Data")).iter().map(|v| field(v, "Vertex").and_then(vec3).unwrap_or([0.0; 3])).collect();
        if points.is_empty() {
            continue;
        }
        let n = points.len() as f64;
        let center = [0, 1, 2].map(|i| points.iter().map(|p| p[i]).sum::<f64>() / n);
        let radius = points.iter().map(|p| (0..3).map(|i| (p[i] - center[i]).powi(2)).sum::<f64>().sqrt()).fold(0.0, f64::max);
        block.set_field("Bounding Sphere", structure([("Center", vec3_value(center)), ("Radius", NifValue::Float(radius))]));
        count += 1;
    }
    count
}

#[derive(Default)]
pub struct SkeletonOpsPanel {
    pub bone_ids: Vec<usize>,
    /// Bone line overlay toggle, read by the viewport.
    pub bones_visible: bool,
}

impl SkeletonOpsPanel {
    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        let nif_id = ctx.registry.active_id.clone();
        let Some(nif) = ctx.nif(&nif_id) else {
            ui.text_disabled("No NIF loaded");
            return;
        };
        if ui.button_with_size("Scan Bones", [scaled(ui, 150.0), 0.0]) {
            self.bone_ids = scan_bones(nif);
        }
        ui.same_line();
        ui.text(format!("{} bone(s)", self.bone_ids.len()));
        ui.separator();
        if ui.checkbox("Show Bone Lines", &mut self.bones_visible) && self.bones_visible && self.bone_ids.is_empty() {
            self.bone_ids = scan_bones(nif);
        }
        ui.separator();
        if !self.bone_ids.is_empty() {
            ui.text("Bones:");
            let mut picked = None;
            ui.child_window("bone_list").size([0.0, scaled(ui, 150.0)]).border(true).build(ui, || {
                for &id in &self.bone_ids {
                    let Some(block) = nif.get_block(id) else { continue };
                    if ui.selectable_config(format!("[{id}] {}", string_field(block, "Name"))).build() {
                        picked = Some(id);
                    }
                }
            });
            if let Some(id) = picked {
                ctx.actions.push(EditorAction::Select { nif_id: nif_id.clone(), block_id: id as i64 });
            }
        }
        ui.separator();
        ui.text("Operations");
        if ui.button_with_size("Fix Bone Bounds", [scaled(ui, 150.0), 0.0])
            && let Some(n) = ctx.run_snapshot(&nif_id, "Fix bone bounds", fix_skinned_bounds, |n| *n > 0)
        {
            ctx.actions.push(EditorAction::Status(format!("Fixed bounds on {n} skinned shape(s)")));
        }
    }
}

#[cfg(test)]
mod tests {
    use nif_core::operations::access::num;

    use super::*;

    #[test]
    fn scans_bones_and_fixes_skinned_bounds() {
        let mut nif = NifFile::new("fo4");
        let bone = nif.add_block("NiNode", None);
        let skin = nif.add_block("BSSkin::Instance", None);
        nif.blocks[skin].set_field("Bones", NifValue::Array(vec![NifValue::Ref(bone as i32), NifValue::Ref(-1)]));
        let shape = nif.add_block("BSTriShape", None);
        nif.blocks[shape].set_field("Skin", NifValue::Ref(skin as i32));
        let vert = |x: f64| structure([("Vertex", vec3_value([x, 0.0, 0.0]))]);
        nif.blocks[shape].set_field("Vertex Data", NifValue::Array(vec![vert(0.0), vert(4.0)]));
        let unskinned = nif.add_block("BSTriShape", None);
        nif.blocks[unskinned].set_field("Vertex Data", NifValue::Array(vec![vert(1.0)]));
        assert_eq!(scan_bones(&nif), [bone]);
        assert_eq!(fix_skinned_bounds(&mut nif), 1);
        let sphere = nif.blocks[shape].get_field("Bounding Sphere").unwrap();
        assert_eq!(field(sphere, "Radius").and_then(num), Some(2.0));
        assert_eq!(field(sphere, "Center").and_then(vec3), Some([2.0, 0.0, 0.0]));
    }
}
