//! `modkit save cosave list|strip`: F4SE co-save (`.f4se`) inspection and per-plugin removal.
//!
//! Layout from F4SE's `f4se/Serialization.cpp` (all little-endian u32):
//! header `F4SE`, formatVersion, f4seVersion, runtimeVersion, numPlugins; then per plugin
//! uid, numChunks, length (bytes that follow, chunk headers included); then per chunk
//! type, version, length, data. F4SE's loader walks plugins while 12 bytes remain and jumps to
//! `start + length` after each plugin's callback, so `numPlugins` is informational.

use super::GroupArgs;
use super::havok::{missing_command, parse_group, require_file};
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use std::path::PathBuf;

const SIGNATURE: &[u8; 4] = b"F4SE";
const HEADER_LEN: usize = 20;
const BLOCK_HEADER_LEN: usize = 12;
const LARGE_PLUGIN_BYTES: u64 = 8 << 20;
const MANY_RECORDS: u32 = 100_000;

// UIDs our own DLLs pass to SetUniqueID (four-character constants, first letter in the high byte).
const KNOWN: &[(u32, &str)] = &[
    (u32::from_be_bytes(*b"FFWK"), "FusionFramework"),
    (u32::from_be_bytes(*b"FHUD"), "FusionHUD"),
    (u32::from_be_bytes(*b"FOMC"), "FusionMap"),
    (u32::from_be_bytes(*b"FPAP"), "FusionPapyrus"),
    (u32::from_be_bytes(*b"F4FS"), "F4FS"),
    (0x4C41_4654, "B21_TalesFromAppalachia"),
    (u32::from_be_bytes(*b"BCHL"), "B21_Challenges"),
    (u32::from_be_bytes(*b"BFSP"), "B21_FoodSpoilage"),
    (u32::from_be_bytes(*b"B21I"), "B21_ImperialCity"),
    (u32::from_be_bytes(*b"B21K"), "B21_KarmaReputation"),
    (u32::from_be_bytes(*b"BLGD"), "B21_Legendary"),
    (u32::from_be_bytes(*b"B21L"), "B21_LegendsOfTheWasteland"),
    (u32::from_be_bytes(*b"B21N"), "B21_NorthernFables"),
    (u32::from_be_bytes(*b"BRSP"), "B21_Respawn"),
    (0x4131_3242, "B21_Robots"),
    (u32::from_be_bytes(*b"B21B"), "B21_TheBank"),
    (u32::from_be_bytes(*b"BTTS"), "B21_ToTheStars"),
    (u32::from_be_bytes(*b"BVEH"), "B21_Vehicles"),
];

#[derive(Parser, Debug)]
#[command(name = "save", disable_help_flag = true, disable_help_subcommand = true)]
struct SaveCli {
    #[command(subcommand)]
    command: Option<SaveCommand>,
}

#[derive(Subcommand, Debug)]
enum SaveCommand {
    Cosave(CosaveCli),
}

#[derive(Args, Debug)]
struct CosaveCli {
    #[command(subcommand)]
    command: Option<CosaveCommand>,
}

