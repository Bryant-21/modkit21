//! `creation_lib.inspection.papyrus`: indexed PSC sources, member summaries over `papyrus_core`'s
//! parser, inheritance lookup and the static evaluation behind quest-papyrus's per-binding audit.

use super::{references, resolve_path};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) fn cf(text: &str) -> String {
    text.to_lowercase()
}

pub(super) fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn array_of<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Python truthiness of a JSON value.
pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn is_int(value: &Value) -> bool {
    value.is_i64() || value.is_u64()
}

pub(super) fn walk<'a>(value: &'a Value, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            out.push(value);
            map.values().for_each(|child| walk(child, out));
        }
        Value::Array(items) => items.iter().for_each(|child| walk(child, out)),
        _ => {}
    }
}

pub(super) fn walked(value: &Value) -> Vec<&Value> {
    let mut out = vec![];
    walk(value, &mut out);
    out
}

pub(super) struct Member {
    pub state: String,
    pub kind: &'static str,
    pub node: Rc<Value>,
}

/// `members`: functions and events of the script and its states, then property accessors.
fn list_members(ast: &Value) -> Vec<Member> {
    let mut out = vec![];
    let scopes = std::iter::once(("".to_string(), ast))
        .chain(array_of(ast, "states").iter().map(|state| (str_of(state, "name").to_string(), state)));
    for (state, scope) in scopes {
        for (field, kind) in [("functions", "function"), ("events", "event")] {
            for member in array_of(scope, field) {
                out.push(Member { state: state.clone(), kind, node: Rc::new(member.clone()) });
            }
        }
    }
    for prop in array_of(ast, "properties") {
        for (accessor, kind) in [("getter", "getter"), ("setter", "setter")] {
            if let Some(body) = prop.get(accessor).filter(|v| truthy(v)) {
                let mut node = body.clone();
                node["name"] = json!(format!("{}.{accessor}", str_of(prop, "name")));
                out.push(Member { state: String::new(), kind, node: Rc::new(node) });
            }
        }
    }
    out
}

/// `splitlines` for the separators Python recognises.
fn py_lines(text: &str) -> Vec<&str> {
    let mut lines = vec![];
    let (mut start, bytes) = (0, text.as_bytes());
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let is_break = matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if is_break {
            lines.push(&text[start..at]);
            let mut end = at + c.len_utf8();
            if c == '\r' && bytes.get(end) == Some(&b'\n') {
                chars.next();
                end += 1;
            }
            start = end;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

pub(super) fn source_slice(text: &str, node: &Value) -> String {
    let pos = node.get("pos").cloned().unwrap_or(json!({}));
    let line = pos.get("line").and_then(Value::as_i64).unwrap_or(1);
    let end_line = pos.get("end_line").and_then(Value::as_i64).unwrap_or(0);
    let lines = py_lines(text);
    let start = (line - 1).max(0) as usize;
    let end = (end_line.max(0) as usize).min(lines.len());
    if start >= end { String::new() } else { lines[start..end].join("\n") }
}

pub(super) fn member_summary(script: &str, state: &str, kind: &str, member: &Value, text: &str) -> Value {
    let status = if truthy(member.get("is_native").unwrap_or(&Value::Null)) {
        "native"
    } else if truthy(member.get("body").unwrap_or(&Value::Null)) {
        "implemented"
    } else {
        "empty"
    };
    json!({"script": script, "state": state, "kind": kind, "name": member["name"],
        "line": member["pos"]["line"], "end_line": member["pos"]["end_line"],
        "status": status, "body": source_slice(text, member)})
}

fn index_roots(roots: &[PathBuf]) -> HashMap<String, Vec<(usize, PathBuf)>> {
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut result: HashMap<String, Vec<(usize, PathBuf)>> = HashMap::new();
    for (priority, root) in roots.iter().enumerate() {
        let mut files = vec![];
        collect(root, &mut files);
        files.sort_by_key(|p| p.to_string_lossy().replace('/', "\\").to_lowercase());
        for path in files {
            if path.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("psc")) {
                let relative = path.strip_prefix(root).unwrap_or(&path).with_extension("");
                let name = relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join(":");
                result.entry(cf(&name)).or_default().push((priority, path));
            }
        }
    }
    result
}

fn mtime_ns(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_nanos() as u64)
}

