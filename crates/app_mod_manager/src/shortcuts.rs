//! Validated persisted command chords, scoped to the focused manager pane.

use std::collections::BTreeMap;

use mod_manager::error::{Error, Result};
use serde_json::{Map, Value};

/// Command, default chord, label; validation order decides conflict text.
pub const COMMANDS: [(&str, &str, &str); 25] = [
    ("search", "Ctrl+F", "Focus search"),
    ("profiles", "Ctrl+P", "Manage profiles"),
    ("executables", "Ctrl+E", "Edit executables"),
    ("run", "Ctrl+R", "Run selected executable"),
    ("settings", "Ctrl+S", "Open settings"),
    ("nexus_game", "Ctrl+N", "Open game Nexus page"),
    ("install_picker", "Ctrl+M", "Choose package"),
    ("refresh", "F5", "Refresh local conflicts"),
    ("dismiss", "Escape", "Dismiss/cancel workflow"),
    ("mod_folder", "Ctrl+Enter", "Mod: open folder"),
    ("mod_select_all", "Ctrl+A", "Mod: select all"),
    ("mod_undo", "Ctrl+Z", "Mod: undo"),
    ("mod_up", "Ctrl+Up", "Mod: move up"),
    ("mod_down", "Ctrl+Down", "Mod: move down"),
    ("mod_edit", "F2", "Mod/group: edit field"),
    ("mod_remove", "Delete", "Mod: review removal"),
    ("mod_toggle", "Space", "Mod: toggle enabled"),
    ("mod_activate", "Enter", "Mod: activate row"),
    ("mod_collapse_group", "Shift+Enter", "Mod: collapse selected group"),
    ("plugin_folder", "Ctrl+Enter", "Plugin: open provider"),
    ("plugin_select_all", "Ctrl+A", "Plugin: select all"),
    ("plugin_up", "Ctrl+Up", "Plugin: move up"),
    ("plugin_down", "Ctrl+Down", "Plugin: move down"),
    ("plugin_toggle", "Space", "Plugin: toggle enabled"),
    ("plugin_edit", "F2", "Plugin: edit draft priority"),
];

pub fn default_chord(command: &str) -> &'static str {
    COMMANDS.iter().find(|c| c.0 == command).map_or("", |c| c.1)
}

pub fn label(command: &str) -> &'static str {
    COMMANDS.iter().find(|c| c.0 == command).map_or("", |c| c.2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Space,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1..F24
    F(u8),
    /// Upper-case A..Z
    Letter(char),
    /// 0..9
    Digit(u8),
}

const NAMED: [(&str, Key); 12] = [
    ("Enter", Key::Enter),
    ("Escape", Key::Escape),
    ("Space", Key::Space),
    ("Delete", Key::Delete),
    ("Up", Key::Up),
    ("Down", Key::Down),
    ("Left", Key::Left),
    ("Right", Key::Right),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
];

