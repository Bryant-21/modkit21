use esp_authoring_core::plugin_api::RecordSummary;

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (fx, mut app) = super::fixture_app();
    let records: Vec<_> = (0..200u32)
        .map(|i| ("MISC", 0x800 + i, 0, vec![("EDID".to_owned(), format!("B21_Rec_{i:03}\0").into_bytes(), None)]))
        .collect();
    let path = crate::test_support::build_plugin(fx.dir.path(), "Many.esp", records, &[], 0);
    app.session().write().map_err(|e| anyhow::anyhow!("{e}"))?.load(&path, Some("fo4"), None)?;
    app.refresh_plugins();
    let handle = app.plugins().iter().find(|p| p.plugin_name == "Many.esp").map(|p| p.handle).unwrap_or_default();
    app.absorb_warmup(crate::loading::warmup(handle));
    let rows = esp_authoring_core::plugin_runtime::plugin_handle_group_record_summaries_native(handle, "MISC")?;
    let key = (handle, "MISC".to_owned());
    app.set_group_records(key.clone(), rows.into_iter().map(|(form_id, signature, editor_id)| RecordSummary { form_id, signature, editor_id }).collect());
    app.p.search_field = "Editor ID".into();
    app.p.filter_text = "rec_1".into();
    let visible = app.filter_group_records(&key).unwrap_or_default();
    anyhow::ensure!(visible.len() == 100, "filter keeps B21_Rec_100..199, got {}", visible.len());
    super::render(screenshot, (520, 900), |ui| app.draw_nav_tree(ui))
}
