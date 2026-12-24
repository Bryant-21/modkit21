//! Conflict scans, batched override analysis and validation.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use esp_authoring_core::editor::validate::validate;
use esp_authoring_core::editor::{ConflictScan, ConflictScanner};
use esp_authoring_core::plugin_runtime as rt;

use crate::jobs::Worker;
use crate::state::{EspEditorApp, SharedSession};

/// Sessions above this many records scan on request: a full scan holds the native store lock.
pub const AUTO_SCAN_MAX_RECORDS: usize = 100_000;
/// Record types per analysis batch.
pub const ANALYSIS_BATCH: usize = 8;

pub type ViewStamp = (u64, Vec<(u64, usize, String)>);

pub enum AnalysisStep {
    Inventory(BTreeMap<String, usize>),
    Batch(ConflictScan),
}

fn scan(session: &SharedSession, signatures: Option<Vec<String>>, cancel: Option<Arc<AtomicBool>>) -> Result<ConflictScan, String> {
    let session = session.read().map_err(|e| e.to_string())?;
    ConflictScanner.scan(&session, signatures.as_deref(), cancel.as_deref()).map_err(|e| e.to_string())
}

impl EspEditorApp {
    /// Restarts the background scan after the load order changed; deferred for very large sessions.
    pub fn start_auto_conflict_scan(&mut self) {
        self.p.conflict_scan = None;
        self.p.auto_deferred = self.plugin_record_counts.values().sum::<usize>() > AUTO_SCAN_MAX_RECORDS;
        if self.p.auto_deferred || self.plugins.is_empty() {
            self.p.auto_rescan_pending = false;
            return;
        }
        if self.p.auto_scan.as_ref().is_some_and(|w| !w.is_done()) {
            self.p.auto_rescan_pending = true;
            return;
        }
        self.p.auto_rescan_pending = false;
        self.p.auto_scan_rejected = false;
        let session = self.session.clone();
        self.p.auto_scan = Some(Worker::spawn(self.view_stamp(), "Conflict scan", move || scan(&session, None, None)));
    }

    pub(crate) fn poll_auto_scan(&mut self) {
        let Some(result) = self.p.auto_scan.as_mut().and_then(Worker::take) else { return };
        let stamp = self.p.auto_scan.take().expect("taken above").stamp.clone();
        match result {
            Ok(scan) if !self.p.auto_rescan_pending && !self.p.auto_scan_rejected && stamp == self.view_stamp() => {
                log::info!("Auto-scan: {} conflict(s)", scan.len());
                self.p.conflict_scan = Some(Arc::new(scan));
                self.p.scan_complete = true;
            }
            Ok(_) => {}
            Err(err) => self.show_error(format!("Conflict scan failed: {err}")),
        }
        if self.p.auto_rescan_pending {
            self.start_auto_conflict_scan();
        }
    }

    pub fn run_conflict_scan(&mut self) {
        if self.is_busy() || self.plugins.is_empty() {
            return;
        }
        self.p.auto_deferred = false;
        self.cancel_override_analysis();
        let session = self.session.clone();
        self.start_background("Scanning conflicts...", move || scan(&session, None, None), |app, result| match result {
            Err(err) => app.show_error(format!("Conflict scan failed: {err}")),
            Ok(scan) => {
                log::info!("Conflict scan: {} conflict(s)", scan.len());
                app.p.conflict_scan = Some(Arc::new(scan));
                app.p.scan_complete = true;
            }
        });
    }

    pub fn analysis_running(&self) -> bool {
        self.p.analysis.is_some()
    }

    pub fn start_override_analysis(&mut self) {
        if self.p.analysis.is_some() || self.is_busy() || self.plugins.is_empty() {
            return;
        }
        self.p.analysis_stamp = Some(self.view_stamp());
        self.p.analysis_completed = 0;
        self.p.analysis_total = 0;
        self.p.analysis_cancelled = false;
        self.p.analysis_cancel = Arc::new(AtomicBool::new(false));
        self.p.analysis_label = "Reading record types".into();
        self.p.analysis_queue.clear();
        self.p.auto_rescan_pending = false;
        self.p.auto_scan_rejected = true;
        let handles: Vec<u64> = self.plugins.iter().map(|p| p.handle).collect();
        self.p.analysis = Some(Worker::spawn((), "Override analysis", move || {
            let mut counts = BTreeMap::new();
            for handle in handles {
                for (sig, n) in rt::plugin_handle_record_counts_native(handle).map_err(|e| e.to_string())? {
                    *counts.entry(sig).or_insert(0) += n;
                }
            }
            Ok(AnalysisStep::Inventory(counts))
        }));
    }

    pub fn cancel_override_analysis(&mut self) {
        if self.p.analysis.is_none() && self.p.analysis_queue.is_empty() {
            return;
        }
        self.p.analysis_cancelled = true;
        self.p.analysis_cancel.store(true, Ordering::Relaxed);
        self.p.analysis_queue.clear();
        self.p.analysis_label = if self.p.analysis.is_some() { "Cancelled; current read finishes safely" } else { "Cancelled" }.into();
    }

