use serde_json::{Map, Value, json};
use ui_kit::dear_app::imgui::{ListClipper, MouseButton, SelectableFlags, StyleColor, TableColumnFlags, TableFlags, TreeNodeFlags, Ui};
use ui_kit::dialogs::pick_file;
use ui_kit::widgets::{field_label, scaled, semantic_color, tooltip, value_column};

use crate::catalog::{TYPES, file_name};
use crate::check::{BIOMES, DISTRICTS, KINDS, MOST_OBJECTS, OWNERS, STYLES, follows, keys_of, widest};
use crate::document::{Document, number, set_or_default};
use crate::pose::Pose;
use crate::workspace::{PAYLOAD, PLUGIN_FILTERS, PoiEditorWorkspace, Reading};

fn row(ui: &Ui, label: &str) -> String {
    field_label(ui, label, value_column(ui))
}

fn dim(ui: &Ui, text: &str) {
    let _color = ui.push_style_color(StyleColor::Text, ui.style_color(StyleColor::TextDisabled));
    ui.text_wrapped(text);
}

fn kind_tip(kind: &str) -> &'static str {
    match kind {
        "land" => "Open country",
        "roadside" => "Beside a road, which is in front of it",
        "lot" => "A building plot in a town, with the street in front of it",
        "sea" => "Floats on open water",
        "seabed" => "Lies on the bottom of the open sea",
        "street" => "In the middle of a street in a town",
        "scene" => "People of a town and what they have set up beside the street",
        "wild" => "A herd or a small camp in open country",
        "pit" => "The floor of a great crater",
        _ => "",
    }
}

/// Swaps the keys that only the old kind reads for those the new one needs.
pub fn change_kind(doc: &mut Document, kind: &str) {
    let [w, d] = crate::scene::half_size(doc);
    let old = doc.text("kind").to_owned();
    let gone: Vec<&str> = keys_of(&old).iter().copied().filter(|k| !keys_of(kind).contains(k)).collect();
    gone.into_iter().for_each(|key| doc.set(key, None));
    doc.set("kind", Some(kind.into()));
    if kind == "lot" {
        if !doc.root.contains_key("size") {
            doc.set("size", Some(json!([number((w * 2.0).max(200.0), 0), number((d * 2.0).max(200.0), 0)])));
        }
        if !doc.root.contains_key("district") {
            doc.set("district", Some("residential".into()));
        }
    } else {
        let radius = doc.number("radius").unwrap_or(w.max(d)).clamp(200.0, widest(kind));
        doc.set("radius", Some(number(radius, 0)));
        if kind == "seabed" && !doc.root.contains_key("depth") {
            doc.set("depth", Some(json!([1000, 6000])));
        }
    }
}

