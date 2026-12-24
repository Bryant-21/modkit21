//! Saving and text/report exports.

use std::path::{Path, PathBuf};

use dear_app::imgui::Ui;
use esp_authoring_core::editor::validate::Issue;
use esp_authoring_core::editor::ConflictReport;
use esp_authoring_core::plugin_runtime as rt;
use serde::Serialize;

use crate::backup::make_backup;
use crate::state::EspEditorApp;

#[derive(Debug, Clone, PartialEq)]
pub struct SaveEntry {
    pub handle: u64,
    pub plugin_name: String,
    pub path: PathBuf,
    pub selected: bool,
}

/// `re.sub(r"[^A-Za-z0-9._-]+", "_", text).strip("._-")`, or `fallback` when empty.
pub fn safe_export_stem(text: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
        } else if !out.ends_with('_') || out.is_empty() {
            out.push('_');
        }
    }
    let cleaned = out.trim_matches(|c| matches!(c, '.' | '_' | '-'));
    if cleaned.is_empty() { fallback.to_owned() } else { cleaned.to_owned() }
}

fn hex_id(form_id: u32) -> String {
    format!("0x{form_id:08X}")
}

fn csv_text(header: &[&str], rows: impl IntoIterator<Item = Vec<String>>) -> Result<String, String> {
    let mut writer = csv::WriterBuilder::new().terminator(csv::Terminator::CRLF).from_writer(Vec::new());
    writer.write_record(header).map_err(|e| e.to_string())?;
    for row in rows {
        writer.write_record(row).map_err(|e| e.to_string())?;
    }
    String::from_utf8(writer.into_inner().map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct ValidationRow<'a> {
    severity: &'a str,
    category: &'a str,
    plugin: &'a str,
    form_id: Option<u32>,
    message: &'a str,
}

#[derive(Serialize)]
struct ValidationPayload<'a> {
    kind: &'a str,
    plugin: &'a str,
    target_handle: Option<u64>,
    rows: Vec<ValidationRow<'a>>,
}

pub fn validation_report_text(issues: &[Issue], plugin_name: &str, target_handle: Option<u64>, fmt: &str) -> Result<String, String> {
    if fmt == "csv" {
        return csv_text(
            &["severity", "category", "plugin", "form_id", "message"],
            issues.iter().map(|i| {
                let form_id = i.form_id.map(hex_id).unwrap_or_default();
                vec![i.severity.as_str().into(), i.category.as_str().into(), i.plugin_name.clone(), form_id, i.message.clone()]
            }),
        );
    }
    let rows = issues
        .iter()
        .map(|i| ValidationRow { severity: i.severity.as_str(), category: i.category.as_str(), plugin: &i.plugin_name, form_id: i.form_id, message: &i.message })
        .collect();
    serde_json::to_string_pretty(&ValidationPayload { kind: "validation_report", plugin: plugin_name, target_handle, rows }).map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct ChainRow<'a> {
    plugin_handle: u64,
    plugin_name: &'a str,
    load_order_index: i32,
    form_id: String,
    payload_hash: u64,
}

#[derive(Serialize)]
struct ConflictRow<'a> {
    form_id: String,
    signature: &'a str,
    editor_id: Option<&'a str>,
    status: &'a str,
    mergeable: bool,
    chain_count: usize,
    winner_plugin: &'a str,
    winner_form_id: String,
    chain: Vec<ChainRow<'a>>,
}

#[derive(Serialize)]
struct ConflictFilters<'a> {
    text: &'a str,
    signature: &'a str,
    mergeable_only: bool,
}

#[derive(Serialize)]
struct ConflictPayload<'a> {
    kind: &'a str,
    active_plugin: &'a str,
    filters: ConflictFilters<'a>,
    rows: Vec<ConflictRow<'a>>,
}

