use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::Value;

/// An action that waits for the plugin draft to be saved or deliberately discarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deferred {
    Launch(String),
    Profile(String),
}

#[derive(Debug, Default)]
pub struct Shared {
    /// Whether the Plugins draft differs from the saved load order (refreshed each frame).
    pub plugins_dirty: bool,
    /// The held action and whether its save is in flight.
    pub deferred: Option<(Deferred, bool)>,
    pub library_path: PathBuf,
    pub incoming_package: Option<PathBuf>,
    pub selected_mods: BTreeSet<String>,
    pub selection_anchor: Option<String>,
    pub detail_id: Option<String>,
    pub query: String,
    pub group: String,
    pub status_filters: BTreeMap<String, String>,
    pub sort_by: String,
    pub descending: bool,
    pub closed_groups: BTreeMap<String, bool>,
    pub row_height: u32,
    pub list_font_size: u32,
    pub metadata_fields: Vec<String>,
    pub show_filters: bool,
    pub pane_ratio: f32,
    pub right_pane: String,
    pub source_mappings: Value,
    pub columns: Value,
}