pub(super) fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

struct Entry {
    value: Rc<Value>,
    members: Rc<Vec<Member>>,
}

pub(super) struct PapyrusSources {
    pub roots: Vec<PathBuf>,
    pub generated_roots: Vec<PathBuf>,
    pub files: HashMap<String, Vec<(usize, PathBuf)>>,
    pub generated: HashMap<String, Vec<(usize, PathBuf)>>,
    cache: RefCell<HashMap<String, Entry>>,
}

/// An insertion-ordered map whose re-insertion keeps the first position (Python dict semantics).
pub(super) struct Ordered<V> {
    index: HashMap<String, usize>,
    pub items: Vec<(String, V)>,
}

impl<V> Ordered<V> {
    fn new() -> Self {
        Ordered { index: HashMap::new(), items: vec![] }
    }
    fn insert(&mut self, key: String, value: V) {
        match self.index.get(&key) {
            Some(&at) => self.items[at].1 = value,
            None => {
                self.index.insert(key.clone(), self.items.len());
                self.items.push((key, value));
            }
        }
    }
    pub fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&at| &self.items[at].1)
    }
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.items.iter().map(|(_, v)| v)
    }
}

pub(super) struct Definition {
    pub source: Rc<Value>,
    pub state: String,
    pub kind: &'static str,
    pub node: Rc<Value>,
}

pub(super) struct Effective {
    pub definitions: Ordered<Definition>,
    pub properties: Ordered<(Rc<Value>, Value)>,
    pub issue: Option<&'static str>,
}

impl PapyrusSources {
    pub fn new(roots: &[String], generated_roots: &[String]) -> Self {
        let roots: Vec<PathBuf> = roots.iter().map(|r| resolve_path(r)).collect();
        let generated_roots: Vec<PathBuf> = generated_roots.iter().map(|r| resolve_path(r)).collect();
        PapyrusSources {
            files: index_roots(&roots),
            generated: index_roots(&generated_roots),
            roots,
            generated_roots,
            cache: RefCell::new(HashMap::new()),
        }
    }

    pub fn get(&self, name: &str) -> Rc<Value> {
        self.entry(name).0
    }

    fn members_of(&self, name: &str) -> Rc<Vec<Member>> {
        self.entry(name).1
    }

    fn entry(&self, name: &str) -> (Rc<Value>, Rc<Vec<Member>>) {
        let key = cf(name);
        if let Some(entry) = self.cache.borrow().get(&key) {
            return (entry.value.clone(), entry.members.clone());
        }
        let (result, members) = self.load(name, &key);
        let entry = Entry { value: Rc::new(Value::Object(result)), members: Rc::new(members) };
        let pair = (entry.value.clone(), entry.members.clone());
        self.cache.borrow_mut().insert(key, entry);
        pair
    }

