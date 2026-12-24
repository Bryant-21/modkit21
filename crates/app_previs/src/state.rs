use std::collections::BTreeSet;
use std::path::Path;

use previs_native::detect::{Action, CellReport, CheckReport, CheckSummary, ClusterReport, Finding};

pub const SOURCE_KINDS: [&str; 3] = ["mo2", "modbox", "plugin"];

pub fn source_label(kind: &str) -> &'static str {
    match kind {
        "mo2" => "MO2 profile",
        "modbox" => "ModBox21 profile",
        _ => "Single plugin + masters",
    }
}

/// Most severe first, as the `ACTIONS` tuple.
pub const ACTIONS: [Action; 5] =
    [Action::RebuildPrecombines, Action::RebuildPrevis, Action::Fix, Action::Warn, Action::Info];

pub fn action_label(action: Action) -> &'static str {
    match action {
        Action::RebuildPrecombines => "Rebuild precombines",
        Action::RebuildPrevis => "Rebuild previs",
        Action::Fix => "Fix",
        Action::Warn => "Warning",
        Action::Info => "Info",
    }
}

#[derive(Debug, Clone, Default)]
pub struct BuildSummary {
    pub patch: String,
    pub archive: String,
    pub cells: Vec<String>,
    pub unchanged: Vec<String>,
    pub added: Vec<String>,
    /// `(form_key, reason)`.
    pub skipped: Vec<(String, String)>,
    pub after: Option<CheckSummary>,
}

#[derive(Debug)]
pub struct PrevisState {
    pub source_kind: String,
    pub mo2_profile_dir: String,
    pub modbox_library: String,
    pub modbox_profile_id: String,
    /// `(id, name)`.
    pub modbox_profiles: Vec<(String, String)>,
    pub plugin_path: String,
    /// Plugins the single plugin is checked against without mastering them (PPF.esm, another mod).
    pub against: Vec<String>,
    pub include_base_conflicts: bool,
    pub restore_disabled: bool,
    pub unprecombined_enabled: bool,
    pub unprecombined_threshold: i32,
    /// "broken", "plugin" (every cell of the single plugin) or "all" (the whole load order).
    pub scope: String,

    pub running: bool,
    pub progress_msg: String,
    pub progress_frac: f32,
    pub error_message: String,

    pub report: Option<CheckReport>,
    pub load_order_label: String,

    pub output_dir: String,
    pub patch_name: String,
    pub into_plugin: bool,
    pub plugin_type: String,
    pub pack: bool,
    pub small_model_cull: bool,
    pub build_log: Vec<String>,
    pub build_result: Option<BuildSummary>,
    pub plugins: Vec<String>,

    pub action_filter: BTreeSet<Action>,
    pub show_overridden_only: bool,
    pub search: String,
    pub selected_cell: String,
    pub selected_cluster: String,
}

impl Default for PrevisState {
    fn default() -> Self {
        Self {
            source_kind: "mo2".into(),
            mo2_profile_dir: String::new(),
            modbox_library: String::new(),
            modbox_profile_id: String::new(),
            modbox_profiles: Vec::new(),
            plugin_path: String::new(),
            against: Vec::new(),
            include_base_conflicts: false,
            restore_disabled: false,
            unprecombined_enabled: false,
            unprecombined_threshold: 5,
            scope: "broken".into(),
            running: false,
            progress_msg: String::new(),
            progress_frac: 0.0,
            error_message: String::new(),
            report: None,
            load_order_label: String::new(),
            output_dir: String::new(),
            patch_name: String::new(),
            into_plugin: false,
            plugin_type: "esp".into(),
            pack: true,
            small_model_cull: false,
            build_log: Vec::new(),
            build_result: None,
            plugins: Vec::new(),
            action_filter: [Action::RebuildPrecombines, Action::RebuildPrevis, Action::Fix, Action::Warn].into(),
            show_overridden_only: false,
            search: String::new(),
            selected_cell: String::new(),
            selected_cluster: String::new(),
        }
    }
}

fn stem(path: &str) -> String {
    Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

impl PrevisState {
    pub fn single_plugin(&self) -> bool {
        self.source_kind == "plugin" && !self.plugin_path.is_empty()
    }

    pub fn against_paths(&self) -> Vec<String> {
        if self.source_kind != "plugin" {
            return Vec::new();
        }
        self.against.iter().filter(|p| !p.trim().is_empty()).cloned().collect()
    }

    pub fn default_patch_name(&self, fallback: &str) -> String {
        let against = self.against_paths();
        match against.first() {
            Some(first) if !self.plugin_path.is_empty() => {
                format!("{} - {} Patch.{}", stem(&self.plugin_path), stem(first), self.plugin_type)
            }
            _ => format!("{}.{}", stem(fallback), self.plugin_type),
        }
    }

    /// The build writes into a copy of the chosen plugin instead of a new patch.
    pub fn stamps_plugin(&self) -> bool {
        self.single_plugin() && self.into_plugin
    }

    pub fn visible_cells(&self) -> Vec<&CellReport> {
        let Some(report) = &self.report else { return Vec::new() };
        let needle = self.search.trim().to_lowercase();
        report
            .cells
            .iter()
            .filter(|cell| match cell.action {
                None => self.show_overridden_only,
                Some(action) => self.action_filter.contains(&action),
            })
            .filter(|cell| {
                needle.is_empty()
                    || matches(
                        [Some(cell.form_key.as_str()), cell.editor_id.as_deref(), cell.world.as_deref(), Some(cell.winning_plugin.as_str())],
                        &cell.findings,
                        &needle,
                    )
            })
            .collect()
    }

    pub fn visible_clusters(&self) -> Vec<&ClusterReport> {
        let Some(report) = &self.report else { return Vec::new() };
        let needle = self.search.trim().to_lowercase();
        report
            .clusters
            .iter()
            .filter(|c| c.action.is_some_and(|a| self.action_filter.contains(&a)))
            .filter(|c| {
                needle.is_empty() || matches([Some(c.form_key.as_str()), None, c.world.as_deref(), None], &c.findings, &needle)
            })
            .collect()
    }
}

/// `_matches`: form key, EditorID, world, winning plugin, then each finding's blamed plugin and rule code.
fn matches(fields: [Option<&str>; 4], findings: &[Finding], needle: &str) -> bool {
    fields
        .into_iter()
        .flatten()
        .chain(findings.iter().filter_map(|f| f.blamed.as_deref()))
        .chain(findings.iter().map(|f| f.code))
        .any(|value| !value.is_empty() && value.to_lowercase().contains(needle))
}
