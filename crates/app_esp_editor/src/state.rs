//! Threading:
//! - The `EditorSession` lives in an `Arc<RwLock<..>>`. The UI thread never blocks on it: drawing reads
//!   the [`PluginRow`] snapshot, refreshed after every job that can change the plugin list.
//! - Modal "busy" jobs run on a worker. Jobs that change the session take the write lock there; while
//!   one runs the UI only draws the overlay.
//! - Non-modal workers read the global `plugin_handle_*` registry with plain `u64` handles, or take the read lock.
//! - Cache invalidations after an edit are queued and applied with `try_write`, so an edit never waits
//!   for a running scan.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use std::sync::atomic::AtomicBool;

use crate::analysis::{AnalysisStep, ViewStamp};
use crate::jobs::Worker;
use crate::overview::{OverviewResult, OverviewStamp};
use crate::nav_tree::{FilterStamp, GroupKey};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use esp_authoring_core::editor::validate::ValidationReport;
use esp_authoring_core::editor::{ConflictScan, EditorSession, SessionOptions};
use esp_authoring_core::plugin_api::RecordSummary;

use crate::jobs::BusyJob;
use crate::navigation::PluginInfo;
use crate::record_view::{ComparisonRow, RecordDocument, Subrecord};

pub type SharedSession = Arc<RwLock<EditorSession>>;

const MAX_MESSAGES: usize = 500;

/// UI-thread copy of one loaded plugin; the session stays the owner.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginRow {
    pub handle: u64,
    pub path: PathBuf,
    pub game: String,
    pub is_master: bool,
    pub load_order_index: usize,
    pub plugin_name: String,
}

