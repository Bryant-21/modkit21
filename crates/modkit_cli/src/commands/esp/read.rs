//! Read-only `modkit esp` subcommands. Orchestration only: every record query runs in `esp_authoring_core`.
//! The `pub(super)` helpers are shared with `check.rs`.

use crate::commands::GroupArgs;
use crate::commands::archive::{check_choice, check_existing, parse, parse_float, parse_int};
use crate::commands::print_help;
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::pyjson;
use clap::{Args, Parser};
use esp_authoring_core::editor::header_flags;
use esp_authoring_core::error::EspError;
use esp_authoring_core::plugin_api::{LoadOptions, Plugin, SearchHit, SearchOptions};
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::record_types::record_type_signature;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub(super) mod inspect;

pub(super) fn esp_error(error: EspError) -> CliError {
    match error {
        EspError::Io(message) => CliError { code: "IO_ERROR", message, exit_code: 1 },
        EspError::Key(_) => CliError::failed(error.to_string()),
        EspError::Value(message) | EspError::Runtime(message) => CliError::failed(message),
    }
}

/// `str(Path(text))`: backslashes on Windows, no `.` segments or doubled separators.
pub(super) fn py_path(text: &str) -> String {
    let sep = if cfg!(windows) { '\\' } else { '/' };
    let unified = if cfg!(windows) { text.replace('/', "\\") } else { text.to_string() };
    let joined = unified.split(sep).filter(|p| !p.is_empty() && *p != ".").collect::<Vec<_>>().join(&sep.to_string());
    match (unified.starts_with(sep), joined.is_empty()) {
        (true, _) => format!("{sep}{joined}"),
        (false, true) => ".".to_string(),
        (false, false) => joined,
    }
}

/// Splits the group arguments into the `esp --game` override and the arguments after the leaf.
fn split_leaf(args: &[String], words: usize) -> (Option<String>, Vec<String>) {
    let (mut game, mut seen, mut index) = (None, 0, 0);
    while index < args.len() && seen < words {
        let arg = &args[index];
        index += 1;
        if arg == "--game" || arg == "--format" {
            if arg == "--game" {
                game = args.get(index).cloned();
            }
            index += 1;
        } else if let Some(value) = arg.strip_prefix("--game=") {
            game = Some(value.to_string());
        } else if !arg.starts_with('-') {
            seen += 1;
        }
    }
    (game, args[index.min(args.len())..].to_vec())
}

/// Parses a leaf's options. `None` once `--help` has been printed.
pub(super) fn parse_leaf<T: Parser>(
    args: &GroupArgs,
    ctx: &Ctx,
    name: &str,
) -> Result<Option<(T, Ctx)>, CliError> {
    let words = name.split(' ').count();
    let (game, rest) = split_leaf(&args.args, words);
    if rest.iter().take_while(|a| *a != "--").any(|a| a == "--help") {
        let path: Vec<String> = std::iter::once("esp").chain(name.split(' ')).map(String::from).collect();
        print_help(&path)?;
        return Ok(None);
    }
    let parsed = parse::<T>(name, &rest)?;
    let mut ctx = ctx.clone();
    if let Some(game) = game {
        ctx.game = game;
        ctx.game_explicit = true;
    }
    Ok(Some((parsed, ctx)))
}

/// Click's `IntRange(min=1)`.
pub(super) fn positive_int(hint: &str, text: Option<&str>) -> Result<Option<usize>, CliError> {
    let Some(text) = text else { return Ok(None) };
    let value = parse_int(hint, text)?;
    if value < 1 {
        return Err(CliError::bad_parameter(hint, format!("{value} is not in the range x>=1.")));
    }
    Ok(Some(value as usize))
}

pub(super) fn require_plugin_file(path: &str) -> Result<PathBuf, CliError> {
    let file = PathBuf::from(path);
    if !file.is_file() {
        return Err(CliError::failed(format!("Plugin not found: {}", py_path(path))));
    }
    Ok(file)
}

pub(super) fn load_plugin(
    path: &Path,
    ctx: &Ctx,
    strings_dir: Option<&str>,
    language: Option<&str>,
    lazy_index: bool,
) -> Result<Plugin, CliError> {
    let options = LoadOptions {
        game: Some(ctx.game.clone()),
        strings_dir: strings_dir.map(PathBuf::from),
        language: language.map(String::from),
        lazy_index,
        ..LoadOptions::default()
    };
    Plugin::load(path, &options).map_err(esp_error)
}