    fn load(&self, name: &str, key: &str) -> (Map<String, Value>, Vec<Member>) {
        let locations = self.files.get(key).cloned().unwrap_or_default();
        let mut result = Map::new();
        result.insert("script".into(), json!(name));
        result.insert("status".into(), json!("missing"));
        result.insert("locations".into(), json!(locations.iter().map(|(_, p)| p.display().to_string()).collect::<Vec<_>>()));
        result.insert("dependencies".into(), json!([]));
        result.insert("members".into(), json!([]));
        result.insert("properties".into(), json!([]));
        result.insert("errors".into(), json!([]));
        let Some((priority, path)) = locations.last().cloned() else { return (result, vec![]) };
        if locations.iter().filter(|(p, _)| *p == priority).count() != 1 {
            result.insert("status".into(), json!("ambiguous"));
            return (result, vec![]);
        }
        result.insert("path".into(), json!(path.display().to_string()));
        let text = match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|raw| {
            let body = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
            String::from_utf8(body.to_vec()).map(|t| (raw.clone(), t)).map_err(|e| e.to_string())
        }) {
            Ok(pair) => pair,
            Err(message) => {
                result.insert("status".into(), json!("invalid"));
                result.insert("errors".into(), json!([{"message": message}]));
                return (result, vec![]);
            }
        };
        let (raw, text) = text;
        let parsed: Value = serde_json::from_str(&papyrus_core::api::parse_text(&text)).unwrap_or(json!({}));
        let ast = parsed.get("ast").cloned().filter(Value::is_object).unwrap_or(json!({}));
        let sha = sha256_hex(&raw);
        let mut errors = parsed.get("errors").cloned().unwrap_or(json!([]));
        result.insert("status".into(), json!("parsed"));
        result.insert("sha256".into(), json!(sha));
        result.insert("mtime_ns".into(), json!(mtime_ns(&path)));
        result.insert("errors".into(), errors.clone());
        result.insert("parent".into(), ast.get("parent").cloned().unwrap_or(Value::Null));
        let mismatch = cf(str_of(&ast, "name")) != key;
        if errors.as_array().is_some_and(|e| !e.is_empty()) || mismatch {
            result.insert("status".into(), json!("invalid"));
            if mismatch {
                errors.as_array_mut().expect("errors list").push(json!({"message": "Scriptname does not match the source-relative path"}));
                result.insert("errors".into(), errors);
            }
        }
        let members = list_members(&ast);
        result.insert(
            "members".into(),
            Value::Array(members.iter().map(|m| member_summary(name, &m.state, m.kind, &m.node, &text)).collect()),
        );
        result.insert("properties".into(), json!(array_of(&ast, "properties")));
        result.insert("dependencies".into(), json!(self.dependencies(&ast, &members, key)));
        if !self.generated_roots.is_empty() {
            let generated = self.generated.get(key).cloned().unwrap_or_default();
            let mut status = json!({"status": "missing"});
            if let Some((g_priority, g_path)) = generated.last() {
                let g_hash = sha256_hex(&std::fs::read(g_path).unwrap_or_default());
                let mut state = if g_hash == sha { "identical" } else { "different" };
                if generated.iter().filter(|(p, _)| p == g_priority).count() != 1 {
                    state = "ambiguous";
                }
                status = json!({"path": g_path.display().to_string(), "sha256": g_hash, "status": state});
            }
            result.insert("generated_source".into(), status);
        }
        result.insert("_ast".into(), ast);
        result.insert("_text".into(), json!(text));
        (result, members)
    }

    fn dependencies(&self, ast: &Value, members: &[Member], key: &str) -> Vec<Value> {
        let mut dependencies: BTreeSet<(String, &str)> = BTreeSet::new();
        if let Some(parent) = ast.get("parent").and_then(Value::as_str).filter(|p| !p.is_empty()) {
            dependencies.insert((parent.to_string(), "extends"));
        }
        for import in array_of(ast, "imports") {
            dependencies.insert((str_of(import, "script_name").to_string(), "import"));
        }
        let structs: HashSet<String> = array_of(ast, "structs").iter().map(|s| cf(str_of(s, "name"))).collect();
        let mut names: HashSet<String> =
            array_of(ast, "properties").iter().chain(array_of(ast, "variables")).map(|n| cf(str_of(n, "name"))).collect();
        for member in members {
            names.extend(array_of(&member.node, "params").iter().map(|p| cf(str_of(p, "name"))));
            names.extend(walked(&member.node).into_iter().filter(|n| str_of(n, "node") == "LocalVarStmt").map(|n| cf(str_of(n, "name"))));
        }
        for node in walked(ast) {
            for field in ["type", "return_type", "target_type", "element_type"] {
                let value = str_of(node, field);
                let value = value.strip_suffix("[]").unwrap_or(value);
                let lower = cf(value);
                if !value.is_empty() && !["int", "float", "bool", "string", "none", "var"].contains(&lower.as_str()) && !structs.contains(&lower) {
                    dependencies.insert((value.split('#').next().unwrap_or_default().to_string(), "type"));
                }
            }
            if str_of(node, "node") == "DotCallExpr" && str_of(&node["object"], "node") == "NameExpr" {
                let value = str_of(&node["object"], "name");
                let lower = cf(value);
                if !names.contains(&lower) && lower != "self" && lower != "parent" {
                    dependencies.insert((value.to_string(), "static_call"));
                }
            }
        }
        dependencies
            .into_iter()
            .filter(|(dep, _)| cf(dep) != key)
            .map(|(dep, kind)| json!({"script": dep, "kind": kind}))
            .collect()
    }

    pub fn lineage(&self, name: &str) -> (Vec<Rc<Value>>, Option<&'static str>) {
        let (mut chain, mut seen) = (vec![], HashSet::new());
        let mut name = Some(name.to_string());
        while let Some(current) = name.filter(|n| !n.is_empty()) {
            if !seen.insert(cf(&current)) {
                return (chain, Some("inheritance_cycle"));
            }
            let source = self.get(&current);
            chain.push(source.clone());
            if str_of(&source, "status") != "parsed" {
                return (chain, Some("incomplete_inheritance"));
            }
            name = source.get("parent").and_then(Value::as_str).map(String::from);
        }
        (chain, None)
    }

    pub fn effective(&self, name: &str) -> Effective {
        let (chain, issue) = self.lineage(name);
        let (mut definitions, mut properties) = (Ordered::new(), Ordered::new());
        for source in chain.iter().rev() {
            for member in self.members_of(str_of(source, "script")).iter() {
                let key = format!("{}\0{}", cf(&member.state), cf(str_of(&member.node, "name")));
                definitions.insert(key, Definition { source: source.clone(), state: member.state.clone(), kind: member.kind, node: member.node.clone() });
            }
            for prop in array_of(&source["_ast"], "properties") {
                properties.insert(cf(str_of(prop, "name")), (source.clone(), prop.clone()));
            }
        }
        Effective { definitions, properties, issue }
    }

    pub fn cached_lineage(&self, name: &str, allowed: &HashSet<String>) -> bool {
        let mut seen = HashSet::new();
        let mut name = Some(name.to_string());
        while let Some(current) = name.filter(|n| !n.is_empty()) {
            let key = cf(&current);
            if !seen.insert(key.clone()) {
                break;
            }
            if !allowed.contains(&key) {
                return false;
            }
            name = self.get(&current).get("parent").and_then(Value::as_str).map(String::from);
        }
        true
    }
}

