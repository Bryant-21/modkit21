use esp_authoring_core::editor::fields::Field;
use esp_authoring_core::plugin_runtime as rt;

use crate::history::redecode;
use crate::record_view::encode_edit;
use crate::state::EspEditorApp;

impl EspEditorApp {
    /// Encodes `fld` as subrecord `idx` of the selected document and writes the record; the
    /// previous payload goes on the undo stack. A refused edit restores the decoded fields.
    pub fn commit_field(&mut self, idx: usize, fld: Field) {
        if self.is_busy() {
            return;
        }
        let Some(doc) = self.selection.document_mut() else { return };
        if idx >= doc.subrecords.len() {
            return;
        }
        if let Some(reason) = doc.edit_errors.get(idx).filter(|r| !r.is_empty()).cloned() {
            redecode(doc);
            return self.show_error(reason);
        }
        let name = fld.name.clone();
        let previous = doc.subrecords.clone();
        let payload = match encode_edit(&fld) {
            Ok(payload) => payload,
            Err(err) => {
                redecode(doc);
                return self.show_error(format!("Unable to edit {name}: {err}"));
            }
        };
        if payload == previous[idx].1 {
            doc.fields[idx] = fld;
            return;
        }
        let mut updated = previous.clone();
        updated[idx].1 = payload;
        let (handle, form_id) = (doc.handle, doc.summary.form_id);
        match rt::plugin_handle_set_record_subrecords_no_py(handle, form_id, updated.clone()) {
            Ok(true) => {}
            Ok(false) => {
                redecode(doc);
                return self.show_error(format!("Unable to edit {name}: Native record update was rejected"));
            }
            Err(err) => {
                redecode(doc);
                return self.show_error(format!("Unable to edit {name}: {err}"));
            }
        }
        doc.subrecords = updated;
        redecode(doc);
        self.push_undo((handle, form_id, previous));
        self.after_record_edit(handle, form_id);
    }
}

#[cfg(test)]
mod tests {
    use esp_authoring_core::editor::fields::{FieldKind, FieldValue};
    use esp_authoring_core::plugin_api::RecordSummary;

    use crate::test_support::FixtureSession;

    fn loaded(fx: &FixtureSession) -> crate::state::EspEditorApp {
        let mut app = fx.app();
        let patch = fx.handle(&app, "E1Patch.esp");
        app.select_record(patch, RecordSummary { form_id: 0x800, signature: "MISC".into(), editor_id: None });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.p.selection_job.is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll();
        }
        app
    }

    fn field_index(app: &crate::state::EspEditorApp, signature: &str) -> usize {
        app.selection.document().unwrap().fields.iter().position(|f| f.signature == signature).unwrap()
    }

    #[test]
    fn editing_a_struct_member_writes_the_record_and_undo_restores_it() {
        let fx = FixtureSession::new();
        let mut app = loaded(&fx);
        let idx = field_index(&app, "DATA");
        let mut fld = app.selection.document().unwrap().fields[idx].clone();
        assert_eq!(fld.kind, FieldKind::Struct);
        fld.components[0].value = FieldValue::Int(42);
        app.commit_field(idx, fld);
        assert!(app.latest_error().is_none(), "{:?}", app.latest_error());
        assert_eq!(app.selection.document().unwrap().fields[idx].components[0].value, FieldValue::Int(42));
        assert!(app.can_undo() && !app.can_redo());
        let patch = fx.handle(&app, "E1Patch.esp");
        assert!(app.dirty_records[&patch].contains(&0x800));
        app.undo();
        assert_eq!(app.selection.document().unwrap().fields[idx].components[0].value, FieldValue::Int(5));
        assert!(app.can_redo());
    }

    #[test]
    fn unchanged_payload_is_not_written_and_bad_text_is_refused() {
        let fx = FixtureSession::new();
        let mut app = loaded(&fx);
        let idx = field_index(&app, "EDID");
        let same = app.selection.document().unwrap().fields[idx].clone();
        app.commit_field(idx, same);
        assert!(!app.can_undo());
        let mut bad = app.selection.document().unwrap().fields[idx].clone();
        bad.value = FieldValue::Text("a\0b".into());
        app.commit_field(idx, bad);
        assert_eq!(app.latest_error(), Some("Unable to edit Editor ID: Text cannot contain a null character"));
        assert_eq!(app.selection.document().unwrap().fields[idx].value, FieldValue::Text("B21_Fixture".into()));
        assert!(!app.can_undo());
    }
}
