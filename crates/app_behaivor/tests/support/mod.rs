#![allow(dead_code)]

use std::path::PathBuf;

/// Recorded goldens for behaivor, or `None` (a visible skip) when absent.
pub fn golden_dir() -> Option<PathBuf> {
    let Some(configured) = std::env::var_os("MK_PARITY_DIR") else {
        eprintln!("SKIP: MK_PARITY_DIR is not set");
        return None;
    };
    let dir = PathBuf::from(configured).join("a1/group4/behaivor");
    if dir.is_dir() {
        return Some(dir);
    }
    eprintln!("SKIP: {} not found", dir.display());
    None
}
