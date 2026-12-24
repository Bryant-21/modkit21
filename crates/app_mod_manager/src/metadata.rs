use anyhow::{Result, bail};
use mod_manager::controller::{Controller, JobState};
use ui_kit::dear_app::imgui::{ListClipper, Ui};
use ui_kit::widgets::{heading, scaled};

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::recovery::show_owned_review;
use crate::testing::record;
use crate::toolbar::button;

#[derive(Default)]
pub struct MetadataUi {
    pub mod_id: String,
    pub title: String,
    pub remove_ack: bool,
    remove_token: String,
    removing: bool,
    pub reference_ack: bool,
    reference_token: String,
    pub field: String,
    pub value: String,
    field_token: String,
    field_saving: bool,
    pub group_path: String,
    group_token: String,
    group_saving: bool,
    pub empty_name: String,
    pub empty_after: String,
    empty_saving: bool,
}

fn idle(ctl: &Controller) -> bool {
    !ctl.busy() && !ctl.runtime_active()
}

fn finished(ctl: &Controller) -> bool {
    !ctl.busy() && ctl.state.job_state == JobState::Completed
}

fn input(ui: &Ui, id: &str, value: &mut String, disabled: bool) {
    let _disabled = ui.begin_disabled_with_cond(disabled);
    ui.set_next_item_width(-1.0);
    ui.input_text(id, value).build();
    record(ui, id);
}

impl MetadataUi {
    pub fn new_mod(&mut self, cx: &mut Ctx<'_>, after: &str) {
        (self.empty_name, self.empty_after, self.empty_saving) = (String::new(), after.into(), false);
        cx.nav.dialog = Dialog::CreateEmptyMod;
    }

