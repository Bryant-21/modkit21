//! `modkit esp` validation and audit subcommands. Orchestration only: validation, hazard scans and the
//! topology audit run in `esp_authoring_core`.

use super::read::{esp_error, leaf_parser, load_plugin, parse_leaf, positive_int, require_plugin_file};
use crate::commands::GroupArgs;
use crate::commands::archive::{check_choice, check_existing};
use crate::commands::ck::env_or_dotenv;
use crate::error::CliError;
use crate::output::{Ctx, output};
use crate::pyjson;
use clap::Parser;
use esp_authoring_core::editor::validate::{Issue, Severity, validate};
use esp_authoring_core::editor::{EditorSession, SessionOptions};
use esp_authoring_core::plugin_api::Plugin;
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::topology_report::{audit_topology_pair, render_topology_report};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

const GAMES: [&str; 6] = ["fo3", "fnv", "fo4", "fo76", "skyrimse", "starfield"];

/// `_resolve_game_data_dir`: `<GAME>_DIR` from the environment, then `.env` in the app root or cwd.
pub(super) fn game_data_dir(game: &str) -> Option<PathBuf> {
    let key = format!("{}_DIR", game.to_uppercase());
    let mut dir = env_or_dotenv(&key);
    if dir.is_empty()
        && let Ok(text) = std::fs::read_to_string(".env")
    {
        let prefix = format!("{key}=");
        dir = text
            .lines()
            .map(str::trim)
            .find_map(|line| line.strip_prefix(&prefix))
            .map(|value| value.trim().trim_matches('"').trim_matches('\'').to_string())
            .unwrap_or_default();
    }
    (!dir.is_empty()).then(|| PathBuf::from(dir).join("Data"))
}

fn master_search_paths(game: &str, plugin_file: &Path) -> Vec<PathBuf> {
    let parent = plugin_file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut paths = vec![parent.to_path_buf()];
    if let Some(data) = game_data_dir(game).filter(|data| !paths.contains(data)) {
        paths.push(data);
    }
    paths
}

/// Warning-level lines for what the session logged.
fn print_session_log(session: &mut EditorSession) {
    for line in session.take_log() {
        if let Some((level @ ("WARNING" | "ERROR"), message)) = line.split_once(": ") {
            eprintln!("{level}:creation_lib.esp.editor.session:{message}");
        }
    }
}

fn open_session(game: &str, plugin_file: &Path, lazy_masters: bool) -> EditorSession {
    EditorSession::new(SessionOptions {
        default_game: game.to_string(),
        auto_scan_conflicts: false,
        master_search_paths: master_search_paths(game, plugin_file),
        lazy_masters,
        game_paths: None,
    })
}

