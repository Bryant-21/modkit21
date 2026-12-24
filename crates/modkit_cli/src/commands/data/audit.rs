//! `modkit data audit-yaml`: record yaml authoring fields checked against the target game's field whitelist
//! (the files `conversion` embeds in `crates/conversion/src/embedded/whitelists`), plus PyYAML-style scalar warnings.
//! YAML is parsed with `saphyr-parser-bw` (YAML 1.2 events) and resolved with PyYAML's YAML 1.1 implicit tags so
//! `yes`, `on` and `0755` warn. Parse error wording is the parser's own, not PyYAML's.

use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::workspace;
use regex::Regex;
use saphyr_parser_bw::{Event, Parser, ScalarStyle, ScanError};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

const WHITELIST_REL: [&str; 5] = ["bacup", "py_bacup_lib", "python", "bacup_lib", "record"];

fn embedded_whitelist(game: &str) -> Option<&'static str> {
    Some(match game {
        "fnv" => include_str!("../../../../conversion/src/embedded/whitelists/fnv.yaml"),
        "fo3" => include_str!("../../../../conversion/src/embedded/whitelists/fo3.yaml"),
        "fo4" => include_str!("../../../../conversion/src/embedded/whitelists/fo4.yaml"),
        "fo76" => include_str!("../../../../conversion/src/embedded/whitelists/fo76.yaml"),
        "skyrimse" => include_str!("../../../../conversion/src/embedded/whitelists/skyrimse.yaml"),
        "starfield" => include_str!("../../../../conversion/src/embedded/whitelists/starfield.yaml"),
        _ => return None,
    })
}

/// The path reported for a game's whitelist, relative to its project root.
fn whitelist_path(game: &str) -> PathBuf {
    let mut path: PathBuf = WHITELIST_REL.iter().collect();
    path.push("whitelists");
    path.push(format!("{game}.yaml"));
    path
}

enum Node {
    Scalar { value: String, plain: bool, tag: Option<String>, line: usize, column: usize },
    Seq(Vec<usize>),
    Map(Vec<(usize, usize)>),
}

#[derive(Default)]
struct Doc {
    nodes: Vec<Node>,
    root: Option<usize>,
    /// `(line, column)` where each node starts, parallel to `nodes`.
    starts: Vec<(usize, usize)>,
}

struct YamlError {
    message: String,
}

/// PyYAML's `Mark.__str__` for a 1-based line and 0-based column.
fn mark_text(text: &str, line: usize, column: usize) -> String {
    let source = text.lines().nth(line.saturating_sub(1)).unwrap_or_default();
    format!("  in \"<unicode string>\", line {line}, column {}:\n    {source}\n    {}^", column + 1, " ".repeat(column))
}

fn scan_error(text: &str, error: &ScanError) -> YamlError {
    let (line, column) = (error.marker().line(), error.marker().col());
    YamlError { message: format!("{}\n{}", error.info(), mark_text(text, line, column)) }
}

type Events<'a> = Vec<(Event<'a>, saphyr_parser_bw::Span)>;

/// PyYAML starts a node at its `&anchor` or `!tag`; the parser reports the value, so walk back over
/// those words on the same line.
fn property_start(lines: &[Vec<char>], line: usize, column: usize) -> usize {
    let Some(chars) = lines.get(line.wrapping_sub(1)) else { return column };
    let mut col = column.min(chars.len());
    loop {
        let mut end = col;
        while end > 0 && chars[end - 1].is_whitespace() {
            end -= 1;
        }
        let mut start = end;
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        if end == col || start == end || !matches!(chars[start], '&' | '!') {
            return col;
        }
        col = start;
    }
}

