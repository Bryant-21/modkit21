use serde_json::{Map, Value, json};
use ui_kit::dear_app::imgui::{Condition, TabItemFlags, TableColumnFlags, TableFlags, Ui, sys};
use ui_kit::widgets::scaled;

use crate::global_state::GlobalState;
use crate::graph::py_int;

pub const DIALOG_ID: &str = "Global Data##global_dlg";
pub const TABS: [(&str, &str); 5] =
    [("variables", "Variables"), ("events", "Events"), ("transitions", "Transitions"), ("payloads", "Payloads"), ("properties", "Properties")];
const VARIABLE_TYPES: [&str; 8] = ["Bool", "Int8", "Int16", "Int32", "Real", "Pointer", "Vector4", "Quaternion"];
const EVENT_FLAGS: [&str; 2] = ["None", "Sync Point"];
const SELF_TRANSITION_MODES: [&str; 4] = ["Continue if Cyclic, Blend if Acyclic", "Continue", "Reset", "Blend"];
const EVENT_MODES: [&str; 4] = ["Default", "Process All", "Ignore From Generator", "Ignore To Generator"];
const TRANSITION_FLAGS: [&str; 5] =
    ["None", "Ignore From World From Model", "Sync", "Ignore To World From Model", "Ignore To World From Model Rotation"];
const END_MODES: [&str; 2] = ["None", "Transition Until End of From Generator"];
const BLEND_CURVES: [&str; 4] = ["Smooth (0)", "Linear (1)", "Linear To Smooth (2)", "Smooth To Linear (3)"];

type Obj = Map<String, Value>;

fn s(map: &Obj, key: &str, default: &str) -> String {
    map.get(key).map_or(default.to_string(), mk_core::py_json::py_str)
}

fn text_cell(ui: &Ui, id: &str, map: &mut Obj, key: &str, default: &str) {
    ui.set_next_item_width(-1.0);
    let mut edit = s(map, key, default);
    if ui.input_text(id, &mut edit).build() {
        map.insert(key.into(), json!(edit));
    }
}

fn combo_enum(ui: &Ui, id: &str, map: &mut Obj, key: &str, options: &[&str]) {
    ui.set_next_item_width(-1.0);
    let current = map.get(key).and_then(py_int).unwrap_or(0);
    let preview = usize::try_from(current).ok().and_then(|i| options.get(i)).map_or(current.to_string(), |o| o.to_string());
    let Some(_combo) = ui.begin_combo(id, preview) else { return };
    for (i, option) in options.iter().enumerate() {
        let selected = i as i64 == current;
        if ui.selectable_config(option).selected(selected).build() {
            map.insert(key.into(), json!(i));
        }
        if selected {
            ui.set_item_default_focus();
        }
    }
}

fn item_table(ui: &Ui, id: &str, prefix: &str, columns: &[(&str, f32)], items: &mut Vec<Value>, row: impl Fn(usize, &mut Obj)) {
    let flags = TableFlags::BORDERS | TableFlags::ROW_BG | TableFlags::RESIZABLE | TableFlags::SCROLL_Y;
    let height = ui.content_region_avail()[1] - ui.frame_height_with_spacing() * 3.0;
    let Some(_table) = ui.begin_table_with_sizing(id, columns.len(), flags, [0.0, height], 0.0) else { return };
    for &(label, width) in columns {
        if width > 0.0 {
            ui.table_setup_column_fixed_width(label, TableColumnFlags::NONE, scaled(ui, width));
        } else {
            ui.table_setup_column(label, TableColumnFlags::NONE, None);
        }
    }
    ui.table_headers_row();
    let mut delete = None;
    for (i, item) in items.iter_mut().enumerate() {
        ui.table_next_row();
        let _id = ui.push_id(&format!("{prefix}_{i}"));
        if let Some(map) = item.as_object_mut() {
            row(i, map);
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some("##ctx"))
            && ui.selectable("Delete")
        {
            delete = Some(i);
        }
    }
    if let Some(i) = delete {
        items.remove(i);
    }
}

pub fn center_next_window(ui: &Ui, size: [f32; 2]) {
    let center = ui.main_viewport().center();
    // SAFETY: plain ImGui calls during a frame; they apply to the next Begin.
    unsafe {
        sys::igSetNextWindowPos(center.into(), Condition::Appearing as i32, [0.5, 0.5].into());
        sys::igSetNextWindowSize(size.map(|v| scaled(ui, v)).into(), Condition::Appearing as i32);
    }
}

#[derive(Default)]
pub struct GlobalDataDialog {
    open: bool,
    pending_open: bool,
    pub tab: String,
    select_tab: bool,
}

