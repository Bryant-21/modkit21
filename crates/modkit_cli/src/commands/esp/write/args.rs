//! Click-style argument parsing for the `esp` write subcommands: declare positionals and options,
//! get Click's wording for usage errors.

use crate::commands::archive::check_choice;
use crate::error::CliError;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
pub enum Pos {
    One(&'static str),
    Optional(&'static str),
    Many(&'static str),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Flag,
    Value,
    Multi,
    Toggle,
}

struct Opt {
    flag: &'static str,
    negated: &'static str,
    kind: Kind,
    required: bool,
}

pub struct Spec {
    pos: Vec<Pos>,
    opts: Vec<Opt>,
}

#[derive(Default)]
pub struct Parsed {
    pos: HashMap<String, Vec<String>>,
    flags: HashSet<String>,
    values: HashMap<String, Vec<String>>,
    toggles: HashMap<String, bool>,
}

fn dest(flag: &str) -> String {
    flag.trim_start_matches('-').replace('-', "_")
}

impl Spec {
    pub fn new(pos: Vec<Pos>) -> Self {
        Self { pos, opts: vec![] }
    }

    fn add(mut self, flag: &'static str, negated: &'static str, kind: Kind, required: bool) -> Self {
        self.opts.push(Opt { flag, negated, kind, required });
        self
    }

    pub fn flag(self, flag: &'static str) -> Self {
        self.add(flag, "", Kind::Flag, false)
    }

    pub fn val(self, flag: &'static str) -> Self {
        self.add(flag, "", Kind::Value, false)
    }

    pub fn req(self, flag: &'static str) -> Self {
        self.add(flag, "", Kind::Value, true)
    }

    pub fn multi(self, flag: &'static str) -> Self {
        self.add(flag, "", Kind::Multi, false)
    }

    pub fn multi_req(self, flag: &'static str) -> Self {
        self.add(flag, "", Kind::Multi, true)
    }

    pub fn toggle(self, on: &'static str, off: &'static str) -> Self {
        self.add(on, off, Kind::Toggle, false)
    }

    pub fn dry_run_output(self) -> Self {
        self.flag("--dry-run").val("--output")
    }

    pub fn loader(self) -> Self {
        self.val("--strings-dir").val("--language").val("--backend")
    }

    pub fn search(self) -> Self {
        self.flag("--substring").flag("--regex").flag("--full").val("--type").flag("--case-sensitive")
    }

    pub fn parse(&self, args: &[String]) -> Result<Parsed, CliError> {
        let mut parsed = Parsed::default();
        let mut positional: Vec<String> = vec![];
        let mut only_positional = false;
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            i += 1;
            if only_positional || !arg.starts_with('-') || arg == "-" {
                positional.push(arg.clone());
                continue;
            }
            if arg == "--" {
                only_positional = true;
                continue;
            }
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if arg.starts_with("--") => (n, Some(v.to_string())),
                _ => (arg.as_str(), None),
            };
            let Some(opt) = self.opts.iter().find(|o| o.flag == name || (!o.negated.is_empty() && o.negated == name))
            else {
                return Err(CliError::usage(format!("No such option '{name}'.")));
            };
            let key = dest(opt.flag);
            match opt.kind {
                Kind::Flag => {
                    parsed.flags.insert(key);
                }
                Kind::Toggle => {
                    parsed.toggles.insert(key, name == opt.flag);
                }
                Kind::Value | Kind::Multi => {
                    let value = match inline {
                        Some(v) => v,
                        None if i < args.len() => {
                            i += 1;
                            args[i - 1].clone()
                        }
                        None => return Err(CliError::usage(format!("Option '{name}' requires an argument."))),
                    };
                    if opt.flag == "--backend" {
                        check_choice("'--backend'", &value, &["auto", "native", "python"])?;
                    }
                    let slot = parsed.values.entry(key).or_default();
                    if opt.kind == Kind::Value {
                        slot.clear();
                    }
                    slot.push(value);
                }
            }
        }
        for opt in self.opts.iter().filter(|o| o.required) {
            if !parsed.values.contains_key(dest(opt.flag).as_str()) {
                return Err(CliError::usage(format!("Missing option '{}'.", opt.flag)));
            }
        }
        let mut rest = positional.into_iter();
        for pos in &self.pos {
            match *pos {
                Pos::One(name) => match rest.next() {
                    Some(v) => {
                        parsed.pos.insert(name.to_string(), vec![v]);
                    }
                    None => return Err(CliError::usage(format!("Missing argument '{}'.", name.to_uppercase()))),
                },
                Pos::Optional(name) => {
                    if let Some(v) = rest.next() {
                        parsed.pos.insert(name.to_string(), vec![v]);
                    }
                }
                Pos::Many(name) => {
                    let all: Vec<String> = rest.by_ref().collect();
                    if all.is_empty() {
                        return Err(CliError::usage(format!("Missing argument '{}...'.", name.to_uppercase())));
                    }
                    parsed.pos.insert(name.to_string(), all);
                }
            }
        }
        let extra: Vec<String> = rest.collect();
        match extra.len() {
            0 => Ok(parsed),
            1 => Err(CliError::usage(format!("Got unexpected extra argument ({})", extra[0]))),
            _ => Err(CliError::usage(format!("Got unexpected extra arguments ({})", extra.join(" ")))),
        }
    }
}

impl Parsed {
    pub fn pos(&self, name: &str) -> &str {
        self.pos.get(name).and_then(|v| v.first()).map_or("", String::as_str)
    }

    pub fn opt_pos(&self, name: &str) -> Option<&str> {
        self.pos.get(name).and_then(|v| v.first()).map(String::as_str)
    }

    pub fn many(&self, name: &str) -> &[String] {
        self.pos.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }

    pub fn val(&self, name: &str) -> Option<&str> {
        self.values.get(name).and_then(|v| v.last()).map(String::as_str)
    }

    pub fn multi(&self, name: &str) -> &[String] {
        self.values.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn toggle(&self, name: &str) -> Option<bool> {
        self.toggles.get(name).copied()
    }
}
