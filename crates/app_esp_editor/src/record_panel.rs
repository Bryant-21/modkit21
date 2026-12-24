//! Record view: header, Fields / Overrides / Source JSON tabs.

use dear_app::imgui::{ListClipper, StyleColor, TableColumnFlags, TableFlags, Ui};
use esp_authoring_core::editor::fields::{Field, FieldKind};
use esp_authoring_core::plugin_runtime as rt;

use crate::record_view::winning_document;
use crate::state::EspEditorApp;

/// Text the field search matches: name, signature, notes and member names.
pub fn field_matches(fld: &Field, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let members: Vec<&str> = fld.spec.as_ref().and_then(|s| s.fields.as_ref()).into_iter().flatten().map(|f| f.authoring_label.as_deref().filter(|l| !l.is_empty()).unwrap_or(&f.name)).collect();
    format!("{} {} {} {}", fld.name, fld.signature, fld.notes, members.join(" ")).to_lowercase().contains(&query)
}

/// Version button tag: Winner, Partial, Source (first) or Override.
pub fn version_tag(index: usize, is_winner: bool, is_partial: bool) -> &'static str {
    if is_winner {
        "Winner"
    } else if is_partial {
        "Partial"
    } else if index == 0 {
        "Source"
    } else {
        "Override"
    }
}

impl EspEditorApp {
    pub fn draw_record_view(&mut self, ui: &Ui) {
        if self.p.show_overview {
            return self.draw_override_overview(ui);
        }
        let Some(rec) = self.selection.record.clone() else {
            ui.text_disabled("Select a record from the navigation tree.");
            return;
        };
        let handle = self.selection.plugin_handle.unwrap_or_default();
        let game = self.plugin(handle).map(|p| p.game.clone());
        let sig_label = self.record_label(&rec.signature, game.as_deref());
        ui_kit::widgets::heading(ui, &format!("{sig_label}  ({})  {:08X}  {}", rec.signature, rec.form_id, rec.editor_id.as_deref().unwrap_or("")), 17.0);
        let Some(doc) = self.selection.document() else {
            if let Some(err) = self.selection.error.clone() {
                ui.text_wrapped(err);
                if ui.button("Retry record") {
                    self.selection.error = None;
                    self.selection.record = None;
                    self.select_record(handle, rec);
                }
            } else {
                ui.text_disabled("Loading record and overrides...");
                if ui.button("Cancel loading") {
                    self.cancel_selection();
                }
            }
            return;
        };
        let (doc_handle, doc_name, form_key) = (doc.handle, doc.plugin_name.clone(), doc.form_key(rec.form_id));
        let winner = winning_document(&self.selection.documents);
        let (winner_handle, winner_name, winner_summary) = (winner.handle, winner.plugin_name.clone(), winner.summary.clone());
        let versions = self.selection.documents.len();
        let identity = self.record_identity_of(doc_handle, rec.form_id);
        let (file_id, owner, session_id) = identity.map_or(("?".into(), None, None), |i| (i.file_id, i.owner, i.session_id));
        ui.text_wrapped(format!("File FormID: {file_id} | Session FormID: {}", session_id.as_deref().unwrap_or("unresolved")));
        ui.text_wrapped(format!("Containing plugin: {doc_name} | Original owner: {}", owner.as_deref().unwrap_or("unresolved")));
        ui.set_item_tooltip("File FormID uses the containing plugin's master table. Session FormID maps the original owner to this editor's load order. Import the game's load order to match engine IDs.");
        ui.text_disabled(format!("Identity: {form_key}"));
        ui.text_disabled(format!("Editing {doc_name}  |  Winner: {winner_name}  |  {versions} version(s)"));
        if doc_handle != winner_handle && ui.small_button("Go to winner") {
            return self.select_record(winner_handle, winner_summary);
        }
        if let Some(err) = self.latest_error.clone() {
            ui.text_wrapped(format!("Last error: {err}"));
            if ui.small_button("Dismiss error") {
                self.latest_error = None;
            }
        }
        ui.separator();
        let Some(_tabs) = ui.tab_bar("##record_views") else { return };
        if let Some(_tab) = ui.tab_item("Fields") {
            self.draw_fields(ui);
        }
        if let Some(_tab) = ui.tab_item("Overrides") {
            self.draw_override_comparison(ui);
        }
        if let Some(_tab) = ui.tab_item("Source JSON") {
            self.draw_source_json(ui, doc_handle, rec.form_id);
        }
    }

    fn draw_source_json(&mut self, ui: &Ui, handle: u64, form_id: u32) {
        let key = (handle, form_id);
        let loaded = self.p.raw_record_text.as_ref().is_some_and(|(k, _)| *k == key);
        if !loaded && ui.button("Load source JSON") {
            self.start_background(
                "Exporting selected record...",
                move || rt::plugin_handle_export_record_text_native(handle, form_id, "json").map_err(|e| e.to_string()),
                move |app, result| match result {
                    Err(err) => app.show_error(format!("Unable to export record text: {err}")),
                    Ok(text) => {
                        if app.selection.document().is_some_and(|d| d.handle == handle) && app.selection.record.as_ref().is_some_and(|r| r.form_id == form_id) {
                            app.p.raw_record_text = Some((key, text));
                        }
                    }
                },
            );
        }
        if let Some((_, text)) = self.p.raw_record_text.as_mut().filter(|(k, _)| *k == key) {
            ui.input_text_multiline("##record_source", text, [-1.0, -1.0]).read_only(true).build();
        }
    }