/// Prints the result, then exits 1 when `failed`.
fn finish(result: Value, ctx: &Ctx, failed: bool) -> Result<(), CliError> {
    output(result, ctx, None, false, &[])?;
    if failed {
        std::process::exit(1);
    }
    Ok(())
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct AuditTopologyArgs {
    source_path: String,
    output_path: String,
    #[arg(long = "source-game")]
    source_game: Option<String>,
    #[arg(long = "target-game")]
    target_game: Option<String>,
    #[arg(long = "format")]
    report_format: Option<String>,
}

pub fn run_audit_topology(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "audit-topology", AuditTopologyArgs);
    check_existing("'SOURCE_PATH'", &a.source_path, true, false)?;
    check_existing("'OUTPUT_PATH'", &a.output_path, true, false)?;
    for (hint, value) in [("'--source-game'", &a.source_game), ("'--target-game'", &a.target_game)] {
        if let Some(value) = value {
            check_choice(hint, value, &GAMES)?;
        }
    }
    if let Some(value) = &a.report_format {
        check_choice("'--format'", value, &["json", "pretty", "compact", "markdown"])?;
    }
    let source_game = a.source_game.as_deref().unwrap_or(&ctx.game);
    let target_game = a.target_game.as_deref().unwrap_or(&ctx.game);
    let report = audit_topology_pair(
        Path::new(&a.source_path),
        Path::new(&a.output_path),
        Some(source_game),
        Some(target_game),
    )
    .map_err(esp_error)?;
    let format = a.report_format.as_deref().unwrap_or(&ctx.fmt);
    let rendered = render_topology_report(&report, format).map_err(esp_error)?;
    if rendered.ends_with('\n') {
        print!("{rendered}");
    } else {
        println!("{rendered}");
    }
    Ok(())
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CheckErrorsArgs {
    plugin_path: String,
    #[arg(long = "no-fail")]
    no_fail: bool,
    #[arg(long = "max-errors", allow_hyphen_values = true)]
    max_errors: Option<String>,
    /// A saved xEdit "Check for Errors" log; adds an `xedit_coverage` section naming the classes this validator misses.
    #[arg(long = "xedit-log")]
    xedit_log: Option<String>,
}

/// One message per record is matched exactly, so a duplicate-FormID issue never credits a class.
fn xedit_coverage(log: &str, issues: &[Issue]) -> Value {
    let header = regex::Regex::new(r"\[\w{4}:([0-9A-F]{8})\]").expect("static regex");
    let numbers = regex::Regex::new(r"\[[0-9A-F]{8}\]|\[\d+\]|\d+").expect("static regex");
    let message = |text: &str| text.split_once(" -> ").map_or(text, |(_, m)| m).trim().to_string();
    let mut reported: HashMap<(String, String), usize> = HashMap::new();
    for issue in issues.iter().filter(|i| i.category.as_str() != "duplicate_form_id") {
        if let Some(id) = issue.form_id {
            *reported.entry((format!("{:06X}", id & 0x00FF_FFFF), message(&issue.message))).or_default() += 1;
        }
    }
    // class -> (lines, matched, first sample)
    let mut classes: BTreeMap<String, (usize, usize, String)> = BTreeMap::new();
    let mut record = String::new();
    for line in log.lines() {
        let body = line.split_once(']').map_or("", |(_, b)| b);
        let trimmed = body.trim_start();
        if body.len() - trimmed.len() >= 2 && trimmed.contains(" -> ") {
            let (path, _) = trimmed.split_once(" -> ").unwrap_or((trimmed, ""));
            let head: Vec<&str> = path.split('\\').take(3).map(str::trim).collect();
            let text = message(trimmed);
            let class = format!("{} -> {}", numbers.replace_all(&head.join(" \\ "), "#"), numbers.replace_all(&text, "#"));
            let entry = classes.entry(class).or_insert_with(|| (0, 0, format!("{record}: {trimmed}")));
            entry.0 += 1;
            if let Some(left) = reported.get_mut(&(record.clone(), text)).filter(|n| **n > 0) {
                *left -= 1;
                entry.1 += 1;
            }
        // A name holding a line break puts the record's `[SIG:ID]` on its own line, with no timestamp.
        } else if let Some(id) = header.captures(line).and_then(|c| c[1].get(2..).map(str::to_string)) {
            record = id;
        }
    }
    let (lines, matched) = classes.values().fold((0, 0), |(l, m), c| (l + c.0, m + c.1));
    let mut uncovered: Vec<_> = classes.iter().filter(|(_, c)| c.1 < c.0).collect();
    uncovered.sort_by_key(|(_, c)| std::cmp::Reverse(c.0 - c.1));
    json!({
        "xedit_lines": lines,
        "matched": matched,
        "uncovered": uncovered.iter().map(|(class, c)| json!({"class": class, "total": c.0, "matched": c.1, "sample": c.2})).collect::<Vec<_>>(),
    })
}

fn validation_issue(issue: &Issue) -> Value {
    json!({
        "severity": issue.severity.as_str(),
        "category": issue.category.as_str(),
        "plugin": issue.plugin_name,
        "form_id": issue.form_id,
        "form_id_hex": issue.form_id.map(|id| format!("{id:08X}")),
        "message": issue.message,
        "signature": issue.signature,
        "path": issue.path,
    })
}

/// `_select_output_issues`: the first `max_errors` errors, plus how many errors and warnings were left out.
fn select_output_issues(issues: &[Issue], max_errors: Option<usize>) -> (Vec<&Issue>, usize, usize) {
    let Some(max) = max_errors else { return (issues.iter().collect(), 0, 0) };
    let (mut kept, mut errors, mut warnings) = (vec![], 0, 0);
    for issue in issues {
        match issue.severity {
            Severity::Warning => warnings += 1,
            Severity::Error => {
                errors += 1;
                if errors <= max {
                    kept.push(issue);
                }
            }
            Severity::Info => {}
        }
    }
    (kept, errors.saturating_sub(max), warnings)
}

pub fn run_check_errors(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "check-errors", CheckErrorsArgs);
    let max_errors = positive_int("'--max-errors'", a.max_errors.as_deref())?;
    let file = require_plugin_file(&a.plugin_path)?;
    let xedit_log = a.xedit_log.as_deref().map(|path| {
        check_existing("'--xedit-log'", path, true, false)?;
        Ok::<_, CliError>(String::from_utf8_lossy(&std::fs::read(path).map_err(CliError::io)?).into_owned())
    }).transpose()?;
    let mut session = open_session(&ctx.game, &file, true);
    let loaded = session.load(&file, Some(&ctx.game), None).map_err(esp_error)?;
    let (handle, plugin_name, game) = (loaded.handle, loaded.plugin_name.clone(), loaded.game.clone());
    print_session_log(&mut session);
    let report = validate(&session, Some(handle)).map_err(esp_error)?;
    let count = |severity| report.issues.iter().filter(|i| i.severity == severity).count();
    let (output_issues, omitted_errors, omitted_warnings) = select_output_issues(&report.issues, max_errors);
    let mut result = Map::new();
    result.insert("plugin".into(), json!(plugin_name));
    result.insert("game".into(), json!(game));
    result.insert("issue_count".into(), json!(report.len()));
    result.insert("error_count".into(), json!(count(Severity::Error)));
    result.insert("warning_count".into(), json!(count(Severity::Warning)));
    result.insert("issues".into(), Value::Array(output_issues.iter().map(|i| validation_issue(i)).collect()));
    if let Some(log) = &xedit_log {
        result.insert("xedit_coverage".into(), xedit_coverage(log, &report.issues));
    }
    if let Some(max) = max_errors {
        result.insert("max_errors".into(), json!(max));
        result.insert("displayed_issue_count".into(), json!(output_issues.len()));
        result.insert("omitted_error_count".into(), json!(omitted_errors));
        result.insert("omitted_warning_count".into(), json!(omitted_warnings));
    }
    finish(Value::Object(result), &ctx, !report.is_empty() && !a.no_fail)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CheckRuntimeHazardsArgs {
    plugin_path: String,
    #[arg(long = "no-fail")]
    no_fail: bool,
    #[arg(long = "max-hazards", allow_hyphen_values = true)]
    max_hazards: Option<String>,
    #[arg(long, default_value = "fo76-to-fo4")]
    profile: String,
}

pub fn run_check_runtime_hazards(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "check-runtime-hazards", CheckRuntimeHazardsArgs);
    let max_hazards = positive_int("'--max-hazards'", a.max_hazards.as_deref())?;
    check_choice("'--profile'", &a.profile, &["fo76-to-fo4", "fo4-target-shape"])?;
    let file = require_plugin_file(&a.plugin_path)?;
    let mut session = open_session(&ctx.game, &file, false);
    let handle = session.load(&file, Some(&ctx.game), None).map_err(esp_error)?.handle;
    print_session_log(&mut session);
    let report = session.scan_runtime_hazards(Some(handle), &a.profile).map_err(esp_error)?;
    finish(report.to_json(max_hazards), &ctx, !report.is_empty() && !a.no_fail)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct AuditFnvQuestsArgs {
    #[arg(required = true)]
    plugin_paths: Vec<String>,
    #[arg(long = "report")]
    report_path: Option<String>,
    #[arg(long = "max-closure-records", default_value = "100000", allow_hyphen_values = true)]
    max_closure_records: String,
}

const STORY_MANAGER_SIGNATURES: [&str; 3] = ["SMBN", "SMEN", "SMQN"];
const EVENT_PRODUCER_SIGNATURES: [&str; 8] = ["ACHR", "ACRE", "ACTI", "CONT", "DOOR", "PACK", "REFR", "TERM"];

#[derive(Clone)]
struct QuestRecord {
    form_key: String,
    editor_id: Option<String>,
    signature: String,
}

impl QuestRecord {
    fn to_json(&self) -> Value {
        json!({"form_key": self.form_key, "editor_id": self.editor_id, "signature": self.signature})
    }
}

/// `NativeFnvQuestReader`.
struct QuestReader {
    plugin: Plugin,
    rows: Vec<(String, Option<String>, String, u32)>,
    rows_by_key: HashMap<String, usize>,
    dialogue_infos: HashMap<String, Vec<String>>,
}

fn error_text(error: impl std::fmt::Display) -> CliError {
    CliError::failed(error.to_string())
}

fn sort_casefold(values: &mut [String]) {
    values.sort_by_key(|v| v.to_lowercase());
}

impl QuestReader {
    fn new(plugin: Plugin) -> Result<Self, CliError> {
        let mut rows: Vec<(String, Option<String>, String, u32)> = vec![];
        let mut rows_by_key: HashMap<String, usize> = HashMap::new();
        for (form_key, editor_id, signature, _object_id, raw) in plugin.record_index_rows(None, None).map_err(esp_error)? {
            let row = (form_key.clone(), Some(editor_id).filter(|e| !e.is_empty()), signature.to_uppercase(), raw);
            match rows_by_key.get(&form_key.to_lowercase()) {
                Some(&slot) => rows[slot] = row,
                None => {
                    rows_by_key.insert(form_key.to_lowercase(), rows.len());
                    rows.push(row);
                }
            }
        }
        let form_keys_by_raw: HashMap<u32, &String> = rows.iter().map(|row| (row.3, &row.0)).collect();
        let canonical = |raw: u32| {
            form_keys_by_raw
                .get(&raw)
                .map_or_else(|| format!("{}:{:06X}", plugin.name(), raw & 0x00FF_FFFF), |key| (*key).clone())
        };
        let text = rt::plugin_handle_extract_dialogue_text_native(plugin.handle(), "json").map_err(esp_error)?;
        let topics: Vec<Value> = serde_json::from_str(&text).map_err(error_text)?;
        let hex = |value: &Value| u32::from_str_radix(value.as_str().unwrap_or_default(), 16).unwrap_or_default();
        let mut dialogue_infos = HashMap::new();
        for topic in &topics {
            let dialogue_key = canonical(hex(&topic["dial_form_id"]));
            let mut info_keys: Vec<String> = topic["infos"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|info| canonical(hex(&info["form_id"])))
                .collect();
            sort_casefold(&mut info_keys);
            dialogue_infos.insert(dialogue_key.to_lowercase(), info_keys);
        }
        Ok(Self { plugin, rows, rows_by_key, dialogue_infos })
    }

    fn records(&self, signatures: Option<&[&str]>) -> Vec<QuestRecord> {
        self.rows
            .iter()
            .filter(|row| signatures.is_none_or(|wanted| wanted.contains(&row.2.as_str())))
            .map(|row| QuestRecord { form_key: row.0.clone(), editor_id: row.1.clone(), signature: row.2.clone() })
            .collect()
    }

    fn references(&self, form_key: &str) -> Result<Vec<String>, CliError> {
        self.plugin.referenced_form_keys(form_key).map_err(esp_error)
    }

    fn referencing(&self, form_key: &str) -> Result<Vec<String>, CliError> {
        self.plugin.referencing_form_keys(form_key).map_err(esp_error)
    }

    fn start_game_enabled(&self, form_key: &str) -> Result<bool, CliError> {
        let Some(&slot) = self.rows_by_key.get(&form_key.to_lowercase()) else { return Ok(false) };
        let subrecords = rt::plugin_handle_record_subrecords_native(self.plugin.handle(), self.rows[slot].3)
            .map_err(esp_error)?
            .unwrap_or_default();
        Ok(subrecords
            .iter()
            .find(|(signature, data, _)| signature.eq_ignore_ascii_case("DATA") && !data.is_empty())
            .is_some_and(|(_, data, _)| data[0] & 1 != 0))
    }

    fn dialogue_info_form_keys(&self, dialogue_form_key: &str) -> &[String] {
        self.dialogue_infos.get(&dialogue_form_key.to_lowercase()).map_or(&[], Vec::as_slice)
    }
}

type RecordIndex = HashMap<String, QuestRecord>;

/// Unique by case-folded key, first position and last value kept (a Python dict).
fn unique_casefold(records: impl IntoIterator<Item = QuestRecord>) -> Vec<QuestRecord> {
    let mut order: Vec<QuestRecord> = vec![];
    let mut slots: HashMap<String, usize> = HashMap::new();
    for record in records {
        match slots.get(&record.form_key.to_lowercase()) {
            Some(&slot) => order[slot] = record,
            None => {
                slots.insert(record.form_key.to_lowercase(), order.len());
                order.push(record);
            }
        }
    }
    order
}

fn resolve_records<'a>(form_keys: impl IntoIterator<Item = &'a String>, index: &RecordIndex) -> Vec<QuestRecord> {
    let mut records: Vec<QuestRecord> = vec![];
    let mut slots: HashMap<String, usize> = HashMap::new();
    for form_key in form_keys {
        let key = form_key.to_lowercase();
        if let Some(record) = index.get(&key) {
            match slots.get(&key) {
                Some(&slot) => records[slot] = record.clone(),
                None => {
                    slots.insert(key, records.len());
                    records.push(record.clone());
                }
            }
        }
    }
    records.sort_by_key(|r| r.form_key.to_lowercase());
    records
}

