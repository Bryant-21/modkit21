//! Nodes keep a dict shape (`nodeID`, `nodeTypeID`, `nodeName`, then the type's properties) so
//! JSON save/load is verbatim. Connections are `[port_idx, from_id, to_id]`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::global_state::{GlobalState, field};
use crate::node_types;
use crate::xml_export;

pub type Node = Map<String, Value>;
pub type Connection = [i64; 3];

const FIRST_NODE_ID: i64 = 90;

/// `int(value)` semantics for the numbers and numeric strings node dicts hold.
pub fn py_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn get_int(node: &Node, key: &str, default: i64) -> i64 {
    node.get(key).and_then(py_int).unwrap_or(default)
}

fn get_str<'a>(node: &'a Node, key: &str) -> &'a str {
    node.get(key).and_then(Value::as_str).unwrap_or("")
}

fn id_list(ids: &BTreeSet<i64>) -> String {
    format!("[{}]", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", "))
}

#[derive(Debug, Clone, Default)]
pub struct ImportStats {
    pub nodes: usize,
    pub connections: usize,
    pub unhandled: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphModel {
    pub nodes: IndexMap<i64, Node>,
    pub connections: Vec<Connection>,
    pub global_state: GlobalState,
    next_node_id: i64,
}

impl Default for GraphModel {
    fn default() -> Self {
        Self { nodes: IndexMap::new(), connections: Vec::new(), global_state: GlobalState::default(), next_node_id: FIRST_NODE_ID }
    }
}

impl GraphModel {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn next_node_id(&self) -> i64 {
        self.next_node_id
    }

    /// A node with its type's defaults; `properties` may override the type's properties, the name and colour.
    pub fn create_node(&mut self, type_id: i64, name: &str, properties: Option<&Node>) -> Result<i64> {
        let defn = node_types::get(type_id).ok_or_else(|| anyhow!("Unknown node type ID: {type_id}"))?;
        if defn.metadata_only {
            bail!("Cannot create metadata-only node: {}", defn.class_name);
        }
        let node_id = self.next_node_id;
        self.next_node_id += 1;
        let mut node = Node::new();
        node.insert("nodeID".into(), json!(node_id));
        node.insert("nodeTypeID".into(), json!(type_id));
        node.insert("nodeColorID".into(), json!(0));
        node.insert("nodeName".into(), json!(if name.is_empty() { defn.class_name.as_str() } else { name }));
        for (prop, _, default) in &defn.properties {
            if prop != "nodeName" {
                node.insert(prop.clone(), default.clone());
            }
        }
        for (k, v) in properties.into_iter().flatten() {
            if defn.has_property(k) || k == "nodeName" || k == "nodeColorID" {
                node.insert(k.clone(), v.clone());
            }
        }
        self.nodes.insert(node_id, node);
        Ok(node_id)
    }

    pub fn delete_node(&mut self, node_id: i64) -> bool {
        if self.nodes.shift_remove(&node_id).is_none() {
            return false;
        }
        self.connections.retain(|c| c[1] != node_id && c[2] != node_id);
        true
    }

    pub fn node(&self, node_id: i64) -> Option<&Node> {
        self.nodes.get(&node_id)
    }

    pub fn set_node_property(&mut self, node_id: i64, prop: &str, value: Value) {
        if let Some(node) = self.nodes.get_mut(&node_id) {
            node.insert(prop.into(), value);
        }
    }

    pub fn type_of(&self, node_id: i64) -> Option<&'static node_types::NodeType> {
        self.nodes.get(&node_id).and_then(|n| n.get("nodeTypeID")).and_then(py_int).and_then(node_types::get)
    }

    /// Connects `from_id`'s output `port_idx` to `to_id`; a single-connection port drops its old link.
    pub fn connect(&mut self, from_id: i64, port_idx: i64, to_id: i64) -> bool {
        if !self.nodes.contains_key(&from_id) || !self.nodes.contains_key(&to_id) {
            return false;
        }
        let conn = [port_idx, from_id, to_id];
        if self.connections.contains(&conn) {
            return false;
        }
        let Some(defn) = self.type_of(from_id) else { return false };
        let Some((_, multi)) = usize::try_from(port_idx).ok().and_then(|p| defn.output_ports.get(p)) else { return false };
        if !multi {
            self.connections.retain(|c| !(c[0] == port_idx && c[1] == from_id));
        }
        self.connections.push(conn);
        true
    }

