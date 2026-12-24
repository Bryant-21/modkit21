//! Scene Tree panel: one header row per NIF session, then its block hierarchy by Ref/Ptr fields.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;

use dear_app::imgui::{MouseButton, StyleColor, StyleVar, Ui};
use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{field, num, ref_id, string_field};
use nif_core::operations::actions::SnapshotAction;
use nif_core::operations::collision::remove_collision;
use nif_core::schema::SCHEMA;
use nif_core::types::categorize_block_type;
use ui_kit::widgets::semantic_color;

use super::collision_info::{
    HavokShapeInfo, havok_shape_detail_lines, inspect_physics_system_shapes, is_collision_block, summarize_collision_block,
    summarize_np_body_shape,
};
use super::properties_header::{HEADER_BLOCK_ID, py_float};
use super::{EditorAction, PanelCtx};
use crate::doc::block_ops::{self, Compat};
use crate::selection::CollisionShapeSelection;

pub const LARGE_TREE_DEFAULT_OPEN_BLOCK_LIMIT: usize = 5000;
const DEFAULT_COLOR: [f32; 4] = [0.7, 0.7, 0.7, 1.0];
const COLLISION_COLOR: [f32; 4] = [0.9, 0.7, 0.4, 1.0];
const ANIM_TYPES: [&str; 7] = [
    "NiControllerSequence",
    "NiControllerManager",
    "NiTransformInterpolator",
    "NiFloatInterpolator",
    "NiTransformData",
    "NiFloatData",
    "NiKeyframeData",
];

pub fn category_color(category: &str) -> [f32; 4] {
    match category {
        "Scene Nodes" => [0.9, 0.8, 0.5, 1.0],
        "Geometry" => [0.6, 0.9, 0.6, 1.0],
        "Shader Properties" | "Material Data" | "Alpha/Blending" => [0.5, 0.7, 0.9, 1.0],
        "Animation Controllers" => [0.4, 0.9, 0.9, 1.0],
        "Collision" | "Constraints" => COLLISION_COLOR,
        _ => DEFAULT_COLOR,
    }
}

pub fn should_default_open_root(nif: &NifFile) -> bool {
    nif.blocks.len() <= LARGE_TREE_DEFAULT_OPEN_BLOCK_LIMIT
}

/// `(field name, referenced block ids)` for each Ref/Ptr field holding at least one live ref.
pub fn ref_fields(block: &NifBlock) -> Vec<(String, Vec<usize>)> {
    let defs = SCHEMA.get_all_fields(&block.type_name);
    block
        .fields
        .iter()
        .filter_map(|(name, value)| {
            let def = super::properties::field_def(&defs, name)?;
            let is_ref = |t: &str| matches!(t, "Ref" | "Ptr");
            if !(is_ref(def.type_name) || def.template.is_some_and(is_ref)) {
                return None;
            }
            let refs: Vec<usize> = match value {
                NifValue::Array(items) => items.iter().filter_map(|v| usize::try_from(ref_id(v)).ok()).collect(),
                v => usize::try_from(ref_id(v)).ok().into_iter().collect(),
            };
            (!refs.is_empty()).then(|| (name.clone(), refs))
        })
        .collect()
}

pub fn block_matches_filter(nif: &NifFile, block_id: usize, filter_lower: &str) -> bool {
    let mut visited = HashSet::new();
    let mut stack = vec![block_id];
    while let Some(id) = stack.pop() {
        let Some(block) = nif.get_block(id) else { continue };
        if !visited.insert(id) {
            continue;
        }
        if string_field(block, "Name").to_lowercase().contains(filter_lower) || block.type_name.to_lowercase().contains(filter_lower) {
            return true;
        }
        stack.extend(ref_fields(block).into_iter().flat_map(|(_, refs)| refs));
    }
    false
}

/// Ancestors of `target` (inclusive) along the first BFS path from block 0.
pub fn expand_path_to(nif: &NifFile, target: usize) -> BTreeSet<usize> {
    if nif.blocks.is_empty() {
        return BTreeSet::new();
    }
    let mut parent: HashMap<usize, Option<usize>> = HashMap::from([(0, None)]);
    let mut queue = VecDeque::from([0]);
    'bfs: while let Some(id) = queue.pop_front() {
        if id == target {
            break;
        }
        let Some(block) = nif.get_block(id) else { continue };
        for child in ref_fields(block).into_iter().flat_map(|(_, refs)| refs) {
            if let std::collections::hash_map::Entry::Vacant(e) = parent.entry(child) {
                e.insert(Some(id));
                queue.push_back(child);
                if child == target {
                    break 'bfs;
                }
            }
        }
    }
    let mut path = BTreeSet::new();
    let mut cur = Some(target);
    while let Some(id) = cur {
        path.insert(id);
        cur = parent.get(&id).copied().flatten();
    }
    path
}

