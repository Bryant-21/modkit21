//! The `workspaces.mod_manager` object of `toolkit_settings.json`. Values the controller or several
//! panels use are applied to `Controller`/`Shared`/`Shortcuts`; the rest live here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use mod_manager::columns::{self, Config, Input, ORDER};
use mod_manager::controller::Controller;
use mod_manager::status;
use serde_json::{Map, Value, json};

use crate::monitors::Monitor;
use crate::shared::Shared;
use crate::shortcuts::Shortcuts;

pub const METADATA_FIELDS: [&str; 5] = ["status", "category", "nexus", "version", "notes"];
pub const SORT_FIELDS: [&str; 14] = [
    "priority", "name", "group", "version", "enabled", "category", "nexus", "notes", "status", "source", "conflicts",
    "updates", "endorsement", "tracking",
];

#[derive(Debug, Default, Clone)]
pub struct Prefs {
    pub library_path: String,
    pub mo2_path: String,
    pub executable_id: String,
    pub profile_executables: BTreeMap<String, String>,
    pub runtime_game: String,
    /// Read-only in the workspace; the launcher passes it to every launch.
    pub disable_mcp: bool,
    /// Run skips the launch review screen and starts at once.
    pub fast_launch: bool,
    /// Launch display overrides: "" keeps the INIs, else fullscreen / windowed / borderless.
    pub window_mode: String,
    /// Width and height; zeros keep the INIs.
    pub resolution: [i32; 2],
    /// Device name of the monitor the window opens on; "" keeps the INIs' position.
    pub monitor: String,
    /// The game keeps running when its window loses focus.
    pub background_play: bool,
    /// Browser links wait in the Nexus queue instead of downloading at once.
    pub ask_nexus_downloads: bool,
    pub category_filter: Option<String>,
    pub closed_groups: BTreeMap<String, BTreeSet<String>>,
    /// A saved library path is reopened on the first frame.
    pub restore_library: bool,
}

pub fn defaults() -> Map<String, Value> {
    let Value::Object(map) = json!({
        "library_path": "", "row_height": 20, "list_font_size": 0,
        "columns": columns_value(&columns::normalize(&Input::default())),
        "shortcuts": Shortcuts::default().to_value(),
        "metadata_fields": ["status", "category", "nexus", "version"], "show_filters": false,
        "pane_ratio": 0.5, "enable_on_install": true, "auto_updates": true, "auto_file_checks": false,
        "update_hours": 6, "download_slots": 1, "nexus_game": "fallout4", "sort_by": "priority", "descending": false,
        "source_mappings": {}, "mo2_path": "", "closed_groups": {}, "executable_id": "", "profile_executables": {}, "target_id": "",
        "runtime_game": "",
    }) else {
        unreachable!()
    };
    map
}

/// Saved column preferences as `columns::Input` (non-string keys and non-numeric widths dropped).
pub fn columns_input(value: &Value) -> Input {
    let order = value["order"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from));
    let widths = value["widths"].as_object().into_iter().flatten();
    Input {
        order: order.collect(),
        widths: widths
            .filter_map(|(k, v)| v.as_f64().filter(|w| w.is_finite()).map(|w| (k.clone(), w)))
            .collect(),
    }
}

pub fn columns_value(config: &Config) -> Value {
    let widths: Map<String, Value> =
        config.widths.iter().enumerate().filter_map(|(i, w)| w.map(|w| (ORDER[i].to_owned(), json!(w)))).collect();
    json!({"order": config.order.iter().map(|&i| ORDER[i]).collect::<Vec<_>>(), "widths": widths})
}

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn number(value: Option<&Value>, default: f64) -> f64 {
    let parsed = match value {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::Bool(b)) => Some(f64::from(u8::from(*b))),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    };
    parsed.filter(|n| n.is_finite()).unwrap_or(default)
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().to_owned()
}

pub const WINDOW_MODES: [(&str, &str); 4] =
    [("", "From INI"), ("fullscreen", "Fullscreen"), ("windowed", "Windowed"), ("borderless", "Borderless windowed")];

