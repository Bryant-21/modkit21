//! Indentation formatter: re-indents, never reflows.

use std::sync::LazyLock;

use regex::Regex;

static DEDENT_BEFORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(else|elseif|endif|endwhile|endfunction|endevent|endstate|endproperty|endgroup)\b").unwrap());
static INDENT_AFTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(function|event|state|if|while|else|elseif|group)\b").unwrap());
static PROPERTY_AUTO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^property\b.*\bauto\b\s*$").unwrap());
static TOP_LEVEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(scriptname|import)\b").unwrap());

const INDENT: &str = "    ";

pub fn format_source(source: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut indent = 0usize;
    for raw in source.split('\n') {
        let stripped = raw.trim();
        if stripped.is_empty() {
            out.push(String::new());
            continue;
        }
        if TOP_LEVEL.is_match(stripped) {
            out.push(stripped.to_string());
            continue;
        }
        if DEDENT_BEFORE.is_match(stripped) {
            indent = indent.saturating_sub(1);
        }
        out.push(format!("{}{stripped}", INDENT.repeat(indent)));
        if INDENT_AFTER.is_match(stripped) || PROPERTY_AUTO.is_match(stripped) {
            indent += 1;
        }
    }
    let mut result = out.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    result
}