fn all_of(
    readers: &[QuestReader],
    form_key: &str,
    fetch: fn(&QuestReader, &str) -> Result<Vec<String>, CliError>,
) -> Result<Vec<String>, CliError> {
    let mut unique: HashMap<String, String> = HashMap::new();
    for reader in readers {
        for reference in fetch(reader, form_key)? {
            unique.insert(reference.to_lowercase(), reference);
        }
    }
    let mut values: Vec<String> = unique.into_values().collect();
    sort_casefold(&mut values);
    Ok(values)
}

fn startup_mechanisms(start_game_enabled: bool, producers: &[QuestRecord]) -> Vec<&'static str> {
    let has = |signatures: &[&str]| producers.iter().any(|p| signatures.contains(&p.signature.as_str()));
    let mut mechanisms = vec![];
    if start_game_enabled {
        mechanisms.push("start_game_enabled");
    }
    if has(&["SCPT"]) {
        mechanisms.push("legacy_script_callsite");
    }
    if has(&["DIAL", "INFO"]) {
        mechanisms.push("dialogue_result_script");
    }
    if has(&EVENT_PRODUCER_SIGNATURES) {
        mechanisms.push("object_or_actor_event");
    }
    if mechanisms.is_empty() {
        mechanisms.push("unresolved");
    }
    mechanisms
}