impl Prefs {
    /// The launch INI overrides the display options ask for, as `FILE:SECTION:KEY=VALUE`.
    /// `monitors` resolves the chosen monitor; one no longer connected leaves the position alone.
    pub fn launch_overrides(&self, monitors: &[Monitor]) -> Vec<String> {
        let mut display: Vec<(&str, i32)> = match self.window_mode.as_str() {
            "fullscreen" => vec![("bFull Screen", 1), ("bBorderless", 0)],
            "windowed" => vec![("bFull Screen", 0), ("bBorderless", 0)],
            "borderless" => vec![("bFull Screen", 0), ("bBorderless", 1)],
            _ => vec![],
        };
        if let [width, height] = self.resolution && width > 0 && height > 0 {
            display.extend([("iSize W", width), ("iSize H", height)]);
        }
        if let Some(monitor) = monitors.iter().find(|m| !self.monitor.is_empty() && m.device == self.monitor) {
            display.extend([("iLocation X", monitor.rect[0]), ("iLocation Y", monitor.rect[1])]);
        }
        // Fallout4Custom.ini is read last and wins, so a [Display] key left there (often iLocation)
        // would undo a Prefs-only override.
        let mut specs: Vec<String> = ["Fallout4Prefs.ini", "Fallout4Custom.ini"]
            .iter()
            .flat_map(|file| display.iter().map(move |(key, value)| format!("{file}:Display:{key}={value}")))
            .collect();
        if self.background_play {
            specs.push("Fallout4Custom.ini:General:bAlwaysActive=1".into());
        }
        specs
    }

    pub fn apply(&mut self, settings: &Map<String, Value>, shared: &mut Shared, keys: &mut Shortcuts, ctl: &mut Controller) {
        let get = |key: &str| settings.get(key);
        shared.columns = columns_value(&columns::normalize(&get("columns").map(columns_input).unwrap_or_default()));
        *keys = Shortcuts::normalize(get("shortcuts"));
        shared.show_filters = get("show_filters").is_some_and(truthy);
        let filters: Option<BTreeMap<String, String>> = match get("status_filters") {
            Some(Value::Object(map)) => map.iter().map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect(),
            _ => Some(BTreeMap::new()),
        };
        shared.status_filters = filters
            .and_then(|f| status::normalized(Some(&f)).ok())
            .unwrap_or_else(|| status::normalized(None).unwrap_or_default());
        self.category_filter = get("category_filter")
            .and_then(Value::as_str)
            .filter(|c| c.chars().count() <= 200)
            .map(String::from);
        shared.pane_ratio = number(get("pane_ratio"), 0.5).clamp(0.25, 0.75) as f32;
        self.executable_id = text(get("executable_id"));
        let chosen = get("profile_executables").and_then(Value::as_object).into_iter().flatten();
        self.profile_executables = chosen.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect();
        ctl.state.target_id = text(get("target_id"));
        self.runtime_game = text(get("runtime_game"));
        self.disable_mcp = get("disable_mcp") == Some(&Value::Bool(true));
        self.fast_launch = get("fast_launch") == Some(&Value::Bool(true));
        self.window_mode = text(get("window_mode"));
        if !WINDOW_MODES.iter().any(|(mode, _)| *mode == self.window_mode) {
            self.window_mode.clear();
        }
        let size = |at: usize| get("resolution").and_then(|v| v.get(at)).and_then(Value::as_i64).filter(|n| (0..=16384).contains(n)).unwrap_or(0) as i32;
        self.resolution = [size(0), size(1)];
        self.monitor = text(get("monitor"));
        self.background_play = get("background_play") == Some(&Value::Bool(true));
        self.ask_nexus_downloads = get("ask_nexus_downloads") == Some(&Value::Bool(true));
        self.library_path = text(get("library_path"));
        shared.library_path = PathBuf::from(&self.library_path);
        self.mo2_path = text(get("mo2_path"));
        shared.row_height = number(get("row_height"), 20.0).trunc().clamp(18.0, 46.0) as u32;
        let font = number(get("list_font_size"), 0.0).trunc();
        shared.list_font_size = if font >= 18.0 { font.min(28.0) as u32 } else { 0 };
        let fields: Vec<&str> = match get("metadata_fields") {
            None => vec!["status", "category", "nexus", "version"],
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
            Some(_) => vec![],
        };
        shared.metadata_fields =
            METADATA_FIELDS.iter().filter(|f| fields.contains(f)).map(|f| (*f).to_owned()).collect();
        self.restore_library = !self.library_path.is_empty();
        let install = &mut ctl.state.install;
        install.enable_on_install = get("enable_on_install").is_none_or(truthy);
        let nexus = &mut ctl.state.nexus;
        nexus.auto_updates = get("auto_updates").is_none_or(truthy);
        nexus.auto_file_checks = get("auto_file_checks").is_some_and(truthy);
        nexus.update_hours = number(get("update_hours"), 6.0).trunc().clamp(1.0, 24.0);
        nexus.nexus_game = get("nexus_game").and_then(Value::as_str).unwrap_or("fallout4").to_owned();
        let slots = match get("download_slots") {
            None => 1,
            Some(v) => v.as_u64().filter(|s| (1..=4).contains(s)).unwrap_or(1) as usize,
        };
        if slots != ctl.state.nexus.download_slots
            && let Err(error) = ctl.set_download_slots(slots)
        {
            ctl.state.error = error.to_string();
        }
        let sort_by = get("sort_by").and_then(Value::as_str).unwrap_or("priority");
        shared.sort_by = if SORT_FIELDS.contains(&sort_by) { sort_by } else { "priority" }.to_owned();
        shared.descending = get("descending").is_some_and(truthy);
        let mappings = get("source_mappings").and_then(Value::as_object).into_iter().flatten();
        shared.source_mappings = Value::Object(mappings.filter(|(_, v)| v.is_string()).map(|(k, v)| (k.clone(), v.clone())).collect());
        let closed = get("closed_groups").and_then(Value::as_object).into_iter().flatten();
        self.closed_groups = closed
            .filter_map(|(profile, groups)| {
                let groups = groups.as_array()?;
                let names: Option<BTreeSet<String>> = groups.iter().map(|g| g.as_str().map(String::from)).collect();
                Some((profile.clone(), names?))
            })
            .collect();
    }