/// Python's `int(text, base)` for `base` 16 or 0.
fn py_int(text: &str, base: u32) -> Option<i128> {
    let trimmed = text.trim();
    let (negative, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let lower = unsigned.to_ascii_lowercase();
    let (radix, digits, prefixed) = match lower.as_str() {
        s if s.starts_with("0x") && matches!(base, 16 | 0) => (16, &s[2..], true),
        s if s.starts_with("0o") && base == 0 => (8, &s[2..], true),
        s if s.starts_with("0b") && base == 0 => (2, &s[2..], true),
        s => (if base == 0 { 10 } else { base }, s, false),
    };
    let digits = if prefixed { digits.strip_prefix('_').unwrap_or(digits) } else { digits };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    let leading_zero_decimal = base == 0 && radix == 10 && digits.len() > 1 && digits.starts_with('0');
    if leading_zero_decimal && digits.chars().any(|c| c != '0' && c != '_') {
        return None;
    }
    let value = i128::from_str_radix(&digits.replace('_', ""), radix).ok()?;
    Some(if negative { -value } else { value })
}

fn hex_u32(text: &str) -> Option<u32> {
    py_int(text, 16).map(|v| v as u32)
}

/// `_resolve_record_id`: a known local hex FormID, else an EditorID (case-insensitive), else any hex FormID.
pub(super) fn resolve_record_id(plugin: &Plugin, record_id: &str) -> Result<Option<u32>, CliError> {
    let hex = hex_u32(record_id);
    if let Some(form_id) = hex {
        let known = rt::plugin_handle_record_context_for_form_id_native(plugin.handle(), form_id)
            .map_err(esp_error)?
            .is_some();
        if known {
            return Ok(Some(form_id));
        }
    }
    let index = plugin.eid_index().map_err(esp_error)?;
    let lowered = record_id.to_lowercase();
    let hit = index
        .get(record_id)
        .or_else(|| index.iter().find(|(k, _)| k.to_lowercase() == lowered).map(|(_, v)| v));
    if let Some(hit) = hit {
        if hit.len() != 1 {
            return Ok(None);
        }
        let tail = hit[0].rsplit(':').next().unwrap_or_default();
        return hex_u32(tail)
            .map(Some)
            .ok_or_else(|| CliError::failed(format!("invalid literal for int() with base 16: '{tail}'")));
    }
    Ok(hex)
}

fn record_type_sig(text: &str) -> Result<String, CliError> {
    record_type_signature(text).map_err(esp_error)
}

fn search_mode(substring: bool, regex: bool) -> Result<&'static str, CliError> {
    if substring && regex {
        return Err(CliError::failed("--substring and --regex are mutually exclusive."));
    }
    Ok(if regex {
        "regex"
    } else if substring {
        "substring"
    } else {
        "glob"
    })
}

fn format_match(
    form_id: u32,
    signature: &str,
    editor_id: Option<&str>,
    full_name: Option<&str>,
    detail: bool,
) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("form_id".into(), json!(format!("{:06X}", form_id & 0x00FF_FFFF)));
    out.insert("signature".into(), json!(signature));
    out.insert("editor_id".into(), json!(editor_id));
    if detail {
        out.insert("full_name".into(), json!(full_name));
    }
    out
}

fn format_hit(hit: &SearchHit, detail: bool) -> Map<String, Value> {
    format_match(hit.form_id, &hit.signature, hit.editor_id.as_deref(), hit.full_name.as_deref(), detail)
}

struct SearchRequest<'a> {
    pattern: &'a str,
    mode: &'a str,
    match_full: bool,
    read_full: bool,
    record_type: Option<&'a str>,
    case_sensitive: bool,
    limit: Option<usize>,
}

fn run_search_records(plugin: &Plugin, request: &SearchRequest) -> Result<Vec<SearchHit>, CliError> {
    let signatures = match request.record_type {
        Some(value) => vec![record_type_sig(value)?],
        None => vec![],
    };
    let options = SearchOptions {
        mode: request.mode.into(),
        match_full: request.match_full,
        read_full: request.read_full,
        signatures,
        case_sensitive: request.case_sensitive,
        limit: request.limit,
    };
    plugin.search_records(request.pattern, &options).map_err(esp_error)
}