/// `filters` is `(text, signature, mergeable_only)` as typed in the Conflicts tab.
pub fn conflict_report_text(reports: &[&ConflictReport], active_name: &str, filters: (&str, &str, bool), fmt: &str) -> Result<String, String> {
    if fmt == "csv" {
        return csv_text(
            &["form_id", "signature", "editor_id", "status", "mergeable", "chain_count", "winner_plugin", "winner_form_id"],
            reports.iter().map(|r| {
                vec![
                    hex_id(r.form_id),
                    r.signature.clone(),
                    r.editor_id.clone().unwrap_or_default(),
                    r.status.as_str().into(),
                    r.mergeable.to_string(),
                    r.chain.len().to_string(),
                    r.winner().plugin_name.clone(),
                    hex_id(r.winner().form_id),
                ]
            }),
        );
    }
    let rows = reports
        .iter()
        .map(|r| ConflictRow {
            form_id: hex_id(r.form_id),
            signature: &r.signature,
            editor_id: r.editor_id.as_deref(),
            status: r.status.as_str(),
            mergeable: r.mergeable,
            chain_count: r.chain.len(),
            winner_plugin: &r.winner().plugin_name,
            winner_form_id: hex_id(r.winner().form_id),
            chain: r
                .chain
                .iter()
                .map(|e| ChainRow { plugin_handle: e.plugin_handle, plugin_name: &e.plugin_name, load_order_index: e.load_order_index, form_id: hex_id(e.form_id), payload_hash: e.payload_hash })
                .collect(),
        })
        .collect();
    let (text, signature, mergeable_only) = filters;
    let payload = ConflictPayload { kind: "conflict_report", active_plugin: active_name, filters: ConflictFilters { text, signature, mergeable_only }, rows };
    serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
}

fn ask_save_path(title: &str, fmt: &str, initial: &str) -> Option<PathBuf> {
    let filter = (fmt.to_uppercase(), format!("*.{fmt}"));
    ui_kit::dialogs::pick_save_file(title, &[(&filter.0, &filter.1), ("All", "*.*")], &format!(".{fmt}"), initial, "")
}

fn save_one(handle: u64, path: &Path, backup: bool) -> Result<(), String> {
    // A new patch plugin has no file yet; never let an empty path resolve against the working directory.
    if path.as_os_str().is_empty() {
        return Err("the plugin has no file yet; use Save As".into());
    }
    if backup {
        make_backup(path).map_err(|e| format!("backup failed: {e}"))?;
    }
    rt::plugin_handle_save_native(handle, &path.to_string_lossy()).map_err(|e| e.to_string())
}

impl EspEditorApp {
    pub fn open_save_popup(&mut self) {
        if self.is_busy() || self.dirty_handles.is_empty() {
            return;
        }
        self.p.save_entries = self
            .plugins
            .iter()
            .filter(|p| self.dirty_handles.contains(&p.handle))
            .map(|p| SaveEntry { handle: p.handle, plugin_name: p.plugin_name.clone(), path: p.path.clone(), selected: true })
            .collect();
        self.p.save_popup_requested = !self.p.save_entries.is_empty();
    }

