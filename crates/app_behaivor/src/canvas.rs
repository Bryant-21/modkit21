use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use dear_node_editor::{EditorContext, LinkId, NodeEditorFrame, NodeEditorUiExt, NodeId, PinId, PinKind, StyleColor as NeColor, StyleVar};
use indexmap::IndexMap;
use ui_kit::dear_app::imgui::{DragDropTargetFlags, DrawFlags, StyleColor, Ui};

use crate::graph::{GraphModel, Node, py_int};
use crate::node_types;

/// Node colour themes (`nodeColorID`), shared with the property editor.
pub const COLOR_THEMES: [[u8; 3]; 18] = [
    [80, 80, 80],
    [100, 140, 200],
    [60, 80, 140],
    [180, 80, 80],
    [140, 80, 160],
    [100, 60, 100],
    [60, 160, 100],
    [80, 140, 80],
    [140, 100, 60],
    [200, 140, 60],
    [200, 200, 80],
    [80, 160, 180],
    [200, 100, 120],
    [160, 120, 180],
    [100, 180, 160],
    [180, 160, 100],
    [120, 100, 80],
    [60, 120, 100],
];

pub const COLOR_THEME_NAMES: [&str; 18] = [
    "Default", "Blue", "Deep Blue", "Red", "Purple", "Eggplant", "Emerald", "Green", "Brown", "Orange", "Yellow", "Cerulean",
    "Rose", "Lavender", "Teal", "Sand", "Mocha", "Forest",
];

pub const DRAG_PAYLOAD: &str = "NODE_TYPE";
const INPUT_PIN_OFFSET: i64 = 50;
const PIN_ICON_SIZE: f32 = 12.0;
const SEGMENTS: std::num::NonZeroUsize = std::num::NonZeroUsize::new(12).unwrap();

/// Output pin `node*100 + port`, input pin `node*100 + 50 + port`.
pub fn output_pin(node_id: i64, port: i64) -> i64 {
    node_id * 100 + port
}

pub fn input_pin(node_id: i64, port: i64) -> i64 {
    node_id * 100 + INPUT_PIN_OFFSET + port
}

/// `(node_id, port, is_input)`.
pub fn decode_pin(pin: i64) -> (i64, i64, bool) {
    let (node, rem) = (pin.div_euclid(100), pin.rem_euclid(100));
    if rem >= INPUT_PIN_OFFSET { (node, rem - INPUT_PIN_OFFSET, true) } else { (node, rem, false) }
}

pub fn theme_rgb(color_id: i64) -> [f32; 3] {
    COLOR_THEMES[color_id.rem_euclid(COLOR_THEMES.len() as i64) as usize].map(|c| f32::from(c) / 255.0)
}

fn type_of(node: &Node) -> Option<&'static node_types::NodeType> {
    node.get("nodeTypeID").and_then(py_int).and_then(node_types::get)
}

fn estimate_node_height(node: &Node) -> f64 {
    let rows = type_of(node).map_or(1, |d| d.input_ports.len().max(d.output_ports.len()).max(1));
    let named = node.get("nodeName").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());
    rows as f64 * 28.0 + if named { 70.0 } else { 50.0 }
}