fn target_startup_strategy(start_game_enabled: bool, producers: &[QuestRecord]) -> (&'static str, &'static str) {
    let has = |signatures: &[&str]| producers.iter().any(|p| signatures.contains(&p.signature.as_str()));
    if start_game_enabled {
        ("preserve_quest_autostart", "not_required")
    } else if has(&["SCPT"]) {
        ("translate_direct_papyrus_callsite", "not_required")
    } else if has(&["DIAL", "INFO"]) {
        ("translate_dialogue_fragment", "not_required")
    } else if has(&EVENT_PRODUCER_SIGNATURES) {
        ("translate_event_producer", "candidate_blocked_pending_event_proof")
    } else {
        ("manual_startup_reconstruction_required", "blocked_no_source_event_proof")
    }
}

fn records_json(records: &[QuestRecord]) -> Value {
    Value::Array(records.iter().map(QuestRecord::to_json).collect())
}

fn plan_quest(quest: &QuestRecord, readers: &[QuestReader], index: &RecordIndex) -> Result<Value, CliError> {
    let mut start_game_enabled = false;
    for reader in readers {
        start_game_enabled |= reader.start_game_enabled(&quest.form_key)?;
    }
    let direct_dependencies =
        resolve_records(&all_of(readers, &quest.form_key, QuestReader::references)?, index);
    let inbound_producers = resolve_records(&all_of(readers, &quest.form_key, QuestReader::referencing)?, index);
    let mut topic_keys = vec![];
    for reader in readers {
        for form_key in reader.referencing(&quest.form_key)? {
            if index.get(&form_key.to_lowercase()).is_some_and(|r| r.signature == "DIAL") {
                topic_keys.push(form_key);
            }
        }
    }
    let topics = resolve_records(&topic_keys, index);
    let info_keys: Vec<String> = topics
        .iter()
        .flat_map(|topic| readers.iter().flat_map(|reader| reader.dialogue_info_form_keys(&topic.form_key).to_vec()))
        .collect();
    let infos = resolve_records(&info_keys, index);
    let (target, story) = target_startup_strategy(start_game_enabled, &inbound_producers);
    Ok(json!({
        "quest": quest.to_json(),
        "start_game_enabled": start_game_enabled,
        "startup_mechanisms": startup_mechanisms(start_game_enabled, &inbound_producers),
        "target_startup_strategy": target,
        "story_manager_strategy": story,
        "direct_dependencies": records_json(&direct_dependencies),
        "inbound_producers": records_json(&inbound_producers),
        "dialogue_topics": records_json(&topics),
        "dialogue_infos": records_json(&infos),
    }))
}

