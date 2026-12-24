//! The 53 node types with their properties and ports. `node_types.json` holds the table, in its order.

use std::sync::LazyLock;

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct NodeType {
    pub type_id: i64,
    pub class_name: String,
    pub xml_class: String,
    pub category: String,
    pub signature: String,
    /// `(name, kind, default)`; kind is `str`, `int`, `bool` or `list`.
    pub properties: Vec<(String, String, Value)>,
    /// `(name, multi_connect)`.
    pub output_ports: Vec<(String, bool)>,
    pub input_ports: Vec<(String, bool)>,
    pub metadata_only: bool,
    pub unsupported: bool,
}

impl NodeType {
    pub fn property(&self, name: &str) -> Option<&(String, String, Value)> {
        self.properties.iter().find(|p| p.0 == name)
    }

    pub fn has_property(&self, name: &str) -> bool {
        self.property(name).is_some()
    }
}

fn ports(v: &Value) -> Vec<(String, bool)> {
    v.as_array().into_iter().flatten().map(|p| (p[0].as_str().unwrap_or("").to_string(), p[1].as_bool().unwrap_or(false))).collect()
}

static TYPES: LazyLock<Vec<NodeType>> = LazyLock::new(|| {
    let table: Value = serde_json::from_str(include_str!("node_types.json")).expect("node_types.json");
    table
        .as_array()
        .expect("array")
        .iter()
        .map(|e| {
            let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
            NodeType {
                type_id: e["type_id"].as_i64().expect("type_id"),
                class_name: s("class_name"),
                xml_class: s("xml_class"),
                category: s("category"),
                signature: s("signature"),
                properties: e["properties"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| (p[0].as_str().unwrap_or("").to_string(), p[1].as_str().unwrap_or("").to_string(), p[2].clone()))
                    .collect(),
                output_ports: ports(&e["output_ports"]),
                input_ports: ports(&e["input_ports"]),
                metadata_only: e["metadata_only"].as_bool().unwrap_or(false),
                unsupported: e["unsupported"].as_bool().unwrap_or(false),
            }
        })
        .collect()
});

pub fn all() -> &'static [NodeType] {
    &TYPES
}

pub fn get(type_id: i64) -> Option<&'static NodeType> {
    TYPES.iter().find(|t| t.type_id == type_id)
}

pub fn by_xml_class(xml_class: &str) -> Option<&'static NodeType> {
    TYPES.iter().find(|t| t.xml_class == xml_class)
}

pub const CATEGORY_ORDER: [&str; 12] = ["Root", "hkbB", "hkbC", "hkbE", "hkbG", "hkbL", "hkbM", "hkbP", "hkbR", "hkbS", "hkbT", "BS"];

pub fn category_label(category: &str) -> &'static str {
    match category {
        "Root" => "Root / Misc",
        "hkbB" => "hkbB* (Blender, Bone, Reference)",
        "hkbC" => "hkbC* (Clip)",
        "hkbE" => "hkbE* (Expression, Event)",
        "hkbG" => "hkbG* (Generator, GetUp)",
        "hkbL" => "hkbL* (Layer)",
        "hkbM" => "hkbM* (Modifier, Manual)",
        "hkbP" => "hkbP* (Pose, Powered)",
        "hkbR" => "hkbR* (Reference, Ragdoll)",
        "hkbS" => "hkbS* (StateMachine)",
        "hkbT" => "hkbT* (Timer, Twist)",
        "BS" => "BS* (Bethesda)",
        _ => "",
    }
}