fn live_ref(block: &NifBlock, name: &str) -> Option<usize> {
    usize::try_from(ref_id(block.get_field(name)?)).ok()
}

/// Shape type behind a node's collision object, for the inline `(collision: ...)` hint.
pub fn node_collision_shape_type(nif: &NifFile, coll_obj: &NifBlock) -> Option<String> {
    if let Some(np) = summarize_np_body_shape(nif, coll_obj) {
        return Some(np);
    }
    let body = nif.get_block(live_ref(coll_obj, "Body")?)?;
    let Some(shape) = live_ref(body, "Shape").and_then(|id| nif.get_block(id)) else { return Some(body.type_name.clone()) };
    let inner = live_ref(shape, "Shape").and_then(|id| nif.get_block(id));
    Some(inner.unwrap_or(shape).type_name.clone())
}

pub fn shape_collision_parent_id(nif: &NifFile, shape: usize) -> Option<usize> {
    block_ops::find_parent(nif, shape).filter(|&p| SCHEMA.is_subtype_of(&nif.blocks[p].type_name, "NiNode"))
}

pub fn has_collision(nif: &NifFile, node: usize) -> bool {
    nif.get_block(node).and_then(|b| live_ref(b, "Collision Object")).is_some()
}

/// `(label, tooltip lines for an attached collision chain)` of one block row.
pub fn block_label(nif: &NifFile, block: &NifBlock, hidden: bool) -> (String, Vec<String>) {
    let mut label = format!("[{}] {}", block.block_id, block.type_name);
    let name = string_field(block, "Name");
    if !name.is_empty() {
        label.push_str(&format!(": \"{name}\""));
    }
    let mut detail = Vec::new();
    if is_collision_block(&block.type_name) {
        let (suffix, lines) = summarize_collision_block(Some(nif), block);
        detail = lines;
        if !suffix.is_empty() {
            label.push_str(&format!("  {suffix}"));
        }
    } else if let Some(coll) = live_ref(block, "Collision Object").and_then(|id| nif.get_block(id)) {
        detail = summarize_collision_block(Some(nif), coll).1;
        if let Some(shape_type) = node_collision_shape_type(nif, coll) {
            label.push_str(&format!("  (collision: {shape_type})"));
        }
    }
    if hidden {
        label.insert_str(0, "[H] ");
    }
    (label, detail)
}

fn body_label(body: &HavokShapeInfo) -> String {
    let mut parts: Vec<String> = body.layer.iter().cloned().collect();
    parts.extend(body.materials.first().cloned());
    if !body.sub_shapes.is_empty() {
        parts.push(format!("{} sub-shapes", body.sub_shapes.len()));
    }
    let suffix = if parts.is_empty() { String::new() } else { format!("  ({})", parts.join(", ")) };
    format!("Body {}: {}{suffix}", body.body_id, body.display_type)
}

fn sub_shape_label(shape: &HavokShapeInfo) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(shape.vertex_count.map(|v| format!("{v} verts")));
    parts.extend(shape.triangle_count.map(|t| format!("{t} tris")));
    parts.extend(shape.materials.first().cloned());
    let suffix = if parts.is_empty() { String::new() } else { format!("  ({})", parts.join(", ")) };
    format!("[{}] {}{suffix}", shape.shape_index.unwrap_or(0), shape.display_type)
}

struct ConnectPoint {
    name: String,
    parent: String,
    translation: [f64; 3],
    rotation: [f64; 4],
    scale: String,
}