struct Closure {
    records: Vec<QuestRecord>,
    unresolved: Vec<String>,
    truncated: bool,
}

fn dependency_closure(
    roots: &[String],
    readers: &[QuestReader],
    index: &RecordIndex,
    max_records: usize,
) -> Result<Closure, CliError> {
    let mut sorted_roots = roots.to_vec();
    sort_casefold(&mut sorted_roots);
    let mut pending: VecDeque<String> = sorted_roots.into();
    let mut visited: HashSet<String> = HashSet::new();
    let mut unresolved: HashMap<String, String> = HashMap::new();
    let mut records: HashMap<String, QuestRecord> = HashMap::new();
    let mut truncated = false;
    while let Some(form_key) = pending.pop_front() {
        let normalized = form_key.to_lowercase();
        if visited.contains(&normalized) {
            continue;
        }
        if visited.len() >= max_records {
            truncated = true;
            break;
        }
        visited.insert(normalized.clone());
        let Some(record) = index.get(&normalized) else {
            unresolved.insert(normalized, form_key);
            continue;
        };
        records.insert(normalized, record.clone());
        let mut neighbors: HashSet<String> = all_of(readers, &record.form_key, QuestReader::references)?.into_iter().collect();
        if record.signature == "QUST" {
            neighbors.extend(all_of(readers, &record.form_key, QuestReader::referencing)?);
        }
        if record.signature == "DIAL" {
            for reader in readers {
                neighbors.extend(reader.dialogue_info_form_keys(&record.form_key).iter().cloned());
            }
        }
        let mut neighbors: Vec<String> = neighbors.into_iter().collect();
        sort_casefold(&mut neighbors);
        pending.extend(neighbors);
    }
    let mut records: Vec<QuestRecord> = records.into_values().collect();
    records.sort_by_key(|r| r.form_key.to_lowercase());
    let mut unresolved: Vec<String> = unresolved.into_values().collect();
    sort_casefold(&mut unresolved);
    Ok(Closure { records, unresolved, truncated })
}