    fn draw_fields(&mut self, ui: &Ui) {
        ui.set_next_item_width(-1.0);
        ui.input_text("##field_filter", &mut self.p.field_filter).hint("Find a field or signature").build();
        let query = self.p.field_filter.clone();
        let _disabled = ui.begin_disabled_with_cond(self.is_busy());
        let flags = TableFlags::ROW_BG | TableFlags::BORDERS_INNER_H | TableFlags::RESIZABLE;
        let Some(_table) = ui.begin_table_with_sizing("##record_fields", 2, flags, [0.0, 0.0], 0.0) else { return };
        ui.table_setup_column_fixed_width("Field", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 210.0));
        ui.table_setup_column("Value", TableColumnFlags::NONE, None);
        ui.table_headers_row();
        let count = self.selection.document().map_or(0, |d| d.fields.len());
        for idx in 0..count {
            let Some(doc) = self.selection.document() else { return };
            let fld = &doc.fields[idx];
            if !field_matches(fld, &query) {
                continue;
            }
            let reason = doc.edit_errors.get(idx).cloned().unwrap_or_default();
            let (name, kind, components, raw_len) = (fld.name.clone(), fld.kind, fld.components.len(), fld.raw.len());
            ui.table_next_row();
            ui.table_set_column_index(0);
            ui.text_wrapped(&name);
            ui.text_disabled(format!("{} | {}", fld.signature, kind.as_str()));
            if !fld.notes.is_empty() && ui.is_item_hovered() {
                ui.set_tooltip(&fld.notes);
            }
            ui.table_set_column_index(1);
            if !reason.is_empty() {
                ui.text_wrapped(&reason);
            }
            if matches!(kind, FieldKind::Struct | FieldKind::Array | FieldKind::Bytes) {
                if kind == FieldKind::Struct && components <= 8 {
                    ui.set_next_item_open_with_cond(true, dear_app::imgui::Condition::FirstUseEver);
                }
                ui_kit::widgets::expandable_section(ui, &format!("Inspect {name}##field_{idx}"), &format!("{raw_len} bytes"), || {
                    let _disabled = ui.begin_disabled_with_cond(!reason.is_empty());
                    self.draw_field_widget(ui, idx);
                });
            } else {
                let _disabled = ui.begin_disabled_with_cond(!reason.is_empty());
                self.draw_field_widget(ui, idx);
            }
        }
    }

    pub(crate) fn draw_override_comparison(&mut self, ui: &Ui) {
        ui.checkbox("Differences only", &mut self.p.differences_only);
        let docs = &self.selection.documents;
        let winner = winning_document(docs).handle;
        let mut go_to = None;
        for (i, doc) in docs.iter().enumerate() {
            if i > 0 {
                ui.same_line();
            }
            let tag = version_tag(i, doc.handle == winner, doc.is_partial());
            if ui.small_button(format!("{tag}: {}##version_{}", doc.plugin_name, doc.handle)) {
                go_to = Some((doc.handle, doc.summary.clone()));
            }
        }
        if let Some((handle, summary)) = go_to {
            return self.select_record(handle, summary);
        }
        let docs = &self.selection.documents;
        let winner_name = docs.iter().find(|d| d.handle == winner).map_or("", |d| d.plugin_name.as_str());
        let rows = if self.p.differences_only { &self.selection.differences } else { &self.selection.comparison };
        ui.text_disabled(format!("{} fields | columns follow load order; winner: {winner_name}", rows.len()));
        if rows.is_empty() {
            ui.text_disabled("These versions have the same displayed values.");
            return;
        }
        let flags = TableFlags::ROW_BG | TableFlags::BORDERS_INNER_V | TableFlags::SCROLL_X | TableFlags::SCROLL_Y | TableFlags::RESIZABLE;
        let Some(_table) = ui.begin_table_with_sizing("##override_values", docs.len() + 1, flags, [-1.0, -1.0], 0.0) else { return };
        ui.table_setup_scroll_freeze(1, 1);
        ui.table_setup_column_fixed_width("Field", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 220.0));
        for doc in docs {
            ui.table_setup_column_fixed_width(&doc.plugin_name, TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 260.0));
        }
        ui.table_headers_row();
        let success = ui_kit::widgets::semantic_color(ui, "success");
        let mut clipper = ListClipper::new(rows.len()).begin(ui);
        while clipper.step() {
            for (_, label, values) in &rows[clipper.display_start()..clipper.display_end()] {
                ui.table_next_row();
                ui.table_set_column_index(0);
                ui.text(label);
                for (col, value) in values.iter().enumerate() {
                    ui.table_set_column_index(col + 1);
                    let text = value.as_deref().unwrap_or("<missing>");
                    {
                        let _color = docs.get(col).is_some_and(|d| d.handle == winner).then(|| ui.push_style_color(StyleColor::Text, success));
                        ui.text(text.chars().take(160).collect::<String>().replace('\n', " "));
                    }
                    if ui.is_item_hovered() {
                        ui.set_tooltip(text.chars().take(4096).collect::<String>());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_search_matches_name_signature_and_members() {
        let fx = crate::test_support::FixtureSession::new();
        let app = fx.app();
        let plugins = app.plugin_infos();
        let base = plugins.iter().find(|p| p.plugin_name == "E1Base.esm").unwrap();
        let summary = esp_authoring_core::plugin_api::RecordSummary { form_id: 0x800, signature: "MISC".into(), editor_id: None };
        let doc = crate::record_view::load_document(base, &summary).unwrap();
        let data = doc.fields.iter().find(|f| f.signature == "DATA").unwrap();
        assert!(field_matches(data, "  data "));
        assert!(field_matches(data, ""));
        assert!(!field_matches(data, "zzz"));
        if let Some(member) = data.spec.as_ref().and_then(|s| s.fields.as_ref()).and_then(|f| f.first()) {
            assert!(field_matches(data, &member.name));
        }
    }
}
