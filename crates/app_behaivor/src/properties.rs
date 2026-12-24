//! Event, variable and payload hints read the keys the importer and the global data dialog write
//! (`eventID`/`eventName`, `variableID`/`variableName`, `payloadName`) first, then fall back to
//! `name`/`index`/`event_id`.

use serde_json::{Map, Value, json};
use ui_kit::dear_app::imgui::{StyleColor, StyleVar, Ui};
use ui_kit::widgets::{expandable_section, scaled, semantic_color};

use crate::canvas::{COLOR_THEME_NAMES, theme_rgb};
use crate::global_state::{GlobalState, field};
use crate::graph::{GraphModel, py_int};
use crate::node_types;

const TRANSITION_FLAG_NAMES: [&str; 15] = [
    "FLAG_USE_TRIGGER_INTERVAL",
    "FLAG_USE_INITIATE_INTERVAL",
    "FLAG_UNINTERRUPTIBLE_WHILE_PLAYING",
    "FLAG_UNINTERRUPTIBLE_WHILE_DELAYED",
    "FLAG_DELAY_STATE_CHANGE",
    "FLAG_DISABLED",
    "FLAG_DISALLOW_RETURN_TO_PREVIOUS_STATE",
    "FLAG_DISALLOW_RANDOM_TRANSITION",
    "FLAG_DISABLE_CONDITION",
    "FLAG_ALLOW_SELF_TRANSITION_BY_TRANSITION_FROM_ANY_STATE",
    "FLAG_IS_GLOBAL_WILDCARD",
    "FLAG_IS_LOCAL_WILDCARD",
    "FLAG_FROM_NESTED_STATE_ID_IS_VALID",
    "FLAG_TO_NESTED_STATE_ID_IS_VALID",
    "FLAG_ABUT_AT_END_OF_FROM_GENERATOR",
];
const EVENT_RANGE_MODE_NAMES: [&str; 3] = ["EVENT_MODE_SEND_ONCE", "EVENT_MODE_SEND_ON_ENTER_RANGE", "EVENT_MODE_SEND_ON_EXIT_RANGE"];
const BINDING_TYPE_NAMES: [&str; 2] = ["BINDING_TYPE_VARIABLE", "BINDING_TYPE_CHARACTER_PROPERTY"];

type Obj = Map<String, Value>;

fn int_of(map: &Obj, key: &str, default: i64) -> i64 {
    map.get(key).and_then(py_int).unwrap_or(default)
}

fn str_of(map: &Obj, key: &str, default: &str) -> String {
    map.get(key).map_or(default.to_string(), mk_core::py_json::py_str)
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn event_id(e: &Value) -> i64 {
    field(e, "eventID").or_else(|| field(e, "event_id")).and_then(py_int).unwrap_or(-1)
}

fn event_name(e: &Value) -> String {
    field(e, "eventName").or_else(|| field(e, "name")).map_or(String::new(), mk_core::py_json::py_str)
}

fn named(v: &Value, key: &str) -> String {
    field(v, key).or_else(|| field(v, "name")).map_or(String::new(), mk_core::py_json::py_str)
}

fn variable_name(v: &Value) -> String {
    named(v, "variableName")
}

fn payload_name(p: &Value) -> String {
    named(p, "payloadName")
}

fn variable_index(v: &Value) -> i64 {
    field(v, "variableID").or_else(|| field(v, "index")).and_then(py_int).unwrap_or(0)
}

struct Fields<'a> {
    ui: &'a Ui,
    gs: &'a GlobalState,
}