fn audit_readers(readers: &[QuestReader], max_closure_records: usize) -> Result<Value, CliError> {
    let mut index: RecordIndex = HashMap::new();
    for reader in readers {
        for record in reader.records(None) {
            index.insert(record.form_key.to_lowercase(), record);
        }
    }
    let by_signatures =
        |signatures: &[&str]| unique_casefold(readers.iter().flat_map(|reader| reader.records(Some(signatures))));
    let mut quests = by_signatures(&["QUST"]);
    quests.sort_by_key(|r| r.form_key.to_lowercase());
    let story = by_signatures(&STORY_MANAGER_SIGNATURES);
    let mut story_counts = Map::new();
    for signature in STORY_MANAGER_SIGNATURES {
        story_counts.insert(signature.into(), json!(story.iter().filter(|r| r.signature == signature).count()));
    }
    let plans: Vec<Value> = quests.iter().map(|q| plan_quest(q, readers, &index)).collect::<Result<_, _>>()?;
    let roots: Vec<String> = quests.iter().map(|q| q.form_key.clone()).collect();
    let closure = dependency_closure(&roots, readers, &index, max_closure_records)?;
    let mut signature_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for record in &closure.records {
        *signature_counts.entry(record.signature.as_str()).or_default() += 1;
    }
    Ok(json!({
        "schema_version": 1,
        "integration_state": "inventory_only_not_wired_to_mvp",
        "source_plugins": readers.iter().map(|r| r.plugin.name()).collect::<Vec<_>>(),
        "source_story_manager_counts": story_counts,
        "quests": plans,
        "dependency_closure": records_json(&closure.records),
        "dependency_signature_counts": signature_counts,
        "unresolved_form_keys": closure.unresolved,
        "closure_truncated": closure.truncated,
    }))
}