/// Columns by BFS depth from the parentless nodes, each column stacked by parent row and centred on y = 0.
pub fn compute_tree_layout(nodes: &IndexMap<i64, Node>, connections: &[[i64; 3]]) -> BTreeMap<i64, [f64; 2]> {
    const X_SPACING: f64 = 500.0;
    const Y_GAP: f64 = 60.0;
    if nodes.is_empty() {
        return BTreeMap::new();
    }
    let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut has_parent = HashSet::new();
    for &[_, from, to] in connections {
        children.entry(from).or_default().push(to);
        has_parent.insert(to);
    }
    let mut ids: Vec<i64> = nodes.keys().copied().collect();
    ids.sort();
    let mut roots: Vec<i64> = ids.iter().copied().filter(|id| !has_parent.contains(id)).collect();
    if roots.is_empty() {
        roots.push(ids[0]);
    }
    let mut layer_of: HashMap<i64, usize> = HashMap::new();
    let mut parent_of: HashMap<i64, i64> = HashMap::new();
    let mut queue: VecDeque<i64> = VecDeque::new();
    for &r in &roots {
        layer_of.insert(r, 0);
        queue.push_back(r);
    }
    while let Some(id) = queue.pop_front() {
        let depth = layer_of[&id];
        for &child in children.get(&id).into_iter().flatten() {
            if let std::collections::hash_map::Entry::Vacant(slot) = layer_of.entry(child) {
                slot.insert(depth + 1);
                parent_of.insert(child, id);
                queue.push_back(child);
            }
        }
    }
    let mut layers: BTreeMap<usize, Vec<i64>> = BTreeMap::new();
    // Links to missing nodes are skipped.
    for id in ids {
        layers.entry(*layer_of.get(&id).unwrap_or(&0)).or_default().push(id);
    }
    let mut positions: BTreeMap<i64, [f64; 2]> = BTreeMap::new();
    for (layer, members) in &mut layers {
        if *layer > 0 {
            let parent_y = |id: &i64| parent_of.get(id).and_then(|p| positions.get(p)).map_or(0.0, |p| p[1]);
            members.sort_by(|a, b| parent_y(a).total_cmp(&parent_y(b)).then(a.cmp(b)));
        } else {
            members.sort();
        }
        let mut y = 0.0;
        for id in members.iter() {
            positions.insert(*id, [*layer as f64 * X_SPACING, y]);
            y += estimate_node_height(&nodes[id]) + Y_GAP;
        }
        if !members.is_empty() {
            let offset = (y - Y_GAP) / 2.0;
            for id in members.iter() {
                positions.get_mut(id).unwrap()[1] -= offset;
            }
        }
    }
    positions
}

#[derive(Default)]
pub struct GraphCanvas {
    editor: Option<EditorContext>,
    pub selected_node_id: Option<i64>,
    pending_create: Option<i64>,
    pending_drop_pos: Option<[f32; 2]>,
    link_map: HashMap<usize, [i64; 3]>,
    frame_count: u32,
    needs_layout: bool,
    fit_pending: bool,
    layout_runs: u32,
    menu_link: Option<usize>,
    menu_node: Option<i64>,
}

impl GraphCanvas {
    pub fn attach(&mut self, editor: EditorContext) {
        self.editor = Some(editor);
        self.frame_count = 0;
    }

    pub fn has_editor(&self) -> bool {
        self.editor.is_some()
    }

    pub fn request_create_node(&mut self, type_id: i64) {
        self.pending_create = Some(type_id);
    }

    pub fn request_layout(&mut self) {
        self.needs_layout = true;
    }

    /// Pans and zooms to show every node on the next frame; node positions stay as they are.
    pub fn navigate_to_content(&mut self) {
        self.fit_pending = true;
    }

    pub fn layout_runs(&self) -> u32 {
        self.layout_runs
    }

    /// Renders the graph; `dragged_type` is the palette entry being dragged, accepted when dropped here.
    pub fn render(&mut self, ui: &Ui, model: &mut GraphModel, dragged_type: Option<i64>) {
        let Some(editor) = self.editor.take() else {
            ui.text_disabled("Node editor unavailable (the NODE_EDITOR add-on was not attached).");
            return;
        };
        let frame = ui.node_editor(&editor, "BehaviorGraph", [0.0, 0.0]);
        if self.frame_count == 0 || self.needs_layout {
            for (id, [x, y]) in compute_tree_layout(&model.nodes, &model.connections) {
                frame.set_node_position(NodeId::new(id as usize), [x as f32, y as f32]);
            }
            if self.needs_layout {
                self.frame_count = 0;
            }
            self.layout_runs += 1;
            self.needs_layout = false;
        }
        let ids: Vec<i64> = model.nodes.keys().copied().collect();
        for id in ids {
            render_node(ui, &frame, id, &model.nodes[&id], &model.connections);
        }
        self.link_map.clear();
        for (i, &[port, from, to]) in model.connections.iter().enumerate() {
            let link = i + 1;
            frame.link(LinkId::new(link), pin(output_pin(from, port)), pin(input_pin(to, 0)));
            self.link_map.insert(link, [port, from, to]);
        }
        self.handle_create(&frame, model);
        self.handle_delete(&frame, model);
        self.handle_pending_create(ui, &frame, model);
        self.selected_node_id = frame.selected_nodes().first().map(|n| n.raw() as i64);
        self.context_menus(ui, &frame, model);
        if (2..=5).contains(&self.frame_count) || std::mem::take(&mut self.fit_pending) {
            frame.navigate_to_content(0.0);
        }
        self.frame_count += 1;
        frame.end();
        if let Some(target) = ui.drag_drop_target()
            && target.accept_payload_empty(DRAG_PAYLOAD, DragDropTargetFlags::empty()).is_some()
            && let Some(type_id) = dragged_type
        {
            self.pending_create = Some(type_id);
            self.pending_drop_pos = Some(ui.io().mouse_pos());
        }
        self.editor = Some(editor);
    }