    pub fn disconnect(&mut self, from_id: i64, port_idx: i64, to_id: i64) -> bool {
        match self.connections.iter().position(|c| *c == [port_idx, from_id, to_id]) {
            Some(i) => {
                self.connections.remove(i);
                true
            }
            None => false,
        }
    }

    /// The default Root -> BehaviorGraph -> StateMachine chain.
    pub fn create_initial_nodes(&mut self) {
        self.clear();
        let root = self.create_node(0, "", None).expect("root type");
        let graph = self.create_node(1, "", None).expect("graph type");
        let sm = self.create_node(5, "", None).expect("state machine type");
        self.connect(root, 0, graph);
        self.connect(graph, 0, sm);
    }

    fn sorted_nodes(&self) -> Vec<&Node> {
        let mut nodes: Vec<&Node> = self.nodes.values().collect();
        nodes.sort_by_key(|n| get_int(n, "nodeID", 0));
        nodes
    }

    /// `json.dump(indent=2)` of `{version, nodes, connections, global_state}`.
    pub fn to_json_string(&self) -> String {
        let data = json!({
            "version": "1.0",
            "nodes": self.sorted_nodes(),
            "connections": self.connections,
            "global_state": self.global_state.to_json(),
        });
        mk_core::py_json::dumps_indent2(&data)
    }

