//! `modkit havok`, plus the clap helpers the other group files share.

use super::{GroupArgs, print_help};
use crate::catalog;
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::error::{ContextKind, ErrorKind};
use clap::{Parser, Subcommand};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Parses a group's raw arguments with clap, serving `--help` from the captured help text.
/// `Ok(None)` means help was printed.
pub(super) fn parse_group<T: Parser>(group: &str, args: &GroupArgs) -> Result<Option<T>, CliError> {
    let raw = &args.args;
    if raw.iter().any(|a| a == "--help") {
        let mut path = vec![group.to_string()];
        for arg in raw.iter().take_while(|a| *a != "--help") {
            if arg.starts_with('-') || !catalog::has_child(&path, arg) {
                break;
            }
            path.push(arg.clone());
        }
        print_help(&path)?;
        return Ok(None);
    }
    T::try_parse_from(std::iter::once(group).chain(raw.iter().map(String::as_str)))
        .map(Some)
        .map_err(usage_error)
}

/// Click's group behaviour when no subcommand is given: the help text for an empty call, else "Missing command.".
pub(super) fn missing_command(path: &[&str], args: &GroupArgs) -> CliError {
    if args.args.is_empty() {
        let path: Vec<String> = path.iter().map(|p| p.to_string()).collect();
        CliError::usage(catalog::help_text(&path).unwrap_or_default())
    } else {
        CliError::usage("Missing command.")
    }
}

fn usage_error(error: clap::Error) -> CliError {
    if error.kind() == ErrorKind::InvalidSubcommand {
        let name = error.get(ContextKind::InvalidSubcommand).map(|v| v.to_string()).unwrap_or_default();
        return CliError::usage(format!("No such command '{name}'."));
    }
    let rendered = error.render().to_string();
    CliError::usage(rendered.lines().next().unwrap_or("").trim_start_matches("error: ").to_string())
}

/// Click's `click.Path(exists=True, dir_okay=False)` check.
pub(super) fn require_file(hint: &str, path: &Path) -> Result<(), CliError> {
    let shown = path.display();
    if !path.exists() {
        return Err(CliError::bad_parameter(hint, format!("File '{shown}' does not exist.")));
    }
    if path.is_dir() {
        return Err(CliError::bad_parameter(hint, format!("'{shown}' is a directory.")));
    }
    Ok(())
}

/// Click's `click.Path(exists=True, file_okay=False)` check.
pub(super) fn require_dir(hint: &str, path: &Path) -> Result<(), CliError> {
    let shown = path.display();
    if !path.exists() {
        return Err(CliError::bad_parameter(hint, format!("Directory '{shown}' does not exist.")));
    }
    if !path.is_dir() {
        return Err(CliError::bad_parameter(hint, format!("'{shown}' is a file.")));
    }
    Ok(())
}

