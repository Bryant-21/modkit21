//! Interrupted and cancelled copies are reported by the controller and leave the completed copies owned.

use std::collections::BTreeSet;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::library::ModRow;
use mod_manager::migration::MigrationReview;
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, TreeNodeFlags, Ui};
use ui_kit::widgets::{heading, scaled, section, status_indicator};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::testing::record;

#[derive(Default)]
pub struct MigrationUi {
    pub selected: BTreeSet<String>,
    pub ack: bool,
    reviewed: Option<MigrationReview>,
}

/// Imported references with a folder: the only rows that can be copied.
pub fn eligible(ctl: &Controller) -> Vec<&ModRow> {
    ctl.state.rows.iter().filter(|row| row.kind == "external" && !row.source.is_empty()).collect()
}

impl MigrationUi {
    pub fn review(&self, ctl: &mut Controller) -> Result<()> {
        let ids: Vec<String> = eligible(ctl).iter().filter(|row| self.selected.contains(&row.id)).map(|row| row.id.clone()).collect();
        ctl.review_migration(ids)
    }

    pub fn matches(&self, review: &MigrationReview) -> bool {
        review.sources.iter().map(|source| source.mod_id.clone()).collect::<BTreeSet<_>>() == self.selected
    }

    pub fn copy(&mut self, ctl: &mut Controller) -> Result<()> {
        let review = ctl.state.reviews.migration_review.as_ref().ok_or_else(|| Error::invalid("Review selected imported sources before copying."))?;
        if !self.ack || !self.matches(review) || review.required > review.free {
            return Err(Error::invalid("Review the selected copies again and confirm them."));
        }
        ctl.migrate()
    }

    /// A different review resets the acknowledgement.
    fn track(&mut self, review: &MigrationReview) {
        if self.reviewed.as_ref() != Some(review) {
            self.reviewed = Some(review.clone());
            self.ack = false;
        }
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Make imported sources independent", 22.0);
        ui.text_wrapped("Copy selected imported mod folders into your owned library. Original folders stay unchanged. All profiles keep the same mod identity, enabled states, groups, and priorities. Each source commits separately; cancelled batches retain completed copies and roll back the current incomplete copy.");
        let rows: Vec<(String, String, String)> =
            eligible(cx.ctl).iter().map(|row| (row.id.clone(), row.name.clone(), row.source.clone())).collect();
        let ids: BTreeSet<&String> = rows.iter().map(|row| &row.0).collect();
        self.selected.retain(|id| ids.contains(id));
        let _disabled = ui.begin_disabled_with_cond(cx.busy());
        if button(ui, "Select available sources##mm_migration", false, true) {
            self.selected = rows.iter().map(|row| row.0.clone()).collect();
        }
        ui.same_line();
        if button(ui, "Clear source selection##mm_migration", false, true) {
            self.selected.clear();
        }
        ui.child_window("source_copy_selection")
            .size([0.0, scaled(ui, 150.0)])
            .child_flags(ChildFlags::BORDERS)
            .build(ui, || {
                let mut clipper = ListClipper::new(rows.len()).begin(ui);
                while clipper.step() {
                    for index in clipper.display_range() {
                        let (id, name, source) = &rows[index];
                        let _id = ui.push_id(id.as_str());
                        let mut value = self.selected.contains(id);
                        if ui.checkbox("##include_source", &mut value) {
                            if value {
                                self.selected.insert(id.clone());
                            } else {
                                self.selected.remove(id);
                            }
                        }
                        ui.same_line();
                        ui.text(name);
                        ui.set_item_tooltip(source);
                    }
                }
            });
        ui.text_wrapped(format!(
            "{} / {} available imported sources selected. Unmanaged game content is excluded.",
            thousands(self.selected.len() as u64),
            thousands(rows.len() as u64)
        ));
        if button(ui, "Review selected copies##mm_migration", true, !self.selected.is_empty()) {
            let reviewed = self.review(cx.ctl);
            report(cx.ctl, reviewed);
        }
        let Some(review) = cx.ctl.state.reviews.migration_review.clone() else { return };
        self.track(&review);
        section(ui, "copy_review", "Copy review", || {
            let files: usize = review
                .sources
                .iter()
                .map(|item| item.manifest.as_object().map(|m| m.len()).or(item.manifest.as_array().map(Vec::len)).unwrap_or(0))
                .sum();
            ui.text_wrapped(format!(
                "{} sources | {} files | {} payload bytes\nEstimated space with headroom: {} bytes\nAvailable at review: {} bytes",
                thousands(review.sources.len() as u64),
                thousands(files as u64),
                thousands(review.bytes),
                thousands(review.required),
                thousands(review.free)
            ));
            ui.text_wrapped("The complete folders are copied, including metadata, hidden files, and empty directories. Stored installer scripts stay inert. Source identity is retained; subsequent uninstall/reinstall affects only the owned copy.");
            if disclosure(ui, "Affected sources and profiles##mm_migration", TreeNodeFlags::NONE) {
                for source in &review.sources {
                    let shown: Vec<&str> = source.profiles.iter().take(20).map(String::as_str).collect();
                    ui.text_wrapped(format!(
                        "{}: {}\nAffected profiles ({}): {}",
                        source.name,
                        source.source,
                        source.profiles.len(),
                        shown.join(", ")
                    ));
                }
            }
            let same = self.matches(&review);
            if !same {
                ui.text_wrapped("Selection changed. Review the selected copies again.");
            }
            if review.required > review.free {
                status_indicator(ui, "Insufficient space at review. Free space is checked again before copying.", "warning");
            }
            ui.checkbox("Copy these sources and preserve every profile reference##mm_migration", &mut self.ack);
            record(ui, "Copy these sources and preserve every profile reference##mm_migration");
            if button(ui, "Copy into owned library##mm_migration", true, same && self.ack && review.required <= review.free) {
                let copied = self.copy(cx.ctl);
                report(cx.ctl, copied);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::{A, B, Fixture};

    #[test]
    fn review_copy_and_selection_change_guard() {
        let mut fixture = Fixture::new();
        std::fs::write(fixture.dir.path().join("sources").join(A).join("file.txt"), b"payload").unwrap();
        assert_eq!(eligible(&fixture.ctl).len(), 2);
        let mut migration = MigrationUi { selected: BTreeSet::from([A.to_owned()]), ..Default::default() };
        migration.review(&mut fixture.ctl).unwrap();
        fixture.settle();
        let review = fixture.ctl.state.reviews.migration_review.clone().expect("review");
        assert!(migration.matches(&review));
        migration.track(&review);
        assert!(migration.copy(&mut fixture.ctl).is_err(), "copy needs the acknowledgement");
        migration.ack = true;
        migration.selected.insert(B.into());
        assert!(!migration.matches(&review));
        assert!(migration.copy(&mut fixture.ctl).is_err(), "a changed selection needs a new review");
        migration.selected.remove(B);
        migration.copy(&mut fixture.ctl).unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
        let row = &fixture.ctl.state.rows[fixture.ctl.state.rows_by_id[A]];
        assert_eq!(row.kind, "owned");
        assert!(fixture.dir.path().join("sources").join(A).join("file.txt").is_file(), "original folder unchanged");
    }
}
