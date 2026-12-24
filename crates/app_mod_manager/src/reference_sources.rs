//! Relinks a referenced mod's shared source pointer after review; no source files are touched.

use anyhow::{Result, bail};
use mod_manager::controller::{Controller, JobState};
use serde_json::Value;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::dialogs::pick_folder;
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nav::Dialog;
use crate::testing::record;
use crate::toolbar::button;

#[derive(Default)]
pub struct SourceUi {
    pub mod_id: String,
    pub path: String,
    token: String,
    pub accept_identity: bool,
    saving: bool,
}

pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn busy(ctl: &Controller) -> bool {
    ctl.busy() || ctl.runtime_active()
}

impl SourceUi {
    pub fn open(&mut self, cx: &mut Ctx<'_>) -> Result<()> {
        let state = &cx.ctl.state;
        let row = state.rows_by_id.get(&state.selected_id).map(|&i| &state.rows[i]);
        let Some(row) = row.filter(|r| r.kind == "external") else {
            bail!("Choose a referenced source mod first.");
        };
        (self.mod_id, self.path, self.token) = (row.id.clone(), row.source.clone(), String::new());
        (self.accept_identity, self.saving) = (false, false);
        cx.ctl.state.reviews.relink_review = None;
        cx.nav.dialog = Dialog::RelinkSource;
        Ok(())
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Relink referenced source folder", 22.0);
        ui.text_wrapped("Choose the same mod at its new location. This updates its shared local source pointer across profiles. Source folders and original MO2 configuration stay intact. A guarded metadata Undo is available afterwards.");
        let ctl = &cx.ctl;
        if self.saving && !ctl.busy() && ctl.state.job_state == JobState::Completed && ctl.state.reviews.relink_review.is_none() {
            cx.nav.dialog = Dialog::None;
            return;
        }
        {
            let _disabled = ui.begin_disabled_with_cond(busy(cx.ctl));
            ui.set_next_item_width(-1.0);
            let mut changed = ui.input_text("##reference_source_path", &mut self.path).build();
            record(ui, "##reference_source_path");
            if button(ui, "Browse reference folder", false, true)
                && let Some(chosen) = pick_folder("Choose the ordinary source folder for this referenced mod", &self.path)
            {
                self.path = chosen.to_string_lossy().into_owned();
                changed = true;
            }
            if changed {
                cx.ctl.state.reviews.relink_review = None;
                (self.accept_identity, self.token) = (false, String::new());
            }
            ui.same_line();
            if button(ui, "Review referenced source", false, !self.path.trim().is_empty()) {
                (self.accept_identity, self.token) = (false, String::new());
                let (id, path) = (self.mod_id.clone(), self.path.clone());
                cx.act(|c| Ok(c.review_reference_source(&id, &path)?));
            }
        }
        let plan = cx.ctl.state.reviews.relink_review.clone();
        let height = -ui.frame_height_with_spacing() * 4.0;
        ui.child_window("reference_source_review").size([0.0, height]).build(ui, || match &plan {
            Some(plan) => {
                if self.token != plan.fingerprint {
                    (self.token, self.accept_identity) = (plan.fingerprint.clone(), false);
                }
                let old = text(&plan.old_source);
                ui.text_wrapped(text(&plan.name));
                ui.text_wrapped(format!("Previous source: {}", if old.is_empty() { "Unavailable" } else { &old }));
                ui.text_wrapped(format!("Reviewed source: {}", plan.source));
                ui.text_wrapped(format!(
                    "{} files, {} bytes; shared by {} local profile entries",
                    thousands(plan.files as u64),
                    thousands(plan.bytes),
                    plan.profiles
                ));
                ui.text_wrapped("Inventory uses names, file identities, sizes and modification times; this is not a filesystem snapshot or a payload-content equivalence check. Confirm this is the same mod before retaining its title/version/Nexus metadata.");
            }
            None => ui.text_wrapped("Review this ordinary folder before changing the source. Nested links and manager-owned libraries are rejected."),
        });
        let _disabled = ui.begin_disabled_with_cond(busy(cx.ctl));
        let ack = "This folder is the same referenced mod";
        ui.checkbox(ack, &mut self.accept_identity);
        record(ui, ack);
        if button(ui, "Apply reviewed source relink", true, plan.is_some() && self.accept_identity) {
            let accept = self.accept_identity;
            cx.act(|c| Ok(c.relink_source(accept)?));
            self.saving = cx.ctl.busy();
        }
        ui.same_line();
        if button(ui, "Cancel source relink", false, true) {
            cx.ctl.state.reviews.relink_review = None;
            cx.nav.dialog = Dialog::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Condition;

    #[test]
    fn relink_reviews_the_typed_folder_and_needs_the_identity_ack() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut page = SourceUi::default();
        f.controller.state.selected_id = "missing".into();
        assert_eq!(page.open(&mut p.cx(&mut f.controller)).unwrap_err().to_string(), "Choose a referenced source mod first.");
        let row = f.controller.state.rows.iter().find(|r| r.kind == "external").unwrap().clone();
        f.controller.state.selected_id = row.id.clone();
        page.open(&mut p.cx(&mut f.controller)).unwrap();
        assert_eq!((page.path.as_str(), p.nav.dialog), (row.source.as_str(), Dialog::RelinkSource));
        let mut h = Headless::new([800.0, 600.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager")
                        .position([0.0, 0.0], Condition::Always)
                        .size([780.0, 580.0], Condition::Always)
                        .build(|| {
                            if p.nav.dialog == Dialog::RelinkSource {
                                page.draw(ui, &mut p.cx(&mut f.controller));
                            }
                        });
                }
            };
        }
        h.warm(draw!());
        h.click(&h.find("Review referenced source"), draw!());
        fixtures::settle(&mut f.controller);
        h.frame(draw!());
        assert!(f.controller.state.reviews.relink_review.is_some(), "{}", f.controller.state.error);
        assert!(!page.accept_identity);
        h.click(&h.find("Cancel source relink"), draw!());
        assert_eq!(p.nav.dialog, Dialog::None);
        assert!(f.controller.state.reviews.relink_review.is_none());
    }
}
