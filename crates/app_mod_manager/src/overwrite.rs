use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use mod_manager::controller::{Controller, OverwriteChange};
use mod_manager::download_files::format_time;
use mod_manager::error::{Error, Result};
use mod_manager::overwrite::{Receipt, Review};
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, TableColumnFlags, TableFlags, TableOptions, TableSizingPolicy, TreeNodeFlags, Ui};
use ui_kit::widgets::{heading, scaled, status_indicator};

use crate::backup_prune::RetainedDeletion;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::panes_downloads::{cell, human_size};
use crate::section::disclosure;
use crate::testing::record;
use crate::toolbar::fill_width;

#[derive(Default)]
pub struct OverwriteUi {
    pub name: String,
    pub selected: String,
    pub clear_ack: bool,
    pub restore_ack: bool,
    pub files: BTreeSet<String>,
    pub sessions_ack: bool,
    key: Option<(PathBuf, String, String, String)>,
}

impl OverwriteUi {
    /// Keeps the backup selection valid and resets both acks when the library, profile, review
    /// or selection moved.
    pub fn sync(&mut self, ctl: &Controller) {
        let records = &ctl.state.overwrite_history;
        if !records.iter().any(|record| record.id == self.selected) {
            self.selected = records.first().map_or_else(String::new, |record| record.id.clone());
        }
        let key = (
            ctl.scope().map(|scope| scope.root()).unwrap_or_default(),
            ctl.state.profile_id.clone(),
            ctl.state.reviews.overwrite_review.as_ref().map_or_else(String::new, |plan| plan.token.clone()),
            self.selected.clone(),
        );
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.clear_ack = false;
            self.restore_ack = false;
            self.sessions_ack = false;
            self.files.clear();
        }
    }

    pub fn clear(&mut self, ctl: &mut Controller) -> Result<()> {
        if !self.clear_ack {
            return Err(Error::invalid("Confirm keeping a complete backup before clearing the output."));
        }
        ctl.change_overwrite(OverwriteChange::Clear)
    }

    pub fn select(&mut self, ctl: &mut Controller, id: &str) {
        self.selected = id.into();
        ctl.state.reviews.overwrite_restore = None;
        self.restore_ack = false;
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, deletion: &mut RetainedDeletion) {
        heading(ui, "Overwrite", 22.0);
        ui.text_wrapped("Files the game and your tools wrote while running through the manager, for this profile and launch target. They load before every mod, so an old copy here hides a newer one in a mod. Settings changed in game are kept here too.");
        if cx.ctl.library.is_none() || cx.ctl.state.profile_id.is_empty() {
            ui.text_wrapped("Choose a local profile first.");
            return;
        }
        if button(ui, "Open in Explorer##mm_overwrite", false, true) {
            cx.act(|ctl| Ok(ctl.open_overwrite()?));
        }
        ui.same_line();
        let running = cx.ctl.runtime_active();
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || running);
        let refresh = button(ui, "Refresh##mm_overwrite", false, true);
        if running {
            status_indicator(ui, "The game or a tool is running. Files it writes are added here when it closes.", "warning");
        } else if refresh || (cx.ctl.state.reviews.overwrite_review.is_none() && !cx.busy() && cx.ctl.state.error.is_empty()) {
            cx.act(|ctl| Ok(ctl.inspect_overwrite()?));
        }
        self.sync(cx.ctl);
        if let Some(plan) = cx.ctl.state.reviews.overwrite_review.clone() {
            self.draw_files(ui, cx, &plan);
            if disclosure(ui, "Copy to a mod, or clear everything", TreeNodeFlags::empty()) {
                fill_width(ui, "New output mod name##mm_overwrite");
                ui.input_text("New output mod name##mm_overwrite", &mut self.name).build();
                record(ui, "New output mod name##mm_overwrite");
                if button(ui, "Copy output to owned mod##mm_overwrite", false, plan.files > 0 && !self.name.trim().is_empty()) {
                    let name = self.name.clone();
                    cx.act(|ctl| Ok(ctl.change_overwrite(OverwriteChange::Copy(name))?));
                }
                ui.checkbox("Keep a complete backup and clear this owned output##mm_overwrite", &mut self.clear_ack);
                record(ui, "Keep a complete backup and clear this owned output##mm_overwrite");
                if button(ui, "Clear output with backup##mm_overwrite", false, self.clear_ack && (plan.files > 0 || !plan.directories.is_empty())) {
                    let cleared = self.clear(cx.ctl);
                    report(cx.ctl, cleared);
                }
            }
        }
        let records = cx.ctl.state.overwrite_history.clone();
        if disclosure(ui, &format!("Backups of removed files ({})###overwrite_backups", records.len()), TreeNodeFlags::empty()) {
            self.draw_backups(ui, cx, deletion, &records);
        }
        ui.separator();
        self.draw_sessions(ui, cx);
    }

    fn draw_backups(&mut self, ui: &Ui, cx: &mut Ctx<'_>, deletion: &mut RetainedDeletion, records: &[Receipt]) {
        let mut chosen = None;
        ui.child_window("overwrite_backup_list")
            .size([0.0, scaled(ui, 120.0)])
            .child_flags(ChildFlags::BORDERS)
            .build(ui, || {
                let mut clipper = ListClipper::new(records.len()).begin(ui);
                while clipper.step() {
                    for index in clipper.display_range() {
                        let record = &records[index];
                        let _id = ui.push_id(record.id.as_str());
                        let label = format!("{} | {} {} | {}###overwrite_backup", record.created, thousands(record.files), if record.partial { "selected files" } else { "files" }, record.state);
                        if ui.selectable_config(label).selected(self.selected == record.id).build() {
                            chosen = Some(record.id.clone());
                        }
                    }
                }
            });
        if let Some(id) = chosen {
            self.select(cx.ctl, &id);
        }
        let selected = records.iter().find(|record| record.id == self.selected);
        if button(ui, "Review output backup restore##mm_overwrite", false, selected.is_some_and(|r| r.state == "complete")) {
            let id = self.selected.clone();
            cx.act(|ctl| Ok(ctl.review_overwrite_restore(&id)?));
        }
        ui.same_line();
        if button(ui, "Review output backup deletion##mm_overwrite", false, selected.is_some()) {
            let opened = deletion.open(cx.ctl, cx.nav, "overwrite", &self.selected);
            report(cx.ctl, opened);
        }
        if cx.ctl.state.reviews.overwrite_restore.is_some() {
            ui.checkbox("Put this backup's files back into Overwrite##mm_overwrite", &mut self.restore_ack);
            record(ui, "Put this backup's files back into Overwrite##mm_overwrite");
            if button(ui, "Restore reviewed output backup##mm_overwrite", true, self.restore_ack) {
                cx.act(|ctl| Ok(ctl.restore_overwrite()?));
            }
            ui.same_line();
            if button(ui, "Cancel output restore##mm_overwrite", false, true) {
                cx.ctl.state.reviews.overwrite_restore = None;
                self.restore_ack = false;
            }
        }
    }

    fn draw_files(&mut self, ui: &Ui, cx: &mut Ctx<'_>, plan: &Review) {
        let replacing: BTreeSet<String> = plan.entries.iter().filter(|e| e.replaces_content()).map(|e| e.path.clone()).collect();
        if !replacing.is_empty() {
            status_indicator(ui, &format!("{} here load instead of a mod's own plugin or archive. The game's Creations menu and tools can leave these behind.", files_text(replacing.len())), "warning");
        }
        ui.text_disabled(format!("{} | {}", files_text(plan.entries.len()), human_size(plan.bytes)));
        let flags = TableFlags::ROW_BG | TableFlags::RESIZABLE | TableFlags::SCROLL_Y | TableFlags::BORDERS_INNER_V;
        let options = TableOptions::new().flags(flags).sizing_policy(TableSizingPolicy::StretchProp);
        if let Some(_table) = ui.begin_table_with_sizing("overwrite_files", 4, options, [0.0, scaled(ui, 210.0)], 0.0) {
            ui.table_setup_column_stretch_weight("File", TableColumnFlags::NONE, 4.0);
            ui.table_setup_column_stretch_weight("Size", TableColumnFlags::NONE, 0.8);
            ui.table_setup_column_stretch_weight("Changed", TableColumnFlags::NONE, 1.5);
            ui.table_setup_column_stretch_weight("Hides the copy in", TableColumnFlags::NONE, 2.0);
            ui.table_setup_scroll_freeze(0, 1);
            ui.table_headers_row();
            let mut clipper = ListClipper::new(plan.entries.len()).begin(ui);
            while clipper.step() {
                for entry in &plan.entries[clipper.display_range()] {
                    let _id = ui.push_id(entry.path.as_str());
                    ui.table_next_row();
                    ui.table_next_column();
                    let mut checked = self.files.contains(&entry.path);
                    if ui.checkbox("##overwrite_file", &mut checked) {
                        if checked { self.files.insert(entry.path.clone()) } else { self.files.remove(&entry.path) };
                    }
                    record(ui, &format!("##overwrite_file {}", entry.path));
                    ui.same_line();
                    cell(ui, &entry.path, 0.0, false);
                    ui.table_next_column();
                    cell(ui, &human_size(entry.size), 0.0, true);
                    ui.table_next_column();
                    cell(ui, &local_time(entry.modified), 0.0, false);
                    ui.table_next_column();
                    cell(ui, &entry.hides, 0.0, false);
                }
            }
        }
        if button(ui, "Select plugins and archives that replace a mod's##mm_overwrite", false, !replacing.is_empty()) {
            self.files = replacing;
        }
        ui.same_line();
        if button(ui, "Remove selected##mm_overwrite", true, !self.files.is_empty()) {
            let files = std::mem::take(&mut self.files);
            cx.act(|ctl| Ok(ctl.change_overwrite(OverwriteChange::ClearFiles(files))?));
        }
        ui.set_item_tooltip("Moves the checked files into a backup you can restore below. Everything else stays.");
        ui.same_line();
        ui.text_disabled(format!("{} selected", files_text(self.files.len())));
    }

    fn draw_sessions(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let sessions = cx.ctl.state.finished_sessions.clone();
        heading(ui, "Past launches", 18.0);
        ui.text_wrapped("Each launch keeps its logs and its own copy of these files. The newest ten are kept. Launches that hold saves are never deleted here.");
        let flags = TableFlags::ROW_BG | TableFlags::RESIZABLE | TableFlags::SCROLL_Y | TableFlags::BORDERS_INNER_V;
        let options = TableOptions::new().flags(flags).sizing_policy(TableSizingPolicy::StretchProp);
        if let Some(_table) = ui.begin_table_with_sizing("past_launches", 4, options, [0.0, scaled(ui, 120.0)], 0.0) {
            ui.table_setup_column_stretch_weight("Ended", TableColumnFlags::NONE, 1.5);
            ui.table_setup_column_stretch_weight("Result", TableColumnFlags::NONE, 1.0);
            ui.table_setup_column_stretch_weight("Size", TableColumnFlags::NONE, 0.8);
            ui.table_setup_column_stretch_weight("Details", TableColumnFlags::NONE, 5.0);
            ui.table_setup_scroll_freeze(0, 1);
            ui.table_headers_row();
            for session in &sessions {
                ui.table_next_row();
                ui.table_next_column();
                cell(ui, &local_time(session.ended), 0.0, false);
                ui.table_next_column();
                cell(ui, &session.state, 0.0, false);
                ui.table_next_column();
                cell(ui, &human_size(session.bytes), 0.0, true);
                ui.table_next_column();
                cell(ui, if session.saves { "Holds saves" } else { &session.error }, 0.0, false);
            }
        }
        let removable: Vec<_> = sessions.iter().filter(|s| !s.saves).collect();
        ui.text_disabled(format!("{} can be deleted | {}", removable.len(), human_size(removable.iter().map(|s| s.bytes).sum())));
        ui.checkbox("Permanently delete these launch folders##mm_overwrite", &mut self.sessions_ack);
        record(ui, "Permanently delete these launch folders##mm_overwrite");
        if button(ui, "Delete past launches##mm_overwrite", false, self.sessions_ack && !removable.is_empty()) {
            let ids = removable.iter().map(|s| s.id.clone()).collect();
            self.sessions_ack = false;
            cx.act(|ctl| Ok(ctl.remove_sessions(ids)?));
        }
    }
}

