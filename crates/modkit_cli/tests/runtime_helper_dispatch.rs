use std::process::Command;

#[test]
fn modkit_recognizes_runtime_helper_flag() {
    let out = Command::new(env!("CARGO_BIN_EXE_modkit"))
        .args(["--modbox21-runtime-helper", "Z:\nonexistent\request.json"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(2), "flag not dispatched: {stderr}");
    assert!(!out.status.success());
    assert!(!stderr.contains("No such option"), "{stderr}");
    assert!(!stderr.trim().is_empty(), "helper failure must be readable");
}
