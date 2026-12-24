use std::path::PathBuf;

use esp_authoring_core::editor::{EditorSession, SessionOptions};
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::schema_meta::model::SubrecordSpec;
use serde_json::{Value, json};

use super::*;

const NAMES: [&str; 4] = ["E1Base.esm", "E1Patch.esp", "E1Third.esp", "E1Loc.esp"];

fn parity() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("MK_PARITY_DIR")?).join("a1/esp_editor");
    dir.join("record_view.json").is_file().then_some(dir)
}

fn golden(dir: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("record_view.json")).unwrap()).unwrap()
}

/// Copies the fixture plugins into a temp dir. The capture loaded them next to the STRINGS files its save
/// wrote (placeholders `LOC_<id>`) but copied only the plugins, so re-saving E1Loc restores those.
pub(crate) fn fixture_session(plugins_dir: &std::path::Path) -> (tempfile::TempDir, EditorSession, Vec<PluginInfo>) {
    let tmp = tempfile::tempdir().unwrap();
    for name in NAMES {
        std::fs::copy(plugins_dir.join(name), tmp.path().join(name)).unwrap();
    }
    let options = esp_authoring_core::plugin_api::LoadOptions { game: Some("fo4".into()), ..Default::default() };
    let mut loc = esp_authoring_core::plugin_api::Plugin::load(&tmp.path().join("E1Loc.esp"), &options).unwrap();
    loc.save(None).unwrap();
    loc.close();
    let mut session = EditorSession::new(SessionOptions {
        auto_scan_conflicts: false,
        master_search_paths: vec![tmp.path().to_path_buf()],
        ..SessionOptions::default()
    });
    for name in NAMES {
        session.load(&tmp.path().join(name), Some("fo4"), None).unwrap();
    }
    let infos = session.plugins().iter().map(PluginInfo::from).collect();
    (tmp, session, infos)
}

fn summaries(handle: u64) -> Vec<RecordSummary> {
    let mut out = Vec::new();
    for (sig, _) in rt::plugin_handle_group_signatures_native(handle).unwrap() {
        for (form_id, signature, editor_id) in rt::plugin_handle_group_record_summaries_native(handle, &sig).unwrap() {
            out.push(RecordSummary { form_id, signature, editor_id });
        }
    }
    out.sort_by(|a, b| (a.form_id, &a.signature).cmp(&(b.form_id, &b.signature)));
    out
}

fn value_from_json(v: &Value) -> FieldValue {
    match v {
        Value::Null => FieldValue::None,
        Value::Bool(b) => FieldValue::Int(*b as i128),
        Value::Number(n) if n.is_f64() => FieldValue::Float(n.as_f64().unwrap()),
        Value::Number(n) => FieldValue::Int(n.as_i64().map(i128::from).unwrap_or_else(|| n.as_u64().unwrap() as i128)),
        Value::String(s) => FieldValue::Text(s.clone()),
        Value::Array(items) => FieldValue::List(items.iter().map(value_from_json).collect()),
        Value::Object(o) if o.contains_key("$bytes") => FieldValue::Bytes(hex::decode(o["$bytes"].as_str().unwrap()).unwrap()),
        Value::Object(o) => FieldValue::Float(o["$float"].as_str().unwrap().parse().unwrap()),
    }
}

fn kind_from_str(s: &str) -> FieldKind {
    use FieldKind::*;
    [Bytes, String, LString, Int, Float, FormId, Enum, FlagSet, Struct, Array, Empty].into_iter().find(|k| k.as_str() == s).unwrap()
}

/// Rebuilds a spec from the golden's lossy flags: only what `edit_reason`/`encode_edit` read.
fn spec_from_json(v: &Value) -> Option<SubrecordSpec> {
    if v.is_null() {
        return None;
    }
    let truthy = |b: &Value, item: Value| if b.as_bool().unwrap_or(false) { json!([item]) } else { json!([]) };
    let fields = v["fields"].as_array().map(|fs| {
        fs.iter()
            .map(|f| {
                json!({
                    "name": "m", "kind": "uint8",
                    "fields": truthy(&f["nested_fields"], json!({"name": "n", "kind": "uint8"})),
                    "union_selector": f["union_selector"],
                    "union_variants": truthy(&f["union_variants"], json!({"name": "v"})),
                    "presence_conditions": truthy(&f["presence_conditions"], json!({"field": "x"})),
                    "array": if f["array"].as_bool().unwrap_or(false) { json!({"layout": "<B"}) } else { Value::Null },
                })
            })
            .collect::<Vec<_>>()
    });
    let array = (!v["array"].is_null()).then(|| json!({"layout": "<if", "count_codec": v["array"]["count_codec"], "count_field": v["array"]["count_field"]}));
    let spec = json!({
        "sig": "TEST", "codec": v["codec"], "localized": v["localized"], "union_selector": v["union_selector"],
        "union_variants": truthy(&v["union_variants"], json!({"name": "v"})),
        "presence_conditions": truthy(&v["presence_conditions"], json!({"field": "x"})),
        "fields": fields, "array": array,
    });
    Some(serde_json::from_value(spec).unwrap())
}

