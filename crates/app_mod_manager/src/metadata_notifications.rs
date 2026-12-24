use std::path::Path;

use mod_manager::metadata_observer::{Notice, dismiss};
use ui_kit::dear_app::imgui::Ui;

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::testing::record;
use crate::toolbar::{button, next_button};

#[derive(Default)]
pub struct MetadataNotificationsUi {
    pub selected: Option<Notice>,
}

impl MetadataNotificationsUi {
    pub fn open(&mut self, cx: &mut Ctx<'_>) {
        self.selected = None;
        cx.nav.dialog = Dialog::SourceMetadataNotices;
    }

    /// Returns `Some(category file)` (empty for a mod notice) when the user asks to review the
    /// selected notice; the caller opens the source metadata review for `selected_id`.
    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) -> Option<String> {
        let mut review = None;
        ui.text_wrapped("Source metadata changes never overwrite local customizations automatically. Review individual fields or dismiss a notice. Missing/unavailable files remain explicit. Notices cover references in this library, including other profiles.");
        if !cx.ctl.observer_error().is_empty() {
            ui.text_wrapped(format!("Observation paused: {}", cx.ctl.observer_error()));
        }
        let index = cx.ctl.observer.index();
        if let Some(index) = index {
            ui.text_disabled(format!(
                "{} notices | {}/{} files reached since refresh; up to 200 listed",
                index.count,
                index.visited,
                index.targets.len()
            ));
        }
        let height = -ui.frame_height_with_spacing() * 3.0;
        ui.child_window("metadata_notices").size([0.0, height]).build(ui, || {
            for notice in index.map(|i| i.notices.as_slice()).unwrap_or_default() {
                let id = format!("{}:{}:{}", notice.owner_id, notice.kind, notice.path);
                let _id = ui.push_id(&id);
                let label = format!("{} - {} {}", notice.name, notice.kind, notice.change);
                if ui.selectable_config(&label).selected(self.selected.as_ref() == Some(notice)).build() {
                    self.selected = Some(notice.clone());
                }
                record(ui, &label);
                let issue = if notice.issue.is_empty() { String::new() } else { format!("\n{}", notice.issue) };
                ui.set_item_tooltip(format!("{}{issue}", notice.path));
            }
        });
        let idle = !cx.ctl.busy() && !cx.ctl.runtime_active();
        if let Some(notice) = self.selected.clone() {
            let path = Path::new(&notice.path);
            ui.text(format!("Source: {}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
            ui.set_item_tooltip(&notice.path);
            if !notice.issue.is_empty() {
                ui.text_wrapped(&notice.issue);
            }
            let state = &cx.ctl.state;
            let owner = if notice.kind == "mod" { &notice.owner_id } else { &state.selected_id };
            let candidate = state.rows_by_id.get(owner).map(|&i| &state.rows[i]);
            let current = cx.ctl.observer.index().is_some_and(|i| i.notices.contains(&notice));
            let same_source = candidate.is_some_and(|c| notice.kind != "mod" || Path::new(&c.source).join("meta.ini") == path);
            let allowed = current
                && same_source
                && candidate.is_some_and(|c| c.kind == "external")
                && idle
                && notice.issue.is_empty()
                && notice.change != "removed";
            let candidate = candidate.map(|c| c.id.clone());
            if button(ui, "Review changed source fields", true, allowed)
                && let Some(id) = candidate
            {
                cx.ctl.state.selected_id = id;
                review = Some(if notice.kind == "categories" { notice.path.clone() } else { String::new() });
            }
            ui.set_item_tooltip("Select a profile containing this referenced mod. A category-map notice reviews the selected referenced mod. Fields start unchecked.");
            next_button(ui, "Dismiss this metadata notice");
            if button(ui, "Dismiss this metadata notice", false, current && idle) {
                cx.act(|c| {
                    let library = c.library.as_ref().ok_or_else(|| anyhow::anyhow!("Open a library first."))?;
                    Ok(dismiss(library, &notice)?)
                });
                self.rescan(cx);
                self.selected = None;
            }
        }
        next_button(ui, "Refresh metadata notices");
        if button(ui, "Refresh metadata notices", false, idle) {
            self.rescan(cx);
        }
        next_button(ui, "Close metadata notices");
        if button(ui, "Close metadata notices", false, true) {
            cx.nav.dialog = Dialog::None;
        }
        review
    }

    // shortcut: the observer has no "scan now" setter, so this drops the listed notices until the
    // rescan lands (~0.2 s); add `MetadataObserver::request_scan` if the flicker matters.
    fn rescan(&self, cx: &mut Ctx<'_>) {
        let now = cx.ctl.now();
        cx.ctl.observer.invalidate(now);
    }
}