impl PoiEditorWorkspace {
    pub(crate) fn draw_objects(&mut self, ui: &Ui) {
        self.draw_plugin_choice(ui);
        ui.set_next_item_width(-1.0);
        ui.input_text("##poi_words", &mut self.filter.words).hint("Search ID, name or model").build();
        ui.set_next_item_width(scaled(ui, 90.0));
        if let Some(_combo) = ui.begin_combo("##poi_type", self.filter.kind.unwrap_or("All types")) {
            for kind in std::iter::once(None).chain(TYPES.map(Some)) {
                if ui.selectable_config(kind.unwrap_or("All types")).selected(self.filter.kind == kind).build() {
                    self.filter.kind = kind;
                }
            }
        }
        ui.same_line();
        ui.checkbox("Far", &mut self.filter.lod);
        tooltip(ui, "Only objects that stay visible from far away");
        ui.same_line();
        ui.checkbox("Everything", &mut self.filter.all);
        tooltip(ui, "Also quest objects, markers, unique people and workshop copies, most of which do not belong in a place");

        let wanted = (self.filter.clone(), self.catalog.plugins.len());
        if self.found_for.as_ref() != Some(&wanted) {
            self.found = self.catalog.search(&self.filter);
            self.found_for = Some(wanted);
        }
        for (plugin, state) in &self.reading {
            match state {
                Reading::Now => ui.text_disabled(format!("Reading {plugin}")),
                Reading::Failed(err) => ui.text_colored(semantic_color(ui, "error"), format!("{plugin}: {err}")),
                _ => {}
            }
        }
        ui.text_disabled(format!("{} objects. Drag one into the scene", self.found.len()));
        let flags = TableFlags::ROW_BG | TableFlags::RESIZABLE | TableFlags::SCROLL_Y;
        let mut add = None;
        if let Some(_table) = ui.begin_table_with_sizing("poi_objects", 3, flags, [0.0, 0.0], 0.0) {
            ui.table_setup_column_stretch_weight("Editor ID", TableColumnFlags::NONE, 1.0);
            ui.table_setup_column_fixed_width("Type", TableColumnFlags::NONE, scaled(ui, 44.0));
            ui.table_setup_column_fixed_width("Size", TableColumnFlags::NONE, scaled(ui, 96.0));
            ui.table_setup_scroll_freeze(0, 1);
            ui.table_headers_row();
            let mut clipper = ListClipper::new(self.found.len()).begin(ui);
            while clipper.step() {
                for at in clipper.display_range() {
                    let index = self.found[at];
                    let row = self.catalog.row(index);
                    let size: [f64; 3] = std::array::from_fn(|k| row.bounds[k + 3] - row.bounds[k]);
                    ui.table_next_row();
                    ui.table_next_column();
                    ui.selectable_config(format!("{}##poi_row{index}", row.id)).flags(SelectableFlags::SPAN_ALL_COLUMNS | SelectableFlags::ALLOW_DOUBLE_CLICK).build();
                    if ui.is_item_hovered() && ui.is_mouse_double_clicked(MouseButton::Left) {
                        add = Some(index);
                    }
                    if let Some(_drag) = ui.drag_drop_source_config(PAYLOAD).begin() {
                        self.dragged = Some(index);
                        ui.text(&row.id);
                    } else {
                        let far = if row.lod { "\nVisible from far away" } else { "" };
                        let why = row.reserved().map(|why| format!("\nThis is {why}")).unwrap_or_default();
                        let name = if row.name.is_empty() { String::new() } else { format!("\n{}", row.name) };
                        tooltip(ui, &format!("{}{name}\n{}{far}{why}", row.form, row.model));
                    }
                    ui.table_next_column();
                    ui.text_disabled(row.kind);
                    ui.table_next_column();
                    ui.text_disabled(size.map(|v| v.to_string()).join("x"));
                }
            }
        }
        if let Some(index) = add {
            self.add_in_view(index);
        }
    }

    fn draw_plugin_choice(&mut self, ui: &Ui) {
        let mut read = None;
        ui.set_next_item_width(-scaled(ui, 90.0));
        if let Some(_combo) = ui.begin_combo("##poi_plugin", self.filter.plugin.as_deref().unwrap_or("All plugins read so far")) {
            if ui.selectable_config("All plugins read so far").selected(self.filter.plugin.is_none()).build() {
                self.filter.plugin = None;
            }
            for name in &self.catalog.plugins {
                if ui.selectable_config(name).selected(self.filter.plugin.as_ref() == Some(name)).build() {
                    self.filter.plugin = Some(name.clone());
                }
            }
            ui.separator();
            for path in self.available.iter().filter(|p| !self.catalog.has_plugin(&file_name(p))) {
                let name = file_name(path);
                if ui.selectable_config(format!("Read {name}")).build() {
                    read = Some(path.clone());
                    self.filter.plugin = Some(name);
                }
            }
        }
        if let Some(path) = read {
            self.read(&path);
        }
        ui.same_line();
        if ui.button("Add plugin") {
            if let Some(path) = pick_file("Add plugin", PLUGIN_FILTERS, "") {
                self.filter.plugin = Some(file_name(&path));
                self.add_plugin(&path);
            }
        }
        tooltip(ui, "Reads a plugin from another folder, such as a converted SeventySix.esm, with the archives beside it");
    }