/// Python's `Path.resolve()`: canonical when the path exists, else canonical parent plus the file name.
pub(super) fn resolved(path: &Path) -> PathBuf {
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

#[derive(Parser, Debug)]
#[command(name = "havok", disable_help_flag = true, disable_help_subcommand = true)]
pub struct HavokCli {
    #[command(subcommand)]
    command: Option<HavokCommand>,
}

#[derive(Subcommand, Debug)]
enum HavokCommand {
    /// Report states, named transitions, variables and variable bindings.
    Inspect { path: PathBuf },
    /// Compare decoded graph fields, following references independently of object numbering.
    Diff { a: PathBuf, b: PathBuf },
    /// List graph classes; optionally look for their exact names in an executable.
    Classes {
        path: PathBuf,
        #[arg(long = "check-exe")]
        check_exe: Option<PathBuf>,
    },
    /// Raw packfile views for tools/re probes.
    #[command(subcommand)]
    Packfile(PackfileCommand),
}

#[derive(Subcommand, Debug)]
enum PackfileCommand {
    /// `hkx_inspect_packfile`: header, sections, classnames and fixups.
    Inspect { path: PathBuf },
    /// `havok_collision_summary`.
    CollisionSummary { path: PathBuf },
    /// `havok_collision_preview`.
    CollisionPreview {
        path: PathBuf,
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
        #[arg(long)]
        body_id: Option<usize>,
    },
    /// `hk_acc_23_div`: Havok's RCPSS plus one Newton-Raphson step.
    Acc23Div {
        #[arg(allow_hyphen_values = true)]
        numerator: f32,
        #[arg(allow_hyphen_values = true)]
        denominator: f32,
    },
}

fn from_json<E: ToString>(text: Result<String, E>) -> Result<Value, CliError> {
    let text = text.map_err(|err| CliError::failed(err.to_string()))?;
    serde_json::from_str(&text).map_err(|err| CliError::failed(err.to_string()))
}

fn packfile(command: PackfileCommand, ctx: &Ctx) -> Result<(), CliError> {
    let read = |path: &Path| -> Result<Vec<u8>, CliError> {
        require_file("'PATH'", path)?;
        std::fs::read(path).map_err(CliError::io)
    };
    let (data, input) = match command {
        PackfileCommand::Inspect { path } => {
            (from_json(havok_native::api::hkx_inspect_packfile(&read(&path)?))?, Some(path))
        }
        PackfileCommand::CollisionSummary { path } => {
            (from_json(havok_native::api::havok_collision_summary(&read(&path)?))?, Some(path))
        }
        PackfileCommand::CollisionPreview { path, scale, body_id } => {
            (from_json(havok_native::api::havok_collision_preview(&read(&path)?, scale, body_id))?, Some(path))
        }
        PackfileCommand::Acc23Div { numerator, denominator } => {
            (json!({"result": havok_native::api::hk_acc_23_div(numerator, denominator)}), None)
        }
    };
    output(data, ctx, None, false, input.as_slice())
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <HavokCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<HavokCli>("havok", args)? else { return Ok(()) };
    match cli.command {
        None => Err(missing_command(&["havok"], args)),
        Some(HavokCommand::Packfile(command)) => packfile(command, ctx),
        Some(HavokCommand::Inspect { path }) => {
            require_file("'PATH'", &path)?;
            let report = behavior_report(&path)?;
            output(report, ctx, None, false, std::slice::from_ref(&path))
        }
        Some(HavokCommand::Diff { a, b }) => {
            require_file("'A'", &a)?;
            require_file("'B'", &b)?;
            let changes = graph_differences(&read_behavior_xml(&a)?, &read_behavior_xml(&b)?)?;
            let data = json!({
                "a": resolved(&a).display().to_string(),
                "b": resolved(&b).display().to_string(),
                "equal": changes.is_empty(),
                "changes": changes,
                "comparison": "Decoded XML fields; defaults and numeric spellings may differ. Unreachable objects are compared separately.",
            });
            output(data, ctx, Some("changes"), false, &[a, b])
        }
        Some(HavokCommand::Classes { path, check_exe }) => {
            require_file("'PATH'", &path)?;
            if let Some(exe) = &check_exe {
                require_file("'--check-exe'", exe)?;
            }
            let report = behavior_report(&path)?;
            let binary = check_exe.as_deref().map(std::fs::read).transpose().map_err(CliError::io)?;
            let rows: Vec<Value> = report["classes"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, count)| {
                    let mut row = json!({"class": name, "count": count});
                    if let Some(binary) = &binary {
                        let mut needle = name.as_bytes().to_vec();
                        needle.push(0);
                        row["name_found"] = json!(contains_bytes(binary, &needle));
                    }
                    row
                })
                .collect();
            let data = json!({
                "path": resolved(&path).display().to_string(),
                "executable": check_exe.as_deref().map(|p| resolved(p).display().to_string()),
                "classes": rows,
                "method": "Exact null-terminated class-name string search; presence does not prove runtime compatibility.",
            });
            let inputs: Vec<PathBuf> = std::iter::once(path).chain(check_exe).collect();
            output(data, ctx, Some("classes"), false, &inputs)
        }
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// `creation_lib.inspection.behavior.read_behavior_xml`: `.xml` files are read as text, anything else is unpacked.
fn read_behavior_xml(path: &Path) -> Result<String, CliError> {
    let is_xml = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml"));
    if is_xml {
        let text = std::fs::read_to_string(path).map_err(CliError::io)?;
        return Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string());
    }
    let bytes = std::fs::read(path).map_err(CliError::io)?;
    havok_native::api::havok_hkx_to_xml(&bytes).map_err(|e| CliError::failed(e.to_string()))
}

fn ref_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"#\w+").expect("ref regex"))
}

