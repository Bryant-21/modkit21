use std::collections::HashMap;

use nif_core::skinning::brushes::PaintMode;
use nif_core::skinning::partitions::{
    BODY_PART_IDS, generate_ssf_path, rebuild_fo4_segments_from_body_parts,
    sync_fo4_segments_from_ids,
};
use nif_core::skinning::{SegmentInfo, SubSegmentInfo};
use ui_kit::dear_app::imgui::{Condition, MouseButton, StyleColor, Ui, WindowFlags};
use ui_kit::widgets::{scaled, semantic_color};

use crate::app::{BrushType, DisplayMode, WeightPainterApp, segment_color};

pub const TRANSFER_POPUP: &str = "Transfer Weights##popup";
const TRANSFER_METHODS: [(&str, &str); 3] = [
    ("Barycentric", "barycentric"),
    ("Proximity", "proximity"),
    ("Hybrid", "hybrid"),
];
const TRANSFER_DESCRIPTIONS: [&str; 3] = [
    "Projects target vertices onto source triangles for precise weight interpolation.",
    "Uses nearest source vertices weighted by inverse distance.",
    "Barycentric with proximity fallback for distant vertices (recommended).",
];
pub const BRUSHES: [(&str, BrushType); 9] = [
    ("Paint", BrushType::Paint),
    ("Smooth", BrushType::Smooth),
    ("Blur", BrushType::Blur),
    ("Gradient", BrushType::Gradient),
    ("Mirror", BrushType::Mirror),
    ("Flood", BrushType::Flood),
    ("Segment", BrushType::Segment),
    ("Mask", BrushType::Mask),
    ("Unmask", BrushType::Unmask),
];

/// First name listed for a body part id, else `Part <id>`.
pub fn part_name(id: i64) -> String {
    BODY_PART_IDS
        .iter()
        .find(|(_, pid)| i64::from(*pid) == id)
        .map_or_else(|| format!("Part {id}"), |(name, _)| (*name).to_owned())
}

fn body_part_items() -> Vec<(&'static str, i32)> {
    let mut items = BODY_PART_IDS.to_vec();
    items.sort_by_key(|(_, pid)| *pid);
    items
}

pub fn vertex_counts(app: &WeightPainterApp) -> Vec<usize> {
    let Some(sd) = &app.skin_data else {
        return Vec::new();
    };
    let mut counts = vec![0; sd.bone_names.len()];
    for (w, b) in sd.weights.iter().zip(&sd.bone_indices) {
        let mut seen = Vec::new();
        for (wj, bj) in w.iter().zip(b) {
            if *wj > 0.0
                && let Some(c) = usize::try_from(*bj).ok().filter(|i| *i < counts.len())
                && !seen.contains(&c)
            {
                seen.push(c);
                counts[c] += 1;
            }
        }
    }
    counts
}

#[derive(Default)]
pub struct BoneTreePanel {
    pub filter: String,
}

