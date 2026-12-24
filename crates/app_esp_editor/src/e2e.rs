//! End-to-end workflow on the fixture plugins: open a folder, search, select, edit, undo/redo,
//! scan conflicts, build a patch, save, then reopen and check what landed on disk.

use std::time::{Duration, Instant};

use esp_authoring_core::editor::fields::FieldValue;
use esp_authoring_core::plugin_api::RecordSummary;

use crate::record_view::load_document;
use crate::state::EspEditorApp;
use crate::test_support::{FixtureSession, wait_idle};

fn wait_until(app: &mut EspEditorApp, done: impl Fn(&EspEditorApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(app) {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(2));
        app.poll();
    }
}

fn handle(app: &EspEditorApp, name: &str) -> u64 {
    app.plugins().iter().find(|p| p.plugin_name == name).unwrap_or_else(|| panic!("{name} loaded")).handle
}

fn data_value(app: &EspEditorApp) -> FieldValue {
    let doc = app.selection.document().expect("record loaded");
    doc.fields.iter().find(|f| f.signature == "DATA").unwrap().components[0].value.clone()
}

#[test]
fn open_search_edit_patch_save_and_reopen() {
    let fx = FixtureSession::new();
    let mut app = EspEditorApp::new(fx.options());
    assert!(app.open_paths(&[fx.dir.path().to_path_buf()]));
    wait_idle(&mut app);
    assert_eq!(app.plugins().len(), 4, "{:?}", app.latest_error());
    let patch = handle(&app, "E1Patch.esp");

    let key = (patch, "MISC".to_owned());
    app.fetch_group(&key);
    wait_until(&mut app, |a| a.p.group_jobs.is_empty());
    app.p.search_field = "Editor ID".into();
    app.p.filter_text = "fixture".into();
    wait_until(&mut app, |a| a.p.filter_jobs.is_empty());
    let hits = app.filter_group_records(&key).unwrap();
    let record = hits.iter().find(|r| r.form_id == 0x800).cloned().expect("B21_Fixture matches");

    app.select_record(patch, record);
    wait_until(&mut app, |a| a.p.selection_job.is_none());
    assert_eq!(app.selection.documents.len(), 2);
    let idx = app.selection.document().unwrap().fields.iter().position(|f| f.signature == "DATA").unwrap();
    let mut fld = app.selection.document().unwrap().fields[idx].clone();
    fld.components[0].value = FieldValue::Int(42);
    app.commit_field(idx, fld);
    assert_eq!(data_value(&app), FieldValue::Int(42));
    app.undo();
    assert_eq!(data_value(&app), FieldValue::Int(5));
    app.redo();
    assert_eq!(data_value(&app), FieldValue::Int(42));
    assert!(app.dirty_handles().contains(&patch));

    app.run_conflict_scan();
    wait_idle(&mut app);
    let scan = app.p.conflict_scan.clone().expect("scan ran");
    assert!(!scan.is_empty());
    app.p.conflict_selected = scan.reports().iter().map(|r| (r.winner().plugin_handle, r.winner().form_id)).collect();
    app.create_patch("B21_E2E");
    wait_idle(&mut app);
    let target = app.patch.expect("patch target");
    app.p.conflict_scan = Some(scan);
    app.add_selected_to_patch(false);
    wait_idle(&mut app);
    assert!(app.latest_error().is_none(), "{:?}", app.latest_error());

    app.save_backup = false;
    app.p.save_entries = vec![crate::save_export::SaveEntry {
        handle: patch,
        plugin_name: "E1Patch.esp".into(),
        path: fx.path("E1Patch.esp"),
        selected: true,
    }];
    app.execute_save_selected();
    wait_idle(&mut app);
    app.active = Some(target);
    app.save_active(true, Some(fx.path("B21_E2E.esp")));
    wait_idle(&mut app);
    assert!(app.latest_error().is_none(), "{:?}", app.latest_error());
    assert!(app.dirty_handles().is_empty(), "{:?}", app.dirty_handles());
    assert_eq!(app.plugin(target).unwrap().plugin_name, "B21_E2E.esp", "the rename survives the refresh");
    app.cleanup();

    let mut again = EspEditorApp::new(fx.options());
    assert!(again.open_paths(&[fx.dir.path().to_path_buf()]));
    wait_idle(&mut again);
    assert_eq!(again.plugins().len(), 5, "{:?}", again.latest_error());
    let reopened = again.plugin(handle(&again, "E1Patch.esp")).unwrap().info();
    let summary = RecordSummary { form_id: 0x800, signature: "MISC".into(), editor_id: None };
    let doc = load_document(&reopened, &summary).unwrap();
    assert_eq!(doc.fields.iter().find(|f| f.signature == "DATA").unwrap().components[0].value, FieldValue::Int(42));
    let patch_groups = crate::loading::warmup(handle(&again, "B21_E2E.esp")).groups;
    assert!(patch_groups.iter().map(|g| g.1).sum::<usize>() >= 1, "winners saved into the patch");
    again.cleanup();
}