fn emit(result: Value, ctx: &Ctx) -> Result<(), CliError> {
    output(result, ctx, None, false, &[])
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub(super) fn check_backend(backend: &str) -> Result<(), CliError> {
    check_choice("'--backend'", backend, &["auto", "native", "python"])
}

fn json_error(error: serde_json::Error) -> CliError {
    CliError::failed(error.to_string())
}

#[derive(Args, Debug, Default)]
struct StringsOpts {
    #[arg(long = "strings-dir")]
    strings_dir: Option<String>,
    #[arg(long)]
    language: Option<String>,
}

#[derive(Args, Debug)]
struct BackendOpt {
    #[arg(long, default_value = "auto")]
    backend: String,
}

#[derive(Args, Debug)]
struct SearchFlags {
    #[arg(long)]
    substring: bool,
    #[arg(long)]
    regex: bool,
    #[arg(long)]
    full: bool,
    #[arg(long = "type")]
    record_type: Option<String>,
    #[arg(long = "case-sensitive")]
    case_sensitive: bool,
}

macro_rules! leaf_parser {
    ($args:expr, $ctx:expr, $name:expr, $ty:ty) => {
        match parse_leaf::<$ty>($args, $ctx, $name)? {
            Some(parsed) => parsed,
            None => return Ok(()),
        }
    };
}
pub(super) use leaf_parser;

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct InspectArgs {
    plugin_path: String,
    #[command(flatten)]
    strings: StringsOpts,
    #[command(flatten)]
    backend: BackendOpt,
}

fn signature_counts(counts: &BTreeMap<String, usize>) -> Vec<Value> {
    let mut ordered: Vec<(&String, &usize)> = counts.iter().collect();
    ordered.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    ordered.iter().map(|(sig, count)| json!({"signature": sig, "count": count})).collect()
}

pub fn run_inspect(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "inspect", InspectArgs);
    check_backend(&a.backend.backend)?;
    let file = require_plugin_file(&a.plugin_path)?;
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), false)?;
    let groups = plugin.group_signatures().map_err(esp_error)?;
    let counts = rt::plugin_handle_record_counts_native(plugin.handle()).map_err(esp_error)?;
    let localized = plugin.localized_strings().map_err(esp_error)?;
    let header = plugin.header().map_err(esp_error)?;
    let result = json!({
        "plugin": plugin.name(),
        "game": plugin.game(),
        "header_size": plugin.header_size().map_err(esp_error)?,
        "record_count": plugin.record_count().map_err(esp_error)?,
        "group_count": groups.len(),
        "masters": header.masters,
        "localized": header.is_localized,
        "localized_string_count": localized.strings.len(),
        "signatures": signature_counts(&counts),
    });
    emit(result, &ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct ListRecordsArgs {
    plugin_path: String,
    #[arg(long = "type")]
    record_types: Vec<String>,
    #[arg(long = "match")]
    match_pattern: Option<String>,
    #[arg(long)]
    substring: bool,
    #[arg(long)]
    regex: bool,
    #[arg(long)]
    full: bool,
    #[arg(long = "case-sensitive")]
    case_sensitive: bool,
    #[arg(long = "has-subrecord")]
    subrecord_signatures: Vec<String>,
    #[arg(long = "include-subrecord-data")]
    include_subrecord_data: bool,
    #[arg(long = "max-results", allow_hyphen_values = true)]
    max_results: Option<String>,
    #[command(flatten)]
    strings: StringsOpts,
    #[command(flatten)]
    backend: BackendOpt,
    #[arg(long = "full-load")]
    full_load: bool,
}

struct ListedMatch {
    form_id: u32,
    signature: String,
    editor_id: Option<String>,
    full_name: Option<String>,
}

pub fn run_list_records(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "list-records", ListRecordsArgs);
    check_backend(&a.backend.backend)?;
    let max_results = a.max_results.as_deref().map(|t| parse_int("'--max-results'", t)).transpose()?;
    let file = require_plugin_file(&a.plugin_path)?;
    let signatures: Vec<String> = a.record_types.iter().map(|t| record_type_sig(t)).collect::<Result<_, _>>()?;
    let subrecords: Vec<String> = a.subrecord_signatures.iter().map(|s| s.to_uppercase()).collect();
    if subrecords.iter().any(|s| s.chars().count() != 4 || !s.is_ascii()) {
        return Err(CliError::failed("--has-subrecord values must be four-character ASCII signatures"));
    }
    if a.include_subrecord_data && subrecords.is_empty() {
        return Err(CliError::failed("--include-subrecord-data requires --has-subrecord"));
    }
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), !a.full_load)?;
    let signature_refs: Vec<&str> = signatures.iter().map(String::as_str).collect();
    let rows = plugin
        .record_index_rows((!signatures.is_empty()).then_some(signature_refs.as_slice()), None)
        .map_err(esp_error)?;
    let form_keys: HashMap<u32, &String> = rows.iter().map(|row| (row.4, &row.0)).collect();

    let all_records = a.match_pattern.is_none()
        || (a.match_pattern.as_deref() == Some("*") && !a.substring && !a.regex);
    let mut matches: Vec<ListedMatch> = if all_records {
        let mut listed: Vec<ListedMatch> = rows
            .iter()
            .map(|row| ListedMatch {
                form_id: row.4,
                signature: row.2.clone(),
                editor_id: Some(row.1.clone()).filter(|e| !e.is_empty()),
                full_name: None,
            })
            .collect();
        if a.full && a.match_pattern.is_some() {
            let options = SearchOptions {
                match_full: true,
                read_full: true,
                signatures: signatures.clone(),
                ..SearchOptions::default()
            };
            let names: HashMap<u32, Option<String>> = plugin
                .search_records("*", &options)
                .map_err(esp_error)?
                .into_iter()
                .map(|hit| (hit.form_id, hit.full_name))
                .collect();
            for item in &mut listed {
                item.full_name = names.get(&item.form_id).cloned().flatten();
            }
        }
        listed
    } else {
        let options = SearchOptions {
            mode: search_mode(a.substring, a.regex)?.into(),
            match_full: a.full,
            read_full: a.full,
            signatures: signatures.clone(),
            case_sensitive: a.case_sensitive,
            limit: if subrecords.is_empty() { max_results.map(|n| n.max(0) as usize) } else { None },
        };
        plugin
            .search_records(a.match_pattern.as_deref().unwrap_or("*"), &options)
            .map_err(esp_error)?
            .into_iter()
            .map(|hit| ListedMatch {
                form_id: hit.form_id,
                signature: hit.signature,
                editor_id: hit.editor_id,
                full_name: hit.full_name,
            })
            .collect()
    };
    if !subrecords.is_empty() {
        let wanted: BTreeSet<u32> =
            rt::plugin_handle_record_form_ids_with_subrecords_native(plugin.handle(), subrecords.clone())
                .map_err(esp_error)?
                .into_iter()
                .collect();
        matches.retain(|m| wanted.contains(&m.form_id));
    }
    if let Some(max) = max_results {
        matches = python_prefix(matches, max);
    }
    let detail = a.full && a.match_pattern.is_some();
    let mut records = vec![];
    for item in &matches {
        let mut record = format_match(item.form_id, &item.signature, item.editor_id.as_deref(), item.full_name.as_deref(), detail);
        let key = form_keys.get(&item.form_id).ok_or_else(|| CliError::failed(format!("KeyError: {}", item.form_id)))?;
        record.insert("form_key".into(), json!(key));
        if a.include_subrecord_data {
            let payloads = rt::plugin_handle_record_subrecords_native(plugin.handle(), item.form_id)
                .map_err(esp_error)?
                .unwrap_or_default();
            let mut data = Map::new();
            for signature in &subrecords {
                let values: Vec<Value> = payloads
                    .iter()
                    .filter(|(actual, ..)| actual == signature)
                    .map(|(_, bytes, _)| json!(bytes.iter().map(|b| format!("{b:02X}")).collect::<String>()))
                    .collect();
                data.insert(signature.clone(), Value::Array(values));
            }
            record.insert("subrecord_data".into(), Value::Object(data));
        }
        records.push(Value::Object(record));
    }
    let result = json!({
        "plugin": plugin.name(),
        "type": if signatures.len() == 1 { json!(signatures[0]) } else { Value::Null },
        "types": signatures,
        "subrecords": subrecords,
        "count": records.len(),
        "records": records,
    });
    emit(result, &ctx)
}