fn build(
    events: &Events,
    pos: &mut usize,
    doc: &mut Doc,
    anchors: &mut HashMap<usize, usize>,
    lines: &[Vec<char>],
) -> Result<usize, YamlError> {
    let (event, span) = &events[*pos];
    *pos += 1;
    let start_of = |has_properties: bool| {
        let (line, column) = (span.start.line(), span.start.col());
        (line, if has_properties { property_start(lines, line, column) } else { column })
    };
    let index = match event {
        Event::Alias(id) => {
            return anchors.get(id).copied().ok_or_else(|| YamlError { message: "found undefined alias".into() });
        }
        Event::Scalar(value, style, anchor, tag) => {
            let start = start_of(*anchor != 0 || tag.is_some());
            let tag = tag.as_ref().map(|t| {
                if t.is_yaml_core_schema() { format!("tag:yaml.org,2002:{}", t.suffix) } else { t.to_string() }
            });
            doc.nodes.push(Node::Scalar {
                value: value.to_string(),
                plain: *style == ScalarStyle::Plain,
                tag,
                line: start.0,
                column: start.1 + 1,
            });
            doc.starts.push(start);
            let index = doc.nodes.len() - 1;
            if *anchor != 0 {
                anchors.insert(*anchor, index);
            }
            return Ok(index);
        }
        Event::SequenceStart(anchor, tag) => {
            doc.nodes.push(Node::Seq(Vec::new()));
            doc.starts.push(start_of(*anchor != 0 || tag.is_some()));
            (doc.nodes.len() - 1, *anchor)
        }
        Event::MappingStart(anchor, tag) => {
            doc.nodes.push(Node::Map(Vec::new()));
            doc.starts.push(start_of(*anchor != 0 || tag.is_some()));
            (doc.nodes.len() - 1, *anchor)
        }
        other => return Err(YamlError { message: format!("unexpected YAML event {other:?}") }),
    };
    let (index, anchor) = index;
    if anchor != 0 {
        anchors.insert(anchor, index);
    }
    let is_map = matches!(doc.nodes[index], Node::Map(_));
    loop {
        if matches!(events[*pos].0, Event::SequenceEnd | Event::MappingEnd) {
            *pos += 1;
            return Ok(index);
        }
        let first = build(events, pos, doc, anchors, lines)?;
        if is_map {
            let second = build(events, pos, doc, anchors, lines)?;
            if let Node::Map(pairs) = &mut doc.nodes[index] {
                pairs.push((first, second));
            }
        } else if let Node::Seq(items) = &mut doc.nodes[index] {
            items.push(first);
        }
    }
}

/// Composes a single document; an empty stream has no root (PyYAML `None`).
fn compose(text: &str) -> Result<Doc, YamlError> {
    let mut events: Events = Vec::new();
    for item in Parser::new_from_str(text) {
        events.push(item.map_err(|e| scan_error(text, &e))?);
    }
    let lines: Vec<Vec<char>> = text.lines().map(|l| l.chars().collect()).collect();
    let mut doc = Doc::default();
    let mut anchors = HashMap::new();
    let mut pos = 0;
    let mut documents = 0;
    while pos < events.len() {
        match &events[pos].0 {
            Event::DocumentStart(_) => {
                let second = events[pos].1.start;
                pos += 1;
                documents += 1;
                if documents > 1 {
                    let (line, column) = doc.root.map_or((1, 0), |root| doc.starts[root]);
                    return Err(YamlError {
                        message: format!(
                            "expected a single document in the stream\n{}\nbut found another document\n{}",
                            mark_text(text, line, column),
                            mark_text(text, second.line(), second.col())
                        ),
                    });
                }
                if !matches!(events[pos].0, Event::DocumentEnd) {
                    let root = build(&events, &mut pos, &mut doc, &mut anchors, &lines)?;
                    doc.root = Some(root);
                }
            }
            _ => pos += 1,
        }
    }
    Ok(doc)
}

fn resolvers() -> &'static [(&'static str, Regex)] {
    static RESOLVERS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    RESOLVERS.get_or_init(|| {
        let table = [
            ("bool", r"^(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)$"),
            (
                "float",
                r"^(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$",
            ),
            (
                "int",
                r"^(?:[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$",
            ),
            ("merge", r"^(?:<<)$"),
            ("null", r"^(?:~|null|Null|NULL|)$"),
            (
                "timestamp",
                r"^(?:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?(?:[Tt]|[ \t]+)[0-9][0-9]?:[0-9][0-9]:[0-9][0-9](?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?)$",
            ),
            ("value", r"^(?:=)$"),
        ];
        table.into_iter().map(|(name, pattern)| (name, Regex::new(pattern).expect("resolver regex"))).collect()
    })
}