fn connect_points(block: &NifBlock) -> Vec<Option<ConnectPoint>> {
    let Some(NifValue::Array(items)) = block.get_field("Connect Points") else { return Vec::new() };
    let text = |cp: &NifValue, k: &str| match field(cp, k) {
        Some(NifValue::String(s) | NifValue::Char(s)) => s.clone(),
        _ => String::new(),
    };
    let coord = |v: Option<&NifValue>, k: &str, default: f64| v.and_then(|v| field(v, k)).and_then(num).unwrap_or(default);
    items
        .iter()
        .map(|cp| {
            matches!(cp, NifValue::Struct(_)).then(|| {
                let t = field(cp, "Translation");
                let r = field(cp, "Rotation");
                ConnectPoint {
                    name: text(cp, "Name"),
                    parent: text(cp, "Parent"),
                    translation: ["x", "y", "z"].map(|k| coord(t, k, 0.0)),
                    rotation: [("w", 1.0), ("x", 0.0), ("y", 0.0), ("z", 0.0)].map(|(k, d)| coord(r, k, d)),
                    scale: field(cp, "Scale").and_then(num).map_or_else(|| "1.0".into(), py_float),
                }
            })
        })
        .collect()
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// Per-panel UI state; the selection itself is app-owned.
#[derive(Default)]
pub struct SceneTreePanel {
    pub filter: String,
    insert_search: String,
    clipboard: Option<Vec<NifBlock>>,
    expand_path: BTreeSet<usize>,
    scroll_to_selected: bool,
}

struct SessionView<'a> {
    nif_id: &'a str,
    nif: &'a NifFile,
    hidden: &'a BTreeSet<u32>,
}

impl SceneTreePanel {
    /// Called when the selection changed outside the tree (viewport pick): opens the path to it.
    pub fn on_selection_changed(&mut self, nif: Option<&NifFile>, block_id: Option<i64>) {
        match (nif, block_id.and_then(|b| usize::try_from(b).ok())) {
            (Some(nif), Some(id)) => {
                self.expand_path = expand_path_to(nif, id);
                // Only the ancestors: opening the target too re-opened a node the user had just collapsed.
                self.expand_path.remove(&id);
                self.scroll_to_selected = true;
            }
            _ => {
                self.expand_path.clear();
                self.scroll_to_selected = false;
            }
        }
    }

    pub fn has_clipboard(&self) -> bool {
        self.clipboard.is_some()
    }

    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        let sessions = ctx.registry.all_sessions();
        if sessions.is_empty() {
            ui.text_disabled("No NIF loaded");
            return;
        }
        let total: usize = sessions.iter().map(|s| s.nif.blocks.len()).sum();
        let hint = if sessions.len() == 1 { format!("Filter {total} blocks") } else { format!("Filter {total} blocks across {} NIFs", sessions.len()) };
        ui.set_next_item_width(-f32::MIN_POSITIVE);
        ui.input_text("##filter", &mut self.filter).hint(hint).build();

