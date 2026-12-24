//! `modkit nif validate <session>` on small fixtures built with `nif_core`'s writer; the expected values were
//! checked against the baseline CLI. Set `MK_NIF_VALIDATE_HOME` to keep the fixture home
//! (`<home>/.modkit/sessions/{broken_ref,orphan,bad_weights}`) for running the baseline CLI on it.

use nif_core_native::model::{NifFile, NifValue};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn fields<const N: usize, C: FromIterator<(String, NifValue)>>(items: [(&str, NifValue); N]) -> C {
    items.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn add_children(nif: &mut NifFile, children: &[usize]) {
    let root = nif.blocks.get_mut(0).expect("root");
    root.set_field("Num Children", NifValue::UInt(children.len() as u64));
    root.set_field("Children", NifValue::Array(children.iter().map(|c| NifValue::Ref(*c as i32)).collect()));
}

fn broken_ref() -> NifFile {
    let mut nif = NifFile::new("fo4");
    add_children(&mut nif, &[99]);
    nif
}

fn orphan() -> NifFile {
    let mut nif = NifFile::new("fo4");
    let child = nif.add_block("NiNode", Some(fields([("Name", NifValue::String("Kept".into()))])));
    add_children(&mut nif, &[child]);
    nif.add_block("NiNode", Some(fields([("Name", NifValue::String("Kept".into()))])));
    nif
}

fn bad_weights() -> NifFile {
    let mut nif = NifFile::new("fo4");
    let vertex = |weights: [f64; 4]| {
        NifValue::Struct(fields([
            ("Vertex", NifValue::Vec3([0.0, 0.0, 0.0])),
            ("Unused W", NifValue::UInt(0)),
            ("Bone Weights", NifValue::Array(weights.map(NifValue::Float).to_vec())),
            ("Bone Indices", NifValue::Array((0..4).map(NifValue::UInt).collect())),
        ]))
    };
    let triangle = |a, b, c| {
        NifValue::Struct(fields([("v1", NifValue::Int(a)), ("v2", NifValue::Int(b)), ("v3", NifValue::Int(c))]))
    };
    let desc: u64 = 7 | (4 << 28) | (1 << 44) | (1 << 50) | (1 << 54);
    let shape = nif.add_block(
        "BSTriShape",
        Some(fields([
            ("Name", NifValue::String("Body".into())),
            ("Vertex Desc", NifValue::UInt(desc)),
            ("Num Vertices", NifValue::UInt(3)),
            ("Num Triangles", NifValue::UInt(2)),
            ("Data Size", NifValue::UInt(0)),
            (
                "Vertex Data",
                NifValue::Array(vec![vertex([1.0, 0.0, 0.0, 0.0]), vertex([0.5, 0.25, 0.0, 0.0]), vertex([0.0; 4])]),
            ),
            ("Triangles", NifValue::Array(vec![triangle(0, 1, 2), triangle(0, 0, 1)])),
        ])),
    );
    add_children(&mut nif, &[shape]);
    nif
}

fn run(home: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .env("HOME", home)
        .env("USERPROFILE", home)
        .args(["--format", "json"])
        .args(args)
        .output()
        .expect("run modkit");
    let body = if out.stdout.is_empty() { &out.stderr } else { &out.stdout };
    serde_json::from_slice(body).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(body)))
}

fn issue_messages(report: &Value, key: &str) -> Vec<String> {
    report[key].as_array().unwrap().iter().map(|i| i["message"].as_str().unwrap().to_string()).collect()
}

#[test]
fn session_validation_matches_baseline_on_fixtures() {
    let kept = std::env::var_os("MK_NIF_VALIDATE_HOME").map(std::path::PathBuf::from);
    let temp = tempfile::tempdir().unwrap();
    let home = kept.as_deref().unwrap_or(temp.path());
    for (sid, mut nif) in [("broken_ref", broken_ref()), ("orphan", orphan()), ("bad_weights", bad_weights())] {
        let dir = home.join(".modkit").join("sessions").join(sid);
        std::fs::create_dir_all(&dir).unwrap();
        nif.save(Some(dir.join("state.nif"))).unwrap();
        let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        std::fs::write(dir.join("meta.json"), json!({"path": "fixture.nif", "created": created}).to_string()).unwrap();
    }

    let broken = run(home, &["nif", "validate", "broken_ref"]);
    assert_eq!(broken["valid"], json!(false));
    assert_eq!(issue_messages(&broken, "errors"), ["references missing block 99"]);
    assert_eq!(broken["errors"][0]["field"], json!("Children"));

    let orphaned = run(home, &["nif", "validate", "orphan"]);
    assert_eq!(orphaned["valid"], json!(true));
    assert_eq!(issue_messages(&orphaned, "warnings"), ["Orphaned block: NiNode (not referenced by any other block)"]);
    assert_eq!(issue_messages(&orphaned, "infos"), ["Duplicate name \"Kept\" (also block 1)"]);

    let weights = run(home, &["nif", "validate", "bad_weights", "--shape", "1"]);
    assert_eq!(weights["total_vertices"], json!(3));
    assert_eq!(weights["total_triangles"], json!(2));
    assert_eq!(weights["valid"], json!(false));
    assert_eq!(weights["unnormalized_vertices"], json!(2));
    assert_eq!(weights["unnormalized_samples"], json!([{"vertex": 1, "weight_sum": 0.75}, {"vertex": 2, "weight_sum": 0.0}]));
    assert_eq!(weights["zero_weight_vertices"], json!(1));
    assert_eq!(weights["unassigned_partitions"], json!(2));

    let not_shape = run(home, &["nif", "validate", "bad_weights", "--shape", "0"]);
    assert_eq!(not_shape["error"]["message"], json!("Block 0 is 'BSFadeNode', expected BSTriShape or subtype"));
    let missing = run(home, &["nif", "validate", "no_such_session"]);
    assert_eq!(missing["error"]["message"], json!("Path or session not found: no_such_session"));
}
