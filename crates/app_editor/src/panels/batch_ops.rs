//! Batch Operations panel: one-click whole-NIF spells. Each spell is one undo step and asks for a scene rebuild.

use std::collections::{BTreeMap, HashMap, HashSet};

use dear_app::imgui::Ui;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::OperationResult;
use nif_core::operations::access::{array, field, field_mut, num, ref_id, string_field, triangle, triangle_value};
use nif_core::operations::collision::{CollisionParams, ShapeType, generate_collision, remove_collision};
use nif_core::operations::{mesh, normals, sanitize};
use nif_core::schema::SCHEMA;
use ui_kit::widgets::scaled;

use super::PanelCtx;

pub const COLLISION_SHAPES: [(&str, &str); 10] = [
    ("Convex Hull", "convex_hull"),
    ("Auto Convex Hull", "convex_fit"),
    ("Box", "box"),
    ("Sphere", "sphere"),
    ("Capsule", "capsule"),
    ("Cylinder", "cylinder"),
    ("Auto Best-Fit", "auto"),
    ("Compound (List)", "list"),
    ("Auto Compressed Mesh", "auto_compressed_mesh"),
    ("Compressed Mesh", "compressed_mesh"),
];
pub const COLLISION_LAYERS: [&str; 6] = ["STATIC", "ANIMSTATIC", "CLUTTER", "WEAPON", "PROJECTILE", "TERRAIN"];
const LOG_LIMIT: usize = 30;
const DOUBLE_SIDED: i64 = 1 << 4;

fn shapes(nif: &NifFile) -> Vec<usize> {
    nif.find_blocks("BSTriShape")
}

fn result(changed: Vec<usize>, message: String) -> OperationResult {
    OperationResult::ok(message, changed)
}

pub fn find_unreferenced_blocks(nif: &NifFile) -> Vec<usize> {
    let referenced: HashSet<i32> = nif.blocks.iter().flat_map(|b| b.get_refs(&SCHEMA)).collect();
    nif.blocks.iter().map(|b| b.block_id).filter(|&id| id != 0 && !referenced.contains(&(id as i32))).collect()
}

pub fn strip_unused(nif: &mut NifFile) -> OperationResult {
    let unused = find_unreferenced_blocks(nif);
    if unused.is_empty() {
        return result(Vec::new(), "No unused blocks found".into());
    }
    nif.remove_blocks(&unused);
    result(unused.clone(), format!("Stripped {} unused block(s)", unused.len()))
}

pub fn rename_shapes(nif: &mut NifFile, prefix: &str) -> OperationResult {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return OperationResult::fail("Enter a prefix first");
    }
    let mut changed = Vec::new();
    for id in shapes(nif) {
        let name = string_field(&nif.blocks[id], "Name");
        if !name.starts_with(prefix) {
            nif.blocks[id].set_field("Name", NifValue::String(format!("{prefix}{name}")));
            changed.push(id);
        }
    }
    let n = changed.len();
    result(changed, format!("Renamed {n} shape(s) with prefix '{prefix}'"))
}

fn negate(value: Option<&mut NifValue>, axes: &[usize]) {
    match value {
        Some(NifValue::Vec3(v)) => axes.iter().for_each(|&i| v[i] = -v[i]),
        Some(v @ NifValue::Struct(_)) => {
            for &i in axes {
                let k = ["x", "y", "z"][i];
                if let Some(c) = field_mut(v, k) {
                    *c = NifValue::Float(-num(c).unwrap_or(0.0));
                }
            }
        }
        _ => {}
    }
}

fn swap_winding(nif: &mut NifFile, id: usize) {
    if let Some(NifValue::Array(tris)) = nif.blocks[id].get_field_mut("Triangles") {
        for t in tris.iter_mut() {
            if let Some([a, b, c]) = triangle(t) {
                *t = triangle_value([b, a, c]);
            }
        }
    }
}

fn vertex_data_mut(nif: &mut NifFile, id: usize) -> Option<&mut Vec<NifValue>> {
    match nif.blocks[id].get_field_mut("Vertex Data") {
        Some(NifValue::Array(v)) if !v.is_empty() => Some(v),
        _ => None,
    }
}

