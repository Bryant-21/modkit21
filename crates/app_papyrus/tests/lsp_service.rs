use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

use app_papyrus::lsp_service::{
    LspRequest, LspService, RECOVERY_MAX_ITERATIONS, RECOVERY_TIME_BUDGET, Severity, discover_source_dirs,
    parse_error_recovery,
};
use papyrus_core::lsp::get_hover;
use papyrus_core::script_db::ScriptDB;
use serde_json::{Value, json};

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

fn read_norm(path: &Path) -> String {
    String::from_utf8_lossy(&fs::read(path).unwrap()).replace("\r\n", "\n").replace('\r', "\n")
}

fn recover(text: &str) -> (Vec<(u32, u32, String)>, bool) {
    let (e, ast) = parse_error_recovery(text, RECOVERY_MAX_ITERATIONS, RECOVERY_TIME_BUDGET);
    (e, ast.is_some())
}

fn wait_for<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(v) = poll() {
            return v;
        }
        assert!(Instant::now() < deadline, "worker timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn lsp_service_recovery_clean_script() {
    let (errors, ast) = recover("Scriptname MyScript\n\nFunction Foo()\nEndFunction\n");
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ast);
}

#[test]
fn lsp_service_recovery_caps_iterations() {
    let lines: Vec<String> = (0..20).map(|i| format!("@@@ bad line {i} @@@")).collect();
    let text = format!("Scriptname X\n{}\n", lines.join("\n"));
    let (errors, _) = parse_error_recovery(&text, 3, RECOVERY_TIME_BUDGET);
    assert!(errors.len() <= 3);
}

#[test]
fn lsp_service_recovery_time_cap() {
    let lines: Vec<String> = (0..20).map(|i| format!("@@@ bad line {i} @@@")).collect();
    let text = format!("Scriptname X\n{}\n", lines.join("\n"));
    let (errors, ast) = parse_error_recovery(&text, 1000, Duration::ZERO);
    assert!(errors.len() <= 1 && ast.is_none());
}

#[test]
fn lsp_service_stale_parse_replaced() {
    let svc = LspService::with_root("fo4", "/nonexistent".into(), vec![]);
    svc.request_parse("foo.psc".into(), "old content".into());
    svc.request_parse("foo.psc".into(), "new content".into());
    assert_eq!(svc.pending_parse_text(Path::new("foo.psc")).as_deref(), Some("new content"));
}

#[test]
fn lsp_service_parse_error_diagnostic_shape() {
    let mut svc = LspService::with_root("fo4", "/nonexistent".into(), vec![]);
    svc.start();
    svc.request_parse("y.psc".into(), "Scriptname X\n@@ bad\n".into());
    let d = wait_for(|| svc.poll_diagnostics().remove(Path::new("y.psc")));
    assert_eq!(d.len(), 1);
    assert_eq!((d[0].line, d[0].col, d[0].end_line, d[0].end_col, d[0].severity), (1, 0, 1, 11, Severity::Error));
}

#[test]
fn lsp_service_discover_source_dirs() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    for d in ["Scripts/Source/User", "mods/B/Scripts/Source/User", "mods/A/Scripts/Source/User", "mods/C/other", "extra", "game/Source/Base"] {
        fs::create_dir_all(r.join(d)).unwrap();
    }
    let extra = vec![r.join("extra"), r.join("missing"), r.join("Scripts/Source/User"), r.join("game/Source")];
    let dirs = discover_source_dirs(r, &extra);
    assert_eq!(
        dirs,
        vec![
            r.join("Scripts/Source/User"),
            r.join("mods/A/Scripts/Source/User"),
            r.join("mods/B/Scripts/Source/User"),
            r.join("extra"),
            r.join("game/Source/Base")
        ]
    );
    assert!(discover_source_dirs(Path::new("/nonexistent"), &[]).is_empty());
}

#[test]
fn lsp_service_recovery_goldens() {
    if parity_missing() { return; }
    let dir = parity_dir().join("recovery");
    let mut seen = 0;
    for entry in fs::read_dir(&dir).unwrap().flatten() {
        if entry.path().extension().is_none_or(|e| e != "json") {
            continue;
        }
        let golden: Value = serde_json::from_str(&fs::read_to_string(entry.path()).unwrap()).unwrap();
        let (src, label) = (golden["source"].as_str().unwrap(), golden["mutation"].as_str().unwrap());
        let input = dir.join("inputs").join(src.replace(".psc", &format!("__{label}.psc")));
        let (errors, ast_ok) = recover(&read_norm(&input));
        let got: Vec<Value> = errors.iter().map(|(l, c, m)| json!([l, c, m])).collect();
        assert_eq!(Value::Array(got), golden["errors"], "{label}");
        assert_eq!(ast_ok, golden["ast_ok"].as_bool().unwrap(), "{label}");
        seen += 1;
    }
    assert_eq!(seen, 12);
}