impl Fields<'_> {
    fn int(&self, label: &str, map: &mut Obj, key: &str, default: i64) -> i64 {
        let value = int_of(map, key, default);
        let mut edit = value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        if self.ui.input_int(label, &mut edit) {
            map.insert(key.into(), json!(edit));
        }
        value
    }

    fn text(&self, label: &str, map: &mut Obj, key: &str, default: &str) {
        let mut edit = str_of(map, key, default);
        if self.ui.input_text(label, &mut edit).build() {
            map.insert(key.into(), json!(edit));
        }
    }

    fn bool(&self, label: &str, map: &mut Obj, key: &str, default: bool) {
        let mut edit = map.get(key).map_or(default, |v| truthy(Some(v)));
        if self.ui.checkbox(label, &mut edit) {
            map.insert(key.into(), json!(edit));
        }
    }

    fn hint(&self, name: &str) {
        if !name.is_empty() {
            self.ui.same_line();
            self.ui.text_colored(semantic_color(self.ui, "accent"), format!("({name})"));
        }
    }

    fn event_hint(&self, id: i64) {
        if id >= 0
            && let Some(e) = self.gs.events.iter().find(|e| event_id(e) == id)
        {
            self.hint(&event_name(e));
        }
    }

    fn payload_hint(&self, id: i64) {
        if let Some(p) = usize::try_from(id).ok().and_then(|i| self.gs.payloads.get(i)) {
            self.hint(&payload_name(p));
        }
    }

    fn variable_hint(&self, index: i64) {
        if index >= 0
            && let Some(v) = self.gs.variables.iter().find(|v| variable_index(v) == index)
        {
            self.hint(&variable_name(v));
        }
    }

    /// A full-width picker writing one of `(id, label)` (after `-1: (none)`) to `map[key]`.
    fn picker(&self, id: &str, map: &mut Obj, key: &str, items: Vec<(i64, String)>) {
        if items.is_empty() {
            return;
        }
        let current = int_of(map, key, -1);
        let mut selected = items.iter().position(|(i, _)| *i == current).map_or(0, |p| p + 1);
        let mut labels = vec!["-1: (none)".to_string()];
        labels.extend(items.iter().map(|(_, l)| l.clone()));
        self.ui.set_next_item_width(self.ui.content_region_avail()[0]);
        if self.ui.combo_simple_string(id, &mut selected, &labels) {
            map.insert(key.into(), json!(if selected == 0 { -1 } else { items[selected - 1].0 }));
        }
    }

    fn event_picker(&self, id: &str, map: &mut Obj, key: &str) {
        let items = self.gs.events.iter().map(|e| (event_id(e), format!("{}: {}", event_id(e), event_name(e)))).collect();
        self.picker(id, map, key, items);
    }

    fn payload_picker(&self, id: &str, map: &mut Obj, key: &str) {
        let items = self.gs.payloads.iter().enumerate().map(|(i, p)| (i as i64, format!("{i}: {}", payload_name(p)))).collect();
        self.picker(id, map, key, items);
    }

    fn variable_picker(&self, id: &str, map: &mut Obj, key: &str) {
        let items =
            self.gs.variables.iter().map(|v| (variable_index(v), format!("{}: {}", variable_index(v), variable_name(v)))).collect();
        self.picker(id, map, key, items);
    }

    fn object_list(&self, header: &str, entries: &mut Vec<Value>, item: &str, uid: &str, add: Value, fields: impl Fn(&Self, usize, &mut Obj)) {
        expandable_section(self.ui, &format!("{header} ({})##{uid}_header", entries.len()), "", || {
            self.ui.indent_by(scaled(self.ui, 8.0));
            let mut remove = None;
            for (i, entry) in entries.iter_mut().enumerate() {
                let Some(_node) = self.ui.tree_node(format!("{item} [{i}]##{uid}_{i}")) else { continue };
                if let Some(map) = entry.as_object_mut() {
                    fields(self, i, map);
                }
                if self.ui.button(format!("Remove##{uid}_rm_{i}")) {
                    remove = Some(i);
                }
            }
            if let Some(i) = remove {
                entries.remove(i);
            }
            if self.ui.button(format!("+ Add {item}##{uid}_add")) {
                entries.push(add.clone());
            }
            self.ui.unindent_by(scaled(self.ui, 8.0));
        });
    }
}

fn list<'a>(node: &'a mut Obj, key: &str, default: Value) -> Option<&'a mut Vec<Value>> {
    node.entry(key).or_insert(default).as_array_mut()
}

fn pad<T: Clone>(entries: &mut Vec<Value>, count: usize, fill: T)
where
    Value: From<T>,
{
    while entries.len() < count {
        entries.push(Value::from(fill.clone()));
    }
}

#[derive(Default)]
pub struct PropertyEditor {
    pub selected_node_id: Option<i64>,
}