/// `items[:n]` with Python's negative-index meaning.
fn python_prefix<T>(mut items: Vec<T>, n: i64) -> Vec<T> {
    let keep = if n >= 0 {
        (n as usize).min(items.len())
    } else {
        items.len().saturating_sub(n.unsigned_abs() as usize)
    };
    items.truncate(keep);
    items
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CellChildrenArgs {
    plugin_path: String,
    cell_id: String,
    #[arg(long = "temporary-only")]
    temporary_only: bool,
    #[arg(long)]
    lazy: bool,
    #[arg(long)]
    eager: bool,
    #[command(flatten)]
    strings: StringsOpts,
}

/// `_resolve_cell_raw_form_id`.
fn resolve_cell_raw_form_id(plugin: &Plugin, cell_id: &str) -> Result<u32, CliError> {
    let text = cell_id.trim();
    let rows = plugin.record_index_rows(Some(&["CELL"]), None).map_err(esp_error)?;
    let matches: Vec<_> = match py_int(text, 16) {
        Some(parsed) => {
            let parsed = (parsed & 0xFFFF_FFFF) as u32;
            if text.strip_prefix("0x").unwrap_or(text).chars().count() > 6 {
                return Ok(parsed);
            }
            rows.iter().filter(|row| row.3 == parsed).collect()
        }
        None => rows.iter().filter(|row| !row.1.is_empty() && row.1.to_lowercase() == text.to_lowercase()).collect(),
    };
    match matches.as_slice() {
        [only] => Ok(only.4),
        [] => Err(CliError::failed(format!(
            "Could not resolve CELL '{cell_id}' (pass a local/raw hex FormID or a CELL EditorID)."
        ))),
        many => {
            let choices = many.iter().take(8).map(|row| format!("{:08X}", row.4)).collect::<Vec<_>>().join(", ");
            Err(CliError::failed(format!("CELL '{cell_id}' is ambiguous; pass one of these raw FormIDs: {choices}")))
        }
    }
}

pub fn run_cell_children(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "cell-children", CellChildrenArgs);
    let lazy = !a.eager || a.lazy;
    let file = require_plugin_file(&a.plugin_path)?;
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), lazy)?;
    let cell_form_id = resolve_cell_raw_form_id(&plugin, &a.cell_id)?;
    let text = rt::plugin_handle_collect_cell_children_json(plugin.handle(), cell_form_id).map_err(esp_error)?;
    let mut children: Vec<Value> = serde_json::from_str(&text).map_err(json_error)?;
    if a.temporary_only {
        children.retain(|child| child["group_type"].as_i64().unwrap_or(-1) == 9);
    }
    let result = json!({
        "plugin": plugin.name(),
        "cell_form_id": format!("{cell_form_id:08X}"),
        "cell_object_id": format!("{:06X}", cell_form_id & 0x00FF_FFFF),
        "lazy": lazy,
        "temporary_only": a.temporary_only,
        "count": children.len(),
        "children": children,
    });
    emit(result, &ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct QuestDialogueArgs {
    plugin_path: String,
    #[arg(required = true)]
    quest_ids: Vec<String>,
    #[command(flatten)]
    strings: StringsOpts,
}

pub fn run_quest_dialogue(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "quest-dialogue", QuestDialogueArgs);
    check_existing("'PLUGIN_PATH'", &a.plugin_path, true, false)?;
    let plugin = load_plugin(Path::new(&a.plugin_path), &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), true)?;
    let quest_rows = plugin.record_index_rows(Some(&["QUST"]), None).map_err(esp_error)?;
    let mut selected: HashMap<String, Value> = HashMap::new();
    let mut selected_order: Vec<String> = vec![];
    let mut owners_by_raw: HashMap<u32, Value> = HashMap::new();
    for quest_id in &a.quest_ids {
        let raw = resolve_record_id(&plugin, quest_id)?;
        let mut matches: Vec<_> = quest_rows.iter().filter(|row| Some(row.4) == raw).collect();
        if matches.is_empty() {
            if let Some(raw) = raw.filter(|r| *r <= 0xFF_FFFF) {
                matches = quest_rows.iter().filter(|row| row.3 == raw).collect();
            }
        }
        let [row] = matches.as_slice() else {
            return Err(CliError::failed(format!("Quest not found or ambiguous: {quest_id}")));
        };
        let key = row.0.to_lowercase();
        if !selected.contains_key(&key) {
            selected_order.push(key.clone());
        }
        let owner = json!({"form_key": row.0, "editor_id": row.1});
        owners_by_raw.insert(row.4, owner.clone());
        selected.insert(key, owner);
    }

    let quest_raws: HashSet<u32> = owners_by_raw.keys().copied().collect();
    let topics = plugin.lazy_quest_topics(&quest_raws).map_err(esp_error)?;
    let mut rows: Vec<Value> = vec![];
    let mut issues: Vec<Value> = vec![];
    for topic in &topics {
        let owner = &owners_by_raw[&topic.quest_form_id];
        let dial = format!("{:08X}", topic.dial_form_id);
        let info_ids: Vec<Value> = topic.info_form_ids.iter().map(|id| json!(format!("{id:08X}"))).collect();
        let record = plugin.read_authoring_record(topic.dial_form_id, false).map_err(esp_error)?;
        let expected = record
            .as_ref()
            .and_then(|r| r["fields"].as_array())
            .and_then(|fields| fields.iter().find_map(|field| field.get("InfoCount").cloned()));
        if let Some(expected) = expected.as_ref().filter(|e| e.as_u64() != Some(info_ids.len() as u64)) {
            issues.push(json!({"topic": &dial, "expected_infos": expected, "returned_infos": info_ids.len()}));
        }
        rows.push(json!({
            "quest": owner,
            "topic_form_id": dial,
            "topic_editor_id": topic.editor_id.as_deref().map(|eid| eid.trim_end_matches('\0')),
            "info_form_ids": info_ids,
            "expected_info_count": expected.unwrap_or(Value::Null),
        }));
    }
    let sort_key = |row: &Value| {
        (
            row["quest"]["form_key"].as_str().unwrap_or_default().to_lowercase(),
            row["topic_form_id"].as_str().unwrap_or_default().to_string(),
        )
    };
    rows.sort_by_key(sort_key);
    let infos: usize = rows.iter().map(|r| r["info_form_ids"].as_array().map_or(0, Vec::len)).sum();
    let quests: Vec<Value> = selected_order.iter().map(|k| selected[k].clone()).collect();
    emit(
        json!({"data": rows, "meta": {
            "plugin": plugin.name(), "quests": quests, "topics": rows.len(), "infos": infos,
            "complete": issues.is_empty(), "issues": issues}}),
        &ctx,
    )
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CollectAssetsArgs {
    plugin_path: String,
    #[arg(long = "kind")]
    asset_kinds: Vec<String>,
    #[arg(long = "type")]
    record_types: Vec<String>,
    #[arg(long = "form-key")]
    form_keys: Vec<String>,
    #[command(flatten)]
    strings: StringsOpts,
    #[command(flatten)]
    backend: BackendOpt,
    #[arg(long = "full-load")]
    full_load: bool,
    #[arg(long = "asset-root")]
    asset_roots: Vec<String>,
    #[arg(long = "archive")]
    archives: Vec<String>,
    #[arg(long = "fail-on-missing")]
    fail_on_missing: bool,
}

