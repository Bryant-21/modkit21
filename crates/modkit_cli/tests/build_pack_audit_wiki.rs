//! `build pack` (incl. texture resizing), `data audit-yaml` and `index download-geck-wiki` replay the
//! recorded goldens in `$MK_PARITY_DIR/k3/gaps_a` (captured by `tools/parity/capture_cli_k3.py gaps_a`). Skipped
//! unless `MK_PARITY_DIR` is set. The wiki cases talk only to a local fake server defined here.

use parity::skip_unless_parity;
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const SKIP_DIRS: [&str; 3] = [".home", ".git", "__pycache__"];

/// Cases whose output differs from the goldens on purpose, and why. The case still has to match once the
/// listed text is masked.
const PARSE_WORDING: &[&str] = &["audit-parse-error"];

fn modkit(args: &[String], work: &Path, env: &[(String, String)]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_modkit"));
    command
        .args(args)
        .current_dir(work)
        .env("MOD_ROOT", work)
        .env("HOME", work.join(".home"))
        .env("USERPROFILE", work.join(".home"))
        .env_remove("FO4_DIR")
        .stdin(std::process::Stdio::null());
    for (key, value) in env {
        command.env(key, value);
    }
    let out = command.output().expect("run modkit");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn manifest(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap();
            if rel.components().any(|c| SKIP_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref())) {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else if rel != Path::new(".env") {
                out.insert(rel.to_string_lossy().replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn normalize(text: &str, work: &Path, wiki: Option<&str>) -> String {
    let raw = work.display().to_string();
    let mut text = text.replace("\r\n", "\n");
    for form in [raw.clone(), raw.replace('\\', "/"), raw.replace('\\', "\\\\")] {
        let re = Regex::new(&format!("(?i){}", regex::escape(&form))).unwrap();
        text = re.replace_all(&text, "{WORK}").into_owned();
    }
    if let Some(base) = wiki {
        text = text.replace(base, "{WIKI}");
    }
    text
}

/// Equal as text, or as JSON documents when both parse (key order does not count).
fn same(expected: &str, actual: &str) -> bool {
    match (serde_json::from_str::<Value>(expected), serde_json::from_str::<Value>(actual)) {
        (Ok(e), Ok(a)) => e == a,
        _ => expected == actual,
    }
}

/// The golden's "Step 0" line names Chrome; the page is requested over HTTP instead.
fn drop_step_zero(text: &str) -> String {
    text.lines().filter(|l| !l.starts_with("Step 0:")).collect::<Vec<_>>().join("\n")
}

fn mask_parse_messages(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map.iter_mut() {
                if matches!(key.as_str(), "error" | "parse_error") && inner.is_string() {
                    *inner = Value::String("<message>".into());
                } else {
                    mask_parse_messages(inner);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_parse_messages),
        _ => {}
    }
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

fn golden_dir() -> Option<PathBuf> {
    parity::parity_dir().map(|dir| dir.join("k3").join("gaps_a"))
}

// The resampler is not bit-exact with Pillow, so resized BA2s compare by content shape.

fn ba2_summary(mod_dir: &Path) -> Value {
    let mut out = serde_json::Map::new();
    let mut archives: Vec<_> = std::fs::read_dir(mod_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "ba2"))
        .collect();
    archives.sort();
    for archive in archives {
        let mut names = bsarchive_native::archive_api::list_archive_files(&archive).unwrap();
        names.sort();
        let entries: Vec<Value> = names
            .iter()
            .map(|name| {
                let bytes = bsarchive_native::archive_api::extract_one_impl(&archive, name).unwrap();
                let path = name.replace('\\', "/");
                let head: String = bytes.iter().take(16).map(|b| format!("{b:02x}")).collect();
                let mut entry = serde_json::json!({"path": path, "size": bytes.len(), "head": head});
                if path.to_lowercase().ends_with(".dds") {
                    let probe = directxtex_native::read_dds_probe_bytes(&bytes).unwrap();
                    entry["dds"] = serde_json::json!([probe.width, probe.height]);
                }
                entry
            })
            .collect();
        out.insert(archive.file_name().unwrap().to_string_lossy().into_owned(), Value::Array(entries));
    }
    Value::Object(out)
}

/// Paths compare case-insensitively; a resized texture only has to match in dimensions.
fn comparable(value: &mut Value, resized: bool) {
    if let Value::Array(items) = value {
        for item in items.iter_mut() {
            if let Some(path) = item["path"].as_str() {
                item["path"] = Value::String(path.to_lowercase());
            }
            if resized && item.get("dds").is_some() {
                item.as_object_mut().unwrap().retain(|key, _| key == "path" || key == "dds");
            }
        }
        items.sort_by_key(|item| item["path"].as_str().unwrap_or_default().to_string());
    }
}

struct FakeWiki {
    base: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

fn fake_wiki(golden: &Path, routes: &serde_json::Map<String, Value>) -> FakeWiki {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let table: BTreeMap<String, Vec<u8>> = routes
        .iter()
        .map(|(path, file)| (path.clone(), std::fs::read(golden.join("fixtures/wiki").join(file.as_str().unwrap())).unwrap()))
        .collect();
    let seen = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            let path = text.split_whitespace().nth(1).unwrap_or_default().to_string();
            seen.lock().unwrap().push(path.clone());
            let (status, body) = match table.get(&path) {
                Some(body) => ("200 OK", body.clone()),
                None => ("404 Not Found", Vec::new()),
            };
            let head = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    FakeWiki { base, requests }
}

fn run_case(golden: &Path, case: &Value, scratch: &Path) -> Vec<String> {
    let id = case["id"].as_str().unwrap();
    let work = scratch.join(id).join("W");
    copy_dir(&golden.join("fixtures"), &work);
    std::fs::create_dir_all(work.join(".home")).unwrap();
    let mut env: Vec<(String, String)> = case["env"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect())
        .unwrap_or_default();
    let wiki = case["wiki"].as_object().map(|routes| fake_wiki(golden, routes));
    if let Some(wiki) = &wiki {
        env.push(("MODKIT_GECK_WIKI_BASE".into(), wiki.base.clone()));
    }
    let before = manifest(&work);
    let (code, stdout, stderr) = modkit(&strings(&case["args"]), &work, &env);
    let after = manifest(&work);

    let mut problems = vec![];
    if code != case["exit_code"].as_i64().unwrap() as i32 {
        problems.push(format!("exit {code} != {}", case["exit_code"]));
    }
    for (stream, actual) in [("stdout", stdout), ("stderr", stderr)] {
        let mut expected =
            String::from_utf8_lossy(&std::fs::read(golden.join("out").join(format!("{id}.{stream}"))).unwrap()).into_owned();
        let mut actual = normalize(&actual, &work, wiki.as_ref().map(|w| w.base.as_str()));
        if wiki.is_some() {
            expected = drop_step_zero(&expected);
            actual = drop_step_zero(&actual);
        }
        if PARSE_WORDING.contains(&id) && stream == "stdout" {
            let (Ok(mut e), Ok(mut a)) = (serde_json::from_str::<Value>(&expected), serde_json::from_str::<Value>(&actual)) else {
                problems.push(format!("stdout is not JSON: {actual}"));
                continue;
            };
            mask_parse_messages(&mut e);
            mask_parse_messages(&mut a);
            if e != a {
                problems.push(format!("stdout differs after masking parse messages\n--- expected\n{e}\n--- actual\n{a}"));
            }
        } else if !same(&expected, &actual) {
            problems.push(format!("{stream} differs\n--- expected\n{expected}\n--- actual\n{actual}"));
        }
    }

    let written: BTreeMap<&String, &Vec<u8>> = after.iter().filter(|(rel, data)| before.get(*rel) != Some(*data)).collect();
    let expected_files = strings(&case["files_written"]);
    let actual_files: Vec<String> = written.keys().map(|rel| (*rel).clone()).collect();
    if actual_files != expected_files {
        problems.push(format!("files written {actual_files:?} != {expected_files:?}"));
    }
    let summarized = case.get("ba2_summary").is_some_and(|s| s.is_object());
    for rel in &expected_files {
        let Some(bytes) = after.get(rel) else { continue };
        if summarized && rel.ends_with(".ba2") {
            continue;
        }
        let expected = std::fs::read(golden.join("files").join(id).join(rel)).unwrap();
        if &expected != bytes {
            problems.push(format!("file {rel}: {} bytes != golden {}", bytes.len(), expected.len()));
        }
    }
    if summarized {
        let resized = case["resized"].as_bool().unwrap_or(false);
        let mut actual = ba2_summary(&work.join("mods/B21_PackMod"));
        let mut expected = case["ba2_summary"].clone();
        for summary in [&mut actual, &mut expected] {
            if let Value::Object(map) = summary {
                map.values_mut().for_each(|v| comparable(v, resized));
            }
        }
        if actual != expected {
            problems.push(format!("ba2 summary differs\n--- expected\n{expected}\n--- actual\n{actual}"));
        }
    }
    if let (Some(wiki), Some(expected)) = (&wiki, case.get("requests")) {
        let seen = wiki.requests.lock().unwrap().clone();
        let collapsed: Vec<&String> = seen.iter().enumerate().filter(|(i, p)| *i == 0 || seen[i - 1] != **p).map(|(_, p)| p).collect();
        let expected = strings(expected);
        if collapsed.iter().map(|s| s.as_str()).collect::<Vec<_>>() != expected {
            problems.push(format!("requests {collapsed:?} != {expected:?}"));
        }
    }
    problems
}

#[test]
fn pack_audit_wiki_commands_match_baseline_goldens() {
    skip_unless_parity!();
    let golden = golden_dir().expect("parity dir");
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(golden.join("cases.json")).unwrap()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut failures = vec![];
    let cases = spec["cases"].as_array().unwrap();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let problems = run_case(&golden, case, scratch.path());
        if problems.is_empty() {
            eprintln!("PASS {id}");
        } else {
            eprintln!("FAIL {id}");
            failures.push(format!("{id}: {}", problems.join("; ")));
        }
    }
    eprintln!("{} cases, {} failed", cases.len(), failures.len());
    assert!(failures.is_empty(), "pack/audit/wiki golden failures:\n{}", failures.join("\n\n"));
}

fn bare_workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::create_dir_all(root.path().join("crates")).unwrap();
    std::fs::create_dir_all(root.path().join(".home")).unwrap();
    root
}

#[test]
fn audit_yaml_reports_paths_relative_to_the_project_root() {
    let root = bare_workspace();
    let records = root.path().join("mods/B21_Rel/yaml/records/KYWD");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join("a.yaml"), "Bogus: 1\n").unwrap();
    let (code, stdout, _) = modkit(&["data", "audit-yaml", "B21_Rel"].map(String::from), root.path(), &[]);
    assert_eq!(code, 1, "{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(report["mod_dir"], format!("mods{sep}B21_Rel"));
    assert_eq!(report["by_record_type"]["KYWD"]["files"][0]["file"], format!("mods{sep}B21_Rel{sep}yaml{sep}records{sep}KYWD{sep}a.yaml"));
}