fn field_from_json(v: &Value) -> Field {
    let pairs = |key: &str| v[key].as_array().unwrap().iter().map(|p| (p[0].as_i64().unwrap(), p[1].as_str().unwrap().to_owned())).collect();
    Field {
        name: v["name"].as_str().unwrap().into(),
        signature: v["signature"].as_str().unwrap().into(),
        kind: kind_from_str(v["kind"].as_str().unwrap()),
        value: value_from_json(&v["value"]),
        raw: hex::decode(v["raw"].as_str().unwrap()).unwrap(),
        spec: spec_from_json(&v["spec"]),
        enum_options: pairs("enum_options"),
        flag_options: pairs("flag_options"),
        notes: String::new(),
        struct_layout: v["struct_layout"].as_str().map(Into::into),
        enum_def: None,
        formlink_target: None,
        components: v["components"].as_array().unwrap().iter().map(field_from_json).collect(),
        rows: v["rows"].as_array().unwrap().iter().map(|r| r.as_array().unwrap().iter().map(field_from_json).collect()).collect(),
        element_field_specs: Vec::new(),
        element_layout: v["element_layout"].as_str().map(Into::into),
    }
}

/// Error messages are matched only for the code's own ValueErrors.
fn assert_call(got: Result<Value, String>, want: &Value, what: &str) {
    match (got, want.get("ok"), want.get("error")) {
        (Ok(v), Some(w), _) => assert_eq!(&v, w, "{what}"),
        (Err(e), None, Some(err)) => {
            if err["type"] == "ValueError" {
                assert_eq!(e, err["message"].as_str().unwrap(), "{what}");
            }
        }
        (got, ..) => panic!("{what}: got {got:?}, want {want}"),
    }
}

fn bytes_json(r: Result<Vec<u8>, String>) -> Result<Value, String> {
    r.map(|b| json!({"$bytes": hex::encode(b)}))
}

#[test]
fn synthetic_encode_edit_reason_and_text_match_golden() {
    let Some(dir) = parity() else { return eprintln!("MK_PARITY_DIR not set; skipping") };
    let g = golden(&dir);
    let stub = RecordDocument::new(0, "Stub.esp", "fo4", RecordSummary { form_id: 0, signature: "MISC".into(), editor_id: None }, vec!["Master.esm".into()]);
    for case in g["synthetic"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let fld = field_from_json(&case["field"]);
        assert_call(bytes_json(encode_edit(&fld)), &case["encode_edit"], &format!("{name} encode"));
        assert_call(Ok(json!(edit_reason(&fld, false))), &case["edit_reason"], &format!("{name} reason"));
        assert_call(Ok(json!(edit_reason(&fld, true))), &case["edit_reason_localized"], &format!("{name} reason loc"));
        assert_call(Ok(json!(field_text(&fld, &stub))), &case["field_text"], &format!("{name} text"));
    }
}