pub fn run_collect_assets(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "collect-assets", CollectAssetsArgs);
    check_backend(&a.backend.backend)?;
    let file = require_plugin_file(&a.plugin_path)?;
    for root in &a.asset_roots {
        check_existing("'--asset-root'", root, false, true)?;
    }
    for archive in &a.archives {
        check_existing("'--archive'", archive, true, false)?;
    }
    let resolve = a.fail_on_missing || !a.asset_roots.is_empty() || !a.archives.is_empty();
    let signatures: Vec<String> =
        a.record_types.iter().filter(|t| !t.trim().is_empty()).map(|t| record_type_sig(t)).collect::<Result<_, _>>()?;
    // A lazy load collects no assets at all, which would pass the resolution check vacuously.
    let lazy = !a.full_load && !resolve;
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), lazy)?;
    let non_empty = |values: &[String]| (!values.is_empty()).then(|| values.to_vec());
    let mut assets = plugin
        .collect_assets(&[], non_empty(&a.asset_kinds), non_empty(&signatures), non_empty(&a.form_keys))
        .map_err(esp_error)?;
    let resolver = resolve.then(|| inspect::Resolver::new(&a.plugin_path, &a.asset_roots, &a.archives)).transpose()?;
    let missing = resolver.as_ref().map(|r| r.mark_missing(&mut assets));
    let mut result = json!({
        "plugin": file_name(&a.plugin_path),
        "asset_kinds": a.asset_kinds,
        "record_types": signatures,
        "form_keys": a.form_keys,
        "count": assets.len(),
        "assets": assets,
    });
    if let (Some(resolver), Some(missing)) = (&resolver, missing) {
        result["missing"] = json!(missing);
        result["resolution"] = resolver.describe();
    }
    emit(result, &ctx)?;
    if a.fail_on_missing && missing.unwrap_or(0) > 0 {
        std::process::exit(1);
    }
    Ok(())
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct SearchArgs {
    plugin_path: String,
    pattern: String,
    #[command(flatten)]
    flags: SearchFlags,
    #[arg(long, allow_hyphen_values = true)]
    limit: Option<String>,
    #[arg(long)]
    detail: bool,
    #[command(flatten)]
    strings: StringsOpts,
    #[command(flatten)]
    backend: BackendOpt,
    #[arg(long = "full-load")]
    full_load: bool,
}

pub fn run_search(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "search", SearchArgs);
    check_backend(&a.backend.backend)?;
    let limit = a.limit.as_deref().map(|t| parse_int("'--limit'", t)).transpose()?;
    let file = require_plugin_file(&a.plugin_path)?;
    let mode = search_mode(a.flags.substring, a.flags.regex)?;
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), !a.full_load)?;
    let hits = run_search_records(
        &plugin,
        &SearchRequest {
            pattern: &a.pattern,
            mode,
            match_full: a.flags.full,
            read_full: a.detail,
            record_type: a.flags.record_type.as_deref(),
            case_sensitive: a.flags.case_sensitive,
            limit: limit.map(|n| n.max(0) as usize),
        },
    )?;
    let show_full = a.detail || a.flags.full;
    let result = json!({
        "plugin": plugin.name(),
        "mode": mode,
        "pattern": a.pattern,
        "count": hits.len(),
        "records": hits.iter().map(|h| Value::Object(format_hit(h, show_full))).collect::<Vec<_>>(),
    });
    emit(result, &ctx)
}