    fn handle_create(&self, frame: &NodeEditorFrame, model: &mut GraphModel) {
        let Some(create) = frame.begin_create([1.0, 1.0, 1.0, 1.0], 1.0) else { return };
        if let Some((a, b)) = create.query_new_link()
            && !a.is_null()
            && !b.is_null()
        {
            let (mut from, mut to) = (decode_pin(a.raw() as i64), decode_pin(b.raw() as i64));
            if from.2 && !to.2 {
                std::mem::swap(&mut from, &mut to);
            }
            let valid = !from.2 && to.2 && from.0 != to.0 && model.nodes.contains_key(&from.0) && model.nodes.contains_key(&to.0);
            if !valid {
                create.reject_new_item();
            } else if create.accept_new_item() {
                model.connect(from.0, from.1, to.0);
            }
        }
        create.end();
    }

    fn handle_delete(&mut self, frame: &NodeEditorFrame, model: &mut GraphModel) {
        let Some(delete) = frame.begin_delete() else { return };
        while let Some((link, _, _)) = delete.query_deleted_link() {
            if delete.accept_deleted_item(true)
                && let Some(&[port, from, to]) = self.link_map.get(&link.raw())
            {
                model.disconnect(from, port, to);
            }
        }
        while let Some(node) = delete.query_deleted_node() {
            let id = node.raw() as i64;
            if model.nodes.get(&id).and_then(|n| n.get("nodeTypeID")).and_then(py_int) == Some(0) {
                delete.reject_deleted_item();
                continue;
            }
            if delete.accept_deleted_item(true) {
                model.delete_node(id);
                if self.selected_node_id == Some(id) {
                    self.selected_node_id = None;
                }
            }
        }
        delete.end();
    }

    fn handle_pending_create(&mut self, ui: &Ui, frame: &NodeEditorFrame, model: &mut GraphModel) {
        let Some(type_id) = self.pending_create.take() else { return };
        match node_types::get(type_id) {
            None => log::warn!("Ignoring unknown pending type_id={type_id}"),
            Some(d) if d.metadata_only => log::warn!("Cannot create metadata-only node type={type_id}"),
            Some(_) => match model.create_node(type_id, "", None) {
                Err(e) => log::error!("Failed to create node: {e}"),
                Ok(id) => {
                    let screen = self.pending_drop_pos.take().unwrap_or_else(|| ui.io().mouse_pos());
                    frame.set_node_position(NodeId::new(id as usize), frame.screen_to_canvas(screen));
                }
            },
        }
    }

