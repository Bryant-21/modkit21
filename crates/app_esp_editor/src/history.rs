//! Undo/redo of record edits.

use esp_authoring_core::RecordView;
use esp_authoring_core::SubrecordView;
use esp_authoring_core::editor::fields::{FieldKind, decode_record};
use esp_authoring_core::plugin_api::RecordSummary;
use esp_authoring_core::plugin_runtime as rt;

use crate::record_view::{RecordDocument, comparison_rows, edit_reason};
use crate::state::{EspEditorApp, HistoryEntry};

pub const HISTORY_LIMIT: usize = 100;

pub fn redecode(doc: &mut RecordDocument) {
    // Decodes with "has an LSTRING field" rather than the header flag.
    let is_localized = doc.fields.iter().any(|f| f.kind == FieldKind::LString);
    let view = RecordView {
        signature: doc.summary.signature.clone(),
        form_id: Some(doc.summary.form_id),
        raw_form_id: Some(doc.summary.form_id),
        form_version: None,
        editor_id: doc.summary.editor_id.clone(),
        subrecords: doc.subrecords.iter().map(|(sig, data, _)| SubrecordView { signature: sig.clone(), data: data.clone() }).collect(),
        children: None,
    };
    if let Ok(fields) = decode_record(&view, &doc.game, is_localized) {
        doc.fields = fields;
    }
    doc.edit_errors = doc.fields.iter().map(|f| edit_reason(f, doc.is_localized)).collect();
}

impl EspEditorApp {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        self.restore_history(true);
    }

    pub fn redo(&mut self) {
        self.restore_history(false);
    }

    pub(crate) fn push_undo(&mut self, entry: HistoryEntry) {
        self.undo.push(entry);
        let excess = self.undo.len().saturating_sub(HISTORY_LIMIT);
        self.undo.drain(..excess);
        self.redo.clear();
    }

    pub(crate) fn drop_history_for(&mut self, handle: u64) {
        self.undo.retain(|e| e.0 != handle);
        self.redo.retain(|e| e.0 != handle);
    }

    fn restore_history(&mut self, from_undo: bool) {
        let source = if from_undo { &self.undo } else { &self.redo };
        let Some((handle, form_id, payload)) = source.last().cloned() else { return };
        if self.is_busy() {
            return;
        }
        let swapped = (|| {
            let current = rt::plugin_handle_record_subrecords_no_py(handle, form_id).map_err(|e| e.to_string())?;
            let current = current.ok_or("Record is no longer available")?;
            let ok = rt::plugin_handle_set_record_subrecords_no_py(handle, form_id, payload.clone()).map_err(|e| e.to_string())?;
            if !ok {
                return Err("Record is no longer available".to_owned());
            }
            Ok::<_, String>(current)
        })();
        let current = match swapped {
            Ok(current) => current,
            Err(err) => return self.show_error(format!("Unable to restore edit: {err}")),
        };
        let (source, target) = if from_undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        source.pop();
        target.push((handle, form_id, current));
        if let Some(doc) = self.selection.document_mut()
            && (doc.handle, doc.summary.form_id) == (handle, form_id)
        {
            doc.subrecords = payload;
            redecode(doc);
        }
        self.after_record_edit(handle, form_id);
    }

    pub(crate) fn after_record_edit(&mut self, handle: u64, form_id: u32) {
        self.dirty_handles.insert(handle);
        self.dirty_records.entry(handle).or_default().insert(form_id);
        self.content_revision += 1;
        self.invalidate_session(None);
        self.p.record_cache.clear();
        self.p.raw_record_text = None;
        // Pre-edit conflict colours are stale; rescans run on request, not per keystroke.
        self.p.conflict_scan = None;
        self.p.scan_complete = false;
        self.cancel_override_analysis();
        let summary = match rt::plugin_handle_record_summary_no_py(handle, form_id) {
            Ok(summary) => summary.map(|(form_id, signature, editor_id)| RecordSummary { form_id, signature, editor_id }),
            Err(err) => {
                self.show_error(format!("Edit applied, but record label could not refresh: {err}"));
                None
            }
        };
        if let Some(summary) = &summary {
            self.refresh_group_label(handle, summary);
        }
        if self.selection.plugin_handle == Some(handle)
            && self.selection.record.as_ref().is_some_and(|r| r.form_id == form_id)
            && let Some(summary) = summary.clone()
        {
            self.selection.record = Some(summary.clone());
            if let Some(doc) = self.selection.document_mut() {
                doc.summary = summary;
            }
        }
        if self.selection.document.is_some() {
            self.selection.comparison = comparison_rows(&self.selection.documents);
            self.selection.differences = differences(&self.selection.comparison);
        }
    }
}

pub fn differences(rows: &[crate::record_view::ComparisonRow]) -> Vec<crate::record_view::ComparisonRow> {
    rows.iter().filter(|(_, _, values)| values.iter().any(|v| *v != values[0])).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FixtureSession, misc_data};

    #[test]
    fn undo_and_redo_swap_payloads_and_mark_dirty() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        let before = rt::plugin_handle_record_subrecords_no_py(base, 0x800).unwrap().unwrap();
        let mut edited = before.clone();
        edited[2].1 = misc_data(42);
        assert!(rt::plugin_handle_set_record_subrecords_no_py(base, 0x800, edited.clone()).unwrap());
        app.push_undo((base, 0x800, before.clone()));
        app.after_record_edit(base, 0x800);
        assert!(app.dirty_handles.contains(&base));

        app.undo();
        assert_eq!(rt::plugin_handle_record_subrecords_no_py(base, 0x800).unwrap().unwrap(), before);
        assert!(!app.can_undo() && app.can_redo());
        app.redo();
        assert_eq!(rt::plugin_handle_record_subrecords_no_py(base, 0x800).unwrap().unwrap(), edited);
        assert!(app.can_undo() && !app.can_redo());
    }

    #[test]
    fn undo_of_missing_record_reports_and_keeps_stack() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        app.push_undo((base, 0x999, Vec::new()));
        app.undo();
        assert_eq!(app.latest_error(), Some("Unable to restore edit: Record is no longer available"));
        assert!(app.can_undo());
    }

    #[test]
    fn history_is_bounded_and_new_edit_clears_redo() {
        let mut app = EspEditorApp::new(Default::default());
        app.redo.push((1, 1, Vec::new()));
        for i in 0..150 {
            app.push_undo((1, i, Vec::new()));
        }
        assert_eq!(app.undo.len(), HISTORY_LIMIT);
        assert_eq!(app.undo[0].1, 50);
        assert!(app.redo.is_empty());
    }
}