#[derive(Subcommand, Debug)]
enum CosaveCommand {
    List {
        cosave: PathBuf,
    },
    Strip {
        cosave: PathBuf,
        /// UID of the plugin to remove: hex (0x46465746), its four letters (FFWK) or a known name. Repeatable.
        #[arg(long, required = true)]
        plugin: Vec<String>,
        /// Co-save to write; never the input.
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <SaveCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<SaveCli>("save", args)? else { return Ok(()) };
    let Some(SaveCommand::Cosave(cosave)) = cli.command else { return Err(missing_command(&["save"], args)) };
    match cosave.command {
        None => Err(missing_command(&["save", "cosave"], args)),
        Some(CosaveCommand::List { cosave }) => {
            require_file("'COSAVE'", &cosave)?;
            let bytes = std::fs::read(&cosave).map_err(|e| CliError::failed(e.to_string()))?;
            output(list(&parse(&bytes)?), ctx, Some("plugins"), false, &[cosave])
        }
        Some(CosaveCommand::Strip { cosave, plugin, output: out }) => {
            require_file("'COSAVE'", &cosave)?;
            if same_file(&cosave, &out) {
                return Err(CliError::usage("--output must not be the input co-save"));
            }
            let bytes = std::fs::read(&cosave).map_err(|e| CliError::failed(e.to_string()))?;
            let parsed = parse(&bytes)?;
            let uids = plugin.iter().map(|p| match_uid(p, &parsed)).collect::<Result<Vec<_>, _>>()?;
            let stripped = strip(&bytes, &parsed, &uids);
            std::fs::write(&out, &stripped).map_err(|e| CliError::failed(e.to_string()))?;
            let removed: Vec<Value> = parsed.plugins.iter().filter(|p| uids.contains(&p.uid)).map(plugin_json).collect();
            let data = json!({"input": cosave, "output": out, "bytes": stripped.len(), "removed": removed});
            output(data, ctx, Some("removed"), false, &[cosave])
        }
    }
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[derive(Debug)]
struct Cosave {
    format_version: u32,
    f4se_version: u32,
    runtime_version: u32,
    declared_plugins: u32,
    plugins: Vec<Plugin>,
    trailing: usize,
}

#[derive(Debug)]
struct Plugin {
    uid: u32,
    offset: usize,
    declared_records: u32,
    /// Bytes after the plugin header, as the header says.
    length: u32,
    records: Vec<Record>,
    /// End of this plugin's bytes in the file (clamped to the file).
    end: usize,
    issues: Vec<String>,
}

#[derive(Debug)]
struct Record {
    tag: u32,
    version: u32,
    length: u32,
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn parse(bytes: &[u8]) -> Result<Cosave, CliError> {
    if bytes.len() < HEADER_LEN || &bytes[..4] != SIGNATURE {
        return Err(CliError::failed("not an F4SE co-save (no F4SE header)"));
    }
    let mut cosave = Cosave {
        format_version: u32_at(bytes, 4),
        f4se_version: u32_at(bytes, 8),
        runtime_version: u32_at(bytes, 12),
        declared_plugins: u32_at(bytes, 16),
        plugins: Vec::new(),
        trailing: 0,
    };
    let mut at = HEADER_LEN;
    while bytes.len() - at >= BLOCK_HEADER_LEN {
        let (uid, declared_records, length) = (u32_at(bytes, at), u32_at(bytes, at + 4), u32_at(bytes, at + 8));
        let data_start = at + BLOCK_HEADER_LEN;
        let declared_end = data_start as u64 + u64::from(length);
        let end = declared_end.min(bytes.len() as u64) as usize;
        let mut plugin = Plugin { uid, offset: at, declared_records, length, records: Vec::new(), end, issues: Vec::new() };
        if declared_end > bytes.len() as u64 {
            plugin.issues.push(format!("truncated: needs {length} bytes, file has {}", end - data_start));
        }
        let mut cursor = data_start;
        for _ in 0..declared_records {
            if end - cursor < BLOCK_HEADER_LEN {
                plugin.issues.push(format!("{} of {declared_records} record headers fit", plugin.records.len()));
                break;
            }
            let record = Record { tag: u32_at(bytes, cursor), version: u32_at(bytes, cursor + 4), length: u32_at(bytes, cursor + 8) };
            cursor += BLOCK_HEADER_LEN;
            if (end - cursor) < record.length as usize {
                plugin.issues.push(format!("record {} overruns the plugin's data", tag_text(record.tag)));
                plugin.records.push(record);
                cursor = end;
                break;
            }
            cursor += record.length as usize;
            plugin.records.push(record);
        }
        if cursor != end && plugin.issues.is_empty() {
            plugin.issues.push(format!("{} bytes after the last record", end - cursor));
        }
        if u64::from(length) > LARGE_PLUGIN_BYTES {
            plugin.issues.push(format!("large: {} MiB", length >> 20));
        }
        if declared_records > MANY_RECORDS {
            plugin.issues.push(format!("{declared_records} records"));
        }
        at = end;
        cosave.plugins.push(plugin);
    }
    cosave.trailing = bytes.len() - at;
    for i in 0..cosave.plugins.len() {
        let uid = cosave.plugins[i].uid;
        if cosave.plugins[..i].iter().any(|p| p.uid == uid) {
            cosave.plugins[i].issues.push("duplicate UID: its plugin's load callback runs again".into());
        }
    }
    Ok(cosave)
}

fn tag_text(value: u32) -> String {
    let bytes = value.to_be_bytes();
    if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        String::new()
    }
}

fn known_name(uid: u32) -> Option<&'static str> {
    KNOWN.iter().find(|(id, _)| *id == uid).map(|(_, name)| *name)
}

fn plugin_json(plugin: &Plugin) -> Value {
    json!({
        "uid": format!("0x{:08X}", plugin.uid),
        "tag": tag_text(plugin.uid),
        "name": known_name(plugin.uid),
        "offset": plugin.offset,
        "records": plugin.declared_records,
        "bytes": plugin.length,
        "record_tags": plugin.records.iter().map(|r| format!("{}/v{} {}", tag_text(r.tag), r.version, r.length)).collect::<Vec<_>>(),
        "issues": plugin.issues,
    })
}

fn list(cosave: &Cosave) -> Value {
    let mut issues = Vec::new();
    if cosave.declared_plugins as usize != cosave.plugins.len() {
        issues.push(format!("header says {} plugins, file holds {}", cosave.declared_plugins, cosave.plugins.len()));
    }
    if cosave.trailing > 0 {
        issues.push(format!("{} stray bytes at the end", cosave.trailing));
    }
    let flagged = cosave.plugins.iter().filter(|p| !p.issues.is_empty()).count();
    json!({
        "summary": {
            "format_version": cosave.format_version,
            "f4se_version": format!("0x{:08X}", cosave.f4se_version),
            "runtime_version": format!("0x{:08X}", cosave.runtime_version),
            "plugins": cosave.plugins.len(),
            "flagged": flagged,
            "issues": issues,
        },
        "plugins": cosave.plugins.iter().map(plugin_json).collect::<Vec<_>>(),
    })
}

fn match_uid(wanted: &str, cosave: &Cosave) -> Result<u32, CliError> {
    let trimmed = wanted.trim();
    let hex = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"));
    let candidates: Vec<u32> = cosave
        .plugins
        .iter()
        .map(|p| p.uid)
        .filter(|&uid| {
            hex.and_then(|h| u32::from_str_radix(h, 16).ok()) == Some(uid)
                || (hex.is_none() && trimmed.len() == 8 && u32::from_str_radix(trimmed, 16).ok() == Some(uid))
                || tag_text(uid) == trimmed
                || known_name(uid).is_some_and(|n| n.eq_ignore_ascii_case(trimmed))
        })
        .collect();
    candidates.first().copied().ok_or_else(|| CliError::failed(format!("no plugin '{wanted}' in this co-save (see modkit save cosave list)")))
}

/// The input with every plugin block whose UID is in `uids` cut out; other bytes are copied as they are.
fn strip(bytes: &[u8], cosave: &Cosave, uids: &[u32]) -> Vec<u8> {
    let kept: Vec<&Plugin> = cosave.plugins.iter().filter(|p| !uids.contains(&p.uid)).collect();
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[..16]);
    let removed = (cosave.plugins.len() - kept.len()) as u32;
    out.extend_from_slice(&cosave.declared_plugins.saturating_sub(removed).to_le_bytes());
    for plugin in kept {
        out.extend_from_slice(&bytes[plugin.offset..plugin.end]);
    }
    out.extend_from_slice(&bytes[bytes.len() - cosave.trailing..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(out: &mut Vec<u8>, a: u32, b: u32, c: u32) {
        for v in [a, b, c] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn plugin(out: &mut Vec<u8>, uid: u32, records: &[(u32, &[u8])]) {
        let length: usize = records.iter().map(|(_, d)| BLOCK_HEADER_LEN + d.len()).sum();
        block(out, uid, records.len() as u32, length as u32);
        for (tag, data) in records {
            block(out, *tag, 1, data.len() as u32);
            out.extend_from_slice(data);
        }
    }

    fn synthetic() -> Vec<u8> {
        let mut out = b"F4SE".to_vec();
        out.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0x0D, 0, 0xF0, 0, 0x0B, 1, 3, 0, 0, 0]);
        plugin(&mut out, u32::from_be_bytes(*b"FFWK"), &[(u32::from_be_bytes(*b"VEND"), b"abcdefgh")]);
        plugin(&mut out, u32::from_be_bytes(*b"HANG"), &[(1, &[0xFF; 4]), (2, b"xy")]);
        plugin(&mut out, u32::from_be_bytes(*b"FHUD"), &[]);
        out
    }

    #[test]
    fn round_trip_lists_and_strips_one_plugin() {
        let bytes = synthetic();
        let cosave = parse(&bytes).unwrap();
        let listed = list(&cosave);
        assert_eq!(listed["summary"]["plugins"], 3);
        assert_eq!(listed["summary"]["flagged"], 0);
        assert_eq!(listed["plugins"][0]["name"], "FusionFramework");
        assert_eq!(listed["plugins"][1]["records"], 2);
        assert_eq!(listed["plugins"][1]["bytes"], 2 * 12 + 4 + 2);

        assert_eq!(strip(&bytes, &cosave, &[]), bytes);
        let uid = match_uid("HANG", &cosave).unwrap();
        let stripped = strip(&bytes, &cosave, &[uid]);
        let again = parse(&stripped).unwrap();
        assert_eq!(again.declared_plugins, 2);
        assert_eq!(again.plugins.iter().map(|p| tag_text(p.uid)).collect::<Vec<_>>(), ["FFWK", "FHUD"]);
        assert_eq!(stripped.len(), bytes.len() - (12 + 2 * 12 + 4 + 2));
        assert_eq!(match_uid("0x4646574B", &again).unwrap(), match_uid("fusionframework", &again).unwrap());
    }

    #[test]
    fn truncated_plugin_is_flagged_and_strippable() {
        let mut bytes = synthetic();
        bytes.truncate(bytes.len() - 12 - 1); // drop FHUD and the last byte of HANG
        let cosave = parse(&bytes).unwrap();
        assert_eq!(cosave.plugins.len(), 2);
        assert!(cosave.plugins[1].issues.iter().any(|i| i.starts_with("truncated")));
        let stripped = strip(&bytes, &cosave, &[cosave.plugins[1].uid]);
        let again = parse(&stripped).unwrap();
        assert_eq!(again.plugins.len(), 1);
        assert!(again.plugins[0].issues.is_empty());
    }
}
