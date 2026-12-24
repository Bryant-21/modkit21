use std::{fs, path::PathBuf};

use app_papyrus::formatter::format_source;
use serde_json::Value;

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn parity_dir() -> PathBuf {
    let root = std::env::var("MK_PARITY_DIR").unwrap_or_default();
    PathBuf::from(root).join("a1/papyrus")
}

fn json(path: PathBuf) -> Value {
    serde_json::from_str(&fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap()
}

/// Same normalisation as the capture script's `read()`.
fn read_script(name: &str) -> String {
    let bytes = fs::read(parity_dir().join("golden").join(name)).unwrap();
    String::from_utf8_lossy(&bytes).replace("\r\n", "\n").replace('\r', "\n")
}

#[test]
fn golden_formatter() {
    if parity_missing() { return; }
    let mut seen = 0;
    for entry in fs::read_dir(parity_dir().join("format")).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let golden = json(entry.path());
        if name == "messy.json" {
            for case in golden.as_array().unwrap() {
                assert_eq!(format_source(case["input"].as_str().unwrap()), case["output"].as_str().unwrap());
            }
        } else {
            let text = read_script(golden["source"].as_str().unwrap());
            assert_eq!(format_source(&text), golden["output"].as_str().unwrap(), "{name}");
        }
        seen += 1;
    }
    assert_eq!(seen, 16);
}