impl PropertyEditor {
    pub fn draw(&mut self, ui: &Ui, model: &mut GraphModel) {
        let GraphModel { nodes, global_state, .. } = model;
        let Some(id) = self.selected_node_id.filter(|id| nodes.contains_key(id)) else {
            ui.text("No node selected");
            return;
        };
        let node = nodes.get_mut(&id).expect("checked");
        let defn = node.get("nodeTypeID").and_then(py_int).and_then(node_types::get);
        ui.text(format!("{} #{id}", defn.map_or("Unknown", |d| d.class_name.as_str())));
        ui.separator();
        let f = Fields { ui, gs: global_state };
        f.text("Name##prop_name", node, "nodeName", "");
        color_picker(ui, node);
        ui.separator();
        for (name, kind, default) in defn.map(|d| d.properties.as_slice()).unwrap_or_default() {
            if name != "nodeName" {
                property(&f, node, name, kind, default);
            }
        }
    }
}

fn color_picker(ui: &Ui, node: &mut Obj) {
    let current = int_of(node, "nodeColorID", 0);
    ui.text("Color:");
    ui.same_line();
    for (i, name) in COLOR_THEME_NAMES.iter().enumerate() {
        if i > 0 && i % 9 != 0 {
            ui.same_line();
        }
        let [r, g, b] = theme_rgb(i as i64);
        let _button = ui.push_style_color(StyleColor::Button, [r, g, b, 1.0]);
        let _hover = ui.push_style_color(StyleColor::ButtonHovered, [(r + 0.15).min(1.0), (g + 0.15).min(1.0), (b + 0.15).min(1.0), 1.0]);
        let selected = (i as i64 == current).then(|| (ui.push_style_color(StyleColor::Border, [1.0; 4]), ui.push_style_var(StyleVar::FrameBorderSize(2.0))));
        if ui.button_with_size(format!("##color_{i}"), [scaled(ui, 18.0); 2]) {
            node.insert("nodeColorID".into(), json!(i));
        }
        drop(selected);
        if ui.is_item_hovered() {
            ui.set_tooltip(name);
        }
    }
}

fn property(f: &Fields, node: &mut Obj, name: &str, kind: &str, default: &Value) {
    let label = format!("{name}##prop");
    match kind {
        "bool" => f.bool(&label, node, name, truthy(Some(default))),
        "str" => f.text(&label, node, name, &mk_core::py_json::py_str(default)),
        "int" => {
            let value = f.int(&label, node, name, py_int(default).unwrap_or(0));
            let lower = name.to_lowercase();
            if lower.contains("eventid") || lower.contains("event_id") {
                f.event_hint(value);
                f.event_picker(&format!("##event_combo_{name}"), node, name);
            } else if lower.contains("payload") {
                f.payload_hint(value);
                f.payload_picker(&format!("##payload_combo_{name}"), node, name);
            } else if lower.contains("variableindex") {
                f.variable_hint(value);
                f.variable_picker(&format!("##var_combo_{name}"), node, name);
            }
        }
        "list" => list_property(f, node, name, default),
        _ => {}
    }
}

