//! `build extract | strip-master | pack-hkx --verify` and `mod import | create (Gitea) | inspect (PEX)` replay the
//! goldens in `$MK_PARITY_DIR/k3` (captured by `tools/parity/capture_cli_k3.py`). Skipped unless `MK_PARITY_DIR` is
//! set. The Gitea cases use an unreachable loopback port or a local fake HTTP endpoint, never a real server.

use parity::skip_unless_parity;
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const SKIP_DIRS: [&str; 3] = [".home", ".git", "__pycache__"];

fn modkit(args: &[String], work: &Path, env: &[(String, String)]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_modkit"));
    command
        .args(args)
        .current_dir(work)
        .env("MOD_ROOT", work)
        .env("HOME", work.join(".home"))
        .env("USERPROFILE", work.join(".home"))
        .env_remove("FO4_DIR")
        .env_remove("GITEA_URL")
        .env_remove("GITEA_USER")
        .env_remove("GITEA_TOKEN")
        .env_remove("GITEA_ORG")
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

fn normalize(text: &str, work: &Path) -> String {
    let raw = work.display().to_string();
    let mut text = text.replace("\r\n", "\n");
    for form in [raw.clone(), raw.replace('\\', "/"), raw.replace('\\', "\\\\")] {
        let re = Regex::new(&format!("(?i){}", regex::escape(&form))).unwrap();
        text = re.replace_all(&text, "{WORK}").into_owned();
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

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

fn run_case(golden: &Path, case: &Value, scratch: &Path) -> Vec<String> {
    let id = case["id"].as_str().unwrap();
    let work = scratch.join(id).join("W");
    copy_dir(&golden.join("fixtures"), &work);
    std::fs::create_dir_all(work.join(".home")).unwrap();
    let env: Vec<(String, String)> = case["env"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect())
        .unwrap_or_default();
    for pre in case["pre"].as_array().unwrap() {
        modkit(&strings(pre), &work, &env);
    }
    let before = manifest(&work);
    let (code, stdout, stderr) = modkit(&strings(&case["args"]), &work, &env);
    let after = manifest(&work);

    let mut problems = vec![];
    if code != case["exit_code"].as_i64().unwrap() as i32 {
        problems.push(format!("exit {code} != {}", case["exit_code"]));
    }
    for (stream, actual) in [("stdout", stdout), ("stderr", stderr)] {
        let expected = String::from_utf8_lossy(&std::fs::read(golden.join("out").join(format!("{id}.{stream}"))).unwrap()).into_owned();
        let actual = normalize(&actual, &work);
        if !same(&expected, &actual) {
            problems.push(format!("{stream} differs\n--- expected\n{expected}\n--- actual\n{actual}"));
        }
    }
    let unstable = strings(&case["unstable_files"]);
    let written: BTreeMap<&String, &Vec<u8>> = after.iter().filter(|(rel, data)| before.get(*rel) != Some(*data)).collect();
    let expected_files = strings(&case["files_written"]);
    let actual_files: Vec<String> = written.keys().map(|rel| (*rel).clone()).collect();
    if actual_files != expected_files {
        problems.push(format!("files written {actual_files:?} != {expected_files:?}"));
    }
    for rel in &expected_files {
        let (Some(bytes), false) = (after.get(rel), unstable.contains(rel)) else { continue };
        let expected = std::fs::read(golden.join("files").join(id).join(rel)).unwrap();
        if &expected != bytes {
            problems.push(format!("file {rel}: {} bytes != golden {}", bytes.len(), expected.len()));
        }
    }
    problems
}

fn golden_dir() -> Option<PathBuf> {
    parity::parity_dir().map(|dir| dir.join("k3"))
}

#[test]
fn gap_commands_match_baseline_goldens() {
    skip_unless_parity!();
    let golden = golden_dir().expect("parity dir");
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(golden.join("cases.json")).unwrap()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut failures = vec![];
    for case in spec["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let problems = run_case(&golden, case, scratch.path());
        if problems.is_empty() {
            eprintln!("PASS {id}");
        } else {
            eprintln!("FAIL {id}");
            failures.push(format!("{id}: {}", problems.join("; ")));
        }
    }
    assert!(failures.is_empty(), "golden failures:\n{}", failures.join("\n\n"));
}

/// A one-shot HTTP endpoint that records the request and answers with `status`.
fn fake_gitea(status: u16) -> (String, std::thread::JoinHandle<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            request.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&request).into_owned();
            if let Some(split) = text.find("\r\n\r\n") {
                let length = text[..split]
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                    .unwrap_or(0);
                if request.len() >= split + 4 + length {
                    break;
                }
            }
        }
        let body = "{}";
        write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        String::from_utf8_lossy(&request).into_owned()
    });
    (url, handle)
}