    /// Windows text-mode bytes, as a text-mode write produces them.
    pub fn save_json(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.to_json_string().replace('\n', "\r\n")).with_context(|| format!("write {}", path.display()))
    }

    pub fn load_json_str(&mut self, text: &str) -> Result<()> {
        let raw: Value = serde_json::from_str(text)?;
        self.clear();
        if let Some(gs) = raw.get("global_state") {
            self.global_state = GlobalState::from_json(gs);
        }
        for nd in raw.get("nodes").and_then(Value::as_array).into_iter().flatten() {
            let node = nd.as_object().cloned().ok_or_else(|| anyhow!("graph nodes must be objects"))?;
            let nid = node.get("nodeID").and_then(py_int).unwrap_or(self.next_node_id);
            self.nodes.insert(nid, node);
            if nid >= self.next_node_id {
                self.next_node_id = nid + 1;
            }
        }
        self.connections = raw
            .get("connections")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|c| {
                let c = c.as_array().filter(|c| c.len() == 3).ok_or_else(|| anyhow!("connections are [port, from, to]"))?;
                let v = |i: usize| py_int(&c[i]).ok_or_else(|| anyhow!("connection values must be integers"));
                Ok([v(0)?, v(1)?, v(2)?])
            })
            .collect::<Result<_>>()?;
        Ok(())
    }

    pub fn load_json(&mut self, path: &Path) -> Result<()> {
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        self.load_json_str(&text)
    }

    pub fn import_xml_str(&mut self, xml: &str) -> Result<ImportStats> {
        self.clear();
        let raw: Value = serde_json::from_str(&havok_native::api::havok_behavior_graph_to_ui_json(xml).map_err(|e| anyhow!("{e}"))?)?;
        for (k, v) in raw.get("nodes").and_then(Value::as_object).into_iter().flatten() {
            let id: i64 = k.parse().with_context(|| format!("node id {k}"))?;
            self.nodes.insert(id, v.as_object().cloned().unwrap_or_default());
        }
        for c in raw.get("connections").and_then(Value::as_array).into_iter().flatten() {
            let c: Vec<i64> = c.as_array().into_iter().flatten().filter_map(py_int).collect();
            if let [p, f, t] = c[..] {
                self.connections.push([p, f, t]);
            }
        }
        if let Some(gs) = raw.get("global_state") {
            self.global_state = GlobalState::from_json(gs);
        }
        self.next_node_id = self.nodes.keys().max().map_or(FIRST_NODE_ID, |m| m + 1);
        Ok(ImportStats {
            nodes: self.nodes.len(),
            connections: self.connections.len(),
            unhandled: raw.get("unhandled").and_then(Value::as_array).cloned().unwrap_or_default(),
        })
    }

    pub fn import_xml(&mut self, path: &Path) -> Result<ImportStats> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        self.import_xml_str(&String::from_utf8_lossy(&bytes))
    }

    pub fn export_xml_string(&self) -> Result<String> {
        xml_export::export_xml(&self.sorted_nodes(), &self.connections, &self.global_state)
    }

    pub fn export_xml(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.export_xml_string()?).with_context(|| format!("write {}", path.display()))
    }

    pub fn import_hkx(&mut self, path: &Path) -> Result<ImportStats> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let xml = havok_native::api::havok_hkx_to_xml(&bytes).map_err(|e| anyhow!("{e}"))?;
        self.import_xml_str(&xml)
    }

    pub fn export_hkx(&self, path: &Path) -> Result<()> {
        let hkx = havok_native::api::havok_xml_to_hkx(&self.export_xml_string()?).map_err(|e| anyhow!("{e}"))?;
        std::fs::write(path, hkx).with_context(|| format!("write {}", path.display()))
    }

    /// Event casing, unnamed states and state machine transition targets.
    pub fn validate(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for e in &self.global_state.events {
            let name = field(e, "eventName").or_else(|| field(e, "name")).and_then(Value::as_str).unwrap_or("").to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut lower: BTreeMap<String, String> = BTreeMap::new();
        for name in &names {
            let key = name.to_lowercase();
            if let Some(previous) = lower.get(&key).filter(|p| *p != name) {
                warnings.push(format!("Inconsistent event casing: '{previous}' vs '{name}'"));
            }
            lower.insert(key, name.clone());
        }
        for node in self.nodes.values() {
            let class = node.get("nodeTypeID").and_then(py_int).and_then(node_types::get).map_or("Unknown", |d| d.class_name.as_str());
            if class == "hkbStateMachineStateInfo" && get_str(node, "nodeName").is_empty() {
                let id = node.get("nodeID").map_or("?".to_string(), mk_core::py_json::py_str);
                warnings.push(format!("State #{id} has no name (unnamed state)"));
            }
        }
        warnings.extend(self.validate_state_machine_transitions());
        warnings
    }

    /// `toStateId` must name a state of the same state machine: cross-machine targets crash Fallout 4
    /// (wild pointer in `hkbStateMachine::OnNotifyEvent`).
    fn validate_state_machine_transitions(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut conn_map: BTreeMap<(i64, i64), Vec<i64>> = BTreeMap::new();
        for &[port, from, to] in &self.connections {
            conn_map.entry((from, port)).or_default().push(to);
        }
        let typed = |id: i64, type_id: i64| self.nodes.get(&id).filter(|n| get_int(n, "nodeTypeID", -1) == type_id);
        let label = |n: &Node, id: i64| {
            let name = get_str(n, "nodeName");
            if name.is_empty() { format!("#{id}") } else { name.to_string() }
        };
        for sm in self.nodes.values().filter(|n| get_int(n, "nodeTypeID", -1) == 5) {
            let sm_id = get_int(sm, "nodeID", 0);
            let sm_label = label(sm, sm_id);
            let states = conn_map.get(&(sm_id, 1)).cloned().unwrap_or_default();
            let valid: BTreeSet<i64> = states.iter().filter_map(|&id| typed(id, 6)).map(|si| get_int(si, "stateId", 0)).collect();
            let start = get_int(sm, "startStateId", 0);
            if !valid.is_empty() && !valid.contains(&start) {
                out.push(format!("StateMachine '{sm_label}': startStateId {start} not in {}", id_list(&valid)));
            }
            for &si_id in &states {
                let Some(si) = typed(si_id, 6) else { continue };
                let from_label = label(si, si_id);
                let from_state = get_int(si, "stateId", 0);
                for &arr_id in conn_map.get(&(si_id, 3)).into_iter().flatten() {
                    let Some(arr) = typed(arr_id, 7) else { continue };
                    for (t_idx, t) in arr.get("transitionArray").and_then(Value::as_array).into_iter().flatten().enumerate() {
                        let target = field(t, "toStateId").and_then(py_int).unwrap_or(0);
                        if valid.contains(&target) {
                            continue;
                        }
                        let ev = field(t, "eventId").map_or("-1".to_string(), mk_core::py_json::py_str);
                        out.push(format!(
                            "SM '{sm_label}': transition[{t_idx}] from '{from_label}' (stateId {from_state}) on eventId {ev} -> toStateId {target} not in {}",
                            id_list(&valid)
                        ));
                    }
                }
            }
        }
        out
    }
}