fn list_property(f: &Fields, node: &mut Obj, name: &str, default: &Value) {
    let ui = f.ui;
    match name {
        "bindingArray" => {
            let Some(entries) = list(node, name, json!([])) else { return };
            let add = json!({"memberPath": "", "variableIndex": -1, "bindingType": "BINDING_TYPE_VARIABLE"});
            f.object_list("Bindings", entries, "Binding", "binding", add, |f, i, e| {
                f.text(&format!("memberPath##bind_mp_{i}"), e, "memberPath", "");
                let vi = f.int(&format!("variableIndex##bind_vi_{i}"), e, "variableIndex", -1);
                f.variable_hint(vi);
                let current = str_of(e, "bindingType", "BINDING_TYPE_VARIABLE");
                let mut idx = BINDING_TYPE_NAMES.iter().position(|n| *n == current).unwrap_or(0);
                if ui.combo_simple_string(format!("bindingType##bind_bt_{i}"), &mut idx, &BINDING_TYPE_NAMES) {
                    e.insert("bindingType".into(), json!(BINDING_TYPE_NAMES[idx]));
                }
            });
        }
        "transitionArray" => {
            let Some(entries) = list(node, name, json!([])) else { return };
            let add = json!({"transition": 0, "eventId": -1, "toStateId": -1, "fromNestedStateId": -1, "toNestedStateId": -1, "priority": 0, "flags": vec![false; 15]});
            f.object_list("Transitions", entries, "Transition", "trans", add, |f, i, e| {
                f.int(&format!("transition##trans_t_{i}"), e, "transition", 0);
                let eid = f.int(&format!("eventId##trans_eid_{i}"), e, "eventId", -1);
                f.event_hint(eid);
                for (key, uid, default) in
                    [("toStateId", "ts", -1), ("fromNestedStateId", "fns", -1), ("toNestedStateId", "tns", -1), ("priority", "pri", 0)]
                {
                    f.int(&format!("{key}##trans_{uid}_{i}"), e, key, default);
                }
                let Some(flags) = list(e, "flags", json!(vec![false; 15])) else { return };
                pad(flags, 15, false);
                if let Some(_flags_node) = ui.tree_node(format!("Flags##trans_flags_{i}")) {
                    for (fi, flag) in TRANSITION_FLAG_NAMES.iter().enumerate() {
                        let mut set = truthy(flags.get(fi));
                        if ui.checkbox(format!("{flag}##trans_fl_{i}_{fi}"), &mut set) {
                            flags[fi] = json!(set);
                        }
                    }
                }
            });
        }
        "eventsArray" => {
            let Some(entries) = list(node, name, json!([])) else { return };
            f.object_list("Events", entries, "Event", "evtarr", json!({"eventID": -1, "payloadID": -1}), |f, i, e| {
                let eid = f.int(&format!("eventID##evtarr_eid_{i}"), e, "eventID", -1);
                f.event_hint(eid);
                f.event_picker(&format!("##evt_evtarr_ecb_{i}"), e, "eventID");
                let pid = f.int(&format!("payloadID##evtarr_pid_{i}"), e, "payloadID", -1);
                f.payload_hint(pid);
            });
        }
        "expressionArray" => {
            let Some(entries) = list(node, name, json!([])) else { return };
            let add = json!({"expression": "", "assignmentIndex": 0, "assignmentEventMode": 0});
            f.object_list("Expressions", entries, "Expression", "expr", add, |f, i, e| {
                f.text(&format!("expression##expr_e_{i}"), e, "expression", "");
                f.int(&format!("assignmentIndex##expr_ai_{i}"), e, "assignmentIndex", 0);
                f.int(&format!("assignmentEventMode##expr_aem_{i}"), e, "assignmentEventMode", 0);
            });
        }
        "triggersArray" => {
            let Some(entries) = list(node, name, json!([])) else { return };
            let add = json!({"localTime": "0.000000", "eventID": -1, "relativeToEndOfClip": false, "acyclic": false, "isAnnotation": false});
            f.object_list("Triggers", entries, "Trigger", "trig", add, |f, i, e| {
                f.text(&format!("localTime##trig_lt_{i}"), e, "localTime", "0.000000");
                let eid = f.int(&format!("eventID##trig_eid_{i}"), e, "eventID", -1);
                f.event_hint(eid);
                f.event_picker(&format!("##evt_trig_ecb_{i}"), e, "eventID");
                for (key, uid) in [("relativeToEndOfClip", "re"), ("acyclic", "ac"), ("isAnnotation", "ia")] {
                    f.bool(&format!("{key}##trig_{uid}_{i}"), e, key, false);
                }
            });
        }
        "rangeArray" => {
            let Some(entries) = list(node, name, json!([])) else { return };
            let add = json!({"upperBound": "0.000000", "eventID": -1, "payloadID": -1, "eventMode": 0});
            f.object_list("Event Ranges", entries, "Range", "rng", add, |f, i, e| {
                f.text(&format!("upperBound##rng_ub_{i}"), e, "upperBound", "0.000000");
                let eid = f.int(&format!("eventID##rng_eid_{i}"), e, "eventID", -1);
                f.event_hint(eid);
                f.event_picker(&format!("##evt_rng_ecb_{i}"), e, "eventID");
                let pid = f.int(&format!("payloadID##rng_pid_{i}"), e, "payloadID", -1);
                f.payload_hint(pid);
                let mut mode = int_of(e, "eventMode", 0).clamp(0, 2) as usize;
                if ui.combo_simple_string(format!("eventMode##rng_em_{i}"), &mut mode, &EVENT_RANGE_MODE_NAMES) {
                    e.insert("eventMode".into(), json!(mode));
                }
            });
        }
        "boneIndices" | "boneWeights" => {
            let Some(entries) = list(node, name, json!([])) else { return };
            let (title, uid) = if name == "boneIndices" { ("Bone Indices", "bi") } else { ("Bone Weights", "bw") };
            expandable_section(ui, &format!("{title} ({})##{uid}_header", entries.len()), "", || {
                ui.indent_by(scaled(ui, 8.0));
                let mut remove = None;
                for (i, entry) in entries.iter_mut().enumerate() {
                    let label = format!("[{i}]##{uid}_{i}");
                    if uid == "bi" {
                        let mut v = py_int(entry).unwrap_or(0).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                        if ui.input_int(&label, &mut v) {
                            *entry = json!(v);
                        }
                    } else {
                        let mut v = mk_core::py_json::py_str(entry);
                        if ui.input_text(&label, &mut v).build() {
                            *entry = json!(v);
                        }
                    }
                    ui.same_line();
                    if ui.small_button(format!("X##{uid}_rm_{i}")) {
                        remove = Some(i);
                    }
                }
                if let Some(i) = remove {
                    entries.remove(i);
                }
                let add_label = if uid == "bi" { "+ Add Bone Index##bi_add" } else { "+ Add Bone Weight##bw_add" };
                if ui.button(add_label) {
                    entries.push(if uid == "bi" { json!(0) } else { json!("0.000000") });
                }
                ui.unindent_by(scaled(ui, 8.0));
            });
        }
        "bIsActiveArray" => {
            let Some(entries) = list(node, name, default.clone()) else { return };
            pad(entries, 10, false);
            expandable_section(ui, "bIsActive[10]##bia_header", "", || {
                ui.indent_by(scaled(ui, 8.0));
                for (i, entry) in entries.iter_mut().take(10).enumerate() {
                    let mut set = truthy(Some(entry));
                    if ui.checkbox(format!("bIsActive[{i}]##bia_{i}"), &mut set) {
                        *entry = json!(set);
                    }
                }
                ui.unindent_by(scaled(ui, 8.0));
            });
        }
        "floatVariable" | "floatValue" => {
            let Some(entries) = list(node, name, json!(vec!["0"; 20])) else { return };
            pad(entries, 20, "0");
            expandable_section(ui, &format!("{name}[20]##fsa_{name}_header"), "", || {
                ui.indent_by(scaled(ui, 8.0));
                for (i, entry) in entries.iter_mut().take(20).enumerate() {
                    let before = mk_core::py_json::py_str(entry);
                    let mut v = before.clone();
                    if ui.input_text(format!("[{i}]##fsa_{name}_{i}"), &mut v).build() {
                        *entry = json!(v);
                    }
                    if name == "floatVariable"
                        && let Ok(index) = before.trim().parse::<i64>()
                    {
                        f.variable_hint(index);
                    }
                }
                ui.unindent_by(scaled(ui, 8.0));
            });
        }
        "intVariable" | "intValue" => {
            let Some(entries) = list(node, name, json!(vec![0; 4])) else { return };
            pad(entries, 4, 0);
            expandable_section(ui, &format!("{name}[4]##fia_{name}_header"), "", || {
                ui.indent_by(scaled(ui, 8.0));
                for (i, entry) in entries.iter_mut().take(4).enumerate() {
                    let mut v = py_int(entry).unwrap_or(0).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                    if ui.input_int(format!("[{i}]##fia_{name}_{i}"), &mut v) {
                        *entry = json!(v);
                    }
                    if name == "intVariable" {
                        f.variable_hint(i64::from(v));
                    }
                }
                ui.unindent_by(scaled(ui, 8.0));
            });
        }
        _ => {
            let count = node.get(name).and_then(Value::as_array).map_or(0, Vec::len);
            ui.text(format!("{name}: (list, {count} items)"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_read_the_keys_imported_and_dialog_data_use() {
        let event = json!({"eventID": 1, "eventName": "attack", "eventFlags": 0});
        let variable = json!({"variableID": 2, "variableName": "speed", "variableType": 3});
        let payload = json!({"payloadID": 0, "payloadName": "Hit"});
        assert_eq!((event_id(&event), event_name(&event)), (1, "attack".to_string()));
        assert_eq!((variable_index(&variable), variable_name(&variable)), (2, "speed".to_string()));
        assert_eq!(payload_name(&payload), "Hit");
        let legacy = json!({"index": 4, "name": "old"});
        assert_eq!((variable_index(&legacy), variable_name(&legacy), payload_name(&legacy)), (4, "old".into(), "old".into()));
    }
}
