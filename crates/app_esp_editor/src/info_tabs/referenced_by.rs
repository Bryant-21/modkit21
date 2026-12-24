//! References load on a worker under the session read lock; a result for another record or view is dropped.

use dear_app::imgui::{ListClipper, Ui};

use crate::jobs::Worker;
use crate::state::EspEditorApp;

/// `(handle, FormID, view stamp)` of the record whose references were asked for.
pub type ReferenceKey = (u64, u32, (u64, Vec<(u64, usize, String)>));
pub type Reference = (u64, u32, String);

pub fn reference_label(plugin_name: &str, form_id: u32, editor_id: Option<&str>) -> String {
    match editor_id.filter(|e| !e.is_empty()) {
        Some(editor_id) => format!("{plugin_name}  {form_id:08X}  {editor_id}"),
        None => format!("{plugin_name}  {form_id:08X}"),
    }
}

impl EspEditorApp {
    fn reference_key(&self) -> Option<ReferenceKey> {
        Some((self.selection.plugin_handle?, self.selection.record.as_ref()?.form_id, self.view_stamp()))
    }

    fn request_references(&mut self, key: ReferenceKey) {
        let (session, (handle, form_id)) = (self.session.clone(), (key.0, key.1));
        let names: Vec<(u64, String)> = self.plugins.iter().map(|p| (p.handle, p.plugin_name.clone())).collect();
        self.p.reference_job = Some(Worker::spawn(key, "References", move || {
            let refs = session.read().map_err(|e| e.to_string())?.referencing(form_id, Some(handle));
            Ok(refs
                .into_iter()
                .map(|(h, fid)| {
                    let name = names.iter().find(|(n, _)| *n == h).map_or("?", |(_, n)| n.as_str());
                    let editor_id = EspEditorApp::record_at(h, fid).and_then(|r| r.editor_id);
                    (h, fid, reference_label(name, fid, editor_id.as_deref()))
                })
                .collect())
        }));
    }

    pub(crate) fn poll_references(&mut self) {
        let Some(result) = self.p.reference_job.as_mut().and_then(Worker::take) else { return };
        let key = self.p.reference_job.take().expect("taken above").stamp.clone();
        if Some(&key) != self.reference_key().as_ref() {
            return;
        }
        match result {
            Ok(refs) => self.p.references = Some((key, refs)),
            Err(err) => self.show_error(format!("Unable to load references: {err}")),
        }
    }

    pub(crate) fn draw_referenced_by_tab(&mut self, ui: &Ui) {
        let Some(key) = self.reference_key() else {
            ui.text_disabled("Select a record to see references.");
            return;
        };
        let current = self.p.references.as_ref().filter(|(k, _)| *k == key).map(|(_, refs)| refs.clone());
        let Some(refs) = current else {
            if self.p.reference_job.as_ref().is_none_or(|j| j.stamp != key) {
                self.request_references(key);
            }
            ui.text_disabled("Loading references...");
            return;
        };
        ui.text(format!("References to file FormID {:08X}: {}", key.1, refs.len()));
        ui.separator();
        let mut go_to = None;
        let mut clipper = ListClipper::new(refs.len()).begin(ui);
        while clipper.step() {
            for (handle, form_id, label) in &refs[clipper.display_start()..clipper.display_end()] {
                if ui.selectable(format!("{label}##ref_{handle}_{form_id}")) {
                    go_to = Some((*handle, *form_id));
                }
            }
        }
        if let Some((handle, form_id)) = go_to
            && let Some(record) = EspEditorApp::record_at(handle, form_id)
        {
            self.select_record(handle, record);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::FixtureSession;
    use esp_authoring_core::plugin_api::RecordSummary;

    #[test]
    fn references_load_for_the_selected_record_only() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        app.selection.plugin_handle = Some(base);
        app.selection.record = Some(RecordSummary { form_id: 0x800, signature: "MISC".into(), editor_id: None });
        let key = app.reference_key().unwrap();
        app.request_references(key.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.p.reference_job.is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll();
        }
        assert!(app.p.references.as_ref().is_some_and(|(k, _)| *k == key), "{:?}", app.latest_error());
        let revision = key.2.0;
        app.request_references(key);
        app.content_revision += 1;
        while app.p.reference_job.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll();
        }
        assert!(app.p.references.as_ref().is_some_and(|(k, _)| k.2.0 == revision), "a stale result is dropped");
    }
}