    pub(crate) fn draw_contents(&mut self, ui: &Ui) {
        let count = self.doc.objects().len();
        ui.text_disabled(format!("{count} of {MOST_OBJECTS} objects"));
        if count == 0 {
            return;
        }
        let clicked = ui.child_window("poi_contents").build(ui, || self.contents_list(ui, count)).flatten();
        if let Some(index) = clicked {
            let from = self.selected.last().copied().filter(|_| ui.io().key_shift());
            match from {
                Some(from) => self.selected = (from.min(index)..=from.max(index)).filter(|&i| i != index).chain([index]).collect(),
                None => self.select(index, ui.io().key_ctrl()),
            }
        }
    }

    /// Returns the number of the object that was clicked.
    fn contents_list(&self, ui: &Ui, count: usize) -> Option<usize> {
        let mut clicked = None;
        let mut clipper = ListClipper::new(count).begin(ui);
        while clipper.step() {
            for index in clipper.display_range() {
                let object = &self.doc.objects()[index];
                let name = self.row_of(index).map_or_else(|| object.get("form").and_then(Value::as_str).unwrap_or("?").to_owned(), |r| format!("{}  {}", r.kind, r.id));
                let chance = object.get("chance").and_then(Value::as_i64).map(|c| format!("  {c}%")).unwrap_or_default();
                let wrong = self.problems.iter().any(|p| p.error && p.object == Some(index));
                let _color = wrong.then(|| ui.push_style_color(StyleColor::Text, semantic_color(ui, "error")));
                if ui.selectable_config(format!("{index}  {name}{chance}##poi_object{index}")).selected(self.selected.contains(&index)).build() {
                    clicked = Some(index);
                }
            }
        }
        clicked
    }

    pub(crate) fn draw_problems(&mut self, ui: &Ui) {
        if self.problems.is_empty() {
            ui.text_disabled(if self.doc.objects().is_empty() { "Drag an object into the scene to begin" } else { "No problems" });
            return;
        }
        let errors = self.problems.iter().filter(|p| p.error).count();
        ui.text_disabled(format!("{errors} errors to fix, {} things worth a look", self.problems.len() - errors));
        let mut clicked = None;
        for (i, problem) in self.problems.iter().enumerate() {
            let _color = ui.push_style_color(StyleColor::Text, semantic_color(ui, if problem.error { "error" } else { "warning" }));
            let mark = if problem.error { "Error" } else { "Look at" };
            if ui.selectable(format!("{mark}: {}##poi_problem{i}", problem.text)) {
                clicked = problem.object;
            }
        }
        if let Some(index) = clicked {
            self.select(index, false);
            self.frame(true);
        }
    }

