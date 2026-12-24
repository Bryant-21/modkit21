//! Helper process that hosts one VST3 plugin editor window (see `vst3_host::editor`).
// The request/reply channel is the parent's stdin/stdout pipes, which a GUI-subsystem exe still inherits.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut request = String::new();
    if let Err(err) = std::io::stdin().read_line(&mut request) {
        println!("{}", serde_json::json!({ "error": err.to_string() }));
        std::process::exit(1);
    }
    #[cfg(windows)]
    let result = app_voice_changer::vst3_host::editor::run_helper(&request, &mut std::io::stdout());
    #[cfg(not(windows))]
    let result: Result<(), String> = Err("plugin editors are only supported on Windows".into());
    if let Err(err) = result {
        println!("{}", serde_json::json!({ "error": err }));
        std::process::exit(2);
    }
}