fn runaway_inputs() -> Vec<(String, String)> {
    let golden = parity_dir().join("golden");
    let mut scripts: Vec<PathBuf> = fs::read_dir(&golden).unwrap().flatten().map(|e| e.path()).collect();
    scripts.sort_by_key(|p| (fs::metadata(p).unwrap().len(), p.clone()));
    let scripts: Vec<PathBuf> = scripts.into_iter().filter(|p| fs::metadata(p).unwrap().len() > 400).take(12).collect();
    let insert = |t: &str, idx: usize, s: &str| {
        let mut ls: Vec<&str> = t.split('\n').collect();
        ls.insert(idx.min(ls.len()), s);
        ls.join("\n")
    };
    let mut out = Vec::new();
    for p in &scripts {
        let t = read_norm(p);
        let n = p.file_name().unwrap().to_string_lossy().to_string();
        let odd: Vec<&str> = t.split('\n').enumerate().map(|(i, l)| if i % 2 == 1 { "@@" } else { l }).collect();
        out.push((format!("many_errors {n}"), odd.join("\n")));
        out.push((format!("property_auto_int {n}"), insert(&t, 2, "Property Auto Int")));
        out.push((format!("braces_function {n}"), insert(&insert(&t, 2, "}}}}"), 4, "Function (")));
        out.push((format!("braces {n}"), insert(&t, 3, "}}}}")));
        out.push((format!("function_paren {n}"), insert(&t, 3, "Function (")));
    }
    out
}

#[test]
fn lsp_service_runaway_inputs_return_bounded() {
    if parity_missing() { return; }
    let inputs = runaway_inputs();
    assert_eq!(inputs.len(), 60);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for (label, text) in inputs {
            let t = Instant::now();
            let (errors, _) = parse_error_recovery(&text, RECOVERY_MAX_ITERATIONS, RECOVERY_TIME_BUDGET);
            tx.send((label, errors.len(), t.elapsed())).unwrap();
        }
    });
    for _ in 0..60 {
        // A runaway parse cannot be interrupted; abort before it eats the machine's memory.
        let Ok((label, n, took)) = rx.recv_timeout(Duration::from_secs(3)) else {
            eprintln!("runaway parse: aborting test process");
            std::process::abort();
        };
        assert!(n <= RECOVERY_MAX_ITERATIONS, "{label}: {n} errors");
        assert!(took < RECOVERY_TIME_BUDGET + Duration::from_secs(1), "{label}: {took:?}");
    }
}

#[test]
fn lsp_service_hover_answers_local_symbols_without_db() {
    let mut svc = LspService::with_root("fo4", "/nonexistent".into(), vec![]);
    svc.start();
    let text = "Scriptname T\n\nInt Function Bump(Int amount) Global\n{ Adds amount. }\nEndFunction\n";
    let path = PathBuf::from("T.psc");
    svc.submit(LspRequest::Hover { path: path.clone(), text: text.into(), line: 2, col: 13 });
    let got = wait_for(|| svc.poll_hover());
    svc.stop();
    assert_eq!((got.path, got.line, got.col), (path, 2, 13));
    let md = got.markdown.unwrap();
    assert!(md.starts_with("```papyrus\nInt Function Bump(Int amount) Global\n```"), "{md}");
    assert!(md.contains("Adds amount.") && md.ends_with("Declared in T"), "{md}");
}

#[test]
fn hover_walks_receiver_and_parent_scripts_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("Base.psc"), "Scriptname Base\n\nFunction Ping(Float delay) Native\n{ Pings. }\n").unwrap();
    fs::write(dir.path().join("Mid.psc"), "Scriptname Mid extends Base\n").unwrap();
    let db = ScriptDB::empty();
    db.add_source_dir(&dir.path().display().to_string());
    let text = "Scriptname T extends Mid\nMid Property m Auto\nFunction F()\n    m.Ping(1.0)\n    Ping(2.0)\nEndFunction\n";
    let ast = papyrus_core::lsp::parse_ast(text);
    let hover = |line, col| get_hover(text, line, col, ast.as_ref(), &db);
    let via_receiver = hover(3, 7).unwrap();
    assert!(via_receiver.contains("Function Ping(Float delay) Native") && via_receiver.contains("Pings.") && via_receiver.ends_with("Declared in Base"));
    assert_eq!(hover(4, 4), Some(via_receiver));
    assert_eq!(hover(1, 1).unwrap(), "```papyrus\nScriptname Mid extends Base\n```");
    assert_eq!(hover(3, 11), None, "number literal");
}