impl Key {
    /// `(canonical label, key)` for a case-folded key name.
    fn parse(folded: &str) -> Option<(String, Key)> {
        if let Some((name, key)) = NAMED.iter().find(|(name, _)| name.to_lowercase() == folded) {
            return Some(((*name).into(), *key));
        }
        if let Some(n) = folded.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
            && (1..=24).contains(&n)
            && folded[1..] == n.to_string()
        {
            return Some((format!("F{n}"), Key::F(n)));
        }
        let mut chars = folded.chars();
        match (chars.next(), chars.next()) {
            (Some(c @ 'a'..='z'), None) => Some((c.to_ascii_uppercase().into(), Key::Letter(c.to_ascii_uppercase()))),
            (Some(c @ '0'..='9'), None) => Some((c.into(), Key::Digit(c as u8 - b'0'))),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    pub text: String,
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// `None` for an empty (disabled) binding.
pub fn parse(value: &str) -> Result<Option<Chord>> {
    if value.chars().count() > 64 {
        return Err(Error::invalid("Shortcut must be a key with optional Ctrl, Shift or Alt modifiers."));
    }
    if value.trim().is_empty() {
        return Ok(None);
    }
    let unsupported =
        || Error::invalid("Use one supported key, for example Ctrl+Shift+J or F6; an empty value disables the command.");
    let parts: Vec<String> = value.split('+').map(|p| p.trim().to_lowercase()).collect();
    let (last, mods) = parts.split_last().ok_or_else(unsupported)?;
    let mut unique = parts.clone();
    unique.sort();
    unique.dedup();
    if unique.len() != parts.len() || mods.iter().any(|m| !["ctrl", "shift", "alt"].contains(&m.as_str())) {
        return Err(unsupported());
    }
    let (label, key) = Key::parse(last).ok_or_else(unsupported)?;
    let has = |m: &str| mods.iter().any(|x| x == m);
    let mut text: Vec<&str> = ["Ctrl", "Shift", "Alt"].into_iter().filter(|m| has(&m.to_lowercase())).collect();
    text.push(&label);
    let text = text.join("+");
    if text == "Alt+F4" {
        return Err(Error::invalid("Alt+F4 belongs to Windows window management."));
    }
    Ok(Some(Chord { text, key, ctrl: has("ctrl"), shift: has("shift"), alt: has("alt") }))
}

pub fn scope(command: &str) -> &'static str {
    if command.starts_with("mod_") {
        "mod"
    } else if command.starts_with("plugin_") {
        "plugin"
    } else {
        "global"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcuts(BTreeMap<&'static str, String>);

impl Default for Shortcuts {
    fn default() -> Self {
        Self(COMMANDS.iter().map(|(c, d, _)| (*c, (*d).to_owned())).collect())
    }
}

impl Shortcuts {
    /// Rejects unknown commands, bad chords and conflicts; missing commands take their default.
    pub fn validate(value: &Map<String, Value>) -> Result<Self> {
        if value.keys().any(|k| default_chord(k).is_empty()) {
            return Err(Error::invalid("Shortcut settings contain an unknown manager command."));
        }
        let mut result = BTreeMap::new();
        let mut used: BTreeMap<String, Vec<(&str, &str)>> = BTreeMap::new();
        for (command, default, _) in COMMANDS {
            let chord = match value.get(command) {
                None => parse(default)?,
                Some(Value::String(text)) => parse(text)?,
                Some(_) => {
                    return Err(Error::invalid("Shortcut must be a key with optional Ctrl, Shift or Alt modifiers."));
                }
            };
            result.insert(command, chord.as_ref().map_or_else(String::new, |c| c.text.clone()));
            let Some(chord) = chord else { continue };
            let context = scope(command);
            if context == "global" && !chord.ctrl && !chord.alt && !matches!(chord.key, Key::F(_)) && command != "dismiss" {
                return Err(Error::invalid(
                    "Global commands require Ctrl/Alt or a function key to preserve row navigation.",
                ));
            }
            let entry = used.entry(chord.text.clone()).or_default();
            if let Some((other, _)) = entry.iter().find(|(_, c)| *c == context || *c == "global" || context == "global") {
                return Err(Error::invalid(format!(
                    "{} conflicts with {} ({}).",
                    label(command),
                    label(other),
                    chord.text
                )));
            }
            entry.push((command, context));
        }
        Ok(Self(result))
    }

    /// Persisted settings, or the defaults when they are missing or invalid.
    pub fn normalize(value: Option<&Value>) -> Self {
        let empty = Map::new();
        Self::validate(value.and_then(Value::as_object).unwrap_or(&empty)).unwrap_or_default()
    }

    pub fn get(&self, command: &str) -> &str {
        self.0.get(command).map_or_else(|| default_chord(command), String::as_str)
    }

    pub fn label(&self, command: &str) -> &str {
        match self.get(command) {
            "" => "Disabled",
            text => text,
        }
    }

    pub fn chord(&self, command: &str) -> Option<Chord> {
        parse(self.get(command)).ok().flatten()
    }

    pub fn to_value(&self) -> Value {
        Value::Object(self.0.iter().map(|(k, v)| ((*k).to_owned(), Value::String(v.clone()))).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn message<T>(result: Result<T>) -> String {
        result.err().expect("expected an error").to_string()
    }

    #[test]
    fn defaults_and_separate_pane_bindings_are_valid() {
        assert_eq!(Shortcuts::validate(&Map::new()).unwrap(), Shortcuts::default());
        let custom =
            Shortcuts::validate(&map(json!({"mod_edit": "ctrl + shift + j", "plugin_edit": "Ctrl+Shift+J", "refresh": "F6"})))
                .unwrap();
        assert_eq!(custom.get("mod_edit"), "Ctrl+Shift+J");
        assert_eq!(custom.get("plugin_edit"), "Ctrl+Shift+J");
        assert_eq!(custom.get("refresh"), "F6");
    }

    #[test]
    fn invalid_chords_fail_without_changing_preferences() {
        let long = "x".repeat(100);
        for value in ["Ctrl+Ctrl+A", "Ctrl+A+B", "Win+J", "Alt+F4", "Ctrl+", long.as_str(), "F25", "F01"] {
            assert!(parse(value).is_err(), "{value}");
        }
        assert!(Shortcuts::validate(&map(json!({"refresh": 1}))).is_err());
        assert_eq!(parse("  ").unwrap(), None);
        let chord = parse("shift+ALT+ctrl+pagedown").unwrap().unwrap();
        assert_eq!((chord.text.as_str(), chord.key), ("Ctrl+Shift+Alt+PageDown", Key::PageDown));
        assert_eq!(parse("7").unwrap().unwrap().key, Key::Digit(7));
    }

    #[test]
    fn conflicts_across_global_and_local_contexts_are_rejected() {
        let text = message(Shortcuts::validate(&map(json!({"mod_edit": "Ctrl+E"}))));
        assert_eq!(text, "Mod/group: edit field conflicts with Edit executables (Ctrl+E).");
        assert!(message(Shortcuts::validate(&map(json!({"mod_remove": "F2"})))).contains("conflicts"));
        assert_eq!(Shortcuts::validate(&map(json!({"mod_remove": ""}))).unwrap().get("mod_remove"), "");
        assert_eq!(Shortcuts::validate(&map(json!({"mod_remove": ""}))).unwrap().label("mod_remove"), "Disabled");
        assert!(message(Shortcuts::validate(&map(json!({"search": "J"})))).starts_with("Global commands require"));
    }

    #[test]
    fn corrupted_persisted_settings_recover_defaults_and_unknown_commands_cannot_save() {
        assert_eq!(Shortcuts::normalize(Some(&json!({"refresh": "bad chord"}))), Shortcuts::default());
        assert_eq!(Shortcuts::normalize(Some(&json!("x"))), Shortcuts::default());
        assert!(message(Shortcuts::validate(&map(json!({"launch_everything": "Ctrl+J"})))).contains("unknown"));
    }
}