    pub(crate) fn draw_place(&mut self, ui: &Ui) {
        self.draw_text(ui, "Name", "name", "What you call the place. Give every file its own.");
        let kind = self.doc.text("kind").to_owned();
        if let Some(_combo) = ui.begin_combo(row(ui, "Kind"), &kind) {
            for name in KINDS {
                if ui.selectable_config(name).selected(kind == name).build() && kind != name {
                    self.edit("Kind", |doc| change_kind(doc, name));
                }
                tooltip(ui, kind_tip(name));
            }
        }
        dim(ui, kind_tip(&kind));
        let reads = keys_of(&kind);
        if kind == "lot" {
            self.draw_pair(ui, "Size", "size", [200.0, 12_000.0], [1024.0; 2]);
            let district = self.doc.text("district").to_owned();
            if let Some(_combo) = ui.begin_combo(row(ui, "District"), &district) {
                for name in DISTRICTS {
                    if ui.selectable_config(name).selected(district == name).build() {
                        self.edit("District", |doc| doc.set("district", Some(name.into())));
                    }
                }
            }
        } else {
            let mut radius = self.doc.number("radius").unwrap_or(0.0) as f32;
            if ui.drag_float_config(row(ui, "Radius")).speed(4.0).range(200.0, widest(&kind) as f32).build(ui, &mut radius) {
                self.edit("Radius", |doc| doc.set("radius", Some(number(f64::from(radius), 0))));
            }
        }
        if reads.contains(&"depth") {
            let mut has = self.doc.root.contains_key("depth");
            if kind != "seabed" && ui.checkbox("Depth of the water matters", &mut has) {
                self.edit("Depth", |doc| doc.set("depth", has.then(|| json!([if kind == "pit" { 0 } else { 1000 }, 3000]))));
            }
            if self.doc.root.contains_key("depth") {
                self.draw_pair(ui, "Depth", "depth", [if kind == "pit" { 0.0 } else { 300.0 }, 14_000.0], [1000.0, 3000.0]);
                tooltip(ui, "The least and the most water it can lie in");
            }
        }
        let mut weight = self.doc.root.get("weight").and_then(Value::as_i64).unwrap_or(1) as i32;
        if ui.drag_int_config(row(ui, "Weight")).speed(0.1).range(1, 100).build(ui, &mut weight) {
            self.edit("Weight", |doc| doc.set("weight", Some(weight.clamp(1, 100).into())));
        }
        tooltip(ui, "How often the place is picked next to others");
        self.draw_text(ui, "Map marker", "marker", "The name on the map. Leave it empty and the place stays a secret.");

        if reads.contains(&"biomes") {
            self.draw_names(ui, "Biomes", "biomes", &BIOMES, "None ticked: all of them, except islands and nuked land");
        }
        if reads.contains(&"owner") {
            self.draw_names(ui, "Owner", "owner", &OWNERS, "Whose towns it belongs to. None ticked: all of them");
        }
        if reads.contains(&"style") {
            self.draw_names(ui, "Style", "style", &STYLES, "Which towns it suits. None ticked: paved and bombed");
        }
        ui.separator();
        if !matches!(kind.as_str(), "street" | "scene" | "wild") {
            self.draw_flag(ui, "Level the ground", "flat", true, "Off keeps the natural slope");
        }
        self.draw_flag(ui, "Burnt", "burnt", false, "Statics wear charred wood, soot and ash");
        if reads.contains(&"hostile") {
            self.draw_flag(ui, "Hostile", "hostile", false, "The group attacks");
        }
        let rooms = self.doc.root.get("rooms").and_then(Value::as_array).map_or(0, Vec::len);
        if rooms > 0 {
            ui.text_disabled(format!("{rooms} rooms, kept as they are"));
        }
        if !self.doc.text("dungeon").is_empty() {
            ui.text_disabled(format!("Its doors lead into a {}, kept as it is", self.doc.text("dungeon")));
        }
    }

    fn draw_text(&mut self, ui: &Ui, label: &str, key: &str, tip: &str) {
        let mut text = self.doc.text(key).to_owned();
        if ui.input_text(row(ui, label), &mut text).build() {
            // The name stays in the file, so that a place without one shows as a problem.
            self.edit(label, |doc| doc.set(key, (key == "name" || !text.is_empty()).then(|| text.into())));
        }
        tooltip(ui, tip);
    }

    fn draw_pair(&mut self, ui: &Ui, label: &str, key: &str, [low, high]: [f32; 2], default: [f64; 2]) {
        let mut pair = self.doc.pair(key).unwrap_or(default).map(|v| v as f32);
        if ui.drag_float_config(row(ui, label)).speed(4.0).range(low, high).build_array(ui, &mut pair) {
            self.edit(label, |doc| doc.set(key, Some(json!(pair.map(|v| number(f64::from(v), 0))))));
        }
    }

