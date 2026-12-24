use esp_authoring_core::plugin_api::RecordSummary;

use crate::history::differences;
use crate::jobs::Worker;
use crate::record_view::{ComparisonRow, RecordDocument, comparison_rows, load_comparison};
use crate::state::{EspEditorApp, Selection};

/// `(handle, form_id, view stamp)`.
pub type SelectionKey = (u64, u32, (u64, Vec<(u64, usize, String)>));
pub type Loaded = (Vec<RecordDocument>, Vec<ComparisonRow>);
pub type SelectionJob = Worker<(u64, SelectionKey), Loaded>;

const RECORD_CACHE: usize = 24;

impl EspEditorApp {
    pub fn select_record(&mut self, handle: u64, record: RecordSummary) {
        let same = self.selection.plugin_handle == Some(handle) && self.selection.record.as_ref().is_some_and(|r| r.form_id == record.form_id);
        if same && (self.selection.document.is_some() || self.p.selection_job.is_some()) {
            return;
        }
        if self.plugin(handle).is_none() {
            return;
        }
        self.cancel_selection();
        self.active = Some(handle);
        self.selection = Selection { plugin_handle: Some(handle), record: Some(record), ..Selection::default() };
        self.on_selection_changed();
        self.request_selection();
    }

    /// Hook for panels that cache per-record state (source text, references, array pages).
    pub(crate) fn on_selection_changed(&mut self) {}

    pub fn cancel_selection(&mut self) {
        self.p.selection_generation += 1;
        self.p.selection_job = None;
        if self.selection.record.is_some() && self.selection.document.is_none() {
            self.selection.error = Some("Loading cancelled. Select the record to try again.".into());
        }
    }

    pub(crate) fn request_selection(&mut self) {
        let (Some(handle), Some(record)) = (self.selection.plugin_handle, self.selection.record.clone()) else { return };
        let Some(plugin) = self.plugin(handle).map(|p| p.info()) else { return };
        let key: SelectionKey = (handle, record.form_id, self.view_stamp());
        if let Some(pos) = self.p.record_cache.iter().position(|(k, ..)| *k == key) {
            let entry = self.p.record_cache.remove(pos).expect("position is valid");
            self.p.record_cache.push_back(entry.clone());
            return self.install_selection(entry.1, entry.2);
        }
        let plugins = self.plugin_infos();
        self.p.selection_job = Some(Worker::spawn((self.p.selection_generation, key), "Record load", move || {
            let documents = load_comparison(&plugins, &plugin, &record)?;
            let rows = comparison_rows(&documents);
            Ok((documents, rows))
        }));
    }

    pub(crate) fn install_selection(&mut self, documents: Vec<RecordDocument>, rows: Vec<ComparisonRow>) {
        let Some(index) = documents.iter().position(|d| Some(d.handle) == self.selection.plugin_handle) else {
            self.selection.error = Some("Selected record is missing from its plugin".into());
            return;
        };
        for doc in &documents {
            self.plugin_masters.insert(doc.handle, doc.masters.clone());
            self.plugin_flags.insert(doc.handle, doc.plugin_flags);
        }
        self.selection.differences = differences(&rows);
        self.selection.comparison = rows;
        self.selection.documents = documents;
        self.selection.document = Some(index);
        self.selection.error = None;
    }

    pub(crate) fn poll_selection(&mut self) {
        let Some(job) = self.p.selection_job.as_mut() else { return };
        let Some(result) = job.take() else { return };
        let (generation, key) = self.p.selection_job.take().expect("checked above").stamp.clone();
        if generation != self.p.selection_generation || key.2 != self.view_stamp() {
            return self.request_selection();
        }
        match result {
            Ok((documents, rows)) => {
                self.p.record_cache.push_back((key, documents.clone(), rows.clone()));
                while self.p.record_cache.len() > RECORD_CACHE {
                    self.p.record_cache.pop_front();
                }
                self.install_selection(documents, rows);
            }
            Err(err) => {
                self.selection.error = Some(err.clone());
                self.show_error(format!("Unable to load record: {err}"));
            }
        }
    }

    pub(crate) fn reload_selection_for(&mut self, handle: u64) {
        self.p.record_cache.clear();
        if self.selection.plugin_handle == Some(handle) {
            self.cancel_selection();
            self.selection.document = None;
            self.selection.documents.clear();
            self.selection.error = None;
            self.request_selection();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FixtureSession;

    pub(crate) fn wait_selection(app: &mut EspEditorApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.p.selection_job.is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll();
        }
    }

    fn summary(form_id: u32) -> RecordSummary {
        RecordSummary { form_id, signature: "MISC".into(), editor_id: Some("B21_Fixture".into()) }
    }

    #[test]
    fn selecting_loads_all_versions_on_a_worker() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        app.select_record(base, summary(0x800));
        assert!(app.p.selection_job.is_some() && app.selection.document().is_none());
        wait_selection(&mut app);
        let names: Vec<&str> = app.selection.documents.iter().map(|d| d.plugin_name.as_str()).collect();
        assert_eq!(names, ["E1Base.esm", "E1Patch.esp"]);
        assert_eq!(app.selection.document().unwrap().plugin_name, "E1Base.esm");
        assert!(app.selection.differences.iter().any(|r| r.1 == "  Value"));
        assert_eq!(app.active, Some(base));
    }

    #[test]
    fn stale_result_is_requested_again_and_cache_serves_repeats() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        app.select_record(base, summary(0x800));
        app.content_revision += 1;
        wait_selection(&mut app);
        assert!(app.selection.document().is_some(), "stale completion re-requested and then installed");
        let cached = app.p.record_cache.len();
        app.selection = Selection::default();
        app.select_record(base, summary(0x800));
        assert!(app.p.selection_job.is_none() && app.selection.document().is_some());
        assert_eq!(app.p.record_cache.len(), cached);
    }

    #[test]
    fn missing_record_reports_error_and_cancel_explains() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        app.select_record(base, summary(0x999));
        wait_selection(&mut app);
        assert_eq!(app.selection.error.as_deref(), Some("Record 00000999 is no longer available"));
        app.select_record(base, summary(0x801));
        app.cancel_selection();
        assert_eq!(app.selection.error.as_deref(), Some("Loading cancelled. Select the record to try again."));
    }
}