pub fn mirror_x(nif: &mut NifFile) -> OperationResult {
    let mut changed = Vec::new();
    for id in shapes(nif) {
        let Some(verts) = vertex_data_mut(nif, id) else { continue };
        for v in verts.iter_mut() {
            negate(field_mut(v, "Vertex"), &[0]);
            negate(field_mut(v, "Normal"), &[0]);
        }
        swap_winding(nif, id);
        changed.push(id);
    }
    let n = changed.len();
    result(changed, format!("Mirrored {n} shape(s) across X axis"))
}

/// The block's existing key for `name` (`Name` or `Name:Suffix`).
fn flags_key(block: &nif_core::model::NifBlock, name: &str) -> Option<String> {
    block.fields.keys().find(|k| k.split(':').next() == Some(name)).cloned()
}

/// Sets Double_Sided (Shader Flags 2, bit 4) on every lighting shader, else on effect shaders.
pub fn set_two_sided(nif: &mut NifFile) -> OperationResult {
    let mut changed = Vec::new();
    for type_name in ["BSLightingShaderProperty", "BSEffectShaderProperty"] {
        for id in nif.find_blocks(type_name) {
            let block = &mut nif.blocks[id];
            let Some(key) = flags_key(block, "Shader Flags 2") else { continue };
            let flags = block.fields[&key].as_i64();
            if flags & DOUBLE_SIDED == 0 {
                block.fields.insert(key, NifValue::UInt((flags | DOUBLE_SIDED) as u64));
                changed.push(id);
            }
        }
        if !changed.is_empty() {
            break;
        }
    }
    let n = changed.len();
    result(changed, format!("Set two-sided on {n} shader(s)"))
}

pub fn remove_alpha(nif: &mut NifFile) -> OperationResult {
    let mut changed = Vec::new();
    for id in shapes(nif) {
        if nif.blocks[id].get_field("Alpha Property").is_some_and(|r| ref_id(r) >= 0) {
            nif.blocks[id].set_field("Alpha Property", NifValue::Ref(-1));
            changed.push(id);
        }
    }
    if !changed.is_empty() {
        let orphans: Vec<usize> = find_unreferenced_blocks(nif).into_iter().filter(|&id| nif.blocks[id].type_name == "NiAlphaProperty").collect();
        nif.remove_blocks(&orphans);
    }
    let n = changed.len();
    result(changed, format!("Removed alpha from {n} shape(s)"))
}

/// Points triangles at the first vertex with the same position (5 decimals); vertices stay.
pub fn remove_duplicate_vertices(nif: &mut NifFile) -> OperationResult {
    let mut total = 0;
    let mut changed = Vec::new();
    for id in shapes(nif) {
        let block = &nif.blocks[id];
        let verts = array(block.get_field("Vertex Data"));
        if verts.is_empty() || array(block.get_field("Triangles")).is_empty() {
            continue;
        }
        let mut first: HashMap<[i64; 3], usize> = HashMap::new();
        let remap: Vec<usize> = verts
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let p = field(v, "Vertex").and_then(nif_core::operations::access::vec3).unwrap_or([0.0; 3]);
                *first.entry(p.map(|c| (c * 1e5).round() as i64)).or_insert(i)
            })
            .collect();
        let dupes = remap.iter().enumerate().filter(|(i, c)| i != *c).count();
        if dupes == 0 {
            continue;
        }
        if let Some(NifValue::Array(tris)) = nif.blocks[id].get_field_mut("Triangles") {
            for t in tris.iter_mut() {
                if let Some(idx) = triangle(t) {
                    *t = triangle_value(idx.map(|i| usize::try_from(i).ok().and_then(|u| remap.get(u)).map_or(i, |&r| r as i64)));
                }
            }
        }
        total += dupes;
        changed.push(id);
    }
    result(changed, format!("Found {total} duplicate vertex position(s)"))
}