/// The record as `get-record` dumps it; `None` when the record does not exist.
fn dump_record(plugin: &Plugin, form_id: u32, authoring: bool) -> Result<Option<Value>, CliError> {
    if authoring {
        return plugin.read_authoring_record(form_id, true).map_err(esp_error);
    }
    match rt::plugin_handle_export_record_text_native(plugin.handle(), form_id, "json") {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(json_error),
        Err(EspError::Key(_) | EspError::Runtime(_)) => Ok(None),
        Err(other) => Err(esp_error(other)),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct GetRecordArgs {
    plugin_path: String,
    record_id: String,
    #[arg(long)]
    authoring: bool,
    #[command(flatten)]
    strings: StringsOpts,
    #[command(flatten)]
    backend: BackendOpt,
    #[arg(long = "full-load")]
    full_load: bool,
}

pub fn run_get_record(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "get-record", GetRecordArgs);
    check_backend(&a.backend.backend)?;
    let file = require_plugin_file(&a.plugin_path)?;
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), !a.full_load)?;
    let Some(form_id) = resolve_record_id(&plugin, &a.record_id)? else {
        return emit(json!({"error": format!("not a FormID or EditorID: {}", a.record_id)}), &ctx);
    };
    match dump_record(&plugin, form_id, a.authoring)? {
        Some(record) => emit(record, &ctx),
        None => emit(json!({"error": format!("record not found: {}", a.record_id)}), &ctx),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct GetRecordsArgs {
    plugin_path: String,
    #[arg(required = true)]
    record_ids: Vec<String>,
    #[arg(long)]
    authoring: bool,
    #[command(flatten)]
    strings: StringsOpts,
    #[command(flatten)]
    backend: BackendOpt,
    #[arg(long = "full-load")]
    full_load: bool,
}

pub fn run_get_records(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "get-records", GetRecordsArgs);
    check_backend(&a.backend.backend)?;
    let file = require_plugin_file(&a.plugin_path)?;
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), !a.full_load)?;
    let (mut records, mut missing) = (vec![], vec![]);
    for record_id in &a.record_ids {
        let record = match resolve_record_id(&plugin, record_id)? {
            Some(form_id) => dump_record(&plugin, form_id, a.authoring)?,
            None => None,
        };
        match record {
            Some(record) => records.push(record),
            None => missing.push(record_id.clone()),
        }
    }
    emit(
        json!({
            "plugin": plugin.name(),
            "requested": a.record_ids.len(),
            "found": records.len(),
            "records": records,
            "missing": missing,
        }),
        &ctx,
    )
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct DiffArgs {
    plugin_a: String,
    plugin_b: String,
    #[arg(long)]
    detail: bool,
    #[arg(long = "type")]
    record_type: Option<String>,
    #[arg(long)]
    semantic: bool,
    #[arg(long = "record")]
    record_ids: Vec<String>,
    #[arg(long = "field")]
    fields: Vec<String>,
    #[arg(long)]
    exclude: Vec<String>,
    #[arg(long = "normalize-references", overrides_with = "raw_references")]
    normalize_references: bool,
    #[arg(long = "raw-references", overrides_with = "normalize_references")]
    raw_references: bool,
    #[command(flatten)]
    backend: BackendOpt,
}

struct DiffEntry {
    object_id: String,
    signature: String,
    editor_id: Option<String>,
    hash: Option<String>,
    form_id: u32,
}

impl DiffEntry {
    fn view(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("object_id".into(), json!(self.object_id));
        map.insert("signature".into(), json!(self.signature));
        map.insert("editor_id".into(), json!(self.editor_id));
        map
    }
}

fn diff_index(plugin: &Plugin, record_type: Option<&str>) -> Result<BTreeMap<u32, DiffEntry>, CliError> {
    let signatures = record_type.map(|t| vec![t.to_string()]);
    let mut index = BTreeMap::new();
    for form_id in rt::plugin_handle_record_form_ids_native(plugin.handle(), signatures).map_err(esp_error)? {
        let Some(summary) = plugin.record_summary(form_id).map_err(esp_error)? else { continue };
        let object = form_id & 0x00FF_FFFF;
        let hash = rt::plugin_handle_record_payload_hash_native(plugin.handle(), form_id).map_err(esp_error)?;
        index.insert(
            object,
            DiffEntry {
                object_id: format!("{object:06X}"),
                signature: summary.signature,
                editor_id: summary.editor_id,
                hash,
                form_id,
            },
        );
    }
    Ok(index)
}

