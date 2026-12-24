//! Result formatting (`--format`, `--output`).

use crate::error::{CliError, emit_error};
use crate::pyjson::{self, py_str};
use crate::query::{ReportOptions, query_options_active, query_result};
use serde_json::Value;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Resolved global options shared by every command (Click's `ctx.obj`).
#[derive(Debug, Clone)]
pub struct Ctx {
    pub game: String,
    pub game_explicit: bool,
    pub fmt: String,
    pub db_dir: PathBuf,
    pub report: ReportOptions,
}

const COLLECTION_KEYS: [&str; 9] =
    ["records", "results", "matches", "children", "files", "bindings", "changes", "assets", "commands"];

/// Prints `data` the way `cli._output.output` does. `input_paths` are the command's existing-path
/// parameters, so `--output` cannot clobber an input.
pub fn output(
    data: Value,
    ctx: &Ctx,
    collection: Option<&str>,
    queried: bool,
    input_paths: &[PathBuf],
) -> Result<(), CliError> {
    if let Some(error) = data.get("error") {
        let code = data.get("code").and_then(Value::as_str).unwrap_or("COMMAND_FAILED");
        emit_error(&py_str(error), &ctx.fmt, code, 1);
        std::process::exit(1);
    }

    let mut collection = collection.map(String::from);
    if collection.is_none() {
        let candidates: Vec<&str> =
            COLLECTION_KEYS.into_iter().filter(|key| data.get(*key).is_some_and(Value::is_array)).collect();
        if let [only] = candidates.as_slice() {
            collection = Some((*only).to_string());
        }
    }
    let data = if !queried && query_options_active(&ctx.report) {
        query_result(&data, &ctx.report, collection.as_deref())?
    } else {
        data
    };

    let Some(destination) = ctx.report.output.as_deref().filter(|s| !s.is_empty()) else {
        let text = render(&data, &ctx.fmt, collection.as_deref());
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(crate::eol::translate(&text).as_bytes());
        let _ = stdout.flush();
        return Ok(());
    };

    let path = resolve(Path::new(&expand_user(destination)));
    if input_paths.iter().any(|p| same_path(&resolve(p), &path)) {
        return Err(CliError::bad_parameter("--output", "Report output must differ from input paths"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    std::fs::write(&path, render(&data, &ctx.fmt, collection.as_deref())).map_err(CliError::io)?;
    let bytes = std::fs::metadata(&path).map_err(CliError::io)?.len();
    let mut summary = serde_json::Map::new();
    summary.insert(
        "artifact".into(),
        serde_json::json!({"path": path.display().to_string(), "bytes": bytes, "format": ctx.fmt}),
    );
    if let Some(meta) = data.get("meta") {
        summary.insert("meta".into(), meta.clone());
    }
    println!("{}", pyjson::dumps(&Value::Object(summary), &pyjson::COMPACT));
    Ok(())
}

fn expand_user(text: &str) -> String {
    match (text.strip_prefix('~'), std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"))) {
        (Some(rest), Ok(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("{home}{rest}"),
        _ => text.to_string(),
    }
}

/// Python `Path.resolve()`: canonical when it exists, else the canonical parent plus the file name.
fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let strip = |p: PathBuf| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    if let Ok(real) = absolute.canonicalize() {
        return strip(real);
    }
    match (absolute.parent().and_then(|p| p.canonicalize().ok()), absolute.file_name()) {
        (Some(parent), Some(name)) => strip(parent).join(name),
        _ => absolute,
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

pub fn format_json(data: &Value, fmt: &str) -> String {
    pyjson::dumps(data, if fmt == "pretty" { &pyjson::PRETTY } else { &pyjson::COMPACT })
}

pub fn render(data: &Value, fmt: &str, collection: Option<&str>) -> String {
    let mut out = String::new();
    match fmt {
        "jsonl" => {
            let empty = Value::Object(Default::default());
            let (rows, meta): (Vec<Value>, Value) = match (data.get("data"), data.get("meta")) {
                (Some(rows), Some(meta)) => (as_rows(rows), meta.clone()),
                _ => match (collection, data.as_object()) {
                    (Some(key), Some(map)) => (
                        map.get(key).map(as_rows).unwrap_or_default(),
                        Value::Object(map.iter().filter(|(k, _)| k.as_str() != key).map(|(k, v)| (k.clone(), v.clone())).collect()),
                    ),
                    _ => (if let Value::Array(a) = data { a.clone() } else { vec![data.clone()] }, empty),
                },
            };
            for row in rows {
                let _ = writeln!(out, "{}", format_json(&serde_json::json!({"kind": "row", "data": row}), "json"));
            }
            let _ = writeln!(out, "{}", format_json(&serde_json::json!({"kind": "meta", "meta": meta}), "json"));
        }
        "table" => format_table(&mut out, data),
        "pretty" => {
            let _ = writeln!(out, "{}", format_json(data, "pretty"));
        }
        _ => {
            let _ = writeln!(out, "{}", format_json(data, "json"));
        }
    }
    out
}

fn as_rows(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(rows) => rows.clone(),
        other => vec![other.clone()],
    }
}

fn format_table(out: &mut String, data: &Value) {
    match data {
        Value::Object(map) => print_dict(out, map.iter().map(|(k, v)| (k.as_str(), py_str(v))).collect()),
        Value::Array(rows) if rows.is_empty() => out.push_str("No results.\n"),
        Value::Array(rows) if rows[0].is_object() => print_table(out, rows),
        Value::Array(rows) => {
            for row in rows {
                let _ = writeln!(out, "{}", py_str(row));
            }
        }
        other => {
            let _ = writeln!(out, "{}", py_str(other));
        }
    }
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn print_dict(out: &mut String, entries: Vec<(&str, String)>) {
    let Some(max_key) = entries.iter().map(|(k, _)| char_len(k)).max() else { return };
    for (key, value) in entries {
        let value = if char_len(&value) > 200 { format!("{}...", truncate_chars(&value, 200)) } else { value };
        let _ = writeln!(out, "  {key}{}  {value}", " ".repeat(max_key - char_len(key)));
    }
}

fn pad(s: &str, width: usize) -> String {
    format!("{s}{}", " ".repeat(width.saturating_sub(char_len(s))))
}

fn print_table(out: &mut String, rows: &[Value]) {
    const SKIP: [&str; 5] = ["yaml_content", "source_code", "content", "yaml_path", "script_path"];
    let mut keys: Vec<&str> = vec![];
    for row in rows {
        for key in row.as_object().into_iter().flat_map(|m| m.keys()) {
            if !keys.contains(&key.as_str()) && !SKIP.contains(&key.as_str()) {
                keys.push(key);
            }
        }
    }
    let cell = |row: &Value, key: &str| row.get(key).map(py_str).unwrap_or_default();
    let widths: Vec<usize> = keys
        .iter()
        .map(|key| {
            let longest = rows.iter().take(50).map(|r| char_len(&cell(r, key)).min(60)).max().unwrap_or(0);
            char_len(key).max(longest).min(60)
        })
        .collect();
    let total_width = widths.iter().sum::<usize>() + keys.len().saturating_sub(1) * 3;
    if total_width > terminal_width() && keys.len() > 3 {
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let _ = writeln!(out, "--- [{}/{}] ---", i + 1, rows.len());
            print_dict(out, keys.iter().map(|k| (*k, cell(row, k))).collect());
        }
        return;
    }
    let header: Vec<String> = keys.iter().zip(&widths).map(|(k, w)| pad(k, *w)).collect();
    let _ = writeln!(out, "{}", header.join(" | "));
    let rule: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    let _ = writeln!(out, "{}", rule.join("-+-"));
    for row in rows {
        let parts: Vec<String> = keys
            .iter()
            .zip(&widths)
            .map(|(key, w)| {
                let value = cell(row, key);
                pad(&if char_len(&value) > *w { format!("{}...", truncate_chars(&value, w.saturating_sub(3))) } else { value }, *w)
            })
            .collect();
        let _ = writeln!(out, "{}", parts.join(" | "));
    }
    let _ = writeln!(out, "\n({} results)", rows.len());
}

/// Terminal columns, or 200 when stdout is not a console (matching `os.get_terminal_size()` failing).
fn terminal_width() -> usize {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
        };
        // SAFETY: plain Win32 query into a zeroed out-struct.
        unsafe {
            let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) != 0 {
                return (info.srWindow.Right - info.srWindow.Left + 1) as usize;
            }
        }
    }
    200
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jsonl_rows_then_meta() {
        let data = json!({"query": "q", "matches": [{"a": 1}, {"a": 2}]});
        assert_eq!(
            render(&data, "jsonl", Some("matches")),
            "{\"kind\":\"row\",\"data\":{\"a\":1}}\n{\"kind\":\"row\",\"data\":{\"a\":2}}\n{\"kind\":\"meta\",\"meta\":{\"query\":\"q\"}}\n"
        );
    }

    #[test]
    fn table_rows_and_dict() {
        let rows = json!([{"id": 1, "name": "x"}, {"id": 22}]);
        assert_eq!(render(&rows, "table", None), "id | name\n---+-----\n1  | x   \n22 |     \n\n(2 results)\n");
        assert_eq!(render(&json!({"ab": [1], "c": true}), "table", None), "  ab  [1]\n  c   True\n");
    }
}