    pub fn collect(&self, shared: &Shared, keys: &Shortcuts, ctl: &Controller) -> Map<String, Value> {
        let library_path = if self.library_path.is_empty() {
            ctl.library.as_ref().map(|l| l.root().display().to_string()).unwrap_or_default()
        } else {
            self.library_path.clone()
        };
        let nexus = &ctl.state.nexus;
        let closed: Map<String, Value> =
            self.closed_groups.iter().map(|(profile, groups)| (profile.clone(), json!(groups))).collect();
        let Value::Object(map) = json!({
            "library_path": library_path, "show_filters": shared.show_filters, "pane_ratio": shared.pane_ratio as f64,
            "row_height": shared.row_height, "list_font_size": shared.list_font_size,
            "columns": shared.columns, "shortcuts": keys.to_value(),
            "metadata_fields": shared.metadata_fields, "enable_on_install": ctl.state.install.enable_on_install,
            "auto_updates": nexus.auto_updates, "update_hours": nexus.update_hours as i64,
            "auto_file_checks": nexus.auto_file_checks, "download_slots": nexus.download_slots,
            "nexus_game": nexus.nexus_game, "sort_by": shared.sort_by, "descending": shared.descending,
            "category_filter": self.category_filter, "status_filters": shared.status_filters,
            "source_mappings": shared.source_mappings, "mo2_path": self.mo2_path,
            "executable_id": self.executable_id, "profile_executables": self.profile_executables, "runtime_game": self.runtime_game,
            "target_id": ctl.state.target_id,
            "disable_mcp": self.disable_mcp, "fast_launch": self.fast_launch,
            "window_mode": self.window_mode, "resolution": self.resolution, "monitor": self.monitor, "background_play": self.background_play, "ask_nexus_downloads": self.ask_nexus_downloads, "closed_groups": closed,
        }) else {
            unreachable!()
        };
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    /// JSON equality with numbers compared as f64 (`1200` == `1200.0`, `0.5f32` == `0.5`).
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-6,
            (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y)),
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
            }
            _ => a == b,
        }
    }

    /// Drops what was added to the stored layout later: per-profile executables and the Run shortcut.
    fn past_baseline(mut value: Value) -> Value {
        value.as_object_mut().unwrap().remove("profile_executables");
        value.as_object_mut().unwrap().remove("ask_nexus_downloads");
        for key in ["fast_launch", "window_mode", "resolution", "monitor", "background_play"] {
            value.as_object_mut().unwrap().remove(key);
        }
        if let Some(keys) = value["shortcuts"].as_object_mut() {
            keys.remove("run");
        }
        value
    }

    fn round_trip(settings: &Map<String, Value>) -> Map<String, Value> {
        let mut f = fixtures::empty();
        let (mut prefs, mut shared, mut keys) = (Prefs::default(), Shared::default(), Shortcuts::default());
        prefs.apply(settings, &mut shared, &mut keys, &mut f.controller);
        prefs.collect(&shared, &keys, &f.controller)
    }

    fn baseline() -> Value {
        serde_json::from_str(include_str!("../tests/data/prefs_baseline.json")).unwrap()
    }

    #[test]
    fn display_options_become_launch_overrides_and_round_trip() {
        let settings = json!({"window_mode": "borderless", "resolution": [2560, 1440], "background_play": true});
        let collected = round_trip(settings.as_object().unwrap());
        assert_eq!(collected["window_mode"], "borderless");
        assert_eq!(collected["resolution"], json!([2560, 1440]));
        let mut prefs = Prefs { window_mode: "borderless".into(), resolution: [2560, 1440], background_play: true, ..Prefs::default() };
        assert_eq!(
            prefs.launch_overrides(&[]),
            [
                "Fallout4Prefs.ini:Display:bFull Screen=0",
                "Fallout4Prefs.ini:Display:bBorderless=1",
                "Fallout4Prefs.ini:Display:iSize W=2560",
                "Fallout4Prefs.ini:Display:iSize H=1440",
                "Fallout4Custom.ini:Display:bFull Screen=0",
                "Fallout4Custom.ini:Display:bBorderless=1",
                "Fallout4Custom.ini:Display:iSize W=2560",
                "Fallout4Custom.ini:Display:iSize H=1440",
                "Fallout4Custom.ini:General:bAlwaysActive=1",
            ]
        );
        prefs = Prefs { resolution: [2560, 0], ..Prefs::default() };
        assert!(prefs.launch_overrides(&[]).is_empty());
        let left = Monitor { device: r"\\.\DISPLAY2".into(), rect: [-1920, 0, 1920, 1080], primary: false };
        prefs = Prefs { monitor: left.device.clone(), ..Prefs::default() };
        assert_eq!(
            prefs.launch_overrides(&[left]),
            [
                "Fallout4Prefs.ini:Display:iLocation X=-1920",
                "Fallout4Prefs.ini:Display:iLocation Y=0",
                "Fallout4Custom.ini:Display:iLocation X=-1920",
                "Fallout4Custom.ini:Display:iLocation Y=0",
            ]
        );
        assert!(prefs.launch_overrides(&[]).is_empty(), "a disconnected monitor leaves the position alone");
        let bad = round_trip(json!({"window_mode": "huge", "resolution": [-5, 99999]}).as_object().unwrap());
        assert_eq!((bad["window_mode"].clone(), bad["resolution"].clone()), (json!(""), json!([0, 0])));
    }

    #[test]
    fn defaults_match_the_baseline() {
        assert!(same(&past_baseline(Value::Object(defaults())), &baseline()["defaults"]));
        assert_eq!(defaults().len(), 23);
    }

    #[test]
    fn baseline_settings_apply_and_collect_like_the_baseline() {
        let baseline = baseline();
        for (input, expected) in [("defaults", "collected_defaults"), ("custom", "collected_custom")] {
            let collected = past_baseline(Value::Object(round_trip(baseline[input].as_object().unwrap())));
            assert!(same(&collected, &baseline[expected]), "{input}: {collected:#}");
            let again = past_baseline(Value::Object(round_trip(baseline[expected].as_object().unwrap())));
            assert!(same(&again, &baseline[expected]), "{expected}: {again:#}");
        }
    }

    #[test]
    fn clamps_and_rejections_match_the_baseline() {
        let cases = [
            (json!({"list_font_size": 30}), "list_font_size", json!(28)),
            (json!({"list_font_size": 17}), "list_font_size", json!(0)),
            (json!({"download_slots": true}), "download_slots", json!(1)),
            (json!({"download_slots": 5}), "download_slots", json!(1)),
            (json!({"download_slots": 3}), "download_slots", json!(3)),
            (json!({"update_hours": 0}), "update_hours", json!(1)),
            (json!({"pane_ratio": 0.1}), "pane_ratio", json!(0.25)),
            (json!({"category_filter": "x".repeat(201)}), "category_filter", Value::Null),
            (json!({"disable_mcp": 1}), "disable_mcp", json!(false)),
            (json!({"disable_mcp": true}), "disable_mcp", json!(true)),
            (json!({"status_filters": {"conflicts": "nope"}}), "status_filters", json!({"conflicts": "all", "endorsement": "all", "tracking": "all", "updates": "all"})),
        ];
        for (input, key, expected) in cases {
            let collected = round_trip(input.as_object().unwrap());
            assert!(same(&collected[key], &expected), "{input}: {}", collected[key]);
        }
    }
}