fn subrecord_delta(a: &Value, b: &Value) -> Value {
    let group = |record: &Value| {
        let mut grouped: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
        for field in record["fields"].as_array().into_iter().flatten() {
            let signature = field.get("signature").and_then(Value::as_str).map(String::from);
            grouped.entry(signature).or_default().push(pyjson::dumps(field.get("value").unwrap_or(&Value::Null), &pyjson::DEFAULT_SORTED));
        }
        grouped
    };
    let (ga, gb) = (group(a), group(b));
    let signatures: BTreeSet<&Option<String>> = ga.keys().chain(gb.keys()).collect();
    let (mut added, mut removed, mut changed) = (vec![], vec![], vec![]);
    for signature in signatures {
        match (ga.get(signature), gb.get(signature)) {
            (None, _) => added.push(json!(signature)),
            (_, None) => removed.push(json!(signature)),
            (Some(av), Some(bv)) => {
                let (mut av, mut bv) = (av.clone(), bv.clone());
                av.sort();
                bv.sort();
                if av != bv {
                    changed.push(json!(signature));
                }
            }
        }
    }
    json!({
        "eid_changed": a.get("eid") != b.get("eid"),
        "subrecords_added": added,
        "subrecords_removed": removed,
        "subrecords_changed": changed,
    })
}

pub fn run_diff(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "diff", DiffArgs);
    check_backend(&a.backend.backend)?;
    let a_file = require_plugin_file(&a.plugin_a)?;
    let b_file = require_plugin_file(&a.plugin_b)?;
    if a.semantic {
        return inspect::semantic_diff(
            &inspect::SemanticDiff {
                a: &a_file,
                b: &b_file,
                record_type: a.record_type.as_deref(),
                record_ids: &a.record_ids,
                fields: &a.fields,
                exclude: &a.exclude,
                normalize: !a.raw_references,
            },
            &ctx,
        );
    }
    if !a.record_ids.is_empty() || !a.fields.is_empty() || !a.exclude.is_empty() {
        return Err(CliError::usage("--record, --field and --exclude require --semantic"));
    }
    let left = load_plugin(&a_file, &ctx, None, None, false)?;
    let right = load_plugin(&b_file, &ctx, None, None, false)?;
    let a_idx = diff_index(&left, a.record_type.as_deref())?;
    let b_idx = diff_index(&right, a.record_type.as_deref())?;
    let added: Vec<&u32> = b_idx.keys().filter(|k| !a_idx.contains_key(k)).collect();
    let removed: Vec<&u32> = a_idx.keys().filter(|k| !b_idx.contains_key(k)).collect();
    let changed: Vec<&u32> = a_idx.keys().filter(|k| b_idx.get(k).is_some_and(|b| b.hash != a_idx[k].hash)).collect();
    let export = |plugin: &Plugin, entry: &DiffEntry| -> Result<Value, CliError> {
        let text = rt::plugin_handle_export_record_text_native(plugin.handle(), entry.form_id, "json").map_err(esp_error)?;
        serde_json::from_str(&text).map_err(json_error)
    };
    let mut changed_records = vec![];
    for key in &changed {
        let mut record = b_idx[key].view();
        if a.detail {
            let delta = subrecord_delta(&export(&left, &a_idx[key])?, &export(&right, &b_idx[key])?);
            record.insert("detail".into(), delta);
        }
        changed_records.push(Value::Object(record));
    }
    emit(
        json!({
            "plugin_a": left.name(),
            "plugin_b": right.name(),
            "counts": {"added": added.len(), "removed": removed.len(), "changed": changed.len()},
            "added": added.iter().map(|k| Value::Object(b_idx[k].view())).collect::<Vec<_>>(),
            "removed": removed.iter().map(|k| Value::Object(a_idx[k].view())).collect::<Vec<_>>(),
            "changed": changed_records,
        }),
        &ctx,
    )
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct HeaderArgs {
    plugin_path: String,
    #[arg(long)]
    author: Option<String>,
    #[arg(long)]
    description: Option<String>,
    #[arg(long = "version", allow_hyphen_values = true)]
    header_version: Option<String>,
    #[arg(long = "next-object-id", allow_hyphen_values = true)]
    next_object_id: Option<String>,
    #[arg(long, overrides_with = "no_esm")]
    esm: bool,
    #[arg(long = "no-esm", overrides_with = "esm")]
    no_esm: bool,
    #[arg(long, overrides_with = "no_esl")]
    esl: bool,
    #[arg(long = "no-esl", overrides_with = "esl")]
    no_esl: bool,
    #[arg(long, overrides_with = "no_medium")]
    medium: bool,
    #[arg(long = "no-medium", overrides_with = "medium")]
    no_medium: bool,
    #[arg(long, overrides_with = "no_update")]
    update: bool,
    #[arg(long = "no-update", overrides_with = "update")]
    no_update: bool,
    #[arg(long, overrides_with = "no_localized")]
    localized: bool,
    #[arg(long = "no-localized", overrides_with = "localized")]
    no_localized: bool,
    #[arg(long = "output")]
    output_path: Option<String>,
    #[command(flatten)]
    backend: BackendOpt,
}

/// The tri-state of a `--x/--no-x` pair; `overrides_with` leaves only the last flag set.
fn toggle(on: bool, off: bool) -> Option<bool> {
    if off {
        Some(false)
    } else if on {
        Some(true)
    } else {
        None
    }
}

fn header_snapshot(plugin: &Plugin) -> Result<Map<String, Value>, CliError> {
    let header = plugin.header().map_err(esp_error)?;
    let flags = header.flags;
    let mut map = Map::new();
    map.insert("author".into(), json!(header.author));
    map.insert("description".into(), json!(header.description));
    map.insert("version".into(), json!(header.version));
    map.insert("next_object_id".into(), json!(format!("{:06X}", header.next_object_id & 0x00FF_FFFF)));
    map.insert(
        "flags".into(),
        json!({
            "esm": flags & header_flags::FLAG_MASTER != 0,
            "esl": flags & header_flags::FLAG_LIGHT != 0,
            "medium": flags & header_flags::FLAG_MEDIUM != 0,
            "update": flags & header_flags::FLAG_UPDATE != 0,
            "localized": flags & header_flags::FLAG_LOCALIZED != 0,
        }),
    );
    map.insert("masters".into(), json!(header.masters.len()));
    Ok(map)
}