fn create_with_gitea(url: &str, token: &str, org: Option<&str>) -> (String, String) {
    let scratch = tempfile::tempdir().unwrap();
    let work = scratch.path().join("W");
    copy_dir(&golden_fixture_app(), &work);
    let mut env = vec![
        ("GITEA_URL".to_string(), url.to_string()),
        ("GITEA_USER".to_string(), "tester".to_string()),
        ("GITEA_TOKEN".to_string(), token.to_string()),
        ("GIT_AUTHOR_NAME".to_string(), "k3".to_string()),
        ("GIT_AUTHOR_EMAIL".to_string(), "k3@example.invalid".to_string()),
        ("GIT_COMMITTER_NAME".to_string(), "k3".to_string()),
        ("GIT_COMMITTER_EMAIL".to_string(), "k3@example.invalid".to_string()),
    ];
    if let Some(org) = org {
        env.push(("GITEA_ORG".to_string(), org.to_string()));
    }
    std::fs::create_dir_all(work.join(".home")).unwrap();
    let args = ["mod", "create", "B21_FakeRemote"].map(String::from);
    let (code, stdout, stderr) = modkit(&args, &work, &env);
    assert_eq!(code, 0, "{stderr}");
    assert!(work.join("mods/B21_FakeRemote/.gitignore").is_file());
    (normalize(&stdout, &work), stderr)
}

fn golden_fixture_app() -> PathBuf {
    // One dir per call: tests run in parallel threads and rewrote a shared .env (os error 32).
    let root = tempfile::tempdir().unwrap().keep();
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::create_dir_all(root.join("ui")).unwrap();
    std::fs::write(root.join(".env"), "MOD_PREFIX=\"B21\"\nDEFAULT_GAME=\"fo4\"\n").unwrap();
    root
}

#[test]
fn mod_create_posts_to_the_user_repos_endpoint_and_pushes_on_201() {
    let (url, server) = fake_gitea(201);
    let (stdout, stderr) = create_with_gitea(&url, "tok", None);
    let request = server.join().unwrap();
    assert!(request.starts_with("POST /api/v1/user/repos HTTP/1.1"), "{request}");
    assert!(request.to_ascii_lowercase().contains("authorization: token tok"), "{request}");
    assert!(request.contains(r#""name":"B21_FakeRemote""#) && request.contains("Fallout 4 mod: B21_FakeRemote"), "{request}");
    assert!(stdout.contains("Creating remote Gitea repository...\nPushing initial commit to Gitea...\n"), "{stdout}");
    assert!(stdout.contains("Push failed after API create (rc="), "{stdout}");
    assert!(stderr.contains("WARNING:creation_lib.mod.git_ops:Push failed after API create"), "{stderr}");
}

#[test]
fn mod_create_uses_the_org_endpoint_and_reports_api_errors() {
    let (url, server) = fake_gitea(500);
    let (stdout, _) = create_with_gitea(&url, "tok", Some("myorg"));
    let request = server.join().unwrap();
    assert!(request.starts_with("POST /api/v1/orgs/myorg/repos HTTP/1.1"), "{request}");
    assert!(stdout.contains("API repo creation HTTP 500: {}\n"), "{stdout}");
    assert!(stdout.contains("API repo creation failed (HTTP 500) \u{2014} trying push-to-create..."), "{stdout}");
}

