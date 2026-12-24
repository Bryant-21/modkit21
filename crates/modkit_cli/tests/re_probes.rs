//! `material dump` and `havok packfile`: no baseline command exists, so the goldens are the recorded
//! `read_bgsm`/`read_bgem` dicts, `hkx_inspect_packfile` and `hk_acc_23_div` (captured by
//! `tools/parity/capture_material_dump_k3.py` and `capture_packfile_inspect_k3.py`). Skipped unless
//! `MK_PARITY_DIR` is set.

use parity::skip_unless_parity;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn modkit_json(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .args(["--format", "json"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run modkit");
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("json stdout")
}

fn golden(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn replay(group: &str, fixtures: &[&str], command: &[&str]) {
    let dir = parity::parity_dir().unwrap().join("k3").join(group);
    for name in fixtures {
        let fixture = dir.join("fixtures").join(name);
        let mut args = command.to_vec();
        args.push(fixture.to_str().unwrap());
        assert_eq!(modkit_json(&args), golden(&dir.join("out").join(format!("{name}.json"))), "{name}");
    }
}

#[test]
fn material_dump_matches_baseline_dicts() {
    skip_unless_parity!();
    replay(
        "material_dump",
        &["sample_v22.bgsm", "sample_v20.bgem"],
        &["material", "dump"],
    );
}

#[test]
fn havok_packfile_inspect_matches_baseline() {
    skip_unless_parity!();
    replay("packfile_inspect", &["skeleton.hkx", "floatercharacter.hkx"], &["havok", "packfile", "inspect"]);
}

#[test]
fn havok_packfile_acc23_div_is_bit_exact() {
    skip_unless_parity!();
    let dir = parity::parity_dir().unwrap().join("k3").join("packfile_inspect");
    for case in golden(&dir.join("acc23_div.json")).as_array().unwrap() {
        let (n, d) = (case["numerator"].as_f64().unwrap().to_string(), case["denominator"].as_f64().unwrap().to_string());
        let result = modkit_json(&["havok", "packfile", "acc23-div", &n, &d])["result"].as_f64().unwrap();
        assert_eq!((result as f32).to_bits() as u64, case["bits"].as_u64().unwrap(), "{n}/{d}");
    }
}
