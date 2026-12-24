use std::fs;
use std::path::{Path, PathBuf};

pub fn golden_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("MK_PARITY_DIR").unwrap_or_default()).join("a1/builder")
}

pub fn parity_missing() -> bool {
    let missing = !golden_dir().is_dir();
    if missing {
        eprintln!("skipped app_builder: MK_PARITY_DIR is not set");
    }
    missing
}

pub fn golden(name: &str) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(golden_dir().join(format!("{name}.json"))).unwrap()).unwrap()
}

pub fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let target = dst.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
