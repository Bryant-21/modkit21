use std::collections::BTreeSet;

use audio_native::voice_reference::{VoiceLine, VoiceReferenceIndex};

/// The browser groups by voice type (not `VoiceLine::group_label`, which prefers character names).
pub fn voice_group_label(line: &VoiceLine) -> String {
    let voice = line.voice_type.trim();
    if voice.is_empty() { "Unknown Voice".into() } else { voice.into() }
}

fn line_text(line: &VoiceLine) -> String {
    format!("{} {}", line.response_text, line.topic_text).to_lowercase()
}

/// Indices into `index.lines` passing every filter (empty filters pass).
pub fn filter_lines(index: &VoiceReferenceIndex, query: &str, group: &str, plugin: &str, available_only: bool) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    let group = group.trim().to_lowercase();
    let plugin = plugin.trim().to_lowercase();
    index
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !available_only || l.available())
        .filter(|(_, l)| plugin.is_empty() || l.plugin.to_lowercase() == plugin)
        .filter(|(_, l)| group.is_empty() || voice_group_label(l).to_lowercase() == group)
        .filter(|(_, l)| needle.is_empty() || line_text(l).contains(&needle))
        .map(|(i, _)| i)
        .collect()
}

/// (voice, line count) over the filtered lines, sorted case-insensitively.
pub fn group_lines(index: &VoiceReferenceIndex, query: &str, plugin: &str, available_only: bool) -> Vec<(String, usize)> {
    let mut groups: Vec<(String, usize)> = Vec::new();
    for i in filter_lines(index, query, "", plugin, available_only) {
        let label = voice_group_label(&index.lines[i]);
        match groups.iter_mut().find(|(g, _)| *g == label) {
            Some((_, n)) => *n += 1,
            None => groups.push((label, 1)),
        }
    }
    groups.sort_by_key(|(g, _)| g.to_lowercase());
    groups
}

pub fn plugin_filter_options(index: Option<&VoiceReferenceIndex>) -> Vec<String> {
    let mut plugins: Vec<String> = index
        .map(|i| i.lines.iter().filter(|l| !l.plugin.is_empty()).map(|l| l.plugin.clone()).collect::<BTreeSet<_>>())
        .unwrap_or_default()
        .into_iter()
        .collect();
    plugins.sort_by_key(|p| p.to_lowercase());
    std::iter::once("All plugins".to_string()).chain(plugins).collect()
}

/// A folder name from a voice/plugin name: runs of `<>:"/\|?*` and control characters become `_`.
pub fn safe_path_component(value: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in value.trim().chars() {
        let bad = matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20;
        if bad {
            if !in_run {
                out.push('_');
            }
        } else {
            out.push(c);
        }
        in_run = bad;
    }
    let cleaned = out.trim_matches([' ', '.']);
    if cleaned.is_empty() { "Unknown".into() } else { cleaned.into() }
}