pub fn run_audit_fnv_quests(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let (a, ctx) = leaf_parser!(args, ctx, "audit-fnv-quests", AuditFnvQuestsArgs);
    for path in &a.plugin_paths {
        check_existing("'PLUGIN_PATHS...'", path, true, false)?;
    }
    let max_closure =
        positive_int("'--max-closure-records'", Some(&a.max_closure_records))?.unwrap_or(100_000);
    let fnv = Ctx { game: "fnv".into(), ..ctx.clone() };
    let readers: Vec<QuestReader> = a
        .plugin_paths
        .iter()
        .map(|path| load_plugin(Path::new(path), &fnv, None, None, false).and_then(QuestReader::new))
        .collect::<Result<_, _>>()?;
    let payload = audit_readers(&readers, max_closure)?;
    if let Some(report_path) = &a.report_path {
        let path = Path::new(report_path);
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(CliError::io)?;
        }
        let style = pyjson::Style { indent: Some(2), item_sep: ",", key_sep: ": ", sort_keys: true };
        std::fs::write(path, format!("{}\n", pyjson::dumps(&payload, &style))).map_err(CliError::io)?;
    }
    output(payload, &ctx, None, false, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use esp_authoring_core::editor::validate::IssueCategory;

    fn issue(form_id: u32, category: IssueCategory, message: &str) -> Issue {
        Issue {
            severity: Severity::Error,
            category,
            plugin_handle: 1,
            plugin_name: "p.esm".into(),
            message: message.into(),
            form_id: Some(form_id),
            path: None,
            signature: None,
        }
    }

    #[test]
    fn xedit_coverage_needs_the_same_message_on_the_same_record() {
        let log = "[00:00] Checking for Errors in [08] p.esm\n\
                   [00:00] Foo [MISC:08001234]\n\
                   [00:00]     MISC \\ YNAM - Sound -> Found a CELL reference, expected: SNDR\n\
                   [00:00] Bar \"Name\n\" [INFO:08005678] (in [DIAL:08000001])\n\
                   [00:00]     INFO \\ DNAM - Shared -> Found a STAT reference, expected: INFO\n";
        let issues = [
            issue(0x0800_1234, IssueCategory::FieldError, "MISC \\ YNAM - Sound -> Found a CELL reference, expected: SNDR"),
            // A duplicate-FormID issue naming the record must not credit its xEdit line.
            issue(0x0800_5678, IssueCategory::DuplicateFormId, "Duplicate FormID 08005678; Found a STAT reference, expected: INFO"),
        ];
        let coverage = xedit_coverage(log, &issues);
        assert_eq!(coverage["xedit_lines"], 2);
        assert_eq!(coverage["matched"], 1);
        assert_eq!(coverage["uncovered"][0]["class"], "INFO \\ DNAM - Shared -> Found a STAT reference, expected: INFO");
    }
}