    pub(crate) fn poll_analysis(&mut self) {
        let Some(result) = self.p.analysis.as_mut().and_then(Worker::take) else { return };
        self.p.analysis = None;
        if self.p.analysis_cancelled || self.p.analysis_stamp.as_ref() != Some(&self.view_stamp()) {
            self.p.analysis_queue.clear();
            self.p.analysis_label = if self.p.analysis_cancelled { "Cancelled" } else { "Records or load order changed; analyze again" }.into();
            return;
        }
        match result {
            Err(err) => {
                self.p.analysis_queue.clear();
                self.p.analysis_label = "Analysis failed".into();
                return self.show_error(format!("Override analysis failed: {err}"));
            }
            Ok(AnalysisStep::Inventory(counts)) => {
                let signatures: Vec<String> = counts.into_keys().collect();
                self.p.analysis_queue = signatures.chunks(ANALYSIS_BATCH).map(<[String]>::to_vec).collect();
                self.p.analysis_total = self.p.analysis_queue.len();
                self.p.conflict_scan = Some(Arc::new(ConflictScan::default()));
                self.p.scan_complete = false;
                self.p.analyzed_types.clear();
            }
            Ok(AnalysisStep::Batch(batch)) => {
                let mut merged = self.p.conflict_scan.as_deref().cloned().unwrap_or_default();
                merged.merge(batch);
                self.p.conflict_scan = Some(Arc::new(merged));
                self.p.analysis_completed += 1;
            }
        }
        if let Some(batch) = self.p.analysis_queue.pop_front() {
            self.p.analyzed_types.extend(batch.iter().cloned());
            self.p.analysis_label = format!("Reading {}", batch.join(", "));
            let (session, cancel) = (self.session.clone(), self.p.analysis_cancel.clone());
            self.p.analysis = Some(Worker::spawn((), "Override analysis", move || scan(&session, Some(batch), Some(cancel)).map(AnalysisStep::Batch)));
        } else {
            self.p.scan_complete = true;
            self.p.analysis_label = "Analysis complete".into();
        }
    }

    /// "Check for Errors" on `handle`, or the active plugin.
    pub fn run_validation(&mut self, handle: Option<u64>) {
        if self.is_busy() {
            return;
        }
        let Some(target) = handle.or(self.active).and_then(|h| self.plugin(h)).cloned() else {
            return self.show_error("Check for errors failed: no active plugin");
        };
        let session = self.session.clone();
        let handle = target.handle;
        self.start_background(
            format!("Checking {} for errors...", target.plugin_name),
            move || validate(&*session.read().map_err(|e| e.to_string())?, Some(handle)).map_err(|e| e.to_string()),
            move |app, result| match result {
                Err(err) => app.show_error(format!("Check for errors failed: {err}")),
                Ok(report) => {
                    app.p.validation_summary = format!("{} issue(s) in {}", report.len(), target.plugin_name);
                    app.p.validation_report = Some(Arc::new(report));
                    app.p.validation_target_handle = Some(handle);
                    let summary = app.p.validation_summary.clone();
                    app.add_message(format!("Check for errors: {summary}"));
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FixtureSession;

    fn wait_workers(app: &mut EspEditorApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while app.p.analysis.is_some() || app.p.auto_scan.is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll();
        }
    }

    #[test]
    fn auto_scan_after_load_and_stale_result_is_rescanned() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        app.start_auto_conflict_scan();
        app.start_auto_conflict_scan();
        assert!(app.p.auto_rescan_pending, "a running scan queues a rescan");
        wait_workers(&mut app);
        let scan = app.p.conflict_scan.clone().expect("rescan landed");
        assert!(!scan.is_empty() && app.p.scan_complete);
    }

    #[test]
    fn batched_analysis_equals_a_full_scan() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        app.start_override_analysis();
        wait_workers(&mut app);
        assert_eq!(app.p.analysis_label, "Analysis complete");
        assert!(app.p.analysis_total >= 1 && app.p.analysis_completed == app.p.analysis_total);
        let batched = app.p.conflict_scan.clone().unwrap();
        let full = ConflictScanner.scan(&app.session().read().unwrap(), None, None).unwrap();
        assert_eq!(batched.len(), full.len());
    }

    #[test]
    fn cancelled_or_stale_analysis_never_applies() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        app.start_override_analysis();
        app.cancel_override_analysis();
        wait_workers(&mut app);
        assert_eq!(app.p.analysis_label, "Cancelled");
        assert!(app.p.conflict_scan.is_none());
        app.start_override_analysis();
        app.content_revision += 1;
        wait_workers(&mut app);
        assert_eq!(app.p.analysis_label, "Records or load order changed; analyze again");
    }
}