    pub fn draw_empty(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if self.empty_saving && finished(cx.ctl) {
            cx.shared.selected_mods = [cx.ctl.state.selected_id.clone()].into();
            cx.shared.selection_anchor = Some(cx.ctl.state.selected_id.clone());
            cx.nav.dialog = Dialog::None;
            return;
        }
        heading(ui, "Create empty mod", 17.0);
        ui.text_wrapped("Add an empty folder to your library. Open it to add loose files or plugins.");
        let anchor = cx.ctl.state.rows_by_id.get(&self.empty_after).map(|&i| cx.ctl.state.rows[i].name.clone());
        ui.text_disabled(anchor.map_or("Insert at the end of the library".into(), |name| format!("Insert below: {name}")));
        ui.set_next_item_width(-1.0);
        if ui.is_window_appearing() {
            ui.set_keyboard_focus_here();
        }
        ui.input_text("##empty_mod_name", &mut self.empty_name).hint("Mod name").build();
        record(ui, "##empty_mod_name");
        if button(ui, "Create mod", true, !self.empty_name.trim().is_empty() && idle(cx.ctl)) {
            let (name, after) = (self.empty_name.clone(), self.empty_after.clone());
            cx.act(|c| Ok(c.create_empty_mod(&name, &after)?));
            self.empty_saving = cx.ctl.busy();
        }
        ui.same_line();
        if button(ui, "Cancel", false, !cx.ctl.busy()) {
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn rename_group(&mut self, cx: &mut Ctx<'_>, group: &str) -> Result<()> {
        (self.group_path, self.group_token, self.group_saving) = (group.into(), String::new(), false);
        cx.ctl.inspect_group_name(group)?;
        cx.nav.dialog = Dialog::RenameGroup;
        Ok(())
    }

    pub fn draw_group(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Rename local organization group", 22.0);
        ui.text_wrapped("This moves the group and every nested descendant in this profile. Mod titles, source folders and other profiles stay intact. Undo restores the previous hierarchy.");
        let Some(plan) = cx.ctl.state.reviews.group_review.clone() else {
            if self.group_saving && finished(cx.ctl) {
                cx.nav.dialog = Dialog::None;
            } else {
                ui.text_disabled(if cx.ctl.busy() { "Reviewing hierarchy..." } else { "Reopen the group to review it again." });
            }
            return;
        };
        if self.group_token != plan.expected {
            (self.group_token, self.group_path) = (plan.expected.clone(), plan.original.clone());
        }
        ui.text_wrapped(format!("{}: {} profile entries including descendants", plan.original, plan.affected));
        input(ui, "##local_group_path", &mut self.group_path, !idle(cx.ctl));
        if button(ui, "Rename reviewed group", true, idle(cx.ctl)) {
            let path = self.group_path.clone();
            cx.act(|c| Ok(c.rename_group(&path)?));
            self.group_saving = cx.ctl.busy();
        }
        ui.same_line();
        if button(ui, "Cancel group rename", false, !cx.ctl.busy()) {
            cx.ctl.state.reviews.group_review = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn edit_field(&mut self, cx: &mut Ctx<'_>, mod_id: &str, field: &str) -> Result<()> {
        cx.ctl.state.selected_id = mod_id.into();
        match field {
            "name" => self.rename(cx),
            "status" => {
                cx.shared.right_pane = "Information".into();
                Ok(())
            }
            _ => {
                (self.mod_id, self.field, self.field_token, self.field_saving) =
                    (mod_id.into(), field.into(), String::new(), false);
                cx.ctl.inspect_mod_field(mod_id, field)?;
                cx.nav.dialog = Dialog::EditModField;
                Ok(())
            }
        }
    }

    pub fn draw_field(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let mut title = self.field.clone();
        if let Some(first) = title.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        heading(ui, &format!("Edit {title}"), 22.0);
        ui.text_wrapped("Priority applies to this local profile; metadata fields are shared across local profiles. These edits survive repeated MO2 imports. Original source files stay intact.");
        if self.field == "nexus" {
            ui.text_wrapped("Changing the mod ID clears the old file ID to avoid attributing an installed file to a different mod.");
        }
        if self.field == "category" {
            ui.text_wrapped("Enter one category path per line, at most 32. The first is primary; an empty value removes memberships.");
        }
        let Some(plan) = cx.ctl.state.reviews.field_review.clone() else {
            if self.field_saving && finished(cx.ctl) {
                cx.nav.dialog = Dialog::None;
            } else {
                ui.text_disabled(if cx.ctl.busy() {
                    "Reviewing local field..."
                } else {
                    "Reopen editing to review the current target."
                });
            }
            return;
        };
        if plan.expected != self.field_token {
            (self.field_token, self.value) = (plan.expected.clone(), plan.value.clone());
        }
        let height = -ui.frame_height_with_spacing() * 3.0;
        let busy = !idle(cx.ctl);
        let multiline = matches!(self.field.as_str(), "category" | "notes");
        ui.child_window("field_edit_body").size([0.0, height]).build(ui, || {
            if multiline {
                let _disabled = ui.begin_disabled_with_cond(busy);
                let size = [0.0, (ui.content_region_avail()[1] - scaled(ui, 10.0)).max(scaled(ui, 80.0))];
                ui.set_next_item_width(-1.0);
                ui.input_text_multiline("##mod_field_value", &mut self.value, size).build();
                record(ui, "##mod_field_value");
            } else {
                input(ui, "##mod_field_value", &mut self.value, busy);
            }
        });
        if button(ui, "Save local field", true, idle(cx.ctl)) {
            let value = self.value.clone();
            cx.act(|c| Ok(c.edit_mod_field(&value)?));
            self.field_saving = cx.ctl.busy();
        }
        ui.same_line();
        if button(ui, "Cancel field edit", false, !cx.ctl.busy()) {
            cx.ctl.state.reviews.field_review = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn rename(&mut self, cx: &mut Ctx<'_>) -> Result<()> {
        let state = &cx.ctl.state;
        let row = state.rows_by_id.get(&state.selected_id).map(|&i| &state.rows[i]);
        let Some(row) = row.filter(|r| matches!(r.kind.as_str(), "external" | "owned")) else {
            bail!("Choose an owned or referenced mod display title.");
        };
        (self.mod_id, self.title) = (row.id.clone(), row.name.clone());
        let id = self.mod_id.clone();
        cx.ctl.inspect_mod_name(&id)?;
        cx.nav.dialog = Dialog::RenameModTitle;
        Ok(())
    }

    pub fn remove(&mut self, cx: &mut Ctx<'_>) -> Result<()> {
        let state = &cx.ctl.state;
        let row = state.rows_by_id.get(&state.selected_id).map(|&i| &state.rows[i]);
        let Some(row) = row.filter(|r| r.kind == "owned") else {
            bail!("Delete applies to owned mods only. Referenced source folders remain intact; disable the reference locally instead.");
        };
        (self.mod_id, self.remove_ack, self.remove_token, self.removing) = (row.id.clone(), false, String::new(), false);
        let id = self.mod_id.clone();
        cx.ctl.review_owned(&id)?;
        cx.nav.dialog = Dialog::RemoveOwnedMod;
        Ok(())
    }

    /// Reviews removing these entries (the selected mod when empty) from the local profile.
    pub fn remove_references(&mut self, cx: &mut Ctx<'_>, selected: Vec<String>) -> Result<()> {
        let selected = if selected.is_empty() { vec![cx.ctl.state.selected_id.clone()] } else { selected };
        (self.reference_ack, self.reference_token, self.removing) = (false, String::new(), false);
        cx.ctl.review_reference_removal(selected)?;
        cx.nav.dialog = Dialog::RemoveReferences;
        Ok(())
    }

    pub fn draw_reference_removal(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Remove local profile entries", 22.0);
        let Some(plan) = cx.ctl.state.reviews.reference_review.clone() else {
            if self.removing && finished(cx.ctl) {
                cx.nav.dialog = Dialog::None;
            } else {
                ui.text_wrapped(if cx.ctl.busy() {
                    "Reviewing selected references/separators..."
                } else {
                    "No valid review is available. Return to Library and review again."
                });
            }
            return;
        };
        if self.reference_token != plan.expected {
            (self.reference_token, self.reference_ack) = (plan.expected.clone(), false);
        }
        ui.text_wrapped(format!("{} entries in {}", plan.mod_ids.len(), plan.profile_name));
        ui.text_wrapped("This removes their membership in this local profile. Source folders and other profiles stay intact. Repeated imports preserve the removal. Undo restores these entries while no later edit has changed the profile.");
        let height = -ui.frame_height_with_spacing() * 3.0;
        ui.child_window("reference_remove_details").size([0.0, height]).build(ui, || {
            let mut clipper = ListClipper::new(plan.mod_ids.len()).begin(ui);
            while clipper.step() {
                for index in clipper.display_range() {
                    ui.text(format!("{} | {}", plan.names[index], plan.kinds[index]));
                }
            }
        });
        let ack = "Remove these reviewed profile entries; retain source content";
        ui.checkbox(ack, &mut self.reference_ack);
        record(ui, ack);
        if button(ui, "Remove reviewed references", true, self.reference_ack && idle(cx.ctl)) {
            cx.act(|c| Ok(c.remove_references()?));
            self.removing = cx.ctl.busy();
        }
        ui.same_line();
        if button(ui, "Cancel reference removal", false, !cx.ctl.busy()) {
            cx.ctl.state.reviews.reference_review = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn draw_rename(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Rename shared display title", 22.0);
        ui.text_wrapped("This changes the mod's display title across local profiles. Identity, source directory, payloads and original MO2 metadata remain intact.");
        let plan = cx.ctl.state.reviews.name_review.clone().filter(|p| p.mod_id == self.mod_id);
        let Some(plan) = plan else {
            let state = &cx.ctl.state;
            let renamed = state.rows_by_id.get(&self.mod_id).is_some_and(|&i| state.rows[i].name == self.title.trim());
            if finished(cx.ctl) && renamed {
                cx.nav.dialog = Dialog::None;
                return;
            }
            ui.text_disabled(if cx.ctl.busy() {
                "Reviewing the frozen local mod target..."
            } else {
                "No reviewed title is available. Return to Library and reopen editing."
            });
            return;
        };
        ui.text_wrapped(format!("Current: {}", plan.name));
        input(ui, "##mod_display_title", &mut self.title, !idle(cx.ctl));
        if button(ui, "Save display title", true, idle(cx.ctl) && !self.title.trim().is_empty()) {
            let title = self.title.clone();
            cx.act(|c| Ok(c.rename_mod_name(&title)?));
        }
        ui.same_line();
        if button(ui, "Cancel title edit", false, !cx.ctl.busy()) {
            cx.ctl.state.reviews.name_review = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn draw_remove(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Remove owned mod with recovery", 22.0);
        let reviews = &cx.ctl.state.reviews;
        let review = reviews.lifecycle_review.clone().filter(|r| r.mod_id == self.mod_id && reviews.restore_preview.is_none());
        let Some(review) = review else {
            if self.removing && finished(cx.ctl) {
                cx.nav.dialog = Dialog::None;
                return;
            }
            ui.text_disabled(if cx.ctl.busy() {
                "Reviewing the frozen owned mod target..."
            } else {
                "No owned review is available. Return to Library and review again."
            });
            return;
        };
        if self.remove_token != review.token {
            (self.remove_token, self.remove_ack) = (review.token.clone(), false);
        }
        ui.text_wrapped(&review.name);
        ui.text_wrapped("Remove this owned mod from every affected local profile and retain its complete folder in Recovery. Source MO2 folders and game directories stay intact.");
        let height = ui.text_line_height_with_spacing().max(ui.content_region_avail()[1] - ui.frame_height_with_spacing() * 3.0);
        ui.child_window("owned_remove_details").size([0.0, height]).build(ui, || show_owned_review(ui, &review));
        let ack = "Keep complete recovery content and remove this owned mod";
        ui.checkbox(ack, &mut self.remove_ack);
        record(ui, ack);
        if button(ui, "Remove reviewed owned mod", true, self.remove_ack && idle(cx.ctl)) {
            cx.act(|c| Ok(c.uninstall()?));
            self.removing = cx.ctl.busy();
        }
        ui.same_line();
        if button(ui, "Cancel mod removal", false, !cx.ctl.busy()) {
            cx.ctl.state.reviews.lifecycle_review = None;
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

    fn first_mod(ctl: &Controller, kind: &str) -> String {
        ctl.state.rows.iter().find(|r| r.kind == kind).map(|r| r.id.clone()).expect("fixture row")
    }

    #[test]
    fn create_empty_mod_selects_it_and_closes() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut page = MetadataUi::default();
        page.new_mod(&mut p.cx(&mut f.controller), "");
        let mut h = Headless::new([800.0, 600.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager")
                        .position([0.0, 0.0], Condition::Always)
                        .size([780.0, 580.0], Condition::Always)
                        .build(|| {
                            if p.nav.dialog == Dialog::CreateEmptyMod {
                                page.draw_empty(ui, &mut p.cx(&mut f.controller));
                            }
                        });
                }
            };
        }
        h.warm(draw!());
        let field = h.find("##empty_mod_name");
        h.text(&field, "Fresh mod", draw!());
        h.click(&h.find("Create mod"), draw!());
        fixtures::settle(&mut f.controller);
        h.frame(draw!());
        assert_eq!(p.nav.dialog, Dialog::None, "{}", f.controller.state.error);
        let selected = &f.controller.state.selected_id;
        let row = &f.controller.state.rows[f.controller.state.rows_by_id[selected]];
        assert_eq!(row.name, "Fresh mod");
        assert!(p.shared.selected_mods.contains(selected));
    }

    #[test]
    fn rename_and_remove_refuse_the_wrong_kinds() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut page = MetadataUi::default();
        f.controller.state.selected_id = first_mod(&f.controller, "external");
        let error = page.remove(&mut p.cx(&mut f.controller)).unwrap_err();
        assert!(error.to_string().starts_with("Delete applies to owned mods only."));
        f.controller.state.selected_id = "missing".into();
        assert_eq!(
            page.rename(&mut p.cx(&mut f.controller)).unwrap_err().to_string(),
            "Choose an owned or referenced mod display title."
        );
        let id = first_mod(&f.controller, "external");
        page.edit_field(&mut p.cx(&mut f.controller), &id, "status").unwrap();
        assert_eq!(p.shared.right_pane, "Information");
    }

    #[test]
    fn field_edit_reviews_saves_and_closes() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut page = MetadataUi::default();
        let id = first_mod(&f.controller, "external");
        page.edit_field(&mut p.cx(&mut f.controller), &id, "notes").unwrap();
        fixtures::settle(&mut f.controller);
        assert_eq!(p.nav.dialog, Dialog::EditModField);
        let mut h = Headless::new([800.0, 600.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager")
                        .position([0.0, 0.0], Condition::Always)
                        .size([780.0, 580.0], Condition::Always)
                        .build(|| {
                            if p.nav.dialog == Dialog::EditModField {
                                page.draw_field(ui, &mut p.cx(&mut f.controller));
                            }
                        });
                }
            };
        }
        h.warm(draw!());
        page.value = "Local note".into();
        h.click(&h.find("Save local field"), draw!());
        fixtures::settle(&mut f.controller);
        h.frame(draw!());
        assert_eq!(p.nav.dialog, Dialog::None, "{}", f.controller.state.error);
    }
}
