use std::path::Path;

mod support;

use app_behaivor::graph::GraphModel;
use app_behaivor::node_types;
use serde_json::{Value, json};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/idle_behavior.xml");

/// The recorded golden, with `wrapAroundStateId` corrected to a real bool.
fn golden(name: &str) -> String {
    let text = std::fs::read_to_string(support::golden_dir().unwrap().join(name)).unwrap().replace('\r', "");
    text.replace(r#"<hkparam name="wrapAroundStateId">False<"#, r#"<hkparam name="wrapAroundStateId">false<"#)
}

fn props(v: Value) -> serde_json::Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn built() -> GraphModel {
    let mut b = GraphModel::default();
    b.create_initial_nodes();
    let sm = 92;
    let mut node = |t: i64, name: &str, p: Value| b.create_node(t, name, Some(&props(p))).unwrap();
    let s1 = node(6, "Idle", json!({"stateId": 0}));
    let s2 = node(6, "", json!({"stateId": 1, "enable": false}));
    let flags: Vec<bool> = (0..15).map(|i| i == 0 || i == 5).collect();
    let arr = node(7, "", json!({"transitionArray": [
        {"transition": 0, "eventId": 1, "toStateId": 1, "flags": flags},
        {"transition": 1, "eventId": 0, "toStateId": 7},
    ]}));
    let clip = node(25, "IdleClip", json!({"animationName": "Actors\\Character\\idle.hkx", "mode": 1}));
    let blend = node(23, "Blend", json!({"subtractLastChild": true}));
    let child = node(24, "", json!({}));
    node(30, "", json!({"eventId": 1, "payload": 0}));
    node(38, "", json!({"eventId": 0, "payload": 1}));
    node(39, "", json!({"EventToCrossBlendID": 1, "EventToCrossBlendPayload": 0}));
    node(43, "", json!({"floatVariable": ["fA", "fB"], "intValue": [3]}));
    node(45, "", json!({"resetAlarm": true, "payload": 1}));
    let vbs = node(17, "", json!({"bindingArray": [{"memberPath": "blendParameter", "variableIndex": 1}]}));
    node(8, "", json!({"eventsArray": [{"eventID": 0, "payloadID": 1}, {"eventID": 1}]}));
    let special = [0, 1, 5, 6, 7, 8, 17, 23, 24, 25, 30, 38, 39, 43, 45];
    let mut generic: Vec<i64> =
        node_types::all().iter().filter(|t| !special.contains(&t.type_id) && !t.metadata_only).map(|t| t.type_id).collect();
    generic.sort();
    for t in generic {
        node(t, "", json!({}));
    }
    for (from, port, to) in
        [(sm, 1, s1), (sm, 1, s2), (s1, 3, arr), (s1, 4, clip), (s2, 4, blend), (blend, 1, child), (child, 1, clip), (blend, 0, vbs), (s2, 0, vbs), (clip, 0, vbs)]
    {
        b.connect(from, port, to);
    }
    b.connect(clip, 0, blend);
    let list = |v: Value| v.as_array().unwrap().clone();
    b.global_state.variables = list(json!([
        {"variableName": "bFlag", "variableType": 0, "variableValue": "1", "variableMinValue": "0", "variableMaxValue": "1"},
        {"variableName": "fSpeed", "variableType": 4, "variableValue": "1.5", "variableMinValue": "-2.25", "variableMaxValue": "oops"},
        {"variableName": "pTarget", "variableType": 5},
        {"variableName": "vDir", "variableType": 6, "variableQuadValues": "1.0 0.0 0.0 0.0"},
    ]));
    b.global_state.events = list(json!([{"eventName": "Jump", "eventFlags": 1}, {"eventName": "jump"}]));
    b.global_state.transitions = list(json!([
        {"transitionName": "Blend", "transitionSelfTransitionMode": 3, "transitionFlags": 2, "transitionEndMode": 1},
        {"transitionName": "Fast"},
    ]));
    b.global_state.payloads = list(json!([{"payloadName": "Hit"}, {"name": "Miss"}]));
    b.global_state.properties = list(json!([{"propertiesName": "Weight", "propertiesType": 4}]));
    b
}

#[test]
fn imported_graph_saves_and_exports_like_the_baseline() {
    if support::golden_dir().is_none() {
        return;
    }
    let mut g = GraphModel::default();
    let stats = g.import_xml(Path::new(FIXTURE)).unwrap();
    let report: Value = serde_json::from_str(&golden("built_validate.json")).unwrap();
    assert_eq!((stats.nodes, stats.connections), (5, 4));
    assert_eq!(Value::Array(stats.unhandled), report["stats"]["unhandled"]);
    assert_eq!(g.to_json_string(), golden("imported.json"));
    assert_eq!(g.export_xml_string().unwrap().replace('\r', ""), golden("imported_export.xml"));
}

#[test]
fn built_graph_saves_exports_and_validates_like_the_baseline() {
    if support::golden_dir().is_none() {
        return;
    }
    let mut b = built();
    assert_eq!(b.to_json_string(), golden("built.json"));
    assert_eq!(b.export_xml_string().unwrap().replace('\r', ""), golden("built_export.xml"));
    let s2 = 94;
    assert!(b.delete_node(s2));
    let report: Value = serde_json::from_str(&golden("built_validate.json")).unwrap();
    assert_eq!(json!(b.validate()), report["validate"]);
    assert_eq!(json!(b.next_node_id()), report["next"]);
    assert_eq!(json!(b.connections), report["connections"]);
}

#[test]
fn json_files_round_trip_with_windows_line_endings() {
    if support::golden_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.json");
    let b = built();
    b.save_json(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(support::golden_dir().unwrap().join("built.json")).unwrap());
    let mut loaded = GraphModel::default();
    loaded.load_json(&path).unwrap();
    assert_eq!(loaded.to_json_string(), b.to_json_string());
    assert_eq!(loaded.next_node_id(), b.next_node_id());
}

#[test]
fn exported_xml_reimports_and_packs() {
    let mut g = GraphModel::default();
    g.import_xml(Path::new(FIXTURE)).unwrap();
    let xml = g.export_xml_string().unwrap();
    let mut again = GraphModel::default();
    let stats = again.import_xml_str(&xml).unwrap();
    let sorted = |g: &GraphModel| {
        let mut c = g.connections.clone();
        c.sort();
        c
    };
    assert!(g.connections.iter().any(|c| c[0] == 1), "the fixture links a state machine to its states");
    assert_eq!(sorted(&again), sorted(&g));
    assert_eq!(stats.nodes, 5);
    let dir = tempfile::tempdir().unwrap();
    let hkx = dir.path().join("idle.hkx");
    g.export_hkx(&hkx).unwrap();
    let mut from_hkx = GraphModel::default();
    assert_eq!(from_hkx.import_hkx(&hkx).unwrap().nodes, 5);
}

#[test]
fn state_machine_graphs_export_to_hkx_and_back() {
    let mut g = GraphModel::default();
    g.create_initial_nodes();
    let state = g.create_node(6, "Idle", Some(&props(json!({"stateId": 0})))).unwrap();
    let clip = g.create_node(25, "IdleClip", Some(&props(json!({"animationName": "Actors\\Character\\idle.hkx"})))).unwrap();
    assert!(g.connect(92, 1, state) && g.connect(state, 4, clip));
    g.set_node_property(92, "wrapAroundStateId", json!(true));
    let xml = g.export_xml_string().unwrap();
    assert!(xml.contains(r#"<hkparam name="wrapAroundStateId">true</hkparam>"#), "a real bool, not a capitalised True");
    let dir = tempfile::tempdir().unwrap();
    let hkx = dir.path().join("sm.hkx");
    g.export_hkx(&hkx).unwrap();
    let mut back = GraphModel::default();
    assert_eq!(back.import_hkx(&hkx).unwrap().nodes, 5);
    let sm = back.nodes.values().find(|n| n["nodeTypeID"] == 5).unwrap();
    assert_eq!(sm["nodeName"], "hkbStateMachine");
    assert!(back.nodes.values().any(|n| n["nodeTypeID"] == 25 && n["animationName"] == "Actors\\Character\\idle.hkx"));
}

#[test]
fn edits_follow_the_baseline_rules() {
    let mut g = GraphModel::default();
    assert!(g.create_node(999, "", None).unwrap_err().to_string().contains("Unknown node type ID: 999"));
    let metadata = node_types::all().iter().find(|t| t.metadata_only).unwrap();
    assert!(g.create_node(metadata.type_id, "", None).unwrap_err().to_string().contains("metadata-only"));
    g.create_initial_nodes();
    let other = g.create_node(5, "Other", Some(&props(json!({"bogus": 1, "nodeColorID": 3})))).unwrap();
    assert!(!g.node(other).unwrap().contains_key("bogus"));
    assert_eq!(g.node(other).unwrap()["nodeColorID"], 3);
    assert!(g.connect(90, 0, other), "variant is single: replaces 90->91");
    assert_eq!(g.connections, vec![[0, 91, 92], [0, 90, other]]);
    assert!(!g.connect(90, 0, other) && !g.connect(90, 9, 91) && !g.connect(90, 0, 999));
    assert!(g.disconnect(90, 0, other) && !g.disconnect(90, 0, other));
}

#[test]
fn export_fails_where_the_baseline_raised() {
    let mut g = GraphModel::default();
    g.create_initial_nodes();
    g.set_node_property(92, "nodeName", json!("Café"));
    assert!(g.export_xml_string().unwrap_err().to_string().contains("ascii"));
    g.set_node_property(92, "nodeName", json!("Cafe"));
    g.global_state.variables = vec![json!({"variableType": 4, "variableValue": 1e40})];
    assert!(g.export_xml_string().unwrap_err().to_string().contains("too large"));
    g.global_state.variables = vec![json!({"variableType": 4, "variableValue": "nan"})];
    assert!(g.export_xml_string().unwrap().contains("<hkparam name=\"value\">2143289344</hkparam>"));
}