    fn context_menus(&mut self, ui: &Ui, frame: &NodeEditorFrame, model: &mut GraphModel) {
        let suspended = frame.suspend();
        if let Some(link) = frame.show_link_context_menu() {
            self.menu_link = Some(link.raw());
            ui.open_popup("##LinkContextMenu");
        }
        if let Some(_popup) = ui.begin_popup("##LinkContextMenu") {
            match self.menu_link.and_then(|l| self.link_map.get(&l)).copied() {
                Some([port, from, to]) => {
                    let ports = model.nodes.get(&from).and_then(type_of).map(|d| d.output_ports.as_slice()).unwrap_or_default();
                    let port_name = usize::try_from(port).ok().and_then(|p| ports.get(p)).map_or(format!("port {port}"), |p| p.0.clone());
                    ui.text_disabled(format!("#{from}.{port_name} -> #{to}"));
                    ui.separator();
                    if ui.menu_item("Delete Link") {
                        model.disconnect(from, port, to);
                    }
                }
                None => ui.text_disabled("(unknown link)"),
            }
        }
        if let Some(node) = frame.show_node_context_menu() {
            self.menu_node = Some(node.raw() as i64);
            ui.open_popup("##NodeContextMenu");
        }
        if let Some(_popup) = ui.begin_popup("##NodeContextMenu") {
            match self.menu_node.filter(|id| model.nodes.contains_key(id)) {
                Some(id) => {
                    let defn = type_of(&model.nodes[&id]);
                    ui.text_disabled(format!("{} #{id}", defn.map_or("?", |d| d.class_name.as_str())));
                    ui.separator();
                    if let Some(_menu) = ui.begin_menu("Set Color") {
                        for (ci, name) in COLOR_THEME_NAMES.iter().enumerate() {
                            let [r, g, b] = theme_rgb(ci as i64);
                            let _text = ui.push_style_color(StyleColor::Text, [r, g, b, 1.0]);
                            if ui.menu_item(name) {
                                model.set_node_property(id, "nodeColorID", ci.into());
                            }
                        }
                    }
                    ui.separator();
                    let can_delete = model.nodes[&id].get("nodeTypeID").and_then(py_int) != Some(0);
                    if ui.menu_item_enabled_selected("Delete Node", Some("Del"), false, can_delete) {
                        model.delete_node(id);
                        if self.selected_node_id == Some(id) {
                            self.selected_node_id = None;
                        }
                    }
                }
                None => ui.text_disabled("(no node)"),
            }
        }
        if frame.show_background_context_menu() {
            ui.open_popup("##CanvasContextMenu");
        }
        if let Some(_popup) = ui.begin_popup("##CanvasContextMenu") {
            ui.text_disabled("Add Node");
            ui.separator();
            let mut categories: BTreeMap<&str, Vec<&node_types::NodeType>> = BTreeMap::new();
            let mut types: Vec<&node_types::NodeType> = node_types::all().iter().filter(|t| !t.metadata_only).collect();
            types.sort_by_key(|t| t.type_id);
            for t in types {
                categories.entry(t.category.as_str()).or_default().push(t);
            }
            for (category, members) in categories {
                if let Some(_menu) = ui.begin_menu(category) {
                    for t in members {
                        if ui.menu_item(format!("{}  (#{})", t.class_name, t.type_id)) {
                            self.pending_create = Some(t.type_id);
                        }
                    }
                }
            }
        }
        suspended.resume();
    }
}

fn pin(id: i64) -> PinId {
    PinId::new(id as usize)
}

fn draw_pin_icon(ui: &Ui, is_input: bool, connected: bool, color: [f32; 4]) {
    let [x, y] = ui.cursor_screen_pos();
    let half = PIN_ICON_SIZE * 0.5;
    let center = [x + half, y + half];
    let bg = [0.125, 0.125, 0.15, 1.0];
    let dl = ui.get_window_draw_list();
    if is_input {
        let r = PIN_ICON_SIZE * 0.45;
        let (p1, p2, p3) = ([center[0] - r * 0.6, center[1] - r], [center[0] + r, center[1]], [center[0] - r * 0.6, center[1] + r]);
        if connected {
            dl.add_triangle(p1, p2, p3, color).filled(true).build();
        } else {
            dl.add_triangle(p1, p2, p3, bg).filled(true).build();
            dl.add_triangle(p1, p2, p3, color).thickness(1.5).build();
        }
    } else {
        let r = PIN_ICON_SIZE * 0.35;
        if connected {
            dl.add_circle(center, r, color).filled(true).num_segments(SEGMENTS).build();
        } else {
            dl.add_circle(center, r, bg).filled(true).num_segments(SEGMENTS).build();
            dl.add_circle(center, r, color).num_segments(SEGMENTS).thickness(1.5).build();
        }
    }
    ui.dummy([PIN_ICON_SIZE, PIN_ICON_SIZE]);
}