    pub fn draw_save_popup(&mut self, ui: &Ui) {
        const ID: &str = "Save Plugins##esp_save_modal";
        if std::mem::take(&mut self.p.save_popup_requested) {
            ui.open_popup(ID);
        }
        let Some(_popup) = ui.begin_modal_popup_config(ID).flags(dear_app::imgui::WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        ui.text("Select plugins to save:");
        ui.separator();
        for entry in &mut self.p.save_entries {
            ui.checkbox(format!("##save_cb_{}", entry.handle), &mut entry.selected);
            ui.same_line();
            let star = if self.dirty_handles.contains(&entry.handle) { "* " } else { "" };
            ui.text_wrapped(format!("{star}{}", entry.plugin_name));
        }
        ui.separator();
        ui.checkbox("Create backup (.bak)##save_backup", &mut self.save_backup);
        ui.separator();
        if ui.button("Save Selected") {
            self.execute_save_selected();
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button("Cancel") {
            ui.close_current_popup();
        }
    }

    /// Saves every checked entry in one busy job; each failure is reported and keeps that plugin dirty.
    pub fn execute_save_selected(&mut self) {
        let jobs: Vec<(u64, String, PathBuf)> =
            self.p.save_entries.iter().filter(|e| e.selected).map(|e| (e.handle, e.plugin_name.clone(), e.path.clone())).collect();
        if jobs.is_empty() {
            return;
        }
        let backup = self.save_backup;
        let label = jobs.iter().map(|j| j.1.as_str()).collect::<Vec<_>>().join(", ");
        self.start_background(
            format!("Saving {label}..."),
            move || Ok(jobs.into_iter().map(|(handle, name, path)| (handle, name, save_one(handle, &path, backup))).collect::<Vec<_>>()),
            |app, result| match result {
                Err(err) => app.show_error(format!("Save failed: {err}")),
                Ok(results) => {
                    for (handle, name, outcome) in results {
                        match outcome {
                            Ok(()) => {
                                app.dirty_handles.remove(&handle);
                                app.dirty_records.remove(&handle);
                                log::info!("Saved {name}");
                            }
                            Err(err) => app.show_error(format!("Save failed for {name}: {err}")),
                        }
                    }
                }
            },
        );
    }

    /// Ctrl+S opens the save popup; Save As writes the active plugin to `target` (dialog when `None`).
    pub fn save_active(&mut self, save_as: bool, target: Option<PathBuf>) {
        if self.is_busy() {
            return;
        }
        let Some(active) = self.active_plugin().cloned() else { return };
        if !save_as {
            return self.open_save_popup();
        }
        let filters = [("Plugin", "*.esp;*.esm;*.esl"), ("All", "*.*")];
        let Some(target) = target.or_else(|| ui_kit::dialogs::pick_save_file("Save plugin as", &filters, ".esp", "", "")) else { return };
        let target_name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if self.plugins.iter().any(|p| p.handle != active.handle && p.plugin_name.eq_ignore_ascii_case(&target_name)) {
            return self.show_error(format!("Save As target {target_name} is already loaded"));
        }
        if !target_name.eq_ignore_ascii_case(&active.plugin_name) {
            let dependents: Vec<String> = self
                .plugins
                .iter()
                .filter(|p| rt::plugin_handle_master_names_no_py(p.handle).unwrap_or_default().iter().any(|m| m.eq_ignore_ascii_case(&active.plugin_name)))
                .map(|p| p.plugin_name.clone())
                .collect();
            if !dependents.is_empty() {
                return self.show_error(format!("Cannot rename {} while required by {}", active.plugin_name, dependents.join(", ")));
            }
        }
        let (handle, backup, path) = (active.handle, self.save_backup, target.clone());
        let session = self.session.clone();
        self.start_background(
            format!("Saving {target_name}..."),
            move || {
                save_one(handle, &path, backup)?;
                let absolute = std::path::absolute(&path).unwrap_or(path);
                session.write().map_err(|e| e.to_string())?.set_plugin_path(handle, absolute);
                Ok(())
            },
            move |app, result| {
                if let Err(err) = result {
                    return app.show_error(format!("Save failed: {err}"));
                }
                app.dirty_handles.remove(&handle);
                app.dirty_records.remove(&handle);
                app.invalidate_plugin_tree(handle, false);
                app.after_plugins_loaded();
                log::info!("Saved {} -> {}", active.plugin_name, target.display());
            },
        );
    }

    pub fn export_plugin_text(&mut self, handle: u64, fmt: &str, target: Option<PathBuf>) {
        if self.is_busy() {
            return;
        }
        let fmt = fmt.to_lowercase();
        let name = self.plugin(handle).map_or("Plugin".to_owned(), |p| p.plugin_name.clone());
        let initial = if name.to_lowercase().ends_with(&format!(".{fmt}")) { name.clone() } else { format!("{name}.{fmt}") };
        let Some(target) = target.or_else(|| ask_save_path(&format!("Export Plugin as {}", fmt.to_uppercase()), &fmt, &initial)) else { return };
        self.start_background(
            format!("Exporting {name}..."),
            move || {
                let text = rt::plugin_handle_export_plugin_text_native(handle, "lossless", &fmt).map_err(|e| e.to_string())?;
                std::fs::write(&target, text).map_err(|e| e.to_string())?;
                Ok(target)
            },
            move |app, result| match result {
                Err(err) => app.show_error(format!("Export failed: {err}")),
                Ok(path) => log::info!("Exported {name} to {}", path.display()),
            },
        );
    }

    pub fn export_record_text(&mut self, handle: u64, form_id: u32, label: Option<&str>, fmt: &str, target: Option<PathBuf>) {
        if self.is_busy() {
            return;
        }
        let fmt = fmt.to_lowercase();
        let initial = format!("{}.{fmt}", safe_export_stem(label.filter(|l| !l.is_empty()).unwrap_or("Record"), "Record"));
        let Some(target) = target.or_else(|| ask_save_path(&format!("Export Record as {}", fmt.to_uppercase()), &fmt, &initial)) else { return };
        self.start_background(
            format!("Exporting {form_id:08X}..."),
            move || {
                let text = rt::plugin_handle_export_record_text_native(handle, form_id, &fmt).map_err(|e| e.to_string())?;
                std::fs::write(&target, text).map_err(|e| e.to_string())?;
                Ok(target)
            },
            |app, result| {
                if let Err(err) = result {
                    app.show_error(format!("Export failed: {err}"));
                }
            },
        );
    }

    pub fn visible_conflict_reports(&self) -> Vec<&ConflictReport> {
        let (Some(scan), Some(active)) = (self.p.conflict_scan.as_deref(), self.active) else { return Vec::new() };
        let sig = self.p.conflict_filter_signature.trim().to_uppercase();
        let text = self.p.conflict_filter_text.trim().to_lowercase();
        let mut reports = scan.reports();
        reports.sort_by(|a, b| (&a.signature, a.form_id).cmp(&(&b.signature, b.form_id)));
        reports
            .into_iter()
            .filter(|r| sig.is_empty() || r.signature.to_uppercase() == sig)
            .filter(|r| r.chain.iter().any(|e| e.plugin_handle == active))
            .filter(|r| !self.p.conflict_only_mergeable || r.mergeable)
            .filter(|r| {
                text.is_empty() || r.editor_id.as_deref().unwrap_or("").to_lowercase().contains(&text) || format!("{:08x}", r.form_id).contains(&text)
            })
            .collect()
    }

    pub fn export_validation_report(&mut self, fmt: &str, target: Option<PathBuf>) {
        if self.is_busy() {
            return;
        }
        let Some(report) = self.p.validation_report.clone() else { return };
        let fmt = fmt.to_lowercase();
        let target_handle = self.p.validation_target_handle;
        let name = target_handle.and_then(|h| self.plugin(h)).map_or("validation".to_owned(), |p| p.plugin_name.clone());
        let initial = format!("{}.validation.{fmt}", safe_export_stem(&name, "validation"));
        let title = format!("Export Validation Report as {}", fmt.to_uppercase());
        let Some(path) = target.or_else(|| ask_save_path(&title, &fmt, &initial)) else { return };
        self.start_background(
            "Exporting validation report...",
            move || {
                let text = validation_report_text(&report.issues, &name, target_handle, &fmt)?;
                std::fs::write(&path, text).map_err(|e| e.to_string())?;
                Ok(path)
            },
            |app, result| {
                if let Err(err) = result {
                    app.show_error(format!("Export failed: {err}"));
                }
            },
        );
    }

    pub fn export_conflict_report(&mut self, fmt: &str, target: Option<PathBuf>) {
        if self.is_busy() || self.p.conflict_scan.is_none() {
            return;
        }
        let fmt = fmt.to_lowercase();
        let active_name = self.active_plugin().map_or("conflicts".to_owned(), |p| p.plugin_name.clone());
        let initial = format!("{}.conflicts.{fmt}", safe_export_stem(&active_name, "conflicts"));
        let title = format!("Export Conflict Report as {}", fmt.to_uppercase());
        let Some(path) = target.or_else(|| ask_save_path(&title, &fmt, &initial)) else { return };
        let filters = (self.p.conflict_filter_text.clone(), self.p.conflict_filter_signature.clone(), self.p.conflict_only_mergeable);
        let text = conflict_report_text(&self.visible_conflict_reports(), &active_name, (&filters.0, &filters.1, filters.2), &fmt);
        self.start_background(
            "Exporting conflict report...",
            move || {
                std::fs::write(&path, text?).map_err(|e| e.to_string())?;
                Ok(path)
            },
            |app, result| {
                if let Err(err) = result {
                    app.show_error(format!("Export failed: {err}"));
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use esp_authoring_core::editor::validate::{IssueCategory, Severity};
    use esp_authoring_core::editor::ConflictScanner;

    use super::*;
    use crate::test_support::{FixtureSession, wait_idle};

    #[test]
    fn export_stems_match_the_baseline_regex() {
        assert_eq!(safe_export_stem("B21 Record/x", "Record"), "B21_Record_x");
        assert_eq!(safe_export_stem("..__", "Record"), "Record");
        assert_eq!(safe_export_stem("Test.esp", "v"), "Test.esp");
    }

    #[test]
    fn validation_report_csv_and_json() {
        let issue = |message: &str, form_id| Issue {
            severity: Severity::Error,
            category: IssueCategory::MissingMaster,
            plugin_handle: 1,
            plugin_name: "Test.esp".into(),
            message: message.into(),
            form_id,
            path: None,
            signature: None,
        };
        let issues = [issue("Missing master", None), issue("Identical to master", Some(0x0100_0800))];
        let json: serde_json::Value = serde_json::from_str(&validation_report_text(&issues, "Test.esp", Some(1), "json").unwrap()).unwrap();
        assert_eq!(json["kind"], "validation_report");
        assert_eq!(json["rows"][1]["form_id"], 0x0100_0800);
        let csv = validation_report_text(&issues, "Test.esp", Some(1), "csv").unwrap();
        assert_eq!(csv.lines().nth(2).unwrap(), "error,missing_master,Test.esp,0x01000800,Identical to master");
        assert!(csv.contains("\r\n"));
    }

    #[test]
    fn conflict_export_respects_filters_and_writes_files() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let scan = ConflictScanner.scan(&app.session().read().unwrap(), None, None).unwrap();
        assert!(!scan.is_empty());
        app.p.conflict_scan = Some(std::sync::Arc::new(scan));
        app.active = Some(fx.handle(&app, "E1Patch.esp"));
        let all = app.visible_conflict_reports().len();
        app.p.conflict_filter_signature = "QUST".into();
        let qust = app.visible_conflict_reports();
        assert!(!qust.is_empty() && qust.len() < all && qust.iter().all(|r| r.signature == "QUST"));
        let qust_len = qust.len();

        let out = fx.path("Patch.conflicts.csv");
        app.export_conflict_report("csv", Some(out.clone()));
        wait_idle(&mut app);
        let text = std::fs::read_to_string(&out).unwrap();
        assert_eq!(text.lines().count(), 1 + qust_len);
        assert!(text.starts_with("form_id,signature,editor_id,status,mergeable,chain_count,winner_plugin,winner_form_id"));
    }

    #[test]
    fn save_as_refuses_rename_of_a_required_master_and_loaded_names() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        app.active = Some(fx.handle(&app, "E1Base.esm"));
        app.save_active(true, Some(fx.path("Renamed.esm")));
        assert_eq!(app.latest_error(), Some("Cannot rename E1Base.esm while required by E1Patch.esp, E1Third.esp"));
        app.save_active(true, Some(fx.path("E1Loc.esp")));
        assert_eq!(app.latest_error(), Some("Save As target E1Loc.esp is already loaded"));
        assert!(!app.is_busy());
    }

    #[test]
    fn export_plugin_and_record_text_write_native_output() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let base = fx.handle(&app, "E1Base.esm");
        app.export_plugin_text(base, "json", Some(fx.path("base.json")));
        wait_idle(&mut app);
        app.export_record_text(base, 0x800, Some("B21_Fixture"), "yaml", Some(fx.path("rec.yaml")));
        wait_idle(&mut app);
        assert!(app.latest_error().is_none(), "{:?}", app.latest_error());
        assert!(std::fs::read_to_string(fx.path("base.json")).unwrap().len() > 10);
        assert!(std::fs::read_to_string(fx.path("rec.yaml")).unwrap().contains("B21_Fixture"));
    }
}