        // The registry stays borrowed while drawing, so edits are queued and applied afterwards.
        let mut ops: Vec<TreeOp> = Vec::new();
        // No frame of its own: the panel already frames the tree, so rows run edge to edge and densely.
        let style = ui.clone_style();
        let background = ui.push_style_color(StyleColor::ChildBg, [0.0; 4]);
        ui.child_window("tree_scroll").size([0.0, 0.0]).build(ui, || {
            // Tooltips and context menus opened from the tree get the normal padding back.
            let _normal = ui.push_style_var(StyleVar::WindowPadding(style.window_padding()));
            let _dense = ui.push_style_var(StyleVar::ItemSpacing([style.item_spacing()[0], style.item_spacing()[1] * 0.35]));
            for session in ctx.registry.all_sessions() {
                if session.nif.blocks.is_empty() {
                    continue;
                }
                self.draw_nif_header(ui, ctx, session.nif_id.as_str(), &session.file_path, session.dirty, session.attachment_point.as_deref().filter(|_| session.parent_nif_id.is_some()), &mut ops);
                let view = SessionView { nif_id: &session.nif_id, nif: &session.nif, hidden: &session.hidden_block_ids };
                let mut visited = HashSet::new();
                self.draw_block(ui, ctx, &view, 0, 0, &mut visited, &mut ops);
            }
        });
        drop(background);
        self.expand_path.clear();
        for op in ops {
            self.apply(ctx, op);
        }
    }

    /// `attached_to` is the connect point name for an attached NIF, `None` for the main one.
    #[allow(clippy::too_many_arguments)]
    fn draw_nif_header(&self, ui: &Ui, ctx: &PanelCtx, nif_id: &str, file_path: &str, dirty: bool, attached_to: Option<&str>, ops: &mut Vec<TreeOp>) {
        let role = attached_to.map_or_else(|| "(main)".to_owned(), |cp| format!("(attached: {cp})"));
        let label = format!("{} {role}{}", file_name(file_path), if dirty { " *" } else { "" });
        let selected = ctx.selection.nif_id.as_deref() == Some(nif_id) && ctx.selection.block_id == Some(HEADER_BLOCK_ID);
        {
            let _text = ui.push_style_color(StyleColor::Text, semantic_color(ui, "accent"));
            ui.tree_node_config(format!("##nif_{nif_id}")).label(&label).leaf(true).no_tree_push_on_open(true).selected(selected).push();
        }
        if ui.is_item_clicked() || ui.is_item_clicked_with_button(MouseButton::Right) {
            ops.push(TreeOp::Action(EditorAction::Select { nif_id: nif_id.into(), block_id: HEADER_BLOCK_ID }));
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("nif_ctx_{nif_id}"))) {
            if ui.menu_item("Save") {
                ops.push(TreeOp::Action(EditorAction::SaveSession(nif_id.into())));
            }
            if attached_to.is_some() && ui.menu_item("Detach NIF") {
                ops.push(TreeOp::Action(EditorAction::DetachNif(nif_id.into())));
            }
            if nif_id == ctx.registry.main_id && ui.menu_item("Bash NIF...") {
                ops.push(TreeOp::Action(EditorAction::PickBashNif));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_block(&mut self, ui: &Ui, ctx: &PanelCtx, view: &SessionView, block_id: usize, depth: usize, visited: &mut HashSet<usize>, ops: &mut Vec<TreeOp>) {
        let Some(block) = view.nif.get_block(block_id) else { return };
        let nif_id = view.nif_id;
        if !visited.insert(block_id) {
            let _c = ui.push_style_color(StyleColor::Text, semantic_color(ui, "muted"));
            ui.tree_node_config(format!("-> [{block_id}] {} (see above)", block.type_name)).leaf(true).no_tree_push_on_open(true).push();
            if ui.is_item_clicked() {
                ops.push(TreeOp::Action(EditorAction::Select { nif_id: nif_id.into(), block_id: block_id as i64 }));
            }
            return;
        }
        if !self.filter.is_empty() && !block_matches_filter(view.nif, block_id, &self.filter.to_lowercase()) {
            return;
        }
        let hidden = view.hidden.contains(&(block_id as u32));
        let (label, coll_lines) = block_label(view.nif, block, hidden);
        let refs = ref_fields(block);
        let is_physics = block.type_name == "bhkPhysicsSystem";
        let cps = if block.type_name == "BSConnectPoint::Parents" { connect_points(block) } else { Vec::new() };
        let has_children = !refs.is_empty() || is_physics || !cps.is_empty();
        let is_node = SCHEMA.is_subtype_of(&block.type_name, "NiNode");
        let is_shape = SCHEMA.is_subtype_of(&block.type_name, "BSTriShape");
        let virtual_here = ctx.selection.collision_shape.as_ref().is_some_and(|c| c.nif_id == nif_id && c.block_id == block_id);
        let selected = ctx.selection.is_block(nif_id, block_id) && !virtual_here;

        let category = categorize_block_type(&block.type_name, Some(&SCHEMA));
        let mut color = category_color(category);
        if hidden {
            color = [color[0] * 0.45, color[1] * 0.45, color[2] * 0.45, 0.55];
        }
        let text_color = ui.push_style_color(StyleColor::Text, color);
        if self.expand_path.contains(&block_id) && has_children {
            ui.set_next_item_open(true);
        }
        let token = ui
            .tree_node_config(format!("##blk_{nif_id}_{block_id}"))
            .label(&label)
            .open_on_arrow(true)
            .leaf(!has_children)
            .selected(selected)
            .default_open(depth == 0 && should_default_open_root(view.nif))
            .push();
        if selected && self.scroll_to_selected {
            ui.set_scroll_here_y(0.5);
            self.scroll_to_selected = false;
        }
        if ui.is_item_clicked() || ui.is_item_clicked_with_button(MouseButton::Right) {
            ops.push(TreeOp::Action(EditorAction::Select { nif_id: nif_id.into(), block_id: block_id as i64 }));
        }
        self.draw_context_menu(ui, view, block, is_node, is_shape, hidden, ops);
        if ui.is_item_hovered() {
            ui.tooltip(|| {
                ui.text(format!("Type: {}", block.type_name));
                ui.text(format!("Block ID: {block_id}"));
                ui.text(format!("Category: {category}"));
                let len = |name: &str| match block.get_field(name) {
                    Some(NifValue::Array(a)) => a.len(),
                    _ => 0,
                };
                if is_shape {
                    ui.text(format!("Vertices: {}", len("Vertex Data")));
                    ui.text(format!("Triangles: {}", len("Triangles")));
                } else if is_collision_block(&block.type_name) {
                    coll_lines.iter().for_each(|l| ui.text(l));
                } else if !coll_lines.is_empty() {
                    ui.separator();
                    ui.text_colored(COLLISION_COLOR, "Attached Collision:");
                    coll_lines.iter().for_each(|l| ui.text(l));
                }
            });
        }
        drop(text_color);

        let Some(_token) = token else { return };
        for (field_name, ids) in &refs {
            if refs.len() > 1 {
                let _c = ui.push_style_color(StyleColor::Text, semantic_color(ui, "muted"));
                ui.tree_node_config(format!("##fld_{block_id}_{field_name}")).label(field_name).leaf(true).no_tree_push_on_open(true).push();
            }
            for &child in ids {
                self.draw_block(ui, ctx, view, child, depth + 1, visited, ops);
            }
        }
        if !cps.is_empty() {
            Self::draw_connect_points(ui, ctx, nif_id, block_id, &cps, ops);
        }
        if is_physics {
            for body in inspect_physics_system_shapes(block) {
                Self::draw_havok_body(ui, ctx, nif_id, block_id, &body, ops);
            }
        }
    }

    fn havok_selected(ctx: &PanelCtx, nif_id: &str, block_id: usize, body_id: i64, shape_index: Option<usize>) -> bool {
        ctx.selection.collision_shape.as_ref().is_some_and(|c| c.nif_id == nif_id && c.block_id == block_id && c.body_id == body_id && c.shape_index == shape_index)
    }

    fn draw_havok_body(ui: &Ui, ctx: &PanelCtx, nif_id: &str, block_id: usize, body: &HavokShapeInfo, ops: &mut Vec<TreeOp>) {
        let select = |shape_index| {
            TreeOp::Action(EditorAction::SelectCollisionShape(CollisionShapeSelection { nif_id: nif_id.into(), block_id, body_id: body.body_id, shape_index }))
        };
        let token = {
            let _c = ui.push_style_color(StyleColor::Text, COLLISION_COLOR);
            let token = ui
                .tree_node_config(format!("##havok_body_{nif_id}_{block_id}_{}", body.body_id))
                .label(body_label(body))
                .open_on_arrow(true)
                .leaf(body.sub_shapes.is_empty())
                .selected(Self::havok_selected(ctx, nif_id, block_id, body.body_id, None))
                .push();
            if ui.is_item_clicked() {
                ops.push(select(None));
            }
            if ui.is_item_hovered() {
                ui.tooltip(|| havok_shape_detail_lines(body).iter().for_each(|l| ui.text(l)));
            }
            token
        };
        let Some(_token) = token else { return };
        for shape in &body.sub_shapes {
            let _c = ui.push_style_color(StyleColor::Text, COLLISION_COLOR);
            ui.tree_node_config(format!("##havok_shape_{nif_id}_{block_id}_{}_{}", shape.body_id, shape.shape_index.unwrap_or(0)))
                .label(sub_shape_label(shape))
                .leaf(true)
                .no_tree_push_on_open(true)
                .selected(Self::havok_selected(ctx, nif_id, block_id, shape.body_id, shape.shape_index))
                .push();
            if ui.is_item_clicked() {
                ops.push(select(shape.shape_index));
            }
            if ui.is_item_hovered() {
                ui.tooltip(|| havok_shape_detail_lines(shape).iter().for_each(|l| ui.text(l)));
            }
        }
    }

    fn draw_connect_points(ui: &Ui, ctx: &PanelCtx, nif_id: &str, block_id: usize, cps: &[Option<ConnectPoint>], ops: &mut Vec<TreeOp>) {
        let children = ctx.registry.get_children(nif_id);
        for (i, cp) in cps.iter().enumerate() {
            let Some(cp) = cp else { continue };
            let attached = children.iter().find(|c| c.attachment_point.as_deref() == Some(cp.name.as_str()));
            let mut label = format!("CP[{i}]: {}", cp.name);
            if let Some(child) = attached {
                label.push_str(&format!(" \u{2192} {}", file_name(&child.file_path)));
            }
            if !cp.parent.is_empty() {
                label.push_str(&format!("  ({})", cp.parent));
            }
            let selected = ctx.selection.connect_point == Some((block_id, i));
            let _text = ui.push_style_color(StyleColor::Text, semantic_color(ui, if attached.is_some() { "success" } else { "warning" }));
            ui.tree_node_config(format!("##cp_{block_id}_{i}")).label(&label).leaf(true).no_tree_push_on_open(true).selected(selected).push();
            if ui.is_item_clicked() {
                ops.push(TreeOp::Action(EditorAction::SelectConnectPoint { nif_id: nif_id.into(), block_id, index: i }));
            }
            if let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("cp_ctx_{block_id}_{i}"))) {
                let pick = TreeOp::Action(EditorAction::PickAttachNif { parent: nif_id.into(), cp: cp.name.clone() });
                if let Some(child) = attached {
                    if ui.menu_item(format!("Detach {}", file_name(&child.file_path))) {
                        ops.push(TreeOp::Action(EditorAction::DetachNif(child.nif_id.clone())));
                    }
                    if ui.menu_item("Replace NIF...") {
                        ops.push(TreeOp::Action(EditorAction::DetachNif(child.nif_id.clone())));
                        ops.push(pick);
                    }
                } else if ui.menu_item("Attach NIF...") {
                    ops.push(pick);
                }
            }
            if ui.is_item_hovered() {
                ui.tooltip(|| {
                    let [x, y, z] = cp.translation;
                    let [rw, rx, ry, rz] = cp.rotation;
                    ui.text(format!("Name: {}", cp.name));
                    ui.text(format!("Parent: {}", cp.parent));
                    ui.text(format!("Pos: ({x:.2}, {y:.2}, {z:.2})"));
                    ui.text(format!("Rot: w={rw:.3} x={rx:.3} y={ry:.3} z={rz:.3}"));
                    ui.text(format!("Scale: {}", cp.scale));
                    if let Some(child) = attached {
                        ui.separator();
                        ui.text(format!("Attached: {}", file_name(&child.file_path)));
                    }
                });
            }
        }
    }

    fn draw_insert_menu(&mut self, ui: &Ui, label: &str, nif_id: &str, parent: usize, ops: &mut Vec<TreeOp>) {
        let Some(_menu) = ui.begin_menu(label) else { return };
        ui.input_text("##insert_search", &mut self.insert_search).build();
        ui.separator();
        let filter = self.insert_search.to_lowercase();
        for (category, types) in block_ops::all_block_types() {
            let filtered: Vec<_> = types.into_iter().filter(|(t, _)| filter.is_empty() || t.to_lowercase().contains(&filter)).collect();
            if filtered.is_empty() {
                continue;
            }
            let Some(_sub) = ui.begin_menu(format!("{category} ({})", filtered.len())) else { continue };
            for (type_name, compat) in filtered {
                let non_fo4 = compat == Compat::NonFo4;
                let _dim = non_fo4.then(|| ui.push_style_color(StyleColor::Text, semantic_color(ui, "muted")));
                if ui.menu_item(type_name) {
                    ops.push(TreeOp::Insert { nif_id: nif_id.into(), type_name: type_name.into(), parent });
                }
                let desc = block_ops::block_type_description(type_name);
                if ui.is_item_hovered() && (!desc.is_empty() || non_fo4) {
                    ui.tooltip(|| {
                        if !desc.is_empty() {
                            ui.text(desc);
                        }
                        if non_fo4 {
                            ui.text_colored(semantic_color(ui, "error"), "Not FO4-compatible");
                        }
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_context_menu(&mut self, ui: &Ui, view: &SessionView, block: &NifBlock, is_node: bool, is_shape: bool, hidden: bool, ops: &mut Vec<TreeOp>) {
        let (nif_id, nif, block_id) = (view.nif_id, view.nif, block.block_id);
        let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("ctx_{nif_id}_{block_id}"))) else { return };
        let edit = |kind| TreeOp::Edit { nif_id: nif_id.into(), block_id, kind };
        if ui.menu_item(if hidden { "Show" } else { "Hide" }) {
            ops.push(TreeOp::Action(EditorAction::ToggleVisibility { nif_id: nif_id.into(), block_id }));
        }
        ui.separator();
        if ui.menu_item("Copy Branch") {
            ops.push(edit(EditKind::Copy));
        }
        if ui.menu_item_enabled_selected("Paste Branch", None::<&str>, false, self.has_clipboard()) {
            ops.push(edit(EditKind::Paste { into_node: is_node }));
        }
        if ui.menu_item("Paste Branch Into New") {
            ops.push(TreeOp::Action(EditorAction::PasteBranchIntoNew { nif_id: nif_id.into(), block_id }));
        }
        if ui.menu_item("Duplicate Branch") {
            ops.push(edit(EditKind::Duplicate));
        }
        ui.separator();
        if ui.menu_item("Move Up") {
            ops.push(edit(EditKind::Move(-1)));
        }
        if ui.menu_item("Move Down") {
            ops.push(edit(EditKind::Move(1)));
        }
        ui.separator();
        if is_node {
            self.draw_insert_menu(ui, "Insert Child", nif_id, block_id, ops);
            let has_coll = has_collision(nif, block_id);
            ui.separator();
            if let Some(_menu) = ui.begin_menu("Collision") {
                if ui.menu_item(if has_coll { "Regenerate Collision..." } else { "Generate Collision..." }) {
                    ops.push(TreeOp::Action(EditorAction::OpenCollisionDialog { node: block_id, sources: Vec::new() }));
                }
                if ui.menu_item_enabled_selected("Remove Collision", None::<&str>, false, has_coll) {
                    ops.push(edit(EditKind::RemoveCollision));
                }
            }
        }
        if is_shape {
            let parent = shape_collision_parent_id(nif, block_id);
            let has_coll = parent.is_some_and(|p| has_collision(nif, p));
            ui.separator();
            if let Some(_menu) = ui.begin_menu("Collision") {
                let label = if has_coll { "Regenerate Collision on Parent..." } else { "Generate Collision on Parent..." };
                if ui.menu_item_enabled_selected(label, None::<&str>, false, parent.is_some())
                    && let Some(node) = parent
                {
                    ops.push(TreeOp::Action(EditorAction::OpenCollisionDialog { node, sources: vec![block_id] }));
                }
            }
            if let Some(_menu) = ui.begin_menu("Attach Property") {
                for prop in ["BSLightingShaderProperty", "BSEffectShaderProperty", "NiAlphaProperty"] {
                    if ui.menu_item(prop) {
                        ops.push(edit(EditKind::AttachProperty(prop)));
                    }
                }
            }
        }
        if !is_node
            && block_id != 0
            && let Some(parent) = block_ops::find_parent(nif, block_id)
        {
            self.draw_insert_menu(ui, "Insert Sibling", nif_id, parent, ops);
        }
        if ANIM_TYPES.contains(&block.type_name.as_str()) && ui.menu_item("Edit Animation...") {
            ops.push(TreeOp::Action(EditorAction::EditAnimation { nif_id: nif_id.into(), block_id }));
        }
        ui.separator();
        if ui.menu_item_enabled_selected("Remove", None::<&str>, false, block_id != 0) {
            ops.push(edit(EditKind::Remove));
        }
    }

    fn apply(&mut self, ctx: &mut PanelCtx, op: TreeOp) {
        match op {
            TreeOp::Action(action) => ctx.actions.push(action),
            TreeOp::Insert { nif_id, type_name, parent } => {
                let action = ctx.nif_mut(&nif_id).map(|nif| block_ops::insert_block(nif, &type_name, Some(parent)));
                ctx.push_snapshot(&nif_id, action);
            }
            TreeOp::Edit { nif_id, block_id, kind } => self.apply_edit(ctx, &nif_id, block_id, kind),
        }
    }

    /// Runs one context-menu edit; an edit that changed nothing pushes no undo entry.
    pub fn apply_edit(&mut self, ctx: &mut PanelCtx, nif_id: &str, block_id: usize, kind: EditKind) {
        if kind == EditKind::Copy {
            let branch = ctx.nif(nif_id).map(|n| block_ops::copy_branch(n, block_id)).unwrap_or_default();
            self.clipboard = (!branch.is_empty()).then_some(branch);
            return;
        }
        let clipboard = self.clipboard.as_deref();
        let Some(nif) = ctx.registry.get_session_mut(nif_id).map(|s| &mut s.nif) else { return };
        let action = match kind {
            EditKind::Copy => None,
            EditKind::Paste { into_node } => clipboard.and_then(|b| block_ops::paste_branch(nif, b, into_node.then_some(block_id))),
            EditKind::Duplicate => block_ops::duplicate_branch(nif, block_id),
            EditKind::Move(dir) => block_ops::move_in_parent(nif, block_id, dir),
            EditKind::AttachProperty(prop) => block_ops::attach_property(nif, block_id, prop),
            EditKind::Remove => block_ops::remove_block(nif, block_id),
            EditKind::RemoveCollision => {
                let mut action = SnapshotAction::new(format!("Remove collision on {block_id}"));
                action.capture_before(nif);
                let result = remove_collision(nif, block_id);
                if !result.success {
                    ctx.actions.push(EditorAction::Status(result.description));
                    return;
                }
                action.capture_after(nif);
                Some(action)
            }
        };
        ctx.push_snapshot(nif_id, action);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Copy,
    Paste { into_node: bool },
    Duplicate,
    Move(i32),
    AttachProperty(&'static str),
    Remove,
    RemoveCollision,
}

enum TreeOp {
    Action(EditorAction),
    Insert { nif_id: String, type_name: String, parent: usize },
    Edit { nif_id: String, block_id: usize, kind: EditKind },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::test_support::Harness;

    /// root(0) -> node(1) "Weapon" -> shape(2) -> shader(3).
    fn sample() -> NifFile {
        let mut nif = NifFile::new("fo4");
        let node = nif.add_block("NiNode", None);
        nif.blocks[node].set_field("Name", NifValue::String("Weapon".into()));
        let shape = nif.add_block("BSTriShape", None);
        let shader = nif.add_block("BSLightingShaderProperty", None);
        nif.blocks[shape].set_field("Shader Property", NifValue::Ref(shader as i32));
        nif.blocks[node].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        nif.blocks[0].set_field("Children", NifValue::Array(vec![NifValue::Ref(node as i32), NifValue::Ref(-1)]));
        nif
    }

    #[test]
    fn refs_filter_and_expand_path() {
        let nif = sample();
        assert_eq!(ref_fields(&nif.blocks[0]), [("Children".to_owned(), vec![1])]);
        assert_eq!(ref_fields(&nif.blocks[2]).iter().find(|(f, _)| f == "Shader Property").unwrap().1, [3]);
        assert!(block_matches_filter(&nif, 0, "weapon"));
        assert!(block_matches_filter(&nif, 0, "lightingshader"));
        assert!(!block_matches_filter(&nif, 2, "weapon"));
        assert_eq!(expand_path_to(&nif, 3), BTreeSet::from([0, 1, 2, 3]));
        // Selecting a node (a tree click included) opens its ancestors only, so it can still be collapsed.
        let mut panel = SceneTreePanel::default();
        panel.on_selection_changed(Some(&nif), Some(2));
        assert_eq!(panel.expand_path, BTreeSet::from([0, 1]));
        assert_eq!(block_label(&nif, &nif.blocks[1], true).0, "[H] [1] NiNode: \"Weapon\"");
        assert_eq!(shape_collision_parent_id(&nif, 2), Some(1));
        assert_eq!(category_color(categorize_block_type("BSTriShape", Some(&SCHEMA))), [0.6, 0.9, 0.6, 1.0]);
    }

    #[test]
    fn copy_paste_and_remove_are_undoable() {
        let mut h = Harness::new(sample());
        let mut panel = SceneTreePanel::default();
        panel.apply_edit(&mut h.ctx(), "main", 2, EditKind::Copy);
        assert!(panel.has_clipboard() && h.undo.undo_len() == 0);
        panel.apply_edit(&mut h.ctx(), "main", 1, EditKind::Paste { into_node: true });
        assert_eq!(h.nif().blocks.len(), 6);
        assert_eq!(h.actions, [EditorAction::RebuildScene]);
        panel.apply_edit(&mut h.ctx(), "main", 1, EditKind::Remove);
        assert_eq!(h.nif().blocks.len(), 1);
        h.undo.undo(&mut h.registry);
        h.undo.undo(&mut h.registry);
        assert_eq!(h.nif().blocks.len(), 4);
        panel.apply_edit(&mut h.ctx(), "main", 0, EditKind::Remove);
        assert_eq!(h.undo.undo_len(), 0);
    }
}
