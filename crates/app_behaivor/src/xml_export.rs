//! Values are interpolated with `str()` semantics and never escaped. Lines end in plain `\r\n`; the reader folds
//! `\r\r\n` and `\r\n` to one newline.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use mk_core::py_json::{float_repr, py_str};
use serde_json::{Value, json};

use crate::global_state::{GlobalState, field};
use crate::graph::Node;
use crate::node_types::{self, NodeType};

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

const VARIABLE_TYPES: [&str; 8] = [
    "VARIABLE_TYPE_BOOL",
    "VARIABLE_TYPE_INT8",
    "VARIABLE_TYPE_INT16",
    "VARIABLE_TYPE_INT32",
    "VARIABLE_TYPE_REAL",
    "VARIABLE_TYPE_POINTER",
    "VARIABLE_TYPE_VECTOR4",
    "VARIABLE_TYPE_QUATERNION",
];

/// The int a dict keyed by ints would match (`True == 1`, `2.0 == 2`).
fn key(v: &Value) -> Option<i64> {
    match v {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9.0e18).map(|f| f as i64)),
        _ => None,
    }
}

fn eq(v: &Value, n: i64) -> bool {
    key(v) == Some(n)
}

fn lookup<'a>(table: &[&'a str], v: &Value, default: &'a str) -> &'a str {
    key(v).and_then(|k| usize::try_from(k).ok()).and_then(|k| table.get(k).copied()).unwrap_or(default)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn get(item: &Value, k: &str, default: Value) -> Value {
    field(item, k).cloned().unwrap_or(default)
}

/// `f"#{base + v}"`; a non-number is an error.
fn reference(base: i64, v: &Value) -> Result<String> {
    match (key(v), v.as_f64()) {
        (Some(k), _) if !v.is_f64() => Ok(format!("#{}", base + k)),
        (_, Some(f)) => Ok(format!("#{}", float_repr(base as f64 + f))),
        _ => bail!("payload/transition index must be a number, got {}", py_str(v)),
    }
}

/// `float(value)` semantics; `None` is the error case, which maps to 0.
fn py_float(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => n.as_f64(),
        // shortcut: no `1_000` digit separators, which float() in other runtimes also accepts; add if a graph uses them.
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `struct.unpack("<I", struct.pack("<f", value))`; packing errors on finite values beyond f32 range.
fn float_to_u32(value: f64) -> Result<u32> {
    if value.is_nan() {
        return Ok(if value.is_sign_negative() { 0xffc0_0000 } else { 0x7fc0_0000 });
    }
    let single = value as f32;
    if single.is_infinite() && value.is_finite() {
        bail!("float too large to pack with f format: {}", float_repr(value));
    }
    Ok(single.to_bits())
}

fn real_bound(v: &Value) -> Result<Value> {
    Ok(match py_float(v) {
        Some(f) => json!(float_to_u32(f)?),
        None => json!(0),
    })
}

fn flags_to_string(flags: &Value) -> Result<String> {
    let items = flags.as_array().ok_or_else(|| anyhow!("transition flags must be a list, got {}", py_str(flags)))?;
    let parts: Vec<&str> =
        items.iter().zip(TRANSITION_FLAG_NAMES).filter(|(set, _)| truthy(set)).map(|(_, name)| name).collect();
    Ok(if parts.is_empty() { "0".into() } else { parts.join("|") })
}

static EMPTY: std::sync::LazyLock<Node> = std::sync::LazyLock::new(Node::new);

struct Writer<'a> {
    out: String,
    conn_map: BTreeMap<(i64, i64), Vec<i64>>,
    export_idx: i64,
    trans_len: i64,
    payload_len: i64,
    nd: &'a Node,
    node_id: Option<i64>,
}

impl Writer<'_> {
    fn w(&mut self, indent: usize, text: impl AsRef<str>) {
        self.out.push_str(&"    ".repeat(indent));
        self.out.push_str(text.as_ref());
        self.out.push_str("\r\n");
    }

    fn v(&self, k: &str, default: Value) -> Value {
        self.nd.get(k).cloned().unwrap_or(default)
    }

    fn s(&self, k: &str, default: Value) -> String {
        py_str(&self.v(k, default))
    }

    fn lower(&self, k: &str, default: bool) -> String {
        self.s(k, json!(default)).to_lowercase()
    }

    fn targets(&self, port: i64) -> Vec<i64> {
        self.node_id.and_then(|id| self.conn_map.get(&(id, port))).cloned().unwrap_or_default()
    }

    fn conn(&self, port: i64) -> String {
        self.targets(port).first().map_or("null".into(), |t| format!("#{t}"))
    }

    fn payload_ref(&self, payload: &Value) -> Result<String> {
        reference(self.export_idx + self.trans_len, payload)
    }

    fn list_param(&mut self, name: &str, port: i64) {
        let targets = self.targets(port);
        self.w(3, format!(r##"<hkparam name="{name}" numelements="{}">"##, targets.len()));
        for t in targets {
            self.w(3, format!("#{t}"));
        }
        self.w(3, "</hkparam>");
    }

    fn standard_header(&mut self, defn: &NodeType, node_id: &str, has_vbs: bool, is_generator: bool) {
        self.w(2, format!(r##"<hkobject class="{}" name="#{node_id}" signature="{}">"##, defn.xml_class, defn.signature));
        self.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
        if has_vbs {
            let vbs = self.conn(0);
            self.w(3, format!(r##"<hkparam name="variableBindingSet">{vbs}</hkparam>"##));
        }
        for c in ["cachedBindables", "areBindablesCached", "hasEnableChanged"] {
            self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
        }
        let (user, name) = (self.s("userData", json!(0)), self.s("nodeName", json!("")));
        self.w(3, format!(r##"<hkparam name="userData">{user}</hkparam>"##));
        self.w(3, format!(r##"<hkparam name="name">{name}</hkparam>"##));
        for c in ["id", "cloneState", "type", "nodeInfo"] {
            self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
        }
        if is_generator {
            for c in ["partitionInfo", "syncInfo", "pad1", "pad2", "pad3", "pad4"] {
                self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
            }
        }
    }

    fn modifier_header(&mut self, defn: &NodeType, node_id: &str) {
        self.standard_header(defn, node_id, true, false);
        let enable = self.lower("enable", true);
        self.w(3, format!(r##"<hkparam name="enable">{enable}</hkparam>"##));
        for c in ["padModifier1", "padModifier2", "padModifier3"] {
            self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
        }
    }

    fn param(&mut self, name: &str, k: &str, default: Value) {
        let value = self.s(k, default);
        self.w(3, format!(r##"<hkparam name="{name}">{value}</hkparam>"##));
    }

    fn event_property(&mut self, event_name: &str, id_key: &str, payload_key: &str) -> Result<()> {
        self.w(3, format!(r##"<hkparam name="{event_name}">"##));
        self.w(4, format!(r##"<hkobject class="hkbEventProperty" name="{event_name}" signature="0xdb38a15">"##));
        let id = self.s(id_key, json!(-1));
        self.w(5, format!(r##"<hkparam name="id">{id}</hkparam>"##));
        let payload = self.v(payload_key, json!(-1));
        let payload = if eq(&payload, -1) { "null".into() } else { self.payload_ref(&payload)? };
        self.w(5, format!(r##"<hkparam name="payload">{payload}</hkparam>"##));
        self.w(4, "</hkobject>");
        self.w(3, "</hkparam>");
        Ok(())
    }

    fn alarm_event(&mut self, payload_requires_event: bool) -> Result<()> {
        self.w(3, r##"<hkparam name="alarmEvent">"##);
        self.w(4, r##"<hkobject class="hkbEventProperty" name="alarmEvent" signature="0xdb38a15">"##);
        let event_id = self.v("eventId", json!(-1));
        self.w(5, format!(r##"<hkparam name="id">{}</hkparam>"##, py_str(&event_id)));
        let payload = self.v("payload", json!(-1));
        // hkbTimerModifier writes a payload reference whenever its event is set, even for payload -1.
        let has_payload = if payload_requires_event { !eq(&event_id, -1) } else { !eq(&payload, -1) };
        let payload = if has_payload { self.payload_ref(&payload)? } else { "null".into() };
        self.w(5, format!(r##"<hkparam name="payload">{payload}</hkparam>"##));
        self.w(4, "</hkobject>");
        self.w(3, "</hkparam>");
        Ok(())
    }

    fn node(&mut self, defn: &NodeType) -> Result<()> {
        let node_id = self.s("nodeID", json!(0));
        let id = node_id.as_str();
        let (cls, sig) = (defn.xml_class.as_str(), defn.signature.as_str());
        match defn.type_id {
            0 => {
                self.w(2, format!(r##"<hkobject class="hkRootLevelContainer" name="#{id}" signature="{sig}">"##));
                self.w(3, r##"<hkparam name="namedVariants" numelements="1">"##);
                self.w(4, "<hkobject>");
                let class_name = self.s("className", json!("hkbBehaviorGraph"));
                self.w(5, format!(r##"<hkparam name="name">{class_name}</hkparam>"##));
                self.w(5, format!(r##"<hkparam name="className">{class_name}</hkparam>"##));
                let variant = self.conn(0);
                self.w(5, format!(r##"<hkparam name="variant">{variant}</hkparam>"##));
                self.w(4, "</hkobject>");
                self.w(3, "</hkparam>");
            }
            1 => {
                self.standard_header(defn, id, false, true);
                self.w(3, r##"<hkparam name="variableBindingSet">null</hkparam>"##);
                self.w(3, r##"<hkparam name="variableMode">VARIABLE_MODE_DISCARD_WHEN_INACTIVE</hkparam>"##);
                let root = self.conn(0);
                self.w(3, format!(r##"<hkparam name="rootGenerator">{root}</hkparam>"##));
                let data = self.export_idx + self.trans_len + self.payload_len + 1;
                self.w(3, format!(r##"<hkparam name="data">#{data}</hkparam>"##));
            }
            5 => {
                self.standard_header(defn, id, true, true);
                self.w(3, r##"<hkparam name="eventToSendWhenStateOrTransitionChanges">"##);
                self.w(4, r##"<hkobject class="hkbEvent" name="eventToSendWhenStateOrTransitionChanges" signature="0x3e0fd810">"##);
                let event = self.s("eventId", json!(-1));
                self.w(5, format!(r##"<hkparam name="id">{event}</hkparam>"##));
                let payload = self.v("payload", json!(-1));
                let payload = if eq(&payload, -1) { "null".into() } else { self.payload_ref(&payload)? };
                self.w(5, format!(r##"<hkparam name="payload">{payload}</hkparam>"##));
                self.w(5, "<!-- sender SERIALIZE_IGNORED -->");
                self.w(4, "</hkobject>");
                self.w(3, "</hkparam>");
                self.w(3, r##"<hkparam name="startStateIdSelector">null</hkparam>"##);
                self.param("startStateId", "startStateId", json!(0));
                self.w(3, r##"<hkparam name="returnToPreviousStateEventId">-1</hkparam>"##);
                for k in ["randomTransitionEventId", "transitionToNextHigherStateEventId", "transitionToNextLowerStateEventId", "syncVariableIndex"] {
                    self.param(k, k, json!(-1));
                }
                // A real bool: a capitalised `False` is rejected by the packer.
                let wrap = self.lower("wrapAroundStateId", false);
                self.w(3, format!(r##"<hkparam name="wrapAroundStateId">{wrap}</hkparam>"##));
                self.w(3, r##"<hkparam name="maxSimultaneousTransitions">32</hkparam>"##);
                self.param("startStateMode", "startStateMode", json!("START_STATE_MODE_DEFAULT"));
                self.param("selfTransitionMode", "selfTransitionMode", json!("SELF_TRANSITION_MODE_NO_TRANSITION"));
                self.list_param("states", 1);
                let wildcards = self.conn(2);
                self.w(3, format!(r##"<hkparam name="wildcardTransitions">{wildcards}</hkparam>"##));
            }
            6 => {
                self.w(2, format!(r##"<hkobject class="{cls}" name="#{id}" signature="{sig}">"##));
                self.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
                let vbs = self.conn(0);
                self.w(3, format!(r##"<hkparam name="variableBindingSet">{vbs}</hkparam>"##));
                for c in ["cachedBindables", "areBindablesCached", "hasEnableChanged"] {
                    self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
                }
                self.w(3, r##"<hkparam name="listeners" numelements="0">"##);
                self.w(3, "</hkparam>");
                for (port, name) in [(1, "enterNotifyEvents"), (2, "exitNotifyEvents"), (3, "transitions"), (4, "generator")] {
                    let target = self.conn(port);
                    self.w(3, format!(r##"<hkparam name="{name}">{target}</hkparam>"##));
                }
                self.param("name", "nodeName", json!(""));
                self.param("stateId", "stateId", json!(0));
                self.param("probability", "probability", json!("1.000000"));
                let enable = self.lower("enable", true);
                self.w(3, format!(r##"<hkparam name="enable">{enable}</hkparam>"##));
                self.w(3, "<!-- hasEventlessTransitions SERIALIZE_IGNORED -->");
            }
            7 => {
                self.w(2, format!(r##"<hkobject class="{cls}" name="#{id}" signature="{sig}">"##));
                self.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
                let array = self.v("transitionArray", json!([]));
                let array = array.as_array().cloned().unwrap_or_default();
                self.w(3, format!(r##"<hkparam name="transitions" numelements="{}">"##, array.len()));
                for t in &array {
                    self.w(4, "<hkobject>");
                    for interval in ["triggerInterval", "initiateInterval"] {
                        self.w(5, format!(r##"<hkparam name="{interval}">"##));
                        self.w(6, format!(r##"<hkobject class="hkbStateMachineTimeInterval" name="{interval}" signature="0x60a881e5">"##));
                        self.w(7, r##"<hkparam name="enterEventId">-1</hkparam>"##);
                        self.w(7, r##"<hkparam name="exitEventId">-1</hkparam>"##);
                        self.w(7, r##"<hkparam name="enterTime">0.0</hkparam>"##);
                        self.w(7, r##"<hkparam name="exitTime">0.0</hkparam>"##);
                        self.w(6, "</hkobject>");
                        self.w(5, "</hkparam>");
                    }
                    let transition = reference(self.export_idx + 1, &get(t, "transition", json!(0)))?;
                    self.w(5, format!(r##"<hkparam name="transition">{transition}</hkparam>"##));
                    self.w(5, r##"<hkparam name="condition">null</hkparam>"##);
                    for (k, default) in [("eventId", -1), ("toStateId", 0), ("fromNestedStateId", 0), ("toNestedStateId", 0), ("priority", 0)] {
                        self.w(5, format!(r##"<hkparam name="{k}">{}</hkparam>"##, py_str(&get(t, k, json!(default)))));
                    }
                    let flags = flags_to_string(&get(t, "flags", Value::Array(vec![Value::Bool(false); 15])))?;
                    self.w(5, format!(r##"<hkparam name="flags">{flags}</hkparam>"##));
                    self.w(4, "</hkobject>");
                }
                self.w(3, "</hkparam>");
                self.w(3, "<!-- hasEventlessTransitions SERIALIZE_IGNORED -->");
                self.w(3, "<!-- hasTimeBoundedTransitions SERIALIZE_IGNORED -->");
            }
            8 => {
                self.w(2, format!(r##"<hkobject class="{cls}" name="#{id}" signature="{sig}">"##));
                self.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
                let events = self.v("eventsArray", json!([]));
                let events = events.as_array().cloned().unwrap_or_default();
                self.w(3, format!(r##"<hkparam name="events" numelements="{}">"##, events.len()));
                for e in &events {
                    self.w(4, "<hkobject>");
                    self.w(5, format!(r##"<hkparam name="id">{}</hkparam>"##, py_str(&get(e, "eventID", json!(-1)))));
                    let payload = get(e, "payloadID", json!(-1));
                    let payload = if payload.is_null() || eq(&payload, -1) { "null".into() } else { self.payload_ref(&payload)? };
                    self.w(5, format!(r##"<hkparam name="payload">{payload}</hkparam>"##));
                    self.w(4, "</hkobject>");
                }
                self.w(3, "</hkparam>");
            }
            17 => {
                self.w(2, format!(r##"<hkobject class="{cls}" name="#{id}" signature="{sig}">"##));
                self.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
                let bindings = self.v("bindingArray", json!([]));
                let bindings = bindings.as_array().cloned().unwrap_or_default();
                self.w(3, format!(r##"<hkparam name="bindings" numelements="{}">"##, bindings.len()));
                for b in &bindings {
                    self.w(4, "<hkobject>");
                    self.w(5, format!(r##"<hkparam name="memberPath">{}</hkparam>"##, py_str(&get(b, "memberPath", json!("")))));
                    for c in ["memberClass", "offsetInObjectPlusOne", "offsetInArrayPlusOne", "rootVariableIndex"] {
                        self.w(5, format!("<!-- {c} SERIALIZE_IGNORED -->"));
                    }
                    self.w(5, format!(r##"<hkparam name="variableIndex">{}</hkparam>"##, py_str(&get(b, "variableIndex", json!(0)))));
                    self.w(5, r##"<hkparam name="bitIndex">255</hkparam>"##);
                    let binding_type = py_str(&get(b, "bindingType", json!("BINDING_TYPE_VARIABLE")));
                    self.w(5, format!(r##"<hkparam name="bindingType">{binding_type}</hkparam>"##));
                    for c in ["memberType", "variableType", "flags"] {
                        self.w(5, format!("<!-- {c} SERIALIZE_IGNORED -->"));
                    }
                    self.w(4, "</hkobject>");
                }
                self.w(3, "</hkparam>");
                self.param("indexOfBindingToEnable", "indexOfBindingToEnable", json!(-1));
                self.w(3, "<!-- hasOutputBinding SERIALIZE_IGNORED -->");
                self.w(3, "<!-- initializedOffsets SERIALIZE_IGNORED -->");
            }
            23 => {
                self.standard_header(defn, id, true, true);
                self.param("referencePoseWeightThreshold", "referencePoseWeightThreshold", json!("0.0"));
                self.param("blendParameter", "blendParameter", json!("0.000000"));
                self.param("minCyclicBlendParameter", "minCyclicBlendParameter", json!("0.000000"));
                self.param("maxCyclicBlendParameter", "maxCyclicBlendParameter", json!("1.000000"));
                self.param("indexOfSyncMasterChild", "indexOfSyncMasterChild", json!(65535));
                self.param("flags", "flagsIndex", json!(0));
                let subtract = self.lower("subtractLastChild", false);
                self.w(3, format!(r##"<hkparam name="subtractLastChild">{subtract}</hkparam>"##));
                self.list_param("children", 1);
                for c in [
                    "childrenInternalStates",
                    "sortedChildren",
                    "endIntervalWeight",
                    "numActiveChildren",
                    "beginIntervalIndex",
                    "endIntervalIndex",
                    "initSync",
                    "doSubtractiveBlend",
                ] {
                    self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
                }
            }
            24 => {
                self.w(2, format!(r##"<hkobject class="{cls}" name="#{id}" signature="{sig}">"##));
                self.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
                let vbs = self.conn(0);
                self.w(3, format!(r##"<hkparam name="variableBindingSet">{vbs}</hkparam>"##));
                for c in ["cachedBindables", "areBindablesCached", "hasEnableChanged"] {
                    self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
                }
                for (port, name) in [(1, "generator"), (2, "boneWeights")] {
                    let target = self.conn(port);
                    self.w(3, format!(r##"<hkparam name="{name}">{target}</hkparam>"##));
                }
                self.param("weight", "weight", json!("1.000000"));
                self.param("worldFromModelWeight", "worldFromModelWeight", json!("1.000000"));
            }
            25 => {
                self.standard_header(defn, id, true, true);
                self.param("animationName", "animationName", json!(""));
                let triggers = self.conn(1);
                self.w(3, format!(r##"<hkparam name="triggers">{triggers}</hkparam>"##));
                for (k, default) in [
                    ("cropStartAmountLocalTime", "0.000000"),
                    ("cropEndAmountLocalTime", "0.000000"),
                    ("startTime", "0.000000"),
                    ("playbackSpeed", "1.000000"),
                    ("enforcedDuration", "0.000000"),
                    ("userControlledTimeFraction", "0.000000"),
                ] {
                    self.param(k, k, json!(default));
                }
                let mode = lookup(&["MODE_SINGLE_PLAY", "MODE_LOOPING", "MODE_USER_CONTROLLED"], &self.v("mode", json!(0)), "MODE_SINGLE_PLAY");
                self.w(3, format!(r##"<hkparam name="mode">{mode}</hkparam>"##));
                self.param("flags", "flagsIndex", json!(0));
            }
            30 => {
                self.modifier_header(defn, id);
                self.param("alarmTimeSeconds", "alarmTimeSeconds", json!("0.000000"));
                self.alarm_event(true)?;
                self.w(3, "<!-- secondsElapsed SERIALIZE_IGNORED -->");
            }
            38 => {
                self.modifier_header(defn, id);
                self.w(3, r##"<hkparam name="contactEvent">"##);
                self.w(4, r##"<hkobject class="hkbEventProperty" name="contactEvent" signature="0xdb38a15">"##);
                let event_id = self.v("eventId", json!(-1));
                self.w(5, format!(r##"<hkparam name="id">{}</hkparam>"##, py_str(&event_id)));
                let payload = self.v("payload", json!(-1));
                let payload = if eq(&event_id, -1) || eq(&payload, -1) { "null".into() } else { self.payload_ref(&payload)? };
                self.w(5, format!(r##"<hkparam name="payload">{payload}</hkparam>"##));
                self.w(4, "</hkobject>");
                self.w(3, "</hkparam>");
                let bones = self.conn(1);
                self.w(3, format!(r##"<hkparam name="bones">{bones}</hkparam>"##));
                self.w(3, "<!-- throwEvent SERIALIZE_IGNORED -->");
            }
            39 => {
                self.standard_header(defn, id, true, true);
                let blender = self.conn(1);
                self.w(3, format!(r##"<hkparam name="pBlenderGenerator">{blender}</hkparam>"##));
                for event in ["EventToFreezeBlendValue", "EventToCrossBlend", "TransitionOutEvent", "TransitionInEvent"] {
                    self.event_property(event, &format!("{event}ID"), &format!("{event}Payload"))?;
                }
                self.w(3, r##"<hkparam name="fBlendParameter">0.0</hkparam>"##);
                self.param("fTransitionDuration", "fTransitionDuration", json!("0.000000"));
                self.w(3, r##"<hkparam name="eBlendCurve">0</hkparam>"##);
                for c in ["pTransitionBlenderGeneratorsA", "sortedChildren", "pTempOutput", "currentMode"] {
                    self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
                }
            }
            43 => {
                self.modifier_header(defn, id);
                let list = |k: &str| self.v(k, json!([])).as_array().cloned().unwrap_or_default();
                let (float_var, float_val, int_var, int_val) =
                    (list("floatVariable"), list("floatValue"), list("intVariable"), list("intValue"));
                let at = |items: &[Value], i: usize, default: Value| py_str(items.get(i).unwrap_or(&default));
                for i in 0..20 {
                    self.w(3, format!(r##"<hkparam name="floatVariable{}">{}</hkparam>"##, i + 1, at(&float_var, i, json!("0"))));
                    self.w(3, format!(r##"<hkparam name="floatValue{}">{}</hkparam>"##, i + 1, at(&float_val, i, json!("0"))));
                }
                for i in 0..4 {
                    self.w(3, format!(r##"<hkparam name="intVariable{}">{}</hkparam>"##, i + 1, at(&int_var, i, json!(0))));
                    self.w(3, format!(r##"<hkparam name="intValue{}">{}</hkparam>"##, i + 1, at(&int_val, i, json!(0))));
                }
            }
            45 => {
                self.modifier_header(defn, id);
                self.param("alarmTimeSeconds", "alarmTimeSeconds", json!("0.000000"));
                self.alarm_event(false)?;
                let reset = self.lower("resetAlarm", false);
                self.w(3, format!(r##"<hkparam name="resetAlarm">{reset}</hkparam>"##));
                self.w(3, "<!-- secondsElapsed SERIALIZE_IGNORED -->");
            }
            _ => self.generic_node(defn, id),
        }
        self.w(2, "</hkobject>");
        Ok(())
    }

    fn generic_node(&mut self, defn: &NodeType, id: &str) {
        self.w(2, format!(r##"<hkobject class="{}" name="#{id}" signature="{}">"##, defn.xml_class, defn.signature));
        self.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
        if defn.output_ports.first().is_some_and(|p| p.0 == "variableBindingSet") {
            let vbs = self.conn(0);
            self.w(3, format!(r##"<hkparam name="variableBindingSet">{vbs}</hkparam>"##));
        }
        if defn.has_property("userData") || defn.has_property("nodeName") {
            for c in ["cachedBindables", "areBindablesCached", "hasEnableChanged"] {
                self.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
            }
            if defn.has_property("userData") {
                self.param("userData", "userData", json!(0));
            }
            if defn.has_property("nodeName") {
                self.param("name", "nodeName", json!(""));
            }
        }
        if defn.has_property("enable") {
            let enable = self.lower("enable", true);
            self.w(3, format!(r##"<hkparam name="enable">{enable}</hkparam>"##));
        }
        const SKIP: [&str; 7] = ["userData", "nodeName", "enable", "nodeID", "nodeTypeID", "nodeColorID", "nodePosition"];
        for (name, kind, default) in &defn.properties {
            if !SKIP.contains(&name.as_str()) && kind != "list" {
                self.param(name, name, default.clone());
            }
        }
        for (port, (name, multi)) in defn.output_ports.iter().enumerate().skip(1) {
            if *multi {
                self.list_param(name, port as i64);
            } else {
                let target = self.conn(port as i64);
                self.w(3, format!(r##"<hkparam name="{name}">{target}</hkparam>"##));
            }
        }
    }
}

fn blending_transition(w: &mut Writer, t: &Value, idx: i64) {
    w.w(2, format!(r##"<hkobject class="hkbBlendingTransitionEffect" name="#{idx}" signature="0x14e54c5c">"##));
    w.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
    w.w(3, r##"<hkparam name="variableBindingSet">null</hkparam>"##);
    for c in ["cachedBindables", "areBindablesCached", "hasEnableChanged"] {
        w.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
    }
    w.w(3, r##"<hkparam name="userData">0</hkparam>"##);
    w.w(3, format!(r##"<hkparam name="name">{}</hkparam>"##, py_str(&get(t, "transitionName", json!("")))));
    for c in ["id", "cloneState", "type", "nodeInfo", "partitionInfo", "syncInfo", "pad1", "pad2", "pad3", "pad4"] {
        w.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
    }
    let self_modes = [
        "SELF_TRANSITION_MODE_CONTINUE_IF_CYCLIC_BLEND_IF_ACYCLIC",
        "SELF_TRANSITION_MODE_CONTINUE",
        "SELF_TRANSITION_MODE_RESET",
        "SELF_TRANSITION_MODE_BLEND",
    ];
    let mode = lookup(&self_modes, &get(t, "transitionSelfTransitionMode", json!(0)), self_modes[0]);
    w.w(3, format!(r##"<hkparam name="selfTransitionMode">{mode}</hkparam>"##));
    let event_modes = ["EVENT_MODE_DEFAULT", "EVENT_MODE_PROCESS_ALL", "EVENT_MODE_IGNORE_FROM_GENERATOR", "EVENT_MODE_IGNORE_TO_GENERATOR"];
    let mode = lookup(&event_modes, &get(t, "transitionEventMode", json!(0)), event_modes[0]);
    w.w(3, format!(r##"<hkparam name="eventMode">{mode}</hkparam>"##));
    for c in ["defaultEventMode", "patchedBindingInfo", "fromGenerator", "toGenerator"] {
        w.w(3, format!("<!-- {c} SERIALIZE_IGNORED -->"));
    }
    w.w(3, format!(r##"<hkparam name="duration">{}</hkparam>"##, py_str(&get(t, "transitionDuration", json!("0.000000")))));
    let fraction = py_str(&get(t, "transitionToGeneratorStartTimeFraction", json!("0.000000")));
    w.w(3, format!(r##"<hkparam name="toGeneratorStartTimeFraction">{fraction}</hkparam>"##));
    let flags = [
        "FLAG_NONE",
        "FLAG_IGNORE_FROM_WORLD_FROM_MODEL",
        "FLAG_SYNC",
        "FLAG_IGNORE_TO_WORLD_FROM_MODEL",
        "FLAG_IGNORE_TO_WORLD_FROM_MODEL_ROTATION",
    ];
    let flag = lookup(&flags, &get(t, "transitionFlags", json!(0)), "FLAG_NONE");
    w.w(3, format!(r##"<hkparam name="flags">{flag}</hkparam>"##));
    let end = lookup(&["END_MODE_NONE", "END_MODE_CAP_DURATION_AT_END_OF_FROM_GENERATOR"], &get(t, "transitionEndMode", json!(0)), "END_MODE_NONE");
    w.w(3, format!(r##"<hkparam name="endMode">{end}</hkparam>"##));
    w.w(3, format!(r##"<hkparam name="blendCurve">{}</hkparam>"##, py_str(&get(t, "transitionBlendCurve", json!(0)))));
    w.w(2, "</hkobject>");
}

fn string_event_payload(w: &mut Writer, payload: &Value, idx: i64) {
    let name = field(payload, "payloadName").cloned().unwrap_or_else(|| get(payload, "name", json!("")));
    w.w(2, format!(r##"<hkobject class="hkbStringEventPayload" name="#{idx}" signature="0xdf5fe694">"##));
    w.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
    w.w(3, format!(r##"<hkparam name="data">{}</hkparam>"##, py_str(&name)));
    w.w(2, "</hkobject>");
}

fn role_infos(w: &mut Writer, name: &str, items: &[Value], type_key: &str) {
    if items.is_empty() {
        w.w(3, format!(r##"<hkparam name="{name}" numelements="0"/>"##));
        return;
    }
    w.w(3, format!(r##"<hkparam name="{name}" numelements="{}">"##, items.len()));
    for item in items {
        w.w(4, "<hkobject>");
        w.w(5, r##"<hkparam name="role">"##);
        w.w(6, r##"<hkobject class="hkbRoleAttribute" name="role" signature="0xfecef669">"##);
        w.w(7, r##"<hkparam name="role">ROLE_DEFAULT</hkparam>"##);
        w.w(7, r##"<hkparam name="flags">FLAG_NONE</hkparam>"##);
        w.w(6, "</hkobject>");
        w.w(5, "</hkparam>");
        let kind = lookup(&VARIABLE_TYPES, &get(item, type_key, json!(0)), VARIABLE_TYPES[0]);
        w.w(5, format!(r##"<hkparam name="type">{kind}</hkparam>"##));
        w.w(4, "</hkobject>");
    }
    w.w(3, "</hkparam>");
}

fn behavior_graph_data(w: &mut Writer, gs: &GlobalState, idx: i64) -> Result<()> {
    w.w(2, format!(r##"<hkobject class="hkbBehaviorGraphData" name="#{idx}" signature="0x907a8222">"##));
    w.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
    w.w(3, r##"<hkparam name="attributeDefaults" numelements="0"/>"##);
    role_infos(w, "variableInfos", &gs.variables, "variableType");
    role_infos(w, "characterPropertyInfos", &gs.properties, "propertiesType");
    if gs.events.is_empty() {
        w.w(3, r##"<hkparam name="eventInfos" numelements="0"/>"##);
    } else {
        w.w(3, format!(r##"<hkparam name="eventInfos" numelements="{}">"##, gs.events.len()));
        for e in &gs.events {
            let flags = if eq(&get(e, "eventFlags", json!(0)), 1) { "FLAG_SYNC_POINT" } else { "0" };
            w.w(4, "<hkobject>");
            w.w(5, format!(r##"<hkparam name="flags">{flags}</hkparam>"##));
            w.w(4, "</hkobject>");
        }
        w.w(3, "</hkparam>");
    }
    if gs.variables.is_empty() {
        w.w(3, r##"<hkparam name="variableBounds" numelements="0"/>"##);
    } else {
        w.w(3, format!(r##"<hkparam name="variableBounds" numelements="{}">"##, gs.variables.len()));
        for var in &gs.variables {
            let (mut min, mut max) = (get(var, "variableMinValue", json!("0")), get(var, "variableMaxValue", json!("0")));
            if eq(&get(var, "variableType", json!(0)), 4) {
                (min, max) = (real_bound(&min)?, real_bound(&max)?);
            }
            w.w(4, "<hkobject>");
            for (name, value) in [("min", min), ("max", max)] {
                w.w(5, format!(r##"<hkparam name="{name}">"##));
                w.w(6, format!(r##"<hkobject class="hkbVariableValue" name="{name}" signature="0xb99bd6a">"##));
                w.w(7, format!(r##"<hkparam name="value">{}</hkparam>"##, py_str(&value)));
                w.w(6, "</hkobject>");
                w.w(5, "</hkparam>");
            }
            w.w(4, "</hkobject>");
        }
        w.w(3, "</hkparam>");
    }
    w.w(3, format!(r##"<hkparam name="variableInitialValues">#{}</hkparam>"##, idx + 1));
    w.w(3, format!(r##"<hkparam name="stringData">#{}</hkparam>"##, idx + 2));
    w.w(2, "</hkobject>");
    Ok(())
}

fn variable_value_set(w: &mut Writer, variables: &[Value], idx: i64) -> Result<()> {
    w.w(2, format!(r##"<hkobject class="hkbVariableValueSet" name="#{idx}" signature="0xeb5f7e25">"##));
    w.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
    let mut pointers = 0;
    if variables.is_empty() {
        w.w(3, r##"<hkparam name="wordVariableValues" numelements="0"/>"##);
    } else {
        w.w(3, format!(r##"<hkparam name="wordVariableValues" numelements="{}">"##, variables.len()));
        for var in variables {
            let kind = get(var, "variableType", json!(0));
            let mut value = get(var, "variableValue", json!("0"));
            if eq(&kind, 4) {
                value = real_bound(&value)?;
            }
            if eq(&kind, 5) {
                pointers += 1;
            }
            w.w(4, "<hkobject>");
            w.w(5, format!(r##"<hkparam name="value">{}</hkparam>"##, py_str(&value)));
            w.w(4, "</hkobject>");
        }
        w.w(3, "</hkparam>");
    }
    let quads: Vec<String> = variables
        .iter()
        .filter(|v| matches!(key(&get(v, "variableType", json!(0))), Some(6 | 7)))
        .map(|v| py_str(&get(v, "variableQuadValues", json!("0.0 0.0 0.0 0.0"))))
        .collect();
    if quads.is_empty() {
        w.w(3, r##"<hkparam name="quadVariableValues" numelements="0"/>"##);
    } else {
        w.w(3, format!(r##"<hkparam name="quadVariableValues" numelements="{}">"##, quads.len()));
        for q in quads {
            w.w(3, q);
        }
        w.w(3, "</hkparam>");
    }
    if pointers == 0 {
        w.w(3, r##"<hkparam name="variantVariableValues" numelements="0"/>"##);
    } else {
        w.w(3, format!(r##"<hkparam name="variantVariableValues" numelements="{pointers}">"##));
        for _ in 0..pointers {
            w.w(3, "null");
        }
        w.w(3, "</hkparam>");
    }
    w.w(2, "</hkobject>");
    Ok(())
}

fn names(w: &mut Writer, param: &str, items: &[Value], k: &str) {
    if items.is_empty() {
        w.w(3, format!(r##"<hkparam name="{param}" numelements="0"/>"##));
        return;
    }
    w.w(3, format!(r##"<hkparam name="{param}" numelements="{}">"##, items.len()));
    for item in items {
        w.w(4, format!("<hkcstring>{}</hkcstring>", py_str(&get(item, k, json!("")))));
    }
    w.w(3, "</hkparam>");
}

fn string_data(w: &mut Writer, gs: &GlobalState, idx: i64) {
    w.w(2, format!(r##"<hkobject class="hkbBehaviorGraphStringData" name="#{idx}" signature="0x1bd27f38">"##));
    w.w(3, "<!-- memSizeAndRefCount SERIALIZE_IGNORED -->");
    names(w, "eventNames", &gs.events, "eventName");
    w.w(3, r##"<hkparam name="attributeNames" numelements="0"/>"##);
    names(w, "variableNames", &gs.variables, "variableName");
    names(w, "characterPropertyNames", &gs.properties, "propertiesName");
    w.w(2, "</hkobject>");
}

/// The packfile XML for `nodes` (sorted by nodeID). Errors on a non-numeric payload or
/// transition index, a REAL bound beyond f32 range, or non-ASCII text.
pub fn export_xml(nodes: &[&Node], connections: &[[i64; 3]], gs: &GlobalState) -> Result<String> {
    let mut conn_map: BTreeMap<(i64, i64), Vec<i64>> = BTreeMap::new();
    for &[port, from, to] in connections {
        conn_map.entry((from, port)).or_default().push(to);
    }
    let export_idx = nodes.iter().filter_map(|n| n.get("nodeID").and_then(key)).max().unwrap_or(90);
    let mut w = Writer {
        out: String::new(),
        conn_map,
        export_idx,
        trans_len: gs.transitions.len() as i64,
        payload_len: gs.payloads.len() as i64,
        nd: nodes.first().copied().unwrap_or(&EMPTY),
        node_id: None,
    };
    w.out.push_str("<?xml version=\"1.0\" encoding=\"ASCII\" standalone=\"no\"?>\r\n");
    w.out.push_str("<hkpackfile classversion=\"11\" contentsversion=\"hk_2014.1.0-r1\">\r\n");
    w.out.push_str("    <hksection name=\"__data__\">\r\n");
    for nd in nodes {
        let defn = nd.get("nodeTypeID").map_or(Some(-1), key).and_then(node_types::get);
        let Some(defn) = defn.filter(|d| !d.metadata_only) else { continue };
        w.nd = nd;
        w.node_id = nd.get("nodeID").map_or(Some(0), key);
        w.node(defn)?;
    }
    let mut idx = export_idx;
    for t in &gs.transitions {
        idx += 1;
        blending_transition(&mut w, t, idx);
    }
    for p in &gs.payloads {
        idx += 1;
        string_event_payload(&mut w, p, idx);
    }
    behavior_graph_data(&mut w, gs, idx + 1)?;
    variable_value_set(&mut w, &gs.variables, idx + 2)?;
    string_data(&mut w, gs, idx + 3);
    w.out.push_str("    </hksection>\r\n");
    w.out.push_str("</hkpackfile>\r\n");
    if let Some(c) = w.out.chars().find(|c| !c.is_ascii()) {
        bail!("'ascii' codec can't encode character {c:?}");
    }
    Ok(w.out)
}