fn render_node(ui: &Ui, frame: &NodeEditorFrame, id: i64, node: &Node, connections: &[[i64; 3]]) {
    let defn = type_of(node);
    let [r, g, b] = theme_rgb(node.get("nodeColorID").and_then(py_int).unwrap_or(0));
    let header_color = [r, g, b, 0.90];
    let pin_color = [(r + 0.3).min(1.0), (g + 0.3).min(1.0), (b + 0.3).min(1.0), 1.0];
    let (rounding, padding) = (6.0, [8.0, 8.0, 8.0, 4.0]);
    let colors = [
        frame.push_style_color(NeColor::NodeBackground, [r * 0.3, g * 0.3, b * 0.3, 0.85]),
        frame.push_style_color(NeColor::NodeBorder, [r * 0.7, g * 0.7, b * 0.7, 1.0]),
    ];
    let vars = [
        frame.push_style_var_float(StyleVar::NodeRounding, rounding),
        frame.push_style_var_vec4(StyleVar::NodePadding, padding),
        frame.push_style_var_float(StyleVar::NodeBorderWidth, 1.5),
    ];
    let node_id = NodeId::new(id as usize);
    let token = frame.begin_node(node_id);
    let class_name = defn.map_or("Unknown", |d| d.class_name.as_str());
    let name = node.get("nodeName").and_then(|v| v.as_str()).unwrap_or("");
    let header_min = ui.cursor_screen_pos();
    {
        let _group = ui.begin_group();
        let _white = ui.push_style_color(StyleColor::Text, [1.0, 1.0, 1.0, 1.0]);
        ui.text(format!("  {class_name}  "));
        if !name.is_empty() && name != class_name {
            let _dim = ui.push_style_color(StyleColor::Text, [0.9, 0.9, 0.9, 0.8]);
            ui.text(format!("  [{name}]  "));
        }
    }
    let header_width = ui.item_rect_size()[0];
    let header_max_y = ui.cursor_screen_pos()[1];
    ui.spacing();
    let inputs = defn.map(|d| d.input_ports.as_slice()).unwrap_or_default();
    let outputs = defn.map(|d| d.output_ports.as_slice()).unwrap_or_default();
    let input_connected = connections.iter().any(|c| c[2] == id);
    if !inputs.is_empty() || !outputs.is_empty() {
        {
            let _left = ui.begin_group();
            for (i, (port, _)) in inputs.iter().enumerate() {
                token.pin(pin(input_pin(id, i as i64)), PinKind::Input, |_| {
                    draw_pin_icon(ui, true, input_connected, pin_color);
                    ui.same_line();
                    ui.text(port);
                });
            }
            if inputs.is_empty() {
                ui.dummy([1.0, 0.0]);
            }
        }
        let left_width = ui.item_rect_size()[0];
        ui.same_line();
        ui.dummy([(header_width.max(120.0) - left_width - 80.0).max(20.0), 1.0]);
        ui.same_line();
        let _right = ui.begin_group();
        for (i, (port, _)) in outputs.iter().enumerate() {
            let connected = connections.iter().any(|c| c[1] == id && c[0] == i as i64);
            token.pin(pin(output_pin(id, i as i64)), PinKind::Output, |_| {
                ui.text(port);
                ui.same_line();
                draw_pin_icon(ui, false, connected, pin_color);
            });
        }
    }
    token.end();
    let size = frame.node_size(node_id);
    if size[0] > 0.0
        && size[1] > 0.0
        && let Some(dl) = frame.node_background_draw_list(node_id)
    {
        let min = [header_min[0] - padding[0], header_min[1] - padding[1]];
        let max = [min[0] + size[0], min[1] + (header_max_y - header_min[1] + 4.0) + padding[1]];
        dl.add_rect(min, max, header_color).filled(true).rounding(rounding).flags(DrawFlags::ROUND_TOP).build();
        dl.add_line([min[0], max[1]], max, [0.0, 0.0, 0.0, 0.3]).thickness(1.0).build();
    }
    for v in vars.into_iter().rev() {
        v.pop();
    }
    for c in colors.into_iter().rev() {
        c.pop();
    }
}