impl PluginRow {
    pub fn info(&self) -> PluginInfo {
        PluginInfo {
            handle: self.handle,
            game: self.game.clone(),
            load_order_index: self.load_order_index,
            plugin_name: self.plugin_name.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Selection {
    pub plugin_handle: Option<u64>,
    pub record: Option<RecordSummary>,
    pub documents: Vec<RecordDocument>,
    /// Index of the selected plugin's version in `documents`, once loaded.
    pub document: Option<usize>,
    pub comparison: Vec<ComparisonRow>,
    pub differences: Vec<ComparisonRow>,
    pub error: Option<String>,
}

impl Selection {
    pub fn document(&self) -> Option<&RecordDocument> {
        self.documents.get(self.document?)
    }

    pub fn document_mut(&mut self) -> Option<&mut RecordDocument> {
        self.documents.get_mut(self.document?)
    }
}

/// `(handle, form_id, subrecords before the change)`.
pub type HistoryEntry = (u64, u32, Vec<Subrecord>);

pub struct EspEditorApp {
    pub(crate) session: SharedSession,
    pub(crate) plugins: Vec<PluginRow>,
    pub(crate) active: Option<u64>,
    pub(crate) patch: Option<u64>,
    pub(crate) selection: Selection,
    pub(crate) busy: Option<BusyJob>,
    pub(crate) undo: Vec<HistoryEntry>,
    pub(crate) redo: Vec<HistoryEntry>,
    pub(crate) dirty_handles: BTreeSet<u64>,
    /// Edited, unsaved records per plugin (blue in the tree until saved).
    pub(crate) dirty_records: BTreeMap<u64, BTreeSet<u32>>,
    pub(crate) content_revision: u64,
    /// Session caches to drop once the lock is free; `None` drops all.
    pub(crate) pending_invalidations: Vec<Option<u32>>,
    pub(crate) messages: Vec<String>,
    pub(crate) latest_error: Option<String>,
    // Warm-up facts per plugin, read by the tree, slots and tooltips.
    pub(crate) cached_groups: HashMap<u64, Vec<(String, usize)>>,
    pub(crate) plugin_record_counts: HashMap<u64, usize>,
    pub(crate) plugin_masters: HashMap<u64, Vec<String>>,
    pub(crate) plugin_flags: HashMap<u64, u32>,
    pub(crate) default_game: String,
    pub(crate) game_paths: Option<crate::loading::GamePathTable>,
    pub(crate) schema_preload_started: HashSet<String>,
    pub(crate) save_backup: bool,
    pub(crate) p: Panels,
}

#[derive(Default)]
pub struct Panels {
    pub save_popup_requested: bool,
    pub save_entries: Vec<crate::save_export::SaveEntry>,
    pub close_popup_handle: Option<u64>,
    pub close_popup_requested: bool,
    pub exit_popup_active: bool,
    pub conflict_scan: Option<Arc<ConflictScan>>,
    pub scan_complete: bool,
    pub conflict_filter_text: String,
    pub conflict_filter_signature: String,
    pub conflict_only_mergeable: bool,
    pub validation_report: Option<Arc<ValidationReport>>,
    pub validation_target_handle: Option<u64>,
    pub search_field: String,
    pub filter_text: String,
    pub filter_signature: String,
    pub record_sort: String,
    pub sort_descending: bool,
    pub show_overview: bool,
    pub slots_cache: Option<(crate::nav_tree::SlotStamp, HashMap<u64, crate::navigation::SessionSlot>)>,
    #[allow(clippy::type_complexity)]
    pub scan_counts_cache: Option<(Arc<ConflictScan>, Arc<(HashMap<u64, usize>, HashMap<u64, usize>, HashMap<u64, usize>)>)>,
    pub group_records: HashMap<GroupKey, Vec<RecordSummary>>,
    pub group_generations: HashMap<GroupKey, u64>,
    pub group_jobs: HashMap<GroupKey, Worker<(), Vec<RecordSummary>>>,
    pub group_errors: HashMap<GroupKey, String>,
    pub known_group_types: HashMap<GroupKey, BTreeSet<String>>,
    pub filtered: HashMap<GroupKey, (FilterStamp, Vec<RecordSummary>)>,
    pub filter_jobs: HashMap<GroupKey, Worker<FilterStamp, Vec<RecordSummary>>>,
    pub filter_errors: HashMap<GroupKey, (FilterStamp, String)>,
    pub selection_generation: u64,
    pub selection_job: Option<crate::selection::SelectionJob>,
    pub record_cache: VecDeque<(crate::selection::SelectionKey, Vec<RecordDocument>, Vec<ComparisonRow>)>,
    pub auto_scan: Option<Worker<ViewStamp, ConflictScan>>,
    pub auto_rescan_pending: bool,
    pub auto_scan_rejected: bool,
    pub auto_deferred: bool,
    pub analysis: Option<Worker<(), AnalysisStep>>,
    pub analysis_queue: VecDeque<Vec<String>>,
    pub analysis_completed: usize,
    pub analysis_total: usize,
    pub analysis_stamp: Option<ViewStamp>,
    pub analysis_label: String,
    pub analysis_cancelled: bool,
    pub analysis_cancel: Arc<AtomicBool>,
    pub analyzed_types: BTreeSet<String>,
    pub validation_summary: String,
    pub overview_query: String,
    pub overview_scope_active: bool,
    pub overview_status: String,
    pub overview_cache: Option<(OverviewStamp, Vec<usize>)>,
    pub overview_job: Option<Worker<OverviewStamp, OverviewResult>>,
    pub overview_error: Option<(OverviewStamp, String)>,
    pub overview_totals: Option<(usize, (usize, usize))>,
    pub popup_request: Option<&'static str>,
    pub change_fid_source: Option<(u64, u32)>,
    pub change_fid_text: String,
    pub renumber_target: Option<u64>,
    pub renumber_text: String,
    pub inject_source: Option<u64>,
    pub inject_target: Option<u64>,
    pub add_masters_target: Option<u64>,
    pub add_masters_selected: BTreeSet<String>,
    pub reachable_set: Option<Arc<HashSet<u32>>>,
    pub orphan_form_ids: HashSet<u32>,
    pub patch_popup_name: String,
    /// `(source handle, source FormID, as_new, deep)` waiting for a new patch plugin.
    pub pending_copy: Option<(u64, u32, bool, bool)>,
    /// Conflicts ticked for the patch, keyed by the winner's `(handle, FormID)`.
    pub conflict_selected: BTreeSet<(u64, u32)>,
    pub field_filter: String,
    pub differences_only: bool,
    /// Source JSON of `(handle, FormID)`, loaded on request.
    pub raw_record_text: Option<((u64, u32), String)>,
    /// Array page per widget id.
    pub array_pages: HashMap<String, usize>,
    pub reference_job: Option<Worker<crate::info_tabs::referenced_by::ReferenceKey, Vec<crate::info_tabs::referenced_by::Reference>>>,
    pub references: Option<(crate::info_tabs::referenced_by::ReferenceKey, Vec<crate::info_tabs::referenced_by::Reference>)>,
    pub header_cache: HashMap<u64, esp_authoring_core::plugin_api::HeaderView>,
    pub header_jobs: HashMap<u64, Worker<(), esp_authoring_core::plugin_api::HeaderView>>,
}

impl EspEditorApp {
    pub fn new(options: SessionOptions) -> Self {
        let default_game = options.default_game.clone();
        let game_paths: Option<crate::loading::GamePathTable> = None;
        Self {
            session: Arc::new(RwLock::new(EditorSession::new(SessionOptions { auto_scan_conflicts: false, ..options }))),
            plugins: Vec::new(),
            active: None,
            patch: None,
            selection: Selection::default(),
            busy: None,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty_handles: BTreeSet::new(),
            dirty_records: BTreeMap::new(),
            content_revision: 0,
            pending_invalidations: Vec::new(),
            messages: Vec::new(),
            latest_error: None,
            cached_groups: HashMap::new(),
            plugin_record_counts: HashMap::new(),
            plugin_masters: HashMap::new(),
            plugin_flags: HashMap::new(),
            default_game,
            game_paths,
            schema_preload_started: HashSet::new(),
            save_backup: true,
            p: Panels {
                search_field: crate::navigation::SEARCH_FIELDS[0].into(),
                record_sort: crate::navigation::RECORD_SORTS[0].into(),
                overview_status: crate::overview::STATUS_OPTIONS[0].into(),
                validation_summary: "(no check run yet)".into(),
                patch_popup_name: crate::patch_ui::DEFAULT_PATCH_NAME.into(),
                ..Panels::default()
            },
        }
    }

    pub fn session(&self) -> &SharedSession {
        &self.session
    }

    pub fn plugins(&self) -> &[PluginRow] {
        &self.plugins
    }

    pub fn plugin(&self, handle: u64) -> Option<&PluginRow> {
        self.plugins.iter().find(|p| p.handle == handle)
    }

    pub fn plugin_infos(&self) -> Vec<PluginInfo> {
        self.plugins.iter().map(PluginRow::info).collect()
    }

    pub fn active_plugin(&self) -> Option<&PluginRow> {
        self.plugin(self.active?)
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    pub fn latest_error(&self) -> Option<&str> {
        self.latest_error.as_deref()
    }

    pub fn dirty_handles(&self) -> &BTreeSet<u64> {
        &self.dirty_handles
    }

    /// Re-reads the plugin list, active and patch handles. Call only when no write job is running.
    pub(crate) fn refresh_plugins(&mut self) {
        let session = self.session.read().unwrap_or_else(|e| e.into_inner());
        self.plugins = session
            .plugins()
            .iter()
            .map(|p| PluginRow {
                handle: p.handle,
                path: p.path.clone(),
                game: p.game.clone(),
                is_master: p.is_master,
                load_order_index: p.load_order_index,
                plugin_name: p.plugin_name.clone(),
            })
            .collect();
        self.patch = session.patch_handle();
        if self.active.is_none_or(|h| !self.plugins.iter().any(|p| p.handle == h)) {
            self.active = session.active().map(|p| p.handle);
        }
    }

    pub(crate) fn view_stamp(&self) -> (u64, Vec<(u64, usize, String)>) {
        (self.content_revision, self.plugins.iter().map(|p| (p.handle, p.load_order_index, p.plugin_name.clone())).collect())
    }

    pub(crate) fn invalidate_session(&mut self, form_id: Option<u32>) {
        self.pending_invalidations.push(form_id);
        self.flush_invalidations();
    }

    pub(crate) fn flush_invalidations(&mut self) {
        if self.pending_invalidations.is_empty() {
            return;
        }
        let Ok(mut session) = self.session.try_write() else { return };
        for item in self.pending_invalidations.drain(..) {
            match item {
                Some(form_id) => session.invalidate_form_id(form_id),
                None => session.invalidate_cache(),
            }
        }
    }

    pub fn show_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        log::error!("{message}");
        self.latest_error = Some(message.clone());
        self.add_message(message);
    }

    pub fn add_message(&mut self, message: impl Into<String>) {
        self.messages.push(message.into());
        if self.messages.len() > MAX_MESSAGES {
            let excess = self.messages.len() - MAX_MESSAGES;
            self.messages.drain(..excess);
        }
    }

    /// Joins workers before closing handles: never close a handle under a worker still using it.
    pub fn cleanup(&mut self) {
        self.busy = None;
        if let Ok(mut session) = self.session.write() {
            session.close_all();
        }
        self.plugins.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_capped_and_errors_are_remembered() {
        let mut app = EspEditorApp::new(SessionOptions::default());
        for i in 0..510 {
            app.add_message(format!("m{i}"));
        }
        app.show_error("boom");
        assert_eq!(app.messages().len(), 500);
        assert_eq!(app.messages().last().unwrap(), "boom");
        assert_eq!(app.latest_error(), Some("boom"));
    }

    #[test]
    fn invalidations_wait_for_the_lock() {
        let mut app = EspEditorApp::new(SessionOptions::default());
        let session = app.session.clone();
        let guard = session.read().unwrap();
        app.invalidate_session(Some(0x800));
        assert_eq!(app.pending_invalidations, vec![Some(0x800)]);
        drop(guard);
        app.flush_invalidations();
        assert!(app.pending_invalidations.is_empty());
    }
}