fn property_uses(member: &Value, name: &str) -> BTreeSet<i64> {
    let body = member.get("body").cloned().unwrap_or(json!([]));
    let mut local_names: HashSet<String> = array_of(member, "params").iter().map(|n| cf(str_of(n, "name"))).collect();
    let nodes = walked(&body);
    local_names.extend(nodes.iter().filter(|n| str_of(n, "node") == "LocalVarStmt").map(|n| cf(str_of(n, "name"))));
    let mut lines = BTreeSet::new();
    for node in nodes {
        let line = node["pos"]["line"].as_i64().unwrap_or(0);
        if str_of(node, "node") == "NameExpr" && cf(str_of(node, "name")) == name && !local_names.contains(name) {
            lines.insert(line);
        }
        if str_of(node, "node") == "DotExpr" && cf(str_of(node, "member")) == name {
            let object = &node["object"];
            if str_of(object, "node") == "NameExpr" && cf(str_of(object, "name")) == "self" {
                lines.insert(line);
            }
        }
    }
    lines
}

/// `evaluate`: literals, `self`, parent quest, known property values and `Game.GetFormFromFile`.
pub(super) fn evaluate(expr: &Value, values: &HashMap<String, Value>, owner: &Value, self_quest: &Value) -> Value {
    if !expr.is_object() {
        return Value::Null;
    }
    let kind = str_of(expr, "node");
    let sub = |e: &Value| evaluate(e, values, owner, self_quest);
    match kind {
        "LiteralExpr" => expr.get("value").cloned().unwrap_or(Value::Null),
        "ParentExpr" => self_quest.clone(),
        "NameExpr" => {
            let name = cf(str_of(expr, "name"));
            if name == "self" { self_quest.clone() } else { values.get(&name).cloned().unwrap_or(Value::Null) }
        }
        "CastExpr" => sub(&expr["expr"]),
        "ArrayAccessExpr" => {
            let (array, index) = (sub(&expr["array"]), sub(&expr["index"]));
            match (array.as_array(), index.as_i64().filter(|_| is_int(&index))) {
                (Some(items), Some(i)) if i >= 0 && (i as usize) < items.len() => items[i as usize].clone(),
                _ => Value::Null,
            }
        }
        "DotExpr" if cf(str_of(&expr["object"], "name")) == "self" => {
            values.get(&cf(str_of(expr, "member"))).cloned().unwrap_or(Value::Null)
        }
        "CallExpr" | "DotCallExpr" => {
            let method = cf(expr.get("function").or_else(|| expr.get("method")).and_then(Value::as_str).unwrap_or(""));
            let object = expr.get("object").cloned().unwrap_or(json!({}));
            if method == "getowningquest" || method == "getquest" {
                let object_name = cf(str_of(&object, "name"));
                if kind == "CallExpr" || object_name == "self" || object_name == "parent" || str_of(&object, "node") == "ParentExpr" {
                    return owner.clone();
                }
                let value = evaluate(&object, values, owner, self_quest);
                if let Some(quest) = value.get("alias_quest") {
                    return quest.clone();
                }
            }
            if method == "getformfromfile" && cf(str_of(&object, "name")) == "game" {
                let args = array_of(expr, "args");
                if args.len() >= 2 {
                    let (oid, plugin) = (evaluate(&args[0], values, &Value::Null, &Value::Null), evaluate(&args[1], values, &Value::Null, &Value::Null));
                    if let (true, Some(oid), Some(plugin)) = (is_int(&oid), oid.as_i64(), plugin.as_str()) {
                        if 0 < oid && oid <= 0xFF_FFFF {
                            return json!(format!("{plugin}:{oid:06X}"));
                        }
                    }
                }
            }
            Value::Null
        }
        _ => Value::Null,
    }
}