impl GlobalDataDialog {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, tab: &str) {
        self.open = true;
        self.pending_open = true;
        self.tab = tab.to_string();
        self.select_tab = true;
    }

    pub fn draw(&mut self, ui: &Ui, gs: &mut GlobalState) {
        if !self.open {
            return;
        }
        if std::mem::take(&mut self.pending_open) {
            ui.open_popup(DIALOG_ID);
        }
        center_next_window(ui, [900.0, 500.0]);
        let Some(_popup) = ui.begin_modal_popup_config(DIALOG_ID).begin() else {
            self.open = false;
            return;
        };
        if let Some(_bar) = ui.tab_bar("global_tabs") {
            // Selects the tab once; forcing it every frame would pin the dialog to it.
            let select = std::mem::take(&mut self.select_tab);
            for (key, label) in TABS {
                let flags = if select && self.tab == key { TabItemFlags::SET_SELECTED } else { TabItemFlags::NONE };
                let Some(_item) = ui.tab_item_with_flags(label, None, flags) else { continue };
                self.tab_body(ui, key, gs);
            }
        }
        ui.separator();
        if ui.button("Close") {
            self.open = false;
            ui.close_current_popup();
        }
    }

    fn tab_body(&mut self, ui: &Ui, key: &str, gs: &mut GlobalState) {
        match key {
            "variables" => {
                let columns = [("ID", 40.0), ("Name", 0.0), ("Type", 110.0), ("Value", 80.0), ("Min", 80.0), ("Max", 80.0), ("Quad Values", 0.0)];
                item_table(ui, "##var_tbl", "var", &columns, &mut gs.variables, |i, v| {
                    ui.table_next_column();
                    ui.text(s(v, "variableID", &i.to_string()));
                    ui.table_next_column();
                    text_cell(ui, "##name", v, "variableName", "");
                    ui.table_next_column();
                    combo_enum(ui, "##type", v, "variableType", &VARIABLE_TYPES);
                    for (id, field, default) in [("##val", "variableValue", "0"), ("##min", "variableMinValue", "0"), ("##max", "variableMaxValue", "0"), ("##quad", "variableQuadValues", "")] {
                        ui.table_next_column();
                        text_cell(ui, id, v, field, default);
                    }
                });
                if ui.button("Add Variable") {
                    let id = gs.variables.len();
                    gs.variables.push(json!({
                        "variableID": id, "variableName": "", "variableType": 0, "variableValue": "0",
                        "variableMinValue": "0", "variableMaxValue": "0", "variableQuadValues": "",
                    }));
                }
                delete_last(ui, &mut gs.variables);
            }
            "events" => {
                item_table(ui, "##evt_tbl", "evt", &[("ID", 40.0), ("Name", 0.0), ("Flags", 130.0)], &mut gs.events, |i, e| {
                    ui.table_next_column();
                    ui.text(s(e, "eventID", &i.to_string()));
                    ui.table_next_column();
                    text_cell(ui, "##name", e, "eventName", "");
                    ui.table_next_column();
                    combo_enum(ui, "##flags", e, "eventFlags", &EVENT_FLAGS);
                });
                if ui.button("Add Event") {
                    let id = gs.events.len();
                    gs.events.push(json!({"eventID": id, "eventName": "", "eventFlags": 0}));
                }
                delete_last(ui, &mut gs.events);
            }
            "transitions" => {
                let columns = [
                    ("ID", 30.0),
                    ("Name", 0.0),
                    ("Duration", 70.0),
                    ("Self Trans. Mode", 120.0),
                    ("Event Mode", 120.0),
                    ("Flags", 120.0),
                    ("End Mode", 120.0),
                    ("Blend Curve", 100.0),
                ];
                item_table(ui, "##trans_tbl", "trans", &columns, &mut gs.transitions, |i, t| {
                    ui.table_next_column();
                    ui.text(s(t, "transitionID", &i.to_string()));
                    ui.table_next_column();
                    text_cell(ui, "##name", t, "transitionName", "");
                    ui.table_next_column();
                    text_cell(ui, "##dur", t, "transitionDuration", "0");
                    for (id, field, options) in [
                        ("##stm", "transitionSelfTransitionMode", &SELF_TRANSITION_MODES[..]),
                        ("##em", "transitionEventMode", &EVENT_MODES[..]),
                        ("##fl", "transitionFlags", &TRANSITION_FLAGS[..]),
                        ("##endm", "transitionEndMode", &END_MODES[..]),
                        ("##bc", "transitionBlendCurve", &BLEND_CURVES[..]),
                    ] {
                        ui.table_next_column();
                        combo_enum(ui, id, t, field, options);
                    }
                });
                if ui.button("Add Transition") {
                    let id = gs.transitions.len();
                    gs.transitions.push(json!({
                        "transitionID": id, "transitionName": "", "transitionDuration": "0", "transitionSelfTransitionMode": 0,
                        "transitionEventMode": 0, "transitionFlags": 0, "transitionEndMode": 0, "transitionBlendCurve": 0,
                        "transitionVariableBindingSet": 0, "transitionToGeneratorStartTimeFraction": "0",
                    }));
                }
                delete_last(ui, &mut gs.transitions);
            }
            "payloads" => {
                item_table(ui, "##pay_tbl", "pay", &[("ID", 40.0), ("Name", 0.0)], &mut gs.payloads, |i, p| {
                    ui.table_next_column();
                    ui.text(s(p, "payloadID", &i.to_string()));
                    ui.table_next_column();
                    text_cell(ui, "##name", p, "payloadName", "");
                });
                if ui.button("Add Payload") {
                    let id = gs.payloads.len();
                    gs.payloads.push(json!({"payloadID": id, "payloadName": ""}));
                }
                delete_last(ui, &mut gs.payloads);
            }
            _ => {
                item_table(ui, "##prop_tbl", "prop", &[("ID", 40.0), ("Name", 0.0), ("Type", 110.0)], &mut gs.properties, |i, p| {
                    ui.table_next_column();
                    ui.text(s(p, "propertiesID", &i.to_string()));
                    ui.table_next_column();
                    text_cell(ui, "##name", p, "propertiesName", "");
                    ui.table_next_column();
                    combo_enum(ui, "##type", p, "propertiesType", &VARIABLE_TYPES);
                });
                if ui.button("Add Property") {
                    let id = gs.properties.len();
                    gs.properties.push(json!({"propertiesID": id, "propertiesName": "", "propertiesType": 0}));
                }
                delete_last(ui, &mut gs.properties);
            }
        }
    }

}

fn delete_last(ui: &Ui, items: &mut Vec<Value>) {
    ui.same_line();
    if ui.button("Delete Last") {
        items.pop();
    }
}