fn files_text(count: usize) -> String {
    format!("{} file{}", thousands(count as u64), if count == 1 { "" } else { "s" })
}

fn local_time(time: SystemTime) -> String {
    format_time(time.duration_since(UNIX_EPOCH).map_or(0, |v| v.as_secs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn review_then_clear_needs_the_ack() {
        let mut fixture = Fixture::new();
        fixture.ctl.inspect_overwrite().unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.reviews.overwrite_review.is_some(), "{}", fixture.ctl.state.error);
        let mut overwrite = OverwriteUi { clear_ack: true, ..Default::default() };
        overwrite.sync(&fixture.ctl);
        assert!(!overwrite.clear_ack, "a new review resets the ack");
        assert!(overwrite.clear(&mut fixture.ctl).is_err());
        assert!(!fixture.ctl.busy());
    }

    #[test]
    fn selecting_a_backup_drops_the_restore_review() {
        let mut fixture = Fixture::new();
        let mut overwrite = OverwriteUi { restore_ack: true, ..Default::default() };
        overwrite.select(&mut fixture.ctl, "b");
        assert!(!overwrite.restore_ack && fixture.ctl.state.reviews.overwrite_restore.is_none());
        overwrite.sync(&fixture.ctl);
        assert!(overwrite.selected.is_empty(), "an unknown selection falls back to the first record");
    }
}