fn binding_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(binding_value).collect()),
        Value::Object(_) => {
            let mut refs = vec![];
            references(value, "", &mut refs);
            if refs.len() != 1 {
                return Value::Null;
            }
            match value.get("Alias").and_then(Value::as_i64) {
                Some(alias) if alias >= 0 => json!({"alias_quest": refs[0].1, "alias": value["Alias"]}),
                _ => json!(refs[0].1),
            }
        }
        other => other.clone(),
    }
}

/// `audit_binding`: property coverage, callback bodies and `SetStage` producers of one VMAD binding.
pub(super) fn audit_binding(
    binding: &Value,
    sources: &PapyrusSources,
    record_key: &Value,
    owner: &Value,
    signature: &Value,
) -> Value {
    let name = str_of(binding, "script");
    let Effective { definitions, properties, issue } = sources.effective(name);
    let nothing = HashMap::new();
    let mut values: HashMap<String, Value> = properties
        .items
        .iter()
        .map(|(key, (_, prop))| (key.clone(), evaluate(prop.get("default").unwrap_or(&Value::Null), &nothing, &Value::Null, &Value::Null)))
        .collect();
    let bound_list = array_of(binding, "properties");
    for p in bound_list {
        values.insert(cf(str_of(p, "propertyName")), binding_value(p.get("Value").unwrap_or(&Value::Null)));
    }
    let (chain, _) = sources.lineage(name);
    let self_quest = if signature.as_str() == Some("QUST") && str_of(binding, "scope") != "alias" { record_key.clone() } else { Value::Null };
    let mut result = binding.as_object().cloned().unwrap_or_default();
    result.insert("record".into(), record_key.clone());
    result.insert("inheritance".into(), json!(chain.iter().map(|s| str_of(s, "script").to_string()).collect::<Vec<_>>()));
    result.insert("inheritance_issue".into(), json!(issue));
    let (mut coverage, mut callbacks, mut producers) = (vec![], vec![], vec![]);
    let callback = binding.get("fragment").map(|f| str_of(f, "FragmentName")).filter(|c| !c.is_empty());
    let mut bound: HashMap<String, &Value> = HashMap::new();
    for p in bound_list {
        bound.insert(cf(str_of(p, "propertyName")), p);
    }
    if callback.is_none() {
        let mut keys: BTreeSet<&str> = properties.items.iter().map(|(k, _)| k.as_str()).collect();
        keys.extend(bound.keys().map(String::as_str));
        for key in keys {
            let prop = bound.get(key);
            let declaration = properties.get(key);
            let uses: Vec<Value> = definitions
                .values()
                .filter_map(|d| {
                    let lines = property_uses(&d.node, key);
                    (!lines.is_empty()).then(|| {
                        json!({"script": str_of(&d.source, "script"), "member": d.node["name"], "state": d.state, "lines": lines})
                    })
                })
                .collect();
            let status = if declaration.is_some() && !uses.is_empty() {
                "used"
            } else if declaration.is_some() {
                "unused"
            } else {
                "undeclared"
            };
            coverage.push(json!({
                "name": prop.map(|p| p["propertyName"].clone()).unwrap_or_else(|| declaration.expect("declared").1["name"].clone()),
                "value": prop.map(|p| p.get("Value").cloned().unwrap_or(Value::Null)).unwrap_or(Value::Null),
                "binding": if prop.is_some() { "vmad" } else { "source_default_or_runtime" },
                "declared_by": declaration.map(|d| json!(str_of(&d.0, "script"))).unwrap_or(Value::Null),
                "status": status, "uses": uses,
            }));
        }
    }
    for def in definitions.values() {
        let member_name = cf(str_of(&def.node, "name"));
        let selected = match callback {
            Some(c) => member_name == cf(c),
            None => def.kind == "event",
        };
        if selected {
            let mut summary =
                member_summary(str_of(&def.source, "script"), &def.state, def.kind, &def.node, str_of(&def.source, "_text"));
            summary["path"] = def.source["path"].clone();
            summary["inherited"] = json!(cf(str_of(&def.source, "script")) != cf(name));
            callbacks.push(summary);
        }
        if callback.is_some() {
            continue;
        }
        let mut local_values = values.clone();
        for param in array_of(&def.node, "params") {
            local_values.insert(cf(str_of(param, "name")), Value::Null);
        }
        let body = def.node.get("body").cloned().unwrap_or(json!([]));
        let nodes = walked(&body);
        let mut assignments: HashSet<String> = HashSet::new();
        for node in &nodes {
            if str_of(node, "node") == "AssignStmt" {
                let target = &node["target"];
                let name = target.get("name").or_else(|| target.get("member")).and_then(Value::as_str).unwrap_or("");
                assignments.insert(cf(name));
            }
        }
        for node in &nodes {
            if str_of(node, "node") == "LocalVarStmt" {
                let key = cf(str_of(node, "name"));
                let value = if assignments.contains(&key) {
                    Value::Null
                } else {
                    evaluate(node.get("value").unwrap_or(&Value::Null), &local_values, owner, &self_quest)
                };
                local_values.insert(key, value);
            }
        }
        for key in &assignments {
            local_values.insert(key.clone(), Value::Null);
        }
        for node in &nodes {
            let kind = str_of(node, "node");
            if kind != "CallExpr" && kind != "DotCallExpr" {
                continue;
            }
            let method = cf(node.get("function").or_else(|| node.get("method")).and_then(Value::as_str).unwrap_or(""));
            if method != "setstage" && method != "setcurrentstageid" {
                continue;
            }
            let target = if kind == "CallExpr" { self_quest.clone() } else { evaluate(&node["object"], &local_values, owner, &self_quest) };
            let args = array_of(node, "args");
            let stage = args.first().map(|a| evaluate(a, &local_values, owner, &self_quest)).unwrap_or(Value::Null);
            let target_text = target.as_str().map(String::from);
            let stage_int = is_int(&stage);
            let resolved = target_text.as_deref().is_some_and(|t| t.contains(':')) && stage_int;
            producers.push(json!({
                "kind": "papyrus", "script": str_of(&def.source, "script"), "path": def.source["path"],
                "member": def.node["name"], "state": def.state, "line": node["pos"]["line"], "column": node["pos"]["col"],
                "target": target_text, "stage": if stage_int { stage.clone() } else { Value::Null },
                "status": if resolved { "resolved_initial_values" } else { "unresolved" },
                "expression": source_slice(str_of(&def.source, "_text"), node),
            }));
        }
    }
    let callbacks_empty = callbacks.is_empty();
    let any_empty = callbacks.iter().any(|c| c["status"] == "empty");
    result.insert("property_coverage".into(), Value::Array(coverage));
    result.insert("callbacks".into(), Value::Array(callbacks));
    result.insert("stage_producers".into(), Value::Array(producers));
    if callback.is_some() {
        let status = if callbacks_empty {
            "missing"
        } else if any_empty {
            "empty"
        } else {
            "covered"
        };
        let incomplete = issue.is_some() || str_of(&sources.get(name), "status") != "parsed";
        result.insert("callback_status".into(), json!(if incomplete { "incomplete_source" } else { status }));
    }
    Value::Object(result)
}