type FlagSetter = fn(&Plugin, bool) -> Result<(), EspError>;

pub fn run_header(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "header", HeaderArgs);
    check_backend(&a.backend.backend)?;
    let version = a.header_version.as_deref().map(|t| parse_float("'--version'", t)).transpose()?;
    let file = require_plugin_file(&a.plugin_path)?;
    let flag_edits: [(Option<bool>, FlagSetter); 5] = [
        (toggle(a.esm, a.no_esm), header_flags::set_master),
        (toggle(a.esl, a.no_esl), header_flags::set_light),
        (toggle(a.medium, a.no_medium), header_flags::set_medium),
        (toggle(a.update, a.no_update), header_flags::set_update),
        (toggle(a.localized, a.no_localized), header_flags::set_localized),
    ];
    let editing = a.author.is_some()
        || a.description.is_some()
        || version.is_some()
        || a.next_object_id.is_some()
        || flag_edits.iter().any(|(value, _)| value.is_some());
    let mut plugin = load_plugin(&file, &ctx, None, None, !editing)?;
    if !editing {
        let mut result = Map::new();
        result.insert("plugin".into(), json!(plugin.name()));
        result.extend(header_snapshot(&plugin)?);
        return emit(Value::Object(result), &ctx);
    }
    let set = |field: &str, value: Value| plugin.set_header_field(field, &value).map_err(esp_error);
    if let Some(author) = &a.author {
        set("author", json!(author))?;
    }
    if let Some(description) = &a.description {
        set("description", json!(description))?;
    }
    if let Some(version) = version {
        set("version", json!(version))?;
    }
    if let Some(text) = &a.next_object_id {
        let value = py_int(text, 0)
            .ok_or_else(|| CliError::failed(format!("--next-object-id must be decimal or 0x-hex: {text}")))?;
        set("next_object_id", json!(value as i64))?;
    }
    for (value, setter) in flag_edits {
        if let Some(on) = value {
            setter(&plugin, on).map_err(esp_error)?;
        }
    }
    let out_path = a.output_path.clone().unwrap_or_else(|| a.plugin_path.clone());
    plugin.save(Some(Path::new(&out_path))).map_err(esp_error)?;
    let mut result = Map::new();
    result.insert("plugin".into(), json!(plugin.name()));
    result.extend(header_snapshot(&plugin)?);
    result.insert("output".into(), json!(py_path(&out_path)));
    emit(Value::Object(result), &ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CountArgs {
    plugin_path: String,
    #[arg(long = "match")]
    match_pattern: Option<String>,
    #[command(flatten)]
    flags: SearchFlags,
    #[command(flatten)]
    strings: StringsOpts,
    #[command(flatten)]
    backend: BackendOpt,
    #[arg(long = "full-load")]
    full_load: bool,
}

pub fn run_count(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "count", CountArgs);
    check_backend(&a.backend.backend)?;
    let file = require_plugin_file(&a.plugin_path)?;
    let plugin = load_plugin(&file, &ctx, a.strings.strings_dir.as_deref(), a.strings.language.as_deref(), !a.full_load)?;
    let counts = rt::plugin_handle_record_counts_native(plugin.handle()).map_err(esp_error)?;
    let mut result = Map::new();
    result.insert("plugin".into(), json!(plugin.name()));
    result.insert("record_count".into(), json!(counts.values().sum::<usize>()));
    let signature = a.flags.record_type.as_deref().map(record_type_sig).transpose()?.filter(|s| !s.is_empty());
    if let Some(signature) = signature {
        result.insert("type".into(), json!(signature));
        result.insert("type_count".into(), json!(counts.get(&signature).copied().unwrap_or(0)));
    } else {
        result.insert("signatures".into(), Value::Array(signature_counts(&counts)));
    }
    if let Some(pattern) = &a.match_pattern {
        let hits = run_search_records(
            &plugin,
            &SearchRequest {
                pattern,
                mode: search_mode(a.flags.substring, a.flags.regex)?,
                match_full: a.flags.full,
                read_full: false,
                record_type: a.flags.record_type.as_deref(),
                case_sensitive: a.flags.case_sensitive,
                limit: None,
            },
        )?;
        result.insert("match_pattern".into(), json!(pattern));
        result.insert("match_count".into(), json!(hits.len()));
    }
    emit(Value::Object(result), &ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct MastersListArgs {
    plugin_path: String,
    #[command(flatten)]
    backend: BackendOpt,
}

pub fn run_masters_list(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "masters list", MastersListArgs);
    check_backend(&a.backend.backend)?;
    let file = require_plugin_file(&a.plugin_path)?;
    let plugin = load_plugin(&file, &ctx, None, None, false)?;
    let header = plugin.header().map_err(esp_error)?;
    let used: BTreeSet<usize> = rt::plugin_handle_used_master_indices_native(plugin.handle())
        .map_err(esp_error)?
        .into_iter()
        .map(usize::from)
        .collect();
    let masters: Vec<Value> = header
        .masters
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let size = header.master_sizes.get(index).copied().unwrap_or(0);
            json!({"index": index, "name": name, "size": size, "used": used.contains(&index)})
        })
        .collect();
    emit(json!({"plugin": plugin.name(), "count": header.masters.len(), "masters": masters}), &ctx)
}