fn token_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:#\w+|null)$").expect("token regex"))
}

type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

fn parse_xml(xml: &str) -> Result<roxmltree::Document<'_>, CliError> {
    roxmltree::Document::parse(xml).map_err(|e| CliError::failed(format!("Invalid behavior XML: {e}")))
}

/// Named `hkobject`s in document order; a repeated name keeps its first position and its last element (dict semantics).
fn named_objects<'a, 'i>(doc: &'a roxmltree::Document<'i>) -> Vec<(&'a str, Node<'a, 'i>)> {
    let mut objects: Vec<(&str, Node)> = vec![];
    let mut position: HashMap<&str, usize> = HashMap::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("hkobject")) {
        let Some(name) = node.attribute("name").filter(|n| !n.is_empty()) else { continue };
        match position.get(name) {
            Some(&slot) => objects[slot].1 = node,
            None => {
                position.insert(name, objects.len());
                objects.push((name, node));
            }
        }
    }
    objects
}

fn param<'a, 'i>(obj: Option<Node<'a, 'i>>, name: &str) -> Option<Node<'a, 'i>> {
    obj?.children().find(|c| c.has_tag_name("hkparam") && c.attribute("name") == Some(name))
}

fn value(obj: Option<Node>, name: &str) -> Option<String> {
    let text = param(obj, name)?.text()?;
    (!text.is_empty()).then(|| text.trim().to_string())
}

fn value_or(obj: Option<Node>, name: &str, default: &str) -> String {
    value(obj, name).unwrap_or_else(|| default.to_string())
}

fn number(obj: Option<Node>, name: &str) -> Result<Option<i64>, CliError> {
    match value(obj, name) {
        None => Ok(None),
        Some(raw) => raw
            .parse::<i64>()
            .map(Some)
            .map_err(|_| CliError::failed(format!("invalid literal for int() with base 10: '{raw}'"))),
    }
}

fn refs(obj: Option<Node>, name: &str) -> Vec<String> {
    let text = value_or(obj, name, "");
    ref_regex().find_iter(&text).map(|m| m.as_str().to_string()).collect()
}