impl BoneTreePanel {
    pub fn draw(&mut self, ui: &Ui, app: &mut WeightPainterApp) {
        let Some(sd) = &app.skin_data else {
            ui.text_disabled("No mesh loaded");
            return;
        };
        let names = sd.bone_names.clone();
        let parents = sd.bone_parents.clone();
        let counts = vertex_counts(app);
        let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut roots = Vec::new();
        if parents.len() == names.len() && !parents.is_empty() {
            for (i, p) in parents.iter().enumerate() {
                match usize::try_from(*p) {
                    Ok(p) => children.entry(p).or_default().push(i),
                    Err(_) => roots.push(i),
                }
            }
        } else {
            roots = (0..names.len()).collect();
        }

        let all = app.display_mode == DisplayMode::AllWeights;
        if ui.button_with_size(if all { "Single Bone" } else { "All Bones" }, [-1.0, 0.0]) {
            app.set_display_mode(if all { DisplayMode::Weights } else { DisplayMode::AllWeights });
        }
        if all {
            ui.text_disabled("Showing all bone influences");
        }
        ui.spacing();
        ui.input_text("Filter##bone_filter_wp", &mut self.filter).build();
        ui.separator();

        let filter = self.filter.trim().to_lowercase();
        let mut clicked = None;
        ui.child_window("##bone_list_scroll_wp").size([0.0, -scaled(ui, 30.0)]).build(ui, || {
            if filter.is_empty() {
                for &root in &roots {
                    draw_bone_node(ui, root, &names, &parents, &children, &counts, app.selected_bone_idx, &mut clicked);
                }
            } else {
                for (i, name) in names.iter().enumerate() {
                    if !name.to_lowercase().contains(&filter) {
                        continue;
                    }
                    let selected = i as i32 == app.selected_bone_idx;
                    let _c = selected.then(|| ui.push_style_color(StyleColor::Text, semantic_color(ui, "accent")));
                    let label = format!("{name} ({})##bone_{i}", counts.get(i).copied().unwrap_or(0));
                    if ui.selectable_config(label).selected(selected).build() {
                        clicked = Some(i);
                    }
                }
            }
        });
        if let Some(i) = clicked {
            app.select_bone(i as i32);
            if app.display_mode == DisplayMode::AllWeights {
                app.set_display_mode(DisplayMode::Weights);
            }
        }

        let has_sel = app.selected_bone_idx >= 0;
        let has_clip = app.copied_weights.is_some();
        {
            let _d = ui.begin_disabled_with_cond(!has_sel);
            if ui.button("Copy##bone_copy") {
                app.copy_bone_weights();
            }
            ui.set_item_tooltip("Copy weights from selected bone (Ctrl+C)");
        }
        ui.same_line();
        let clip_tip = if has_clip {
            format!("Paste weights from {} (Ctrl+V)", app.copied_bone_name)
        } else {
            "Copy a bone's weights first".into()
        };
        {
            let _d = ui.begin_disabled_with_cond(!(has_sel && has_clip));
            if ui.button("Paste##bone_paste") {
                app.paste_bone_weights();
            }
            ui.set_item_tooltip(&clip_tip);
        }
        ui.same_line();
        {
            let can_swap = has_sel && has_clip && app.copied_bone_idx != app.selected_bone_idx;
            let _d = ui.begin_disabled_with_cond(!can_swap);
            if ui.button("Swap##bone_swap") {
                app.swap_bone_weights();
            }
            ui.set_item_tooltip(if has_clip {
                format!("Swap weights: {} <-> selected", app.copied_bone_name)
            } else {
                "Copy a bone's weights first".into()
            });
        }
        ui.separator();
        ui.text(format!("{} bones", names.len()));
        if !app.selected_bone_name.is_empty() {
            ui.same_line();
            ui.text(format!("| Selected: {}", app.selected_bone_name));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bone_node(
    ui: &Ui,
    idx: usize,
    names: &[String],
    parents: &[i32],
    children: &HashMap<usize, Vec<usize>>,
    counts: &[usize],
    selected_idx: i32,
    clicked: &mut Option<usize>,
) {
    let kids = children.get(&idx).map_or(&[][..], Vec::as_slice);
    let selected = idx as i32 == selected_idx;
    let label = format!("{} ({})##bone_{idx}", names[idx], counts.get(idx).copied().unwrap_or(0));
    let mut node = ui
        .tree_node_config(label)
        .open_on_arrow(true)
        .span_avail_width(true)
        .leaf(kids.is_empty())
        .selected(selected);
    if parents.get(idx).is_some_and(|p| *p < 0) {
        node = node.opened(true, Condition::Once);
    }
    let token = {
        let _c = selected.then(|| ui.push_style_color(StyleColor::Text, semantic_color(ui, "accent")));
        node.push()
    };
    if ui.is_item_clicked_with_button(MouseButton::Left) {
        *clicked = Some(idx);
    }
    if token.is_some() {
        for &child in kids {
            draw_bone_node(ui, child, names, parents, children, counts, selected_idx, clicked);
        }
    }
}

#[derive(Default)]
pub struct BrushPanel;

impl BrushPanel {
    pub fn draw(&mut self, ui: &Ui, app: &mut WeightPainterApp) {
        ui.text("Brush Type");
        for (i, (label, brush)) in BRUSHES.into_iter().enumerate() {
            if i > 0 {
                ui.same_line();
                let width = ui.calc_text_size(label)[0] + ui.clone_style().frame_padding()[0] * 2.0;
                if ui.content_region_avail()[0] < width {
                    ui.new_line();
                }
            }
            let selected = app.brush_type == brush;
            let _c = selected.then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
            if ui.button(format!("{label}##brush_{}", label.to_lowercase())) {
                select_brush(app, brush);
            }
            ui.set_item_tooltip(format!("Shortcut: {}", i + 1));
        }
        ui.separator();
        ui.slider("Radius", 0.1, 50.0, &mut app.brush_radius);
        ui.slider("Strength", 0.0, 1.0, &mut app.brush_strength);
        ui.slider("Falloff", 0.01, 1.0, &mut app.brush_falloff);
        ui.separator();

        if app.brush_type == BrushType::Paint {
            ui.text("Mode");
            for (i, (label, mode)) in [
                ("Add", PaintMode::Add),
                ("Subtract", PaintMode::Subtract),
                ("Set", PaintMode::Set),
            ]
            .into_iter()
            .enumerate()
            {
                if i > 0 {
                    ui.same_line();
                }
                let _c = (app.paint_mode == mode).then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
                if ui.button(format!("{label}##mode_{}", label.to_lowercase())) {
                    app.paint_mode = mode;
                }
            }
            ui.separator();
        }
        if app.brush_type == BrushType::Segment {
            let id = app.selected_segment_id;
            if id >= 0 {
                let [r, g, b] = segment_color(id);
                ui.text_colored([r, g, b, 1.0], format!("Target: {} [{id}]", part_name(i64::from(id))));
            } else {
                ui.text_colored(semantic_color(ui, "error"), "Select a segment in the Segments panel first");
            }
            ui.separator();
        }

        ui.checkbox("Auto-normalize", &mut app.auto_normalize);
        ui.checkbox("Mirror X", &mut app.mirror_x);
        ui.checkbox("Wireframe", &mut app.show_wireframe);
        ui.checkbox("Segment Edges", &mut app.show_segment_edges);
        ui.set_item_tooltip("Show segment boundaries over weight view (B)");
        if ui.checkbox("Show Mask", &mut app.show_mask) {
            app.dirty.mask = true;
        }
        ui.set_item_tooltip("Shortcut: M");
        {
            let _d = ui.begin_disabled_with_cond(app.mask.is_none());
            if ui.button("Clear Mask") {
                app.clear_mask();
            }
            ui.same_line();
            if ui.button("Invert Mask") {
                app.invert_mask();
            }
        }
        ui.separator();
        {
            let _d = ui.begin_disabled_with_cond(!app.undo.can_undo());
            if ui.button("Undo (Ctrl+Z)") {
                app.undo();
            }
        }
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!app.undo.can_redo());
            if ui.button("Redo (Ctrl+Y)") {
                app.redo();
            }
        }
        ui.separator();

        ui.spacing();
        ui.text("Transfer Weights");
        {
            let _d = ui.begin_disabled_with_cond(app.skin_data.is_none());
            if ui.button_with_size("Transfer Weights...", [-1.0, 0.0]) {
                app.show_transfer_dialog = true;
            }
        }
        if app.skin_data.is_none() {
            ui.set_item_tooltip("Import a mesh first");
        }
        draw_transfer_popup(ui, app);
    }
}

pub fn select_brush(app: &mut WeightPainterApp, brush: BrushType) {
    app.brush_type = brush;
    if brush != BrushType::Gradient {
        app.gradient_pending = false;
        app.gradient_start = None;
    }
    if brush == BrushType::Segment {
        app.set_display_mode(DisplayMode::Segments);
    }
}

/// Opened by `show_transfer_dialog` (Brush panel or File menu).
pub fn draw_transfer_popup(ui: &Ui, app: &mut WeightPainterApp) {
    if std::mem::take(&mut app.show_transfer_dialog) {
        app.transfer_stats.clear();
        ui.open_popup(TRANSFER_POPUP);
    }
    let Some(_popup) = ui
        .begin_modal_popup_config(TRANSFER_POPUP)
        .flags(WindowFlags::ALWAYS_AUTO_RESIZE)
        .begin()
    else {
        return;
    };
    ui.text("Source Mesh");
    ui.separator();
    let reference = app
        .reference_skin
        .as_ref()
        .map(|r| (r.num_vertices(), r.bone_names.len()));
    if ui.radio_button("Use Reference Body", !app.transfer_from_file) {
        app.transfer_from_file = false;
    }
    if reference.is_none() {
        ui.same_line();
        ui.text_disabled("(not loaded)");
    }
    if ui.radio_button("Browse NIF File", app.transfer_from_file) {
        app.transfer_from_file = true;
    }
    if app.transfer_from_file {
        ui.indent();
        ui.set_next_item_width(-scaled(ui, 80.0));
        ui.input_text("##transfer_path", &mut app.transfer_file_path).build();
        ui.same_line();
        if ui.button("Browse##transfer")
            && let Some(p) = ui_kit::dialogs::pick_file("Transfer Source", &[("NIF files", "*.nif"), ("All files", "*.*")], "")
        {
            app.transfer_file_path = p.to_string_lossy().into_owned();
        }
        ui.unindent();
    } else if let Some((v, b)) = reference {
        ui.indent();
        ui.text_disabled(format!("Reference body ({v} verts, {b} bones)"));
        ui.unindent();
    }
    ui.spacing();
    ui.text("Method");
    ui.separator();
    for (i, (label, _)) in TRANSFER_METHODS.iter().enumerate() {
        if ui.radio_button(format!("{label}##xfer_method"), app.transfer_method == i) {
            app.transfer_method = i;
        }
        if i < TRANSFER_METHODS.len() - 1 {
            ui.same_line();
        }
    }
    ui.text_wrapped(TRANSFER_DESCRIPTIONS[app.transfer_method]);
    ui.spacing();
    ui.text("Options");
    ui.separator();
    ui.input_text("Bone Filter", &mut app.transfer_bone_filter).build();
    ui.set_item_tooltip("Only transfer bones whose names contain this text (leave empty for all)");
    ui.checkbox("Transfer Segments", &mut app.transfer_segments);
    ui.set_item_tooltip("Re-assign segment IDs based on transferred bone weights");
    if let Some(sd) = &app.skin_data {
        ui.spacing();
        ui.text_disabled(format!("Target: {} vertices", sd.num_vertices()));
        if let (false, Some((v, b))) = (app.transfer_from_file, reference) {
            ui.text_disabled(format!("Source: {v} vertices, {b} bones"));
        }
    }
    if !app.transfer_stats.is_empty() {
        ui.spacing();
        ui.text_colored(semantic_color(ui, "success"), format!("Result: {}", app.transfer_stats));
    }
    ui.spacing();
    ui.separator();
    let can_transfer = app.skin_data.is_some()
        && if app.transfer_from_file {
            !app.transfer_file_path.trim().is_empty()
        } else {
            reference.is_some()
        };
    {
        let _d = ui.begin_disabled_with_cond(!can_transfer);
        if ui.button_with_size("Transfer", [scaled(ui, 120.0), 0.0]) {
            let path = app.transfer_from_file.then(|| std::path::PathBuf::from(app.transfer_file_path.trim()));
            let (method, filter, segments) = (
                TRANSFER_METHODS[app.transfer_method].1,
                app.transfer_bone_filter.clone(),
                app.transfer_segments,
            );
            app.transfer_weights_from_mesh(path.as_deref(), method, &filter, segments);
        }
    }
    ui.same_line();
    if ui.button_with_size("Close", [scaled(ui, 120.0), 0.0]) {
        ui.close_current_popup();
    }
}

fn swatch(ui: &Ui, id: i32) {
    let [r, g, b] = segment_color(id);
    let pos = ui.cursor_screen_pos();
    ui.get_window_draw_list()
        .add_rect([pos[0], pos[1]], [pos[0] + scaled(ui, 10.0), pos[1] + scaled(ui, 10.0)], [r, g, b, 1.0])
        .filled(true)
        .build();
    ui.dummy([scaled(ui, 14.0), scaled(ui, 10.0)]);
    ui.same_line();
}

enum SegmentAction {
    Select(i32, i32),
    AddSub(usize),
    Delete(usize),
    SetPart(usize, i32),
    DeleteSub(usize, usize),
    SetSubPart(usize, usize, i32),
}

/// Selection is `(segment, sub-segment)`, -1 for none.
pub struct SegmentPanel {
    pub selected_seg: i32,
    pub selected_subseg: i32,
}

impl Default for SegmentPanel {
    fn default() -> Self {
        Self {
            selected_seg: -1,
            selected_subseg: -1,
        }
    }
}

impl SegmentPanel {
    pub fn draw(&mut self, ui: &Ui, app: &mut WeightPainterApp) {
        let Some(sd) = app.skin_data.as_mut() else {
            ui.text_disabled("No mesh loaded");
            return;
        };
        let has_segments = !sd.segments.is_empty();
        if has_segments {
            ui.text_disabled(format!("FO4 Segments ({})", sd.segments.len()));
            ui.set_next_item_width(-scaled(ui, 80.0));
            let mut ssf = sd.ssf_file.clone();
            if ui
                .input_text("##ssf_path", &mut ssf)
                .enter_returns_true(true)
                .build()
            {
                sd.ssf_file = ssf;
                app.modified = true;
            }
            ui.same_line();
            if ui.button("Auto##ssf_auto") && !app.file_path.is_empty() {
                sd.ssf_file = generate_ssf_path(&app.file_path);
                app.modified = true;
            }
            if ui.is_item_hovered() {
                ui.tooltip_text("Generate SSF path from NIF filename");
            }
        } else {
            ui.text_disabled("Flat Segments (Skyrim)");
        }
        ui.separator();

        let mut action = None;
        let (sel_seg, sel_sub) = (self.selected_seg, self.selected_subseg);
        let selected_segment_id = app.selected_segment_id;
        let sd = app.skin_data.as_ref().expect("checked above");
        ui.child_window("##segment_tree_scroll").size([0.0, -scaled(ui, 120.0)]).build(ui, || {
            if has_segments {
                draw_segment_tree(ui, &sd.segments, sel_seg, sel_sub, &mut action);
            } else {
                draw_flat_segments(ui, &sd.segment_ids, selected_segment_id, &mut action);
            }
        });
        ui.separator();
        let total = sd.num_triangles();
        if has_segments {
            let assigned: i64 = sd.segments.iter().map(|s| s.num_primitives).sum();
            ui.text(format!(
                "Total: {total} tris | Segments: {} ({assigned} assigned)",
                sd.segments.len()
            ));
        } else {
            let unassigned = sd.segment_ids.iter().filter(|&&s| s == -1).count();
            ui.text(format!("Total: {total} tris, {} assigned", total - unassigned));
        }
        ui.separator();
        if let Some(action) = action {
            self.apply(app, action);
        }
        self.draw_actions(ui, app, has_segments);
    }

