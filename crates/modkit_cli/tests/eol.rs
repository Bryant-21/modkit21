//! Raw stdout bytes, line endings included: text-mode output writes CRLF on Windows.

fn stdout_of(args: &[&str]) -> Vec<u8> {
    std::process::Command::new(env!("CARGO_BIN_EXE_modkit")).args(args).output().expect("run modkit").stdout
}

fn assert_native_eol(bytes: &[u8]) {
    let eol: &[u8] = if cfg!(windows) { b"\r\n" } else { b"\n" };
    assert!(bytes.ends_with(eol), "tail {:?}", &bytes[bytes.len().saturating_sub(4)..]);
    let bare = bytes.iter().enumerate().filter(|&(i, &b)| b == b'\n' && (!cfg!(windows) || i == 0 || bytes[i - 1] != b'\r')).count();
    assert_eq!(bare, 0, "bare LF in output");
}

#[test]
fn stdout_uses_platform_line_endings() {
    for args in [&["--format", "json", "capabilities"][..], &["--format", "compact", "capabilities"], &["--help"]] {
        assert_native_eol(&stdout_of(args));
    }
}

#[test]
fn output_file_is_lf_while_stdout_is_native() {
    let dir = std::env::temp_dir().join(format!("eol_out_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("caps.json");
    let args = ["--format", "json", "--output", file.to_str().unwrap(), "capabilities"];
    let summary = stdout_of(&args);
    assert_native_eol(&summary);
    // the file is written with `\n` only
    assert!(!std::fs::read(&file).unwrap().contains(&b'\r'));
    std::fs::remove_dir_all(dir).ok();
}