    fn draw_flag(&mut self, ui: &Ui, label: &str, key: &str, default: bool, tip: &str) {
        let mut on = self.doc.root.get(key).and_then(Value::as_bool).unwrap_or(default);
        if ui.checkbox(label, &mut on) {
            self.edit(label, |doc| doc.set(key, (on != default).then(|| on.into())));
        }
        tooltip(ui, tip);
    }

    /// A list of names, left out of the file where none is ticked.
    fn draw_names(&mut self, ui: &Ui, label: &str, key: &str, names: &[&str], tip: &str) {
        if !ui.collapsing_header(label, TreeNodeFlags::DEFAULT_OPEN) {
            return;
        }
        dim(ui, tip);
        let ticked = |doc: &Document, name: &str| doc.root.get(key).and_then(Value::as_array).is_some_and(|l| l.iter().any(|v| v == name));
        let width = scaled(ui, 105.0);
        let columns = ((ui.content_region_avail()[0] / width) as usize).max(1);
        for (i, name) in names.iter().enumerate() {
            if i % columns > 0 {
                ui.same_line_with_pos((i % columns) as f32 * width + ui.clone_style().window_padding()[0]);
            }
            let mut on = ticked(&self.doc, name);
            if ui.checkbox(format!("{name}##{key}"), &mut on) {
                self.edit(label, |doc| {
                    let mut list = doc.root.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
                    if on {
                        list.push((*name).into());
                    } else {
                        list.retain(|v| v != name);
                    }
                    doc.set(key, (!list.is_empty()).then(|| list.into()));
                });
            }
        }
    }

    pub(crate) fn draw_selected(&mut self, ui: &Ui) {
        let Some(&lead) = self.selected.last() else {
            ui.text_disabled("Click an object in the scene or in the contents");
            return;
        };
        let Some(object) = self.doc.objects().get(lead).cloned() else { return };
        let form = object.get("form").and_then(Value::as_str).unwrap_or("").to_owned();
        let known = self.row_of(lead).cloned();
        if self.selected.len() > 1 {
            ui.text(format!("{} objects. Changes apply to all of them", self.selected.len()));
        }
        ui.text(format!("{lead}  {}", known.as_ref().map_or("Unknown object", |r| r.id.as_str())));
        ui.text_disabled(&form);
        if let Some(row) = &known {
            ui.text_wrapped(format!("{} {}\n{}", row.kind, row.name, row.model));
        }
        ui.separator();

        let pose = Pose::read(&object);
        let mut at = pose.at.as_vec3().to_array();
        if ui.drag_float_config(row(ui, "Offset")).speed(1.0).range(-8192.0, 8192.0).build_array(ui, &mut at) {
            let by = glam::Vec3::from(at).as_dvec3() - pose.at;
            self.edit_poses("Move object", |p| p.at += by);
        }
        tooltip(ui, "East, north and up from the middle of the place");
        for (label, axis) in [("Yaw", 2), ("Pitch", 0), ("Roll", 1)] {
            let mut turn = pose.turn[axis] as f32;
            if ui.drag_float_config(row(ui, label)).speed(1.0).range(-360.0, 360.0).build(ui, &mut turn) {
                self.edit_poses("Turn object", |p| p.turn[axis] = f64::from(turn));
            }
        }
        let mut scale = pose.scale as f32;
        if ui.drag_float_config(row(ui, "Scale")).speed(0.01).range(0.01, 10.0).build(ui, &mut scale) {
            self.edit_poses("Scale object", |p| p.scale = f64::from(scale));
        }
        ui.separator();

        let mut chance = object.get("chance").and_then(Value::as_i64).unwrap_or(100) as i32;
        if ui.drag_int_config(row(ui, "Chance")).speed(1.0).range(1, 100).build(ui, &mut chance) {
            self.edit_objects("Chance", |o| set_or_default(o, "chance", chance.clamp(1, 100).into(), 100.into()));
        }
        tooltip(ui, "In percent. Each copy of the place rolls once and stays that way.");
        let kind = self.doc.text("kind").to_owned();
        let mut follow = follows(&kind, &object);
        if ui.checkbox("Follow the ground", &mut follow) {
            self.edit_objects("Follow", |o| set_or_default(o, "follow", follow.into(), (kind == "wild").into()));
        }
        tooltip(ui, "Counts its height from the ground under it instead of the middle of the place. For trees, rocks and wrecks on a slope.");
        let has = |key: &str| object.get(key).is_some();
        let of = |kinds: &[&str]| known.as_ref().is_none_or(|r| kinds.contains(&r.kind));
        if of(&["LIGH", "MSTT"]) || has("night") {
            self.draw_object_flag(ui, &object, "Only at night", "night", "Shines from 19 to 6 o'clock only");
        }
        if kind == "seabed" || kind == "pit" || has("afloat") {
            self.draw_object_flag(ui, &object, "Afloat", "afloat", "Counts its height from the surface of the water");
        }
        if of(&["DOOR", "CONT"]) || has("lock") {
            let mut lock = object.get("lock").and_then(Value::as_i64).unwrap_or(0) as i32;
            if ui.drag_int_config(row(ui, "Lock")).speed(1.0).range(0, 100).build(ui, &mut lock) {
                self.edit_objects("Lock", |o| set_or_default(o, "lock", lock.clamp(0, 100).into(), 0.into()));
            }
            tooltip(ui, "How hard it is to open, 1 to 100. 0 leaves it open.");
        }
        if of(&["LIGH"]) || has("reach") {
            let mut reach = object.get("reach").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            if ui.drag_float_config(row(ui, "Reach")).speed(5.0).range(0.0, 1500.0).build(ui, &mut reach) {
                self.edit_objects("Reach", |o| set_or_default(o, "reach", number(f64::from(reach), 0), 0.into()));
            }
            tooltip(ui, "How much farther it shines than its record says");
        }
        if let Some(stock) = object.get("stock") {
            ui.text_disabled(format!("Sells from the chest at {stock}"));
        }
    }