    fn apply(&mut self, app: &mut WeightPainterApp, action: SegmentAction) {
        match action {
            SegmentAction::Select(seg, sub) => {
                if app.skin_data.as_ref().is_none_or(|sd| sd.segments.is_empty()) {
                    // Flat list: a click toggles the segment id directly.
                    app.select_segment(if app.selected_segment_id == seg { -1 } else { seg });
                    return;
                }
                if self.selected_seg == seg && self.selected_subseg == sub {
                    (self.selected_seg, self.selected_subseg) = (-1, -1);
                    app.select_segment(-1);
                } else {
                    (self.selected_seg, self.selected_subseg) = (seg, sub);
                    app.select_segment(seg);
                }
            }
            SegmentAction::AddSub(seg) => {
                app.push_undo("Add Sub-Segment");
                if let Some(s) = app.skin_data.as_mut().and_then(|sd| sd.segments.get_mut(seg)) {
                    s.sub_segments.push(SubSegmentInfo::new(0, 0, 30));
                }
                app.modified = true;
                app.dirty.segments = true;
            }
            SegmentAction::Delete(seg) => {
                app.push_undo("Delete Segment");
                if let Some(sd) = app.skin_data.as_mut().filter(|sd| seg < sd.segments.len()) {
                    sd.segments.remove(seg);
                    let seg = seg as i32;
                    for id in &mut sd.segment_ids {
                        if *id == seg {
                            *id = -1;
                        } else if *id > seg {
                            *id -= 1;
                        }
                    }
                    if self.selected_seg == seg {
                        (self.selected_seg, self.selected_subseg) = (-1, -1);
                        app.select_segment(-1);
                    } else if self.selected_seg > seg {
                        self.selected_seg -= 1;
                    }
                }
                app.modified = true;
                app.dirty.mesh = true;
            }
            SegmentAction::SetPart(seg, pid) => {
                app.push_undo("Set Body Part");
                if let Some(s) = app.skin_data.as_mut().and_then(|sd| sd.segments.get_mut(seg)) {
                    s.user_index = i64::from(pid);
                    for sub in &mut s.sub_segments {
                        sub.user_index = i64::from(pid);
                    }
                }
                app.modified = true;
                app.dirty.segments = true;
            }
            SegmentAction::DeleteSub(seg, sub) => {
                app.push_undo("Delete Sub-Segment");
                if let Some(subs) = app
                    .skin_data
                    .as_mut()
                    .and_then(|sd| sd.segments.get_mut(seg))
                    .map(|s| &mut s.sub_segments)
                    .filter(|subs| sub < subs.len())
                {
                    subs.remove(sub);
                    let (seg, sub) = (seg as i32, sub as i32);
                    if self.selected_seg == seg && self.selected_subseg == sub {
                        self.selected_subseg = -1;
                        app.select_segment(-1);
                    } else if self.selected_seg == seg && self.selected_subseg > sub {
                        self.selected_subseg -= 1;
                    }
                }
                app.modified = true;
                app.dirty.segments = true;
            }
            SegmentAction::SetSubPart(seg, sub, pid) => {
                app.push_undo("Set Sub-Segment Body Part");
                if let Some(s) = app
                    .skin_data
                    .as_mut()
                    .and_then(|sd| sd.segments.get_mut(seg))
                    .and_then(|s| s.sub_segments.get_mut(sub))
                {
                    s.user_index = i64::from(pid);
                }
                app.modified = true;
                app.dirty.segments = true;
            }
        }
    }