/// The tag suffix PyYAML resolves a plain scalar to (`str` when no resolver matches).
fn implicit_tag(value: &str) -> &'static str {
    resolvers().iter().find(|(_, regex)| regex.is_match(value)).map_or("str", |(name, _)| name)
}

fn node_tag(node: &Node) -> Option<String> {
    match node {
        Node::Scalar { value, plain, tag, .. } => match tag {
            Some(tag) => Some(tag.clone()),
            None if *plain => Some(format!("tag:yaml.org,2002:{}", implicit_tag(value))),
            None => Some("tag:yaml.org,2002:str".to_string()),
        },
        _ => None,
    }
}

fn scalar_warnings(doc: &Doc) -> Vec<Value> {
    fn visit(doc: &Doc, index: usize, seen: &mut HashSet<usize>, out: &mut Vec<Value>) {
        if !seen.insert(index) {
            return;
        }
        match &doc.nodes[index] {
            Node::Scalar { value, plain: true, line, column, .. } => {
                let tag = node_tag(&doc.nodes[index]).unwrap_or_default();
                let reason = if tag.ends_with(":bool") && !matches!(value.to_lowercase().as_str(), "true" | "false") {
                    Some("YAML 1.1 interprets this as a boolean; quote it if you intend a string.")
                } else if tag.ends_with(":int")
                    && (["0x", "-0x", "+0x"].iter().any(|p| value.to_lowercase().starts_with(p))
                        || value.chars().count() > 1 && value.starts_with('0'))
                {
                    Some("YAML interprets this as a number; quote identifiers to preserve their spelling and radix.")
                } else {
                    None
                };
                if let Some(message) = reason {
                    out.push(json!({
                        "line": line, "column": column, "value": value,
                        "parsed_as": tag.rsplit(':').next().unwrap_or_default(), "message": message
                    }));
                }
            }
            Node::Scalar { .. } => {}
            Node::Map(pairs) => {
                for (key, value) in pairs {
                    visit(doc, *key, seen, out);
                    visit(doc, *value, seen, out);
                }
            }
            Node::Seq(items) => {
                for item in items {
                    visit(doc, *item, seen, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(root) = doc.root {
        visit(doc, root, &mut HashSet::new(), &mut out);
    }
    out
}

/// Python `str(key)` for the key types a record yaml uses.
fn py_key(doc: &Doc, index: usize) -> String {
    let Node::Scalar { value, .. } = &doc.nodes[index] else {
        return String::new();
    };
    let tag = node_tag(&doc.nodes[index]).unwrap_or_default();
    match tag.rsplit(':').next().unwrap_or_default() {
        "bool" => match value.to_lowercase().as_str() {
            "yes" | "true" | "on" => "True",
            _ => "False",
        }
        .to_string(),
        "null" => "None".to_string(),
        "int" => py_int(value).map_or_else(|| value.clone(), |n| n.to_string()),
        "float" => value.replace('_', "").parse::<f64>().map_or_else(
            |_| value.clone(),
            |f| if f.fract() == 0.0 && f.abs() < 1e16 { format!("{f:.1}") } else { f.to_string() },
        ),
        _ => value.clone(),
    }
}

fn py_int(value: &str) -> Option<i128> {
    let clean = value.replace('_', "");
    let (negative, digits) = match clean.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, clean.strip_prefix('+').unwrap_or(&clean)),
    };
    let number = if let Some(hex) = digits.strip_prefix("0x") {
        i128::from_str_radix(hex, 16).ok()?
    } else if let Some(bin) = digits.strip_prefix("0b") {
        i128::from_str_radix(bin, 2).ok()?
    } else if digits.contains(':') {
        digits.split(':').try_fold(0i128, |acc, part| Some(acc * 60 + part.parse::<i128>().ok()?))?
    } else if digits.len() > 1 && digits.starts_with('0') {
        i128::from_str_radix(digits, 8).ok()?
    } else {
        digits.parse().ok()?
    };
    Some(if negative { -number } else { number })
}

fn is_merge_key(doc: &Doc, index: usize) -> bool {
    node_tag(&doc.nodes[index]).is_some_and(|t| t == "tag:yaml.org,2002:merge")
}

/// A mapping's pairs after PyYAML's `flatten_mapping`: merged pairs first, then the mapping's own.
fn flat_pairs(doc: &Doc, index: usize) -> Vec<(usize, usize)> {
    let Node::Map(pairs) = &doc.nodes[index] else {
        return Vec::new();
    };
    let (mut merged, mut own) = (Vec::new(), Vec::new());
    for &(key, value) in pairs {
        if !is_merge_key(doc, key) {
            own.push((key, value));
            continue;
        }
        match &doc.nodes[value] {
            Node::Map(_) => merged.extend(flat_pairs(doc, value)),
            Node::Seq(items) => {
                let mut parts: Vec<_> =
                    items.iter().filter(|i| matches!(doc.nodes[**i], Node::Map(_))).map(|i| flat_pairs(doc, *i)).collect();
                parts.reverse();
                merged.extend(parts.into_iter().flatten());
            }
            Node::Scalar { .. } => {}
        }
    }
    merged.extend(own);
    merged
}

fn map_keys(doc: &Doc, index: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    flat_pairs(doc, index).into_iter().map(|(k, _)| py_key(doc, k)).filter(|k| seen.insert(k.clone())).collect()
}

fn lookup(doc: &Doc, map: usize, name: &str) -> Option<usize> {
    flat_pairs(doc, map)
        .into_iter()
        .filter(|(k, _)| matches!(&doc.nodes[*k], Node::Scalar { .. }) && py_key(doc, *k) == name)
        .map(|(_, v)| v)
        .next_back()
}

fn record_field_names(doc: &Doc) -> Vec<String> {
    let Some(root) = doc.root.filter(|r| matches!(doc.nodes[*r], Node::Map(_))) else {
        return Vec::new();
    };
    if let Some(fields) = lookup(doc, root, "fields")
        && let Node::Seq(items) = &doc.nodes[fields]
    {
        return items.iter().filter(|i| matches!(doc.nodes[**i], Node::Map(_))).flat_map(|i| map_keys(doc, *i)).collect();
    }
    map_keys(doc, root)
}

type Whitelist = HashMap<String, BTreeSet<String>>;

fn string_list(doc: &Doc, index: Option<usize>) -> Vec<String> {
    match index.map(|i| &doc.nodes[i]) {
        Some(Node::Seq(items)) => items.iter().map(|i| py_key(doc, *i)).collect(),
        _ => Vec::new(),
    }
}

fn load_whitelist(text: &str) -> Result<Whitelist, YamlError> {
    let doc = compose(text)?;
    let mut result = Whitelist::new();
    let Some(root) = doc.root.filter(|r| matches!(doc.nodes[*r], Node::Map(_))) else {
        return Ok(result);
    };
    let section = |name: &str, from: usize| lookup(&doc, from, name).filter(|i| matches!(doc.nodes[*i], Node::Map(_)));
    if let Some(types) = section("record_types", root) {
        for (key, value) in flat_pairs(&doc, types) {
            result.insert(py_key(&doc, key), string_list(&doc, Some(value)).into_iter().collect());
        }
    }
    if let Some(overrides) = section("overrides", root) {
        if let Some(add) = section("add", overrides) {
            for (key, value) in flat_pairs(&doc, add) {
                result.entry(py_key(&doc, key)).or_default().extend(string_list(&doc, Some(value)));
            }
        }
        if let Some(drop) = section("drop", overrides) {
            for (key, value) in flat_pairs(&doc, drop) {
                if let Some(fields) = result.get_mut(&py_key(&doc, key)) {
                    for field in string_list(&doc, Some(value)) {
                        fields.remove(&field);
                    }
                }
            }
        }
    }
    Ok(result)
}

/// Python `str(Path(...))` on Windows: separators normalised, `.` components dropped.
fn py_path(path: &Path) -> String {
    path.components().filter(|c| !matches!(c, Component::CurDir)).collect::<PathBuf>().display().to_string()
}

/// Relative to the project root when under it, else as given.
fn display_path(path: &Path, root: &Path) -> String {
    let (path, root) = (py_path(path), py_path(root));
    let prefix = format!("{}{}", root.trim_end_matches(std::path::MAIN_SEPARATOR), std::path::MAIN_SEPARATOR);
    match path.get(..prefix.len()) {
        Some(head) if path.len() > prefix.len() && head.eq_ignore_ascii_case(&prefix) => path[prefix.len()..].to_string(),
        _ => path,
    }
}

fn component_key(path: &Path) -> Vec<String> {
    path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect()
}

fn sorted_by_path(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_by(|a, b| component_key(a).cmp(&component_key(b)));
    paths
}

fn yaml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            yaml_files(&path, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("yaml")) {
            out.push(path);
        }
    }
}

fn record_yamls(yaml_dir: &Path) -> Vec<(String, PathBuf)> {
    let records = yaml_dir.join("records");
    let root = if records.is_dir() { records } else { yaml_dir.to_path_buf() };
    let dirs = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let mut out = Vec::new();
    for dir in sorted_by_path(dirs.collect()) {
        let record_type = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut files = Vec::new();
        yaml_files(&dir, &mut files);
        out.extend(sorted_by_path(files).into_iter().map(|f| (record_type.clone(), f)));
    }
    out
}

/// `collections.Counter`: insertion-ordered, `most_common` stable among ties.
#[derive(Default)]
struct Counter(Vec<(String, usize)>);

impl Counter {
    fn add(&mut self, key: &str) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some((_, count)) => *count += 1,
            None => self.0.push((key.to_string(), 1)),
        }
    }

    fn most_common(&self, n: usize) -> Value {
        let mut items = self.0.clone();
        items.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        Value::Array(items.into_iter().take(n).map(|(k, c)| json!([k, c])).collect())
    }
}