    fn draw_object_flag(&mut self, ui: &Ui, object: &Value, label: &str, key: &str, tip: &str) {
        let mut on = crate::check::is_set(object, key);
        if ui.checkbox(label, &mut on) {
            self.edit_objects(label, |o| set_or_default(o, key, on.into(), false.into()));
        }
        tooltip(ui, tip);
    }

    fn edit_objects(&mut self, label: &str, change: impl Fn(&mut Map<String, Value>)) {
        let selected = self.selected.clone();
        self.edit(label, |doc| {
            for index in selected {
                if let Some(object) = doc.object_mut(index) {
                    change(object);
                }
            }
        });
    }

    fn edit_poses(&mut self, label: &str, change: impl Fn(&mut Pose)) {
        self.edit_objects(label, |object| {
            let mut pose = Pose::read(&Value::Object(object.clone()));
            change(&mut pose);
            pose.write(object);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_kind_swaps_the_keys_only_the_old_one_reads() {
        let mut doc = Document::parse(r#"{"name": "A", "kind": "land", "biomes": ["shore"], "radius": 1000, "note": 1, "objects": []}"#).unwrap();
        change_kind(&mut doc, "lot");
        assert_eq!(Value::Object(doc.root.clone()), json!({"name": "A", "kind": "lot", "note": 1, "size": [2000, 2000], "district": "residential", "objects": []}));
        change_kind(&mut doc, "scene");
        assert_eq!(Value::Object(doc.root.clone()), json!({"name": "A", "kind": "scene", "note": 1, "radius": 400, "objects": []}));
        change_kind(&mut doc, "seabed");
        assert!(doc.pair("depth").is_some());
    }
}