#[test]
fn documents_comparisons_and_real_fields_match_golden() {
    let Some(dir) = parity() else { return eprintln!("MK_PARITY_DIR not set; skipping") };
    let g = golden(&dir);
    let (_tmp, _session, plugins) = fixture_session(&dir.join("plugins"));
    let by_name = |n: &str| plugins.iter().find(|p| p.plugin_name == n).unwrap().clone();
    let names: Vec<&str> = plugins.iter().map(|p| p.plugin_name.as_str()).collect();
    for (i, p) in g["session_plugins"].as_array().unwrap().iter().enumerate() {
        assert_eq!(names[i], p["name"].as_str().unwrap());
    }

    let mut documents = g["documents"].as_array().unwrap().iter().filter(|d| d["plugin"] != "DummyMod.esp");
    let mut real = g["real_fields"].as_array().unwrap().iter().filter(|d| d["plugin"] != "DummyMod.esp");
    for name in NAMES {
        let plugin = by_name(name);
        for s in summaries(plugin.handle) {
            let want = documents.next().unwrap();
            assert_eq!(want["summary"]["form_id"], s.form_id);
            let doc = load_document(&plugin, &s).unwrap();
            let w = &want["result"]["ok"];
            let subs: Vec<Value> = doc.subrecords.iter().map(|(sig, d, t)| json!([sig, hex::encode(d), t])).collect();
            assert_eq!(json!(subs), w["subrecords"], "{name} {:X}", s.form_id);
            assert_eq!(json!(doc.masters), w["masters"]);
            assert_eq!(json!(doc.flags), w["flags"]);
            assert_eq!(json!(doc.plugin_flags), w["plugin_flags"]);
            assert_eq!(json!(doc.is_localized), w["is_localized"]);
            assert_eq!(json!(doc.is_partial()), w["is_partial"], "{name} {:X} partial", s.form_id);
            assert_eq!(json!(doc.edit_errors), w["edit_errors"], "{name} {:X}", s.form_id);
            let loc: serde_json::Map<String, Value> = doc.localized_values.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
            assert_eq!(Value::Object(loc), w["localized_values"]);
            let texts: Vec<String> = doc.fields.iter().map(|f| field_text(f, &doc)).collect();
            assert_eq!(json!(texts), w["field_texts"], "{name} {:X}", s.form_id);
            let kinds: Vec<(&str, &str)> = doc.fields.iter().map(|f| (f.name.as_str(), f.kind.as_str())).collect();
            let want_kinds: Vec<(&str, &str)> =
                w["fields"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap(), f["kind"].as_str().unwrap())).collect();
            assert_eq!(kinds, want_kinds);
            for (probe, key) in w["form_keys"].as_object().unwrap() {
                assert_eq!(doc.form_key(probe.parse().unwrap()), key.as_str().unwrap());
            }
            for fld in &doc.fields {
                let want = real.next().unwrap();
                assert_eq!(want["signature"].as_str().unwrap(), fld.signature);
                assert_call(bytes_json(encode_edit(fld)), &want["encode_edit"], &format!("{name} {} encode", fld.signature));
                assert_call(Ok(json!(edit_reason(fld, doc.is_localized))), &want["edit_reason"], &format!("{name} {} reason", fld.signature));
            }
        }
    }
    assert!(documents.next().is_none() && real.next().is_none());
    let missing = load_document(&by_name("E1Base.esm"), &RecordSummary { form_id: 0x999, signature: "MISC".into(), editor_id: Some("x".into()) });
    assert_eq!(missing.unwrap_err(), g["missing_document"]["error"]["message"].as_str().unwrap());

    let mut comparisons = g["comparisons"].as_array().unwrap().iter();
    for name in NAMES {
        let plugin = by_name(name);
        for s in summaries(plugin.handle) {
            let want = comparisons.next().unwrap();
            let docs = load_comparison(&plugins, &plugin, &s).unwrap();
            let got_docs: Vec<Value> = docs.iter().map(|d| json!({"plugin_name": d.plugin_name, "form_id": d.summary.form_id})).collect();
            assert_eq!(json!(got_docs), want["documents"], "{name} {:X}", s.form_id);
            assert_eq!(winning_document(&docs).plugin_name, want["winner"].as_str().unwrap());
            let rows: Vec<Value> = comparison_rows(&docs)
                .into_iter()
                .map(|(key, label, values)| {
                    let key: Vec<Value> = key.into_iter().map(|k| match k { KeyPart::Sig(s) => json!(s), KeyPart::Index(i) => json!(i) }).collect();
                    json!({"key": key, "label": label, "values": values})
                })
                .collect();
            assert_eq!(json!(rows), want["rows"], "{name} {:X}", s.form_id);
        }
    }

    let base = by_name("E1Base.esm");
    for chain in g["partial_chains"].as_array().unwrap() {
        let form_id = chain["form_id"].as_u64().unwrap() as u32;
        let s = summaries(base.handle).into_iter().find(|s| s.form_id == form_id).unwrap();
        let docs = load_comparison(&plugins, &base, &s).unwrap();
        let partial: Vec<bool> = docs.iter().map(RecordDocument::is_partial).collect();
        assert_eq!(json!(partial), chain["partial"]);
        assert_eq!(winning_document(&docs).plugin_name, chain["winner"].as_str().unwrap());
        let partials: Vec<RecordDocument> = docs.into_iter().filter(RecordDocument::is_partial).collect();
        assert_eq!(winning_document(&partials).plugin_name, chain["winner_of_partials_only"].as_str().unwrap());
    }
}

#[test]
fn python_float_repr() {
    assert_eq!(py_float(1.0), "1.0");
    assert_eq!(py_float(2.5), "2.5");
    assert_eq!(py_float(1e20), "1e+20");
    assert_eq!(py_float(1e-5), "1e-05");
    assert_eq!(py_float(f64::NAN), "nan");
}