#[derive(Default)]
struct RecordTypeInfo {
    files: Vec<Value>,
    counts: Counter,
    checked: usize,
}

pub(super) fn run(mod_name: &str, mods_dir: &str, ctx: &Ctx) -> Result<(), CliError> {
    let root = workspace::app_root();
    let mods_root = if mods_dir.is_empty() { root.join("mods") } else { PathBuf::from(mods_dir) };
    let mod_dir = mods_root.join(mod_name);
    let yaml_dir = mod_dir.join("yaml");
    if !yaml_dir.is_dir() {
        return output(json!({"error": format!("Mod yaml directory not found: {}", py_path(&yaml_dir))}), ctx, None, false, &[]);
    }

    let game_file = std::fs::read_to_string(mod_dir.join(".game")).ok().filter(|_| mod_dir.join(".game").is_file());
    let target_game = if ctx.game_explicit && !ctx.game.is_empty() {
        ctx.game.clone()
    } else if let Some(text) = game_file.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        text
    } else if !ctx.game.is_empty() {
        ctx.game.clone()
    } else {
        std::env::var("DEFAULT_GAME").unwrap_or_else(|_| "fo4".into())
    };

    let Some(text) = embedded_whitelist(&target_game) else {
        let path = py_path(&root.join(whitelist_path(&target_game)));
        let message = format!(
            "Whitelist not found: {path}."
        );
        return output(json!({"error": message}), ctx, None, false, &[]);
    };
    let whitelist = load_whitelist(text).map_err(|e| CliError::failed(e.message))?;

    let mut per_type: Vec<(String, RecordTypeInfo)> = Vec::new();
    let mut global = Counter::default();
    let (mut files_checked, mut files_with_unknowns, mut unknown_total) = (0usize, 0usize, 0usize);
    let mut unknown_record_types = BTreeSet::new();
    let (mut warnings, mut parse_errors) = (Vec::new(), Vec::new());

    for (record_type, path) in record_yamls(&yaml_dir) {
        files_checked += 1;
        let slot = match per_type.iter().position(|(name, _)| *name == record_type) {
            Some(slot) => slot,
            None => {
                per_type.push((record_type.clone(), RecordTypeInfo::default()));
                per_type.len() - 1
            }
        };
        per_type[slot].1.checked += 1;
        let shown = display_path(&path, &root);
        let bytes = std::fs::read(&path).map_err(CliError::io)?;
        let source = String::from_utf8(bytes).map_err(|e| CliError::failed(e.to_string()))?;
        let source = source.replace("\r\n", "\n").replace('\r', "\n");
        let source = source.strip_prefix('\u{feff}').unwrap_or(&source);
        let doc = match compose(source) {
            Ok(doc) => doc,
            Err(error) => {
                parse_errors.push(json!({"file": shown, "error": error.message}));
                per_type[slot].1.files.push(json!({"file": shown, "parse_error": error.message}));
                continue;
            }
        };
        warnings.extend(scalar_warnings(&doc).into_iter().map(|w| {
            let mut entry = serde_json::Map::new();
            entry.insert("file".into(), json!(shown));
            entry.extend(w.as_object().cloned().unwrap_or_default());
            Value::Object(entry)
        }));

        let names = record_field_names(&doc);
        let info = &mut per_type[slot].1;
        match whitelist.get(&record_type) {
            None => {
                unknown_record_types.insert(record_type.clone());
                let mut sorted = names.clone();
                sorted.sort();
                info.files.push(json!({"file": shown, "unknown_fields": sorted, "reason": "record type not in whitelist"}));
                for name in &names {
                    info.counts.add(name);
                    global.add(&format!("{record_type}.{name}"));
                    unknown_total += 1;
                }
                files_with_unknowns += 1;
            }
            Some(allowed) => {
                let mut unknowns: Vec<_> = names.iter().filter(|n| !allowed.contains(*n)).cloned().collect();
                unknowns.sort();
                if !unknowns.is_empty() {
                    files_with_unknowns += 1;
                    unknown_total += unknowns.len();
                    info.files.push(json!({"file": shown, "unknown_fields": unknowns}));
                    for name in &unknowns {
                        info.counts.add(name);
                        global.add(&format!("{record_type}.{name}"));
                    }
                }
            }
        }
    }

    per_type.sort_by(|a, b| a.0.cmp(&b.0));
    let mut by_record_type = serde_json::Map::new();
    for (name, info) in per_type.into_iter().filter(|(_, info)| !info.files.is_empty()) {
        by_record_type.insert(
            name,
            json!({
                "files_checked": info.checked,
                "files_with_unknowns": info.files.len(),
                "top_unknown_fields": info.counts.most_common(10),
                "files": info.files,
            }),
        );
    }
    let failed = unknown_total > 0 || !unknown_record_types.is_empty() || !parse_errors.is_empty();
    let status = if !parse_errors.is_empty() {
        "parse_errors"
    } else if failed {
        "unknowns_found"
    } else if !warnings.is_empty() {
        "scalar_warnings"
    } else {
        "clean"
    };
    let report = json!({
        "mod": mod_name,
        "mod_dir": display_path(&mod_dir, &root),
        "target_game": target_game,
        "whitelist": py_path(&whitelist_path(&target_game)),
        "files_checked": files_checked,
        "files_with_unknowns": files_with_unknowns,
        "unknown_fields_total": unknown_total,
        "unknown_record_types": unknown_record_types,
        "top_unknown_fields_global": global.most_common(20),
        "by_record_type": by_record_type,
        "scalar_warnings": warnings,
        "parse_errors": parse_errors,
        "status": status,
    });
    output(report, ctx, None, false, &[])?;
    if failed {
        std::process::exit(1);
    }
    Ok(())
}
