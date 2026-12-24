use std::collections::BTreeSet;

use anyhow::{Result, bail};
use mod_manager::controller::{Controller, JobState};
use mod_manager::source_metadata::LABELS;
use serde_json::Value;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::dialogs::pick_file;
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::reference_sources::text;
use crate::testing::record;
use crate::toolbar::button;

#[derive(Default)]
pub struct SourceMetadataUi {
    pub mod_id: String,
    pub category_file: String,
    token: String,
    pub selected: BTreeSet<String>,
    saving: bool,
}

fn display(field: &str, value: &Value) -> String {
    match field {
        "nexus" => {
            let game = text(&value[0]);
            let game = if game.is_empty() { "No game".into() } else { game };
            format!("{game} / mod {} / file {}", text(&value[1]), text(&value[2]))
        }
        "categories" => {
            let names: Vec<String> = value.as_array().map(|a| a.iter().map(text).collect()).unwrap_or_default();
            if names.is_empty() { "Uncategorized".into() } else { names.join(", ") }
        }
        _ => {
            let value = text(value);
            if value.is_empty() { "Empty".into() } else { value }
        }
    }
}

fn label(field: &str) -> &str {
    LABELS.iter().find(|(name, _)| *name == field).map_or(field, |(_, label)| label)
}

fn busy(ctl: &Controller) -> bool {
    ctl.busy() || ctl.runtime_active()
}

impl SourceMetadataUi {
    pub fn open(&mut self, cx: &mut Ctx<'_>, category_file: &str) -> Result<()> {
        let state = &cx.ctl.state;
        let row = state.rows_by_id.get(&state.selected_id).map(|&i| &state.rows[i]);
        let Some(row) = row.filter(|r| r.kind == "external") else {
            bail!("Choose a referenced mod first.");
        };
        (self.mod_id, self.category_file, self.token) = (row.id.clone(), category_file.into(), String::new());
        (self.selected, self.saving) = (BTreeSet::new(), false);
        cx.ctl.state.reviews.source_metadata_review = None;
        cx.nav.dialog = Dialog::RefreshSourceMetadata;
        let id = self.mod_id.clone();
        cx.ctl.review_source_metadata(&id, category_file)?;
        Ok(())
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Refresh referenced source metadata", 22.0);
        ui.text_wrapped("Choose fields from meta.ini to refresh shared local metadata. Unchecked fields retain local customizations. Guarded Undo is available afterwards.");
        let ctl = &cx.ctl;
        if self.saving
            && !ctl.busy()
            && ctl.state.job_state == JobState::Completed
            && ctl.state.reviews.source_metadata_review.is_none()
        {
            cx.nav.dialog = Dialog::None;
            return;
        }
        {
            let _disabled = ui.begin_disabled_with_cond(busy(cx.ctl));
            ui.set_next_item_width(-1.0);
            let mut changed = ui
                .input_text("##source_category_mapping", &mut self.category_file)
                .hint("Optional MO2 categories.dat mapping")
                .build();
            record(ui, "##source_category_mapping");
            if button(ui, "Choose category mapping", false, true)
                && let Some(chosen) = pick_file("Choose the source MO2 category mapping", &[("MO2 categories", "*.dat")], "")
            {
                self.category_file = chosen.to_string_lossy().into_owned();
                changed = true;
            }
            if changed {
                cx.ctl.state.reviews.source_metadata_review = None;
                (self.selected, self.token) = (BTreeSet::new(), String::new());
            }
            ui.same_line();
            if button(ui, "Review source metadata", false, true) {
                (self.selected, self.token) = (BTreeSet::new(), String::new());
                let (id, file) = (self.mod_id.clone(), self.category_file.clone());
                cx.act(|c| Ok(c.review_source_metadata(&id, &file)?));
            }
        }
        let plan = cx.ctl.state.reviews.source_metadata_review.clone();
        let height = -ui.frame_height_with_spacing() * 3.0;
        let disabled = busy(cx.ctl);
        ui.child_window("source_metadata_review").size([0.0, height]).build(ui, || {
            let Some(plan) = &plan else {
                ui.text_wrapped("Review the source metadata before choosing fields. Category IDs need an explicit category mapping. Unsupported encoded values remain unavailable.");
                return;
            };
            let token = format!("{}{:?}", plan.expected, plan.inputs);
            if self.token != token {
                (self.token, self.selected) = (token, BTreeSet::new());
            }
            ui.text_wrapped(format!("{} | {} local profile entries", plan.name, plan.profiles));
            ui.text_wrapped(format!("Source: {}", plan.source));
            let _disabled = ui.begin_disabled_with_cond(disabled);
            for field in &plan.fields {
                let _id = ui.push_id(&field.name);
                let mut chosen = self.selected.contains(&field.name);
                let checkbox = format!("{}###source_field", label(&field.name));
                let changed = {
                    let _issue = ui.begin_disabled_with_cond(!field.issue.is_empty());
                    ui.checkbox(&checkbox, &mut chosen)
                };
                record(ui, &checkbox);
                if changed && field.issue.is_empty() {
                    if chosen {
                        self.selected.insert(field.name.clone());
                    } else {
                        self.selected.remove(&field.name);
                    }
                }
                ui.text_wrapped(format!("Local: {}", display(&field.name, &field.current)));
                if field.issue.is_empty() {
                    ui.text_wrapped(format!("Source: {}", display(&field.name, &field.value)));
                } else {
                    ui.text_wrapped(format!("Unavailable: {}", field.issue));
                }
                if !field.warning.is_empty() {
                    ui.text_wrapped(&field.warning);
                }
                ui.separator();
            }
        });
        let _disabled = ui.begin_disabled_with_cond(busy(cx.ctl));
        ui.text_disabled(format!("{} fields selected", self.selected.len()));
        if button(ui, "Apply selected source fields", true, plan.is_some() && !self.selected.is_empty()) {
            let selected: Vec<String> = self.selected.iter().cloned().collect();
            cx.act(|c| Ok(c.refresh_source_metadata(selected)?));
            self.saving = cx.ctl.busy();
        }
        ui.same_line();
        if button(ui, "Cancel metadata refresh", false, true) {
            cx.ctl.state.reviews.source_metadata_review = None;
            cx.nav.dialog = Dialog::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};

    #[test]
    fn open_reviews_the_selected_reference_only() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut page = SourceMetadataUi::default();
        f.controller.state.selected_id = "missing".into();
        let error = page.open(&mut p.cx(&mut f.controller), "").unwrap_err();
        assert_eq!(error.to_string(), "Choose a referenced mod first.");
        let id = f.controller.state.rows.iter().find(|r| r.kind == "external").unwrap().id.clone();
        f.controller.state.selected_id = id;
        page.open(&mut p.cx(&mut f.controller), "").unwrap();
        fixtures::settle(&mut f.controller);
        assert_eq!(p.nav.dialog, Dialog::RefreshSourceMetadata);
        assert!(f.controller.state.reviews.source_metadata_review.is_some(), "{}", f.controller.state.error);
    }
}