fn text_items(obj: Option<Node>, name: &str) -> Vec<String> {
    param(obj, name)
        .map(|element| {
            element
                .children()
                .filter(|c| c.has_tag_name("hkcstring"))
                .map(|item| item.text().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn hkobject_children<'a, 'i>(array: Option<Node<'a, 'i>>) -> Vec<Node<'a, 'i>> {
    array.map(|a| a.children().filter(|c| c.has_tag_name("hkobject")).collect()).unwrap_or_default()
}

/// `creation_lib.inspection.behavior.behavior_report`.
pub(crate) fn behavior_report(path: &Path) -> Result<Value, CliError> {
    let xml = read_behavior_xml(path)?;
    let doc = parse_xml(&xml)?;
    let objects = named_objects(&doc);
    if objects.is_empty() {
        return Err(CliError::failed("No named HKX objects found"));
    }
    let lookup: HashMap<&str, Node> = objects.iter().map(|(n, node)| (*n, *node)).collect();
    let strings = objects.iter().find(|(_, n)| n.attribute("class") == Some("hkbBehaviorGraphStringData")).map(|(_, n)| *n);
    let events = text_items(strings, "eventNames");
    let variables = text_items(strings, "variableNames");
    let properties = text_items(strings, "characterPropertyNames");

    let mut transitions = vec![];
    let mut machines = vec![];
    let mut clips = vec![];
    let mut links: Vec<Value> = vec![];
    let mut bindings = vec![];

    for (identifier, node) in &objects {
        let obj = Some(*node);
        for element in node.descendants().filter(|n| n.has_tag_name("hkparam")) {
            let field = element.attribute("name").unwrap_or("");
            if matches!(field, "name" | "animationName" | "eventNames" | "variableNames") {
                continue;
            }
            for target in ref_regex().find_iter(element.text().unwrap_or("")) {
                links.push(json!({"from": identifier, "to": target.as_str(), "field": element.attribute("name")}));
            }
        }
        let class = node.attribute("class").unwrap_or("");
        if class == "hkbClipGenerator" {
            clips.push(json!({
                "id": identifier,
                "name": value(obj, "name"),
                "animation": value(obj, "animationName"),
                "mode": value(obj, "mode"),
                "triggers": value(obj, "triggers"),
            }));
        }
        if class == "hkbVariableBindingSet" {
            let array = param(obj, "bindings");
            let owners: Vec<&str> = objects
                .iter()
                .filter(|(_, owner)| refs(Some(*owner), "variableBindingSet").iter().any(|r| r == *identifier))
                .map(|(key, _)| *key)
                .collect();
            for (index, binding) in hkobject_children(array).into_iter().enumerate() {
                let binding_type = value_or(Some(binding), "bindingType", "0");
                let variable_index = number(Some(binding), "variableIndex")?;
                let source = if matches!(binding_type.as_str(), "1" | "BINDING_TYPE_CHARACTER_PROPERTY") {
                    &properties
                } else {
                    &variables
                };
                let variable = variable_index
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| source.get(i))
                    .cloned();
                bindings.push(json!({
                    "set": identifier,
                    "index": index,
                    "owners": owners,
                    "member_path": value(Some(binding), "memberPath"),
                    "variable_index": variable_index,
                    "variable": variable,
                    "binding_type": binding_type,
                    "binding_type_explicit": param(Some(binding), "bindingType").is_some(),
                    "bit_index": number(Some(binding), "bitIndex")?,
                    "enable_binding_index": number(obj, "indexOfBindingToEnable")?,
                }));
            }
        }
        if class != "hkbStateMachine" {
            continue;
        }
        let mut states = vec![];
        for state_ref in refs(obj, "states") {
            let Some(&state) = lookup.get(state_ref.as_str()) else { continue };
            states.push(json!({
                "id": state_ref,
                "state_id": number(Some(state), "stateId")?,
                "name": value(Some(state), "name"),
                "generator": value(Some(state), "generator"),
                "transitions": value(Some(state), "transitions"),
            }));
        }
        let mut state_names: HashMap<Option<i64>, Option<String>> = HashMap::new();
        for state in &states {
            state_names.insert(state["state_id"].as_i64(), state["name"].as_str().map(String::from));
        }
        let mut sources: Vec<(Option<i64>, Option<String>)> =
            states.iter().map(|s| (s["state_id"].as_i64(), s["transitions"].as_str().map(String::from))).collect();
        sources.push((None, value(obj, "wildcardTransitions")));
        for (source, transition_ref) in sources {
            let owner = transition_ref.as_deref().and_then(|r| lookup.get(r).copied());
            let Some(array) = param(owner, "transitions") else { continue };
            for transition in hkobject_children(Some(array)) {
                let event = number(Some(transition), "eventId")?;
                let target = number(Some(transition), "toStateId")?;
                let event_name = event.and_then(|e| usize::try_from(e).ok()).and_then(|e| events.get(e)).cloned();
                transitions.push(json!({
                    "machine": identifier,
                    "from_state": source,
                    "to_state": target,
                    "to_name": state_names.get(&target).cloned().flatten(),
                    "event_id": event,
                    "event": event_name,
                    "condition": value(Some(transition), "condition"),
                    "effect": value(Some(transition), "transition"),
                    "flags": value(Some(transition), "flags"),
                }));
            }
        }
        machines.push(json!({
            "id": identifier,
            "name": value(obj, "name"),
            "start_state": number(obj, "startStateId")?,
            "states": states,
        }));
    }

    let unresolved: Vec<&Value> = links.iter().filter(|l| !lookup.contains_key(l["to"].as_str().unwrap_or(""))).collect();
    let mut classes: BTreeMap<&str, u64> = BTreeMap::new();
    for (_, node) in &objects {
        *classes.entry(node.attribute("class").unwrap_or("")).or_default() += 1;
    }
    let indexed = |names: &[String]| -> Vec<Value> {
        names.iter().enumerate().map(|(i, name)| json!({"id": i, "name": name})).collect()
    };
    Ok(json!({
        "path": resolved(path).display().to_string(),
        "node_count": objects.len(),
        "classes": classes,
        "events": indexed(&events),
        "variables": indexed(&variables),
        "character_properties": indexed(&properties),
        "bindings": bindings,
        "state_machines": machines,
        "transitions": transitions,
        "clips": clips,
        "links": links,
        "unresolved_references": unresolved,
    }))
}

/// `creation_lib.inspection.havok.graph_snapshot`: objects renumbered in reference order, fields as values.
struct Snapshot<'a, 'i> {
    objects: Vec<(&'a str, Node<'a, 'i>)>,
    position: HashMap<&'a str, usize>,
    order: Vec<usize>,
    identifiers: HashMap<usize, String>,
}

impl<'a, 'i> Snapshot<'a, 'i> {
    fn reference(&mut self, name: &str) -> Result<String, CliError> {
        let index = *self
            .position
            .get(name)
            .ok_or_else(|| CliError::failed(format!("Unresolved HKX object reference: {name}")))?;
        if let Some(id) = self.identifiers.get(&index) {
            return Ok(id.clone());
        }
        let id = format!("#{}", self.identifiers.len());
        self.identifiers.insert(index, id.clone());
        self.order.push(index);
        Ok(id)
    }

    fn element_value(&mut self, element: Node<'a, 'i>) -> Result<Value, CliError> {
        if element.has_tag_name("hkcstring") {
            return Ok(Value::String(element.text().unwrap_or("").to_string()));
        }
        let children: Vec<Node> = element.children().filter(|c| c.is_element()).collect();
        if !children.is_empty() {
            if children.iter().all(|c| c.has_tag_name("hkparam")) {
                let mut names: Vec<&str> = children.iter().map(|c| c.attribute("name").unwrap_or("")).collect();
                names.sort_unstable();
                if names.windows(2).any(|w| w[0] == w[1]) {
                    return Err(CliError::failed("Duplicate HKX parameter names"));
                }
                let mut sorted = children.clone();
                sorted.sort_by_key(|c| c.attribute("name").unwrap_or(""));
                let mut fields = Map::new();
                for child in sorted {
                    let key = child.attribute("name").unwrap_or("").to_string();
                    fields.insert(key, self.element_value(child)?);
                }
                return Ok(Value::Object(fields));
            }
            let items = children.into_iter().map(|c| self.element_value(c)).collect::<Result<Vec<_>, _>>()?;
            return Ok(Value::Array(items));
        }
        let text = element.text().unwrap_or("").trim();
        let tokens: Vec<&str> = text.split_whitespace().collect();
        if !tokens.is_empty() && tokens.iter().all(|t| token_regex().is_match(t)) {
            let mut parts = vec![];
            for token in tokens {
                parts.push(if token == "null" { token.to_string() } else { self.reference(token)? });
            }
            return Ok(Value::String(parts.join(" ")));
        }
        Ok(Value::String(text.to_string()))
    }
}

fn graph_snapshot(xml: &str) -> Result<Value, CliError> {
    let doc = parse_xml(xml)?;
    let objects = named_objects(&doc);
    if objects.is_empty() {
        return Err(CliError::failed("No named HKX objects found"));
    }
    let named_total = doc
        .descendants()
        .filter(|n| n.has_tag_name("hkobject") && n.attribute("name").is_some_and(|s| !s.is_empty()))
        .count();
    if named_total != objects.len() {
        return Err(CliError::failed("Duplicate HKX object names"));
    }
    let position = objects.iter().enumerate().map(|(i, (name, _))| (*name, i)).collect();
    let first = objects[0].0;
    let mut snapshot = Snapshot { objects, position, order: vec![], identifiers: HashMap::new() };
    let top = doc.root_element().attribute("toplevelobject").filter(|t| !t.is_empty());
    snapshot.reference(top.unwrap_or(first))?;
    let mut result = Map::new();
    let mut step = 0;
    while step < snapshot.objects.len() {
        if step == snapshot.order.len() {
            let mut remaining: Vec<usize> =
                (0..snapshot.objects.len()).filter(|i| !snapshot.identifiers.contains_key(i)).collect();
            remaining.sort_by_cached_key(|&i| {
                let node = snapshot.objects[i].1;
                (node.attribute("class").unwrap_or("").to_string(), et_string(node))
            });
            let name = snapshot.objects[remaining[0]].0;
            snapshot.reference(name)?;
        }
        let index = snapshot.order[step];
        let obj = snapshot.objects[index].1;
        let id = snapshot.identifiers[&index].clone();
        let class = obj.attribute("class").map_or(Value::Null, |c| Value::String(c.to_string()));
        let fields = snapshot.element_value(obj)?;
        result.insert(id, json!({"class": class, "fields": fields}));
        step += 1;
    }
    Ok(Value::Object(result))
}

/// Approximates `xml.etree.ElementTree.tostring` (tail included), used only to order unreachable objects.
fn et_string(node: Node) -> String {
    let mut out = String::new();
    write_element(node, &mut out);
    if let Some(tail) = node.next_sibling().filter(|s| s.is_text()).and_then(|s| s.text()) {
        out.push_str(&escape_text(tail));
    }
    out
}

fn write_element(node: Node, out: &mut String) {
    out.push('<');
    out.push_str(node.tag_name().name());
    for attribute in node.attributes() {
        out.push_str(&format!(" {}=\"{}\"", attribute.name(), escape_attr(attribute.value())));
    }
    if node.children().next().is_none() {
        out.push_str(" />");
        return;
    }
    out.push('>');
    for child in node.children() {
        if child.is_text() {
            out.push_str(&escape_text(child.text().unwrap_or("")));
        } else if child.is_element() {
            write_element(child, out);
        }
    }
    out.push_str(&format!("</{}>", node.tag_name().name()));
}

fn escape_text(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if (c as u32) > 127 => out.push_str(&format!("&#{};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn escape_attr(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#09;"),
            c if (c as u32) > 127 => out.push_str(&format!("&#{};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub(super) fn graph_differences(before_xml: &str, after_xml: &str) -> Result<Vec<Value>, CliError> {
    let before = graph_snapshot(before_xml)?;
    let after = graph_snapshot(after_xml)?;
    let mut changes = vec![];
    field_differences(Some(&before), Some(&after), "", &mut changes);
    Ok(changes)
}

/// `creation_lib.inspection.records.field_differences` (the CLI passes no include/exclude filters).
fn field_differences(before: Option<&Value>, after: Option<&Value>, path: &str, out: &mut Vec<Value>) {
    let is_dict = |v: Option<&Value>| v.is_some_and(Value::is_object);
    let added = before.is_none() && after.and_then(Value::as_object).is_some_and(|m| !m.is_empty());
    let removed = after.is_none() && before.and_then(Value::as_object).is_some_and(|m| !m.is_empty());
    if is_dict(before) && is_dict(after) || added || removed {
        let empty = Map::new();
        let before_map = if added { &empty } else { before.and_then(Value::as_object).unwrap_or(&empty) };
        let after_map = if removed { &empty } else { after.and_then(Value::as_object).unwrap_or(&empty) };
        let keys: BTreeSet<&String> = before_map.keys().chain(after_map.keys()).collect();
        for key in keys {
            let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
            field_differences(before_map.get(key), after_map.get(key), &child, out);
        }
        return;
    }
    if let (Some(Value::Array(b)), Some(Value::Array(a))) = (before, after) {
        for index in 0..b.len().max(a.len()) {
            field_differences(b.get(index), a.get(index), &format!("{path}.{index}"), out);
        }
        return;
    }
    if before.is_none() && after.is_none() || before.is_some() && before == after {
        return;
    }
    out.push(json!({
        "path": path,
        "before": before.cloned().unwrap_or(Value::Null),
        "after": after.cloned().unwrap_or(Value::Null),
        "before_present": before.is_some(),
        "after_present": after.is_some(),
    }));
}