/// Points refs at the first of each group of identical lighting shaders.
pub fn combine_duplicate_properties(nif: &mut NifFile) -> OperationResult {
    let shaders = nif.find_blocks("BSLightingShaderProperty");
    if shaders.len() < 2 {
        return result(Vec::new(), "Nothing to combine".into());
    }
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for id in shaders {
        let mut fields: Vec<_> = nif.blocks[id].fields.iter().collect();
        fields.sort_by(|a, b| a.0.cmp(b.0));
        groups.entry(format!("{fields:?}")).or_default().push(id);
    }
    let remap: HashMap<i32, i32> = groups.values().flat_map(|ids| ids[1..].iter().map(|&d| (d as i32, ids[0] as i32))).collect();
    let mut changed = Vec::new();
    for block in &mut nif.blocks {
        let mut hit = false;
        for value in block.fields.values_mut() {
            if let NifValue::Ref(r) = value
                && let Some(&canonical) = remap.get(r)
            {
                *r = canonical;
                hit = true;
            }
        }
        if hit {
            changed.push(block.block_id);
        }
    }
    result(changed, format!("Merged {} duplicate shader properties", remap.len()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spell {
    FixNormals,
    StripUnused,
    SetTwoSided,
    RemoveAlpha,
    MirrorX,
    FlipFaces,
    FlipNormals,
    NormalizeNormals,
    UpdateBounds,
    PruneDegenerateTris,
    RemoveDuplicateVertices,
    FlipUvsV,
    CombineDuplicateProperties,
    RemoveBogusNodes,
    SanitizeLinks,
}

impl Spell {
    pub const BUTTONS: [(&'static str, Spell); 15] = [
        ("Fix Normals", Spell::FixNormals),
        ("Strip Unused", Spell::StripUnused),
        ("Set All Two-Sided", Spell::SetTwoSided),
        ("Remove Alpha", Spell::RemoveAlpha),
        ("Mirror Mesh (X)", Spell::MirrorX),
        ("Flip Faces", Spell::FlipFaces),
        ("Flip Normals", Spell::FlipNormals),
        ("Normalize Normals", Spell::NormalizeNormals),
        ("Update All Bounds", Spell::UpdateBounds),
        ("Prune Degen Tris", Spell::PruneDegenerateTris),
        ("Remove Dup Verts", Spell::RemoveDuplicateVertices),
        ("Flip UVs (V)", Spell::FlipUvsV),
        ("Combine Dup Props", Spell::CombineDuplicateProperties),
        ("Remove Bogus Nodes", Spell::RemoveBogusNodes),
        ("Sanitize Links", Spell::SanitizeLinks),
    ];

    pub fn run(self, nif: &mut NifFile) -> OperationResult {
        match self {
            Spell::FixNormals => normals::fix_normals(nif, None),
            Spell::StripUnused => strip_unused(nif),
            Spell::SetTwoSided => set_two_sided(nif),
            Spell::RemoveAlpha => remove_alpha(nif),
            Spell::MirrorX => mirror_x(nif),
            Spell::FlipFaces => mesh::flip_faces(nif, None),
            Spell::FlipNormals => normals::flip_normals(nif, None),
            Spell::NormalizeNormals => normals::normalize_normals(nif, None),
            Spell::UpdateBounds => mesh::update_bounds(nif, None),
            Spell::PruneDegenerateTris => mesh::prune_degenerate_tris(nif, None),
            Spell::RemoveDuplicateVertices => remove_duplicate_vertices(nif),
            Spell::FlipUvsV => mesh::flip_uvs_v(nif, None),
            Spell::CombineDuplicateProperties => combine_duplicate_properties(nif),
            Spell::RemoveBogusNodes => sanitize::remove_bogus_nodes(nif),
            Spell::SanitizeLinks => sanitize::sanitize_links(nif),
        }
    }
}

fn changed(r: &OperationResult) -> bool {
    r.success && !r.modified_block_ids.is_empty()
}

pub struct BatchOpsPanel {
    pub rename_prefix: String,
    pub collision_type: usize,
    pub collision_layer: usize,
    pub include_child_nodes: bool,
    pub log: Vec<String>,
}

impl Default for BatchOpsPanel {
    fn default() -> Self {
        Self { rename_prefix: String::new(), collision_type: 1, collision_layer: 0, include_child_nodes: true, log: Vec::new() }
    }
}

impl BatchOpsPanel {
    fn log_msg(&mut self, msg: impl Into<String>) {
        self.log.push(msg.into());
        let excess = self.log.len().saturating_sub(LOG_LIMIT);
        self.log.drain(..excess);
    }

    fn log_result(&mut self, r: &OperationResult) {
        if r.success {
            self.log_msg(r.description.clone());
        } else {
            self.log_msg(format!("Error: {}", r.description));
            for w in &r.warnings {
                self.log_msg(format!("  Warning: {w}"));
            }
        }
    }

    /// Runs `op` as one undo step and logs its result.
    pub fn run(&mut self, ctx: &mut PanelCtx, nif_id: &str, description: &str, op: impl FnOnce(&mut NifFile) -> OperationResult) -> bool {
        let Some(r) = ctx.run_snapshot(nif_id, description, op, changed) else { return false };
        self.log_result(&r);
        changed(&r)
    }

    pub fn generate_collision(&mut self, ctx: &mut PanelCtx, nif_id: &str) -> bool {
        let Some(profile) = ctx.registry.get_session(nif_id).and_then(|s| s.game_profile) else {
            self.log_msg("Error: no game profile resolved for collision generation");
            return false;
        };
        let shape_type = COLLISION_SHAPES[self.collision_type].1.parse().unwrap_or(ShapeType::ConvexHull);
        let layer = COLLISION_LAYERS[self.collision_layer];
        let params = CollisionParams { shape_type, layer, profile: Some(profile), include_child_nodes: self.include_child_nodes, ..Default::default() };
        self.run(ctx, nif_id, "Generate collision", |nif| generate_collision(nif, 0, &params))
    }

    /// `show_collision` is the viewport's collision overlay toggle; generating turns it on.
    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx, show_collision: &mut bool) {
        let nif_id = ctx.registry.active_id.clone();
        if ctx.nif(&nif_id).is_none() {
            ui.text_disabled("No NIF loaded");
            return;
        }
        ui.text("Spells");
        ui.separator();
        for (i, (label, spell)) in Spell::BUTTONS.iter().enumerate() {
            if i == 12 {
                ui.separator();
                ui.text("Optimization");
                ui.separator();
            } else if i % 2 == 1 {
                ui.same_line();
            }
            if ui.button_with_size(label, [scaled(ui, 180.0), 0.0]) {
                self.run(ctx, &nif_id, label, |nif| spell.run(nif));
            }
        }
        ui.separator();
        ui.text("Rename Shapes:");
        {
            let _w = ui.push_item_width(scaled(ui, 130.0));
            ui.input_text("Prefix##rename", &mut self.rename_prefix).build();
        }
        ui.same_line();
        if ui.button("Apply##rename") {
            let prefix = self.rename_prefix.clone();
            self.run(ctx, &nif_id, "Rename shapes", |nif| rename_shapes(nif, &prefix));
        }
        ui.separator();
        ui.text("Collision");
        ui.separator();
        {
            let _w = ui.push_item_width(scaled(ui, 130.0));
            let shapes: Vec<&str> = COLLISION_SHAPES.iter().map(|s| s.0).collect();
            ui.combo_simple_string("Shape##coll", &mut self.collision_type, &shapes);
            ui.combo_simple_string("Layer##coll", &mut self.collision_layer, &COLLISION_LAYERS);
        }
        ui.checkbox("Use child NiNode meshes##batch_coll", &mut self.include_child_nodes);
        if ui.button_with_size("Generate Collision", [scaled(ui, 180.0), 0.0]) && self.generate_collision(ctx, &nif_id) {
            *show_collision = true;
        }
        ui.same_line();
        if ui.button_with_size("Remove Collision", [scaled(ui, 180.0), 0.0]) {
            self.run(ctx, &nif_id, "Remove collision", |nif| remove_collision(nif, 0));
        }
        ui.checkbox("Show Collision", show_collision);
        ui.separator();
        if !self.log.is_empty() {
            ui.child_window("batch_log").size([0.0, 0.0]).border(true).build(ui, || {
                for entry in &self.log {
                    ui.text_wrapped(entry);
                }
                if ui.scroll_y() >= ui.scroll_max_y() - 10.0 {
                    ui.set_scroll_here_y(1.0);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use nif_core::operations::access::{structure, vec3, vec3_value};

    use super::*;
    use crate::panels::test_support::Harness;

    fn shape_nif() -> (NifFile, usize) {
        let mut nif = NifFile::new("fo4");
        let shape = nif.add_block("BSTriShape", None);
        nif.blocks[0].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        let vert = |p: [f64; 3]| structure([("Vertex", vec3_value(p)), ("Normal", vec3_value([1.0, 0.0, 0.0]))]);
        nif.blocks[shape].set_field("Vertex Data", NifValue::Array(vec![vert([1.0, 0.0, 0.0]), vert([0.0, 1.0, 0.0]), vert([1.0, 0.0, 0.0])]));
        nif.blocks[shape].set_field("Triangles", NifValue::Array(vec![triangle_value([0, 1, 2])]));
        (nif, shape)
    }

    #[test]
    fn mirror_dedupe_and_strip() {
        let (mut nif, shape) = shape_nif();
        mirror_x(&mut nif);
        let verts = array(nif.blocks[shape].get_field("Vertex Data"));
        assert_eq!(field(&verts[0], "Vertex").and_then(vec3), Some([-1.0, 0.0, 0.0]));
        assert_eq!(field(&verts[0], "Normal").and_then(vec3), Some([-1.0, 0.0, 0.0]));
        assert_eq!(triangle(&array(nif.blocks[shape].get_field("Triangles"))[0]), Some([1, 0, 2]));
        let r = remove_duplicate_vertices(&mut nif);
        assert_eq!(r.description, "Found 1 duplicate vertex position(s)");
        assert_eq!(triangle(&array(nif.blocks[shape].get_field("Triangles"))[0]), Some([1, 0, 0]));
        let orphan = nif.add_block("NiAlphaProperty", None);
        assert_eq!(find_unreferenced_blocks(&nif), [orphan]);
        assert_eq!(strip_unused(&mut nif).modified_block_ids, [orphan]);
        assert_eq!(nif.blocks.len(), 2);
    }

    #[test]
    fn two_sided_alpha_rename_and_combine() {
        let (mut nif, shape) = shape_nif();
        let a = nif.add_block("BSLightingShaderProperty", None);
        let b = nif.add_block("BSLightingShaderProperty", None);
        nif.blocks[shape].set_field("Shader Property", NifValue::Ref(b as i32));
        assert_eq!(combine_duplicate_properties(&mut nif).description, "Merged 1 duplicate shader properties");
        assert_eq!(nif.blocks[shape].get_field("Shader Property").map(ref_id), Some(a as i32));
        assert_eq!(set_two_sided(&mut nif).modified_block_ids, [a, b]);
        let key = flags_key(&nif.blocks[a], "Shader Flags 2").expect("default flags field");
        assert_eq!(nif.blocks[a].fields[&key].as_i64() & DOUBLE_SIDED, DOUBLE_SIDED);
        assert!(set_two_sided(&mut nif).modified_block_ids.is_empty());
        let alpha = nif.add_block("NiAlphaProperty", None);
        nif.blocks[shape].set_field("Alpha Property", NifValue::Ref(alpha as i32));
        let before = nif.blocks.len();
        assert_eq!(remove_alpha(&mut nif).modified_block_ids, [shape]);
        assert_eq!(nif.blocks.len(), before - 1);
        assert_eq!(rename_shapes(&mut nif, " W_ ").modified_block_ids, [shape]);
        assert_eq!(string_field(&nif.blocks[shape], "Name"), "W_");
        assert!(rename_shapes(&mut nif, "W_").modified_block_ids.is_empty());
    }

    #[test]
    fn spells_are_undoable_and_collision_needs_a_profile() {
        let (nif, shape) = shape_nif();
        let mut h = Harness::new(nif);
        let mut panel = BatchOpsPanel::default();
        assert_eq!(panel.collision_type, 1);
        assert!(panel.run(&mut h.ctx(), "main", "Mirror", mirror_x));
        assert_eq!(h.undo.undo_len(), 1);
        h.undo.undo(&mut h.registry);
        assert_eq!(field(&array(h.nif().blocks[shape].get_field("Vertex Data"))[0], "Vertex").and_then(vec3), Some([1.0, 0.0, 0.0]));
        assert!(!panel.generate_collision(&mut h.ctx(), "main"));
        assert!(panel.log.last().unwrap().to_lowercase().contains("game profile"));
        h.registry.get_session_mut("main").unwrap().game_profile = mk_core::game_profiles::get_profile("fo4");
        panel.include_child_nodes = false;
        panel.generate_collision(&mut h.ctx(), "main");
        assert!(!panel.log.last().unwrap().to_lowercase().contains("game profile"));
    }
}