    fn draw_actions(&mut self, ui: &Ui, app: &mut WeightPainterApp, has_segments: bool) {
        let Some(sd) = &app.skin_data else {
            return;
        };
        let has_bones = !sd.bone_names.is_empty();
        let has_assigned = sd.segment_ids.iter().any(|&s| s >= 0);
        let has_ref = app.reference_skin.is_some();
        if has_segments {
            if ui.button_with_size("Add Segment", [-1.0, 0.0]) {
                app.push_undo("Add Segment");
                if let Some(sd) = app.skin_data.as_mut() {
                    sd.segments.push(SegmentInfo::default());
                }
                app.modified = true;
                app.dirty.segments = true;
            }
            ui.spacing();
        }
        {
            let _d = ui.begin_disabled_with_cond(!has_bones);
            if ui.button_with_size("Auto-assign from Bones", [-1.0, 0.0]) {
                app.auto_assign_segments("bones");
            }
        }
        if !has_bones {
            ui.set_item_tooltip("Requires bone names in the mesh");
        }
        {
            let _d = ui.begin_disabled_with_cond(!has_ref);
            if ui.button_with_size("Auto-assign from Reference", [-1.0, 0.0]) {
                app.auto_assign_segments("reference");
            }
        }
        if !has_ref {
            ui.set_item_tooltip("Requires a loaded reference body");
        }
        ui.spacing();
        {
            let _d = ui.begin_disabled_with_cond(!has_assigned);
            if ui.button_with_size("Rebuild Segments from IDs", [-1.0, 0.0]) {
                app.push_undo("Rebuild Segments");
                if let Some(sd) = app.skin_data.as_mut() {
                    let result = if sd.segments.is_empty() {
                        let ids = sd.segment_ids.clone();
                        rebuild_fo4_segments_from_body_parts(sd, &ids).map(|(segments, ids)| {
                            sd.segments = segments;
                            sd.segment_ids = ids;
                        })
                    } else {
                        sync_fo4_segments_from_ids(sd).map(|segments| sd.segments = segments)
                    };
                    if let Err(err) = result {
                        app.status_text = format!("Rebuild failed: {err}");
                    }
                }
                app.modified = true;
                app.dirty.mesh = true;
            }
        }
        if ui.is_item_hovered() {
            ui.tooltip_text(
                "Rebuild FO4 segment hierarchy from painted segment IDs.\nUse after auto-assign or segment painting.",
            );
        }
        ui.spacing();
        ui.separator();
        let segment_view = app.display_mode == DisplayMode::Segments;
        if ui.button_with_size(
            if segment_view { "Hide Segment View" } else { "Show Segment View" },
            [-1.0, 0.0],
        ) {
            if segment_view {
                app.selected_segment_id = -1;
                app.set_display_mode(DisplayMode::Weights);
            } else {
                app.set_display_mode(DisplayMode::Segments);
            }
        }
    }
}

fn draw_segment_tree(ui: &Ui, segments: &[SegmentInfo], sel_seg: i32, sel_sub: i32, action: &mut Option<SegmentAction>) {
    for (si, seg) in segments.iter().enumerate() {
        swatch(ui, si as i32);
        let label = format!(
            "Segment {si} ({} tris, {} sub)##seg_{si}",
            seg.num_primitives,
            seg.sub_segments.len()
        );
        let token = ui
            .tree_node_config(label)
            .open_on_arrow(true)
            .span_avail_width(true)
            .leaf(seg.sub_segments.is_empty())
            .selected(sel_seg == si as i32 && sel_sub == -1)
            .push();
        if ui.is_item_clicked_with_button(MouseButton::Left) {
            *action = Some(SegmentAction::Select(si as i32, -1));
        }
        if let Some(_ctx) = ui.begin_popup_context_item() {
            if ui.menu_item("Add Sub-Segment") {
                *action = Some(SegmentAction::AddSub(si));
            }
            if ui.menu_item("Delete Segment") {
                *action = Some(SegmentAction::Delete(si));
            }
            ui.separator();
            if let Some(_menu) = ui.begin_menu("Set Body Part") {
                for (name, pid) in body_part_items() {
                    if ui.menu_item(format!("{name} ({pid})")) {
                        *action = Some(SegmentAction::SetPart(si, pid));
                    }
                }
            }
        }
        if token.is_none() {
            continue;
        }
        for (ssi, sub) in seg.sub_segments.iter().enumerate() {
            swatch(ui, si as i32);
            let mut label = format!(
                "{} [{}] ({} tris)",
                part_name(sub.user_index),
                sub.user_index,
                sub.num_primitives
            );
            if sub.bone_id != 0xFFFF_FFFF {
                label += &format!(" bone=0x{:08X}", sub.bone_id);
            }
            let _leaf = ui
                .tree_node_config(format!("{label}##sseg_{si}_{ssi}"))
                .leaf(true)
                .span_avail_width(true)
                .selected(sel_seg == si as i32 && sel_sub == ssi as i32)
                .push();
            if ui.is_item_clicked_with_button(MouseButton::Left) {
                *action = Some(SegmentAction::Select(si as i32, ssi as i32));
            }
            if let Some(_ctx) = ui.begin_popup_context_item() {
                if ui.menu_item("Delete Sub-Segment") {
                    *action = Some(SegmentAction::DeleteSub(si, ssi));
                }
                ui.separator();
                if let Some(_menu) = ui.begin_menu("Set Body Part") {
                    for (name, pid) in body_part_items() {
                        if ui.menu_item(format!("{name} ({pid})")) {
                            *action = Some(SegmentAction::SetSubPart(si, ssi, pid));
                        }
                    }
                }
            }
        }
    }
}

fn draw_flat_segments(ui: &Ui, ids: &[i32], selected: i32, action: &mut Option<SegmentAction>) {
    let mut unique: Vec<i32> = ids.iter().copied().filter(|&s| s != -1).collect();
    unique.sort_unstable();
    unique.dedup();
    for &id in &unique {
        let count = ids.iter().filter(|&&s| s == id).count();
        swatch(ui, id);
        if ui
            .selectable_config(format!("Segment {id} ({count} tris)##seg_{id}"))
            .selected(id == selected)
            .build()
        {
            *action = Some(SegmentAction::Select(id, -1));
        }
    }
    let unassigned = ids.iter().filter(|&&s| s == -1).count();
    if unassigned > 0 {
        ui.text_colored(semantic_color(ui, "error"), format!("Unassigned: {unassigned} tris"));
    }
    if unique.is_empty() && unassigned == 0 {
        ui.text_disabled("No segment data");
    }
}
