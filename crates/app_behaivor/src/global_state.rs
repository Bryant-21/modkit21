//! Items stay the raw dicts the importer, the dialogs and the presets write (`variableName`, `eventName`,
//! `transitionName`, ...). There are no `add_variable`-style helpers: callers edit the lists directly.

use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlobalState {
    pub variables: Vec<Value>,
    pub events: Vec<Value>,
    pub payloads: Vec<Value>,
    pub transitions: Vec<Value>,
    pub properties: Vec<Value>,
}

fn list(data: &Value, key: &str) -> Vec<Value> {
    data.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
}

impl GlobalState {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn to_json(&self) -> Value {
        json!({
            "variables": self.variables,
            "events": self.events,
            "payloads": self.payloads,
            "transitions": self.transitions,
            "properties": self.properties,
        })
    }

    pub fn from_json(data: &Value) -> Self {
        Self {
            variables: list(data, "variables"),
            events: list(data, "events"),
            payloads: list(data, "payloads"),
            transitions: list(data, "transitions"),
            properties: list(data, "properties"),
        }
    }
}

/// `dict.get(key, default)` on an item that may not be an object.
pub fn field<'a>(item: &'a Value, key: &str) -> Option<&'a Value> {
    item.as_object().and_then(|m: &Map<String, Value>| m.get(key))
}
