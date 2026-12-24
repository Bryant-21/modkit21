use std::collections::BTreeMap;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::profile_recipes::{Candidate, Entry, ImportPlan, Recipe};
use mod_manager::text::fold;
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, StyleColor, TreeNodeFlags, Ui};
use ui_kit::dialogs::pick_file;
use ui_kit::widgets::{heading, scaled};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::testing::record;
use crate::toolbar::fill_width;

#[derive(Default)]
pub struct TransfersUi {
    pub path: String,
    pub name: String,
    pub query: String,
    pub config_name: String,
    /// Recipe entry id to local mod id.
    pub mapping: BTreeMap<String, String>,
    pub ack: bool,
    seen: Option<Recipe>,
    reviewed: Option<ImportPlan>,
    payloads: Vec<Entry>,
    positions: BTreeMap<String, usize>,
}

fn truncated(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

impl TransfersUi {
    /// A newly read recipe resets the form to the proven suggestions.
    pub fn sync(&mut self, ctl: &Controller) {
        let Some(recipe) = &ctl.state.reviews.recipe else { return };
        if self.seen.as_ref() == Some(recipe) {
            return;
        }
        self.seen = Some(recipe.clone());
        self.mapping = ctl.state.reviews.recipe_suggestions.clone();
        self.name = format!("{} (transferred)", truncated(&recipe.name, 185));
        self.ack = false;
        self.query.clear();
        self.config_name = recipe.files.first().map_or_else(String::new, |file| file.0.clone());
        self.payloads = recipe.entries.iter().filter(|entry| entry.kind != "separator").cloned().collect();
        self.positions = recipe.entries.iter().enumerate().map(|(index, entry)| (entry.id.clone(), index)).collect();
    }

    pub fn missing(&self) -> usize {
        self.payloads.iter().filter(|entry| !self.mapping.contains_key(&entry.id)).count()
    }

    /// The open plan was reviewed for exactly this recipe, profile, name and mapping.
    pub fn same(&self, ctl: &Controller) -> bool {
        let (Some(plan), Some(recipe)) = (&ctl.state.reviews.recipe_plan, &ctl.state.reviews.recipe) else { return false };
        let mapping: Vec<(String, String)> = self.mapping.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        plan.recipe == *recipe && plan.template == ctl.state.profile_id && plan.name == self.name.trim() && plan.mapping == mapping
    }

    pub fn review(&mut self, ctl: &mut Controller) -> Result<()> {
        self.ack = false;
        ctl.review_recipe(self.mapping.clone(), &self.name)
    }

    pub fn apply(&self, ctl: &mut Controller) -> Result<()> {
        if !self.same(ctl) || !self.ack {
            return Err(Error::invalid("Review this profile transfer again and confirm it."));
        }
        ctl.apply_recipe()
    }

    pub fn cancel(&mut self, ctl: &mut Controller) {
        ctl.state.reviews.recipe_plan = None;
        self.ack = false;
        ctl.state.status = "Profile transfer cancelled; no profile changed.".into();
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Portable profile recipes", 22.0);
        ui.text_wrapped("Transfer activation, priority, groups and local configuration to a new profile. Map payloads already present in the destination library. Mod payloads, saves, executable definitions, credential stores and source-folder metadata stay separate; allowlisted configuration text is retained.");
        let footer = ui.frame_height_with_spacing() * 4.0;
        let height = scaled(ui, 100.0).max(ui.content_region_avail()[1] - footer);
        ui.child_window("recipe_details").size([0.0, height]).build(ui, || self.draw_details(ui, cx));
        let allowed = !cx.busy() && !cx.ctl.runtime_active();
        let mapped = cx.ctl.state.reviews.recipe.is_some() && self.missing() == 0;
        let same = self.same(cx.ctl);
        if button(ui, "Review profile transfer##mm_recipe", false, allowed && mapped && !self.name.trim().is_empty()) {
            let reviewed = self.review(cx.ctl);
            report(cx.ctl, reviewed);
        }
        let plan = cx.ctl.state.reviews.recipe_plan.clone();
        match plan.filter(|_| same) {
            Some(plan) => {
                if self.reviewed.as_ref() != Some(&plan) {
                    self.reviewed = Some(plan.clone());
                    self.ack = false;
                }
                ui.text_disabled(format!(
                    "{}{} | {} entries",
                    if plan.existing { "Existing: " } else { "New: " },
                    truncated(&plan.name, 32),
                    thousands(plan.recipe.entries.len() as u64)
                ));
                ui.set_item_tooltip(format!(
                    "{}\n{} allowlisted configuration files\n{}",
                    plan.name,
                    plan.recipe.files.len(),
                    if plan.existing {
                        "Repeat import preserves all existing local edits."
                    } else {
                        "New metadata references the reviewed mapped mods."
                    }
                ));
                ui.checkbox("Keep original profiles and import this reviewed mapping##mm_recipe", &mut self.ack);
                record(ui, "Keep original profiles and import this reviewed mapping##mm_recipe");
            }
            None => self.ack = false,
        }
        let existing = cx.ctl.state.reviews.recipe_plan.as_ref().is_some_and(|plan| plan.existing);
        let apply = if existing { "Use existing transferred profile##mm_recipe" } else { "Import reviewed profile##mm_recipe" };
        if button(ui, apply, true, allowed && same && self.ack) {
            let applied = self.apply(cx.ctl);
            report(cx.ctl, applied);
        }
        ui.same_line();
        if button(ui, "Cancel transfer##mm_recipe", false, allowed) {
            self.cancel(cx.ctl);
        }
    }

    fn draw_details(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        if button(ui, "Export current profile recipe##mm_recipe", false, true) {
            cx.act(|ctl| Ok(ctl.export_recipe()?));
        }
        if !cx.ctl.state.reviews.recipe_export.is_empty() {
            let mut exported = cx.ctl.state.reviews.recipe_export.clone();
            ui.set_next_item_width(-1.0);
            ui.input_text("##recipe_export_path", &mut exported).read_only(true).build();
            record(ui, "##recipe_export_path");
        }
        ui.separator();
        ui.set_next_item_width(-1.0);
        ui.input_text("##recipe_path", &mut self.path).hint("A .modbox-profile.json recipe").build();
        record(ui, "##recipe_path");
        if button(ui, "Choose recipe##mm_recipe", false, true)
            && let Some(path) = pick_file("Choose a profile recipe", &[("Profile recipe", "*.modbox-profile.json *.json")], "")
        {
            self.path = path.to_string_lossy().into_owned();
        }
        ui.same_line();
        if button(ui, "Read recipe##mm_recipe", false, !self.path.trim().is_empty()) {
            let path = self.path.clone();
            cx.act(|ctl| Ok(ctl.inspect_recipe(path)?));
        }
        self.sync(cx.ctl);
        let Some(recipe) = cx.ctl.state.reviews.recipe.clone() else { return };
        let missing = self.missing();
        ui.text_wrapped(format!(
            "{} | {}\n{} payload references, {} local separators, {} configuration files\n{} unmapped; names are never guessed. Separators will be created as local metadata.",
            recipe.name,
            recipe.game,
            thousands(self.payloads.len() as u64),
            thousands((recipe.entries.len() - self.payloads.len()) as u64),
            recipe.files.len(),
            thousands(missing as u64)
        ));
        fill_width(ui, "New profile name##mm_recipe");
        ui.input_text("New profile name##mm_recipe", &mut self.name).build();
        record(ui, "New profile name##mm_recipe");
        let open = if missing > 0 { TreeNodeFlags::DEFAULT_OPEN } else { TreeNodeFlags::NONE };
        if disclosure(ui, "Map recipe mods##mm_recipe", open) {
            ui.set_next_item_width(-1.0);
            ui.input_text("##recipe_candidate_query", &mut self.query).hint("Filter available local mods").build();
            record(ui, "##recipe_candidate_query");
            let query = fold(&self.query);
            let candidates: Vec<&Candidate> =
                cx.ctl.state.reviews.recipe_candidates.iter().filter(|row| fold(&row.name).contains(&query)).collect();
            let available: BTreeMap<&str, &Candidate> =
                cx.ctl.state.reviews.recipe_candidates.iter().map(|row| (row.id.as_str(), row)).collect();
            self.draw_mappings(ui, &candidates, &available);
        }
        if disclosure(ui, "Configuration preview##mm_recipe", TreeNodeFlags::NONE) {
            let names: Vec<&str> = recipe.files.iter().map(|file| file.0.as_str()).collect();
            if !names.is_empty() {
                let mut index = names.iter().position(|name| *name == self.config_name).unwrap_or(0);
                if ui.combo_simple_string("Recipe configuration##mm_recipe", &mut index, &names) {
                    self.config_name = names[index].into();
                }
                let mut text = recipe.files.get(index).map_or_else(String::new, |file| file.1.clone());
                ui.input_text_multiline("##recipe_config_preview", &mut text, [-1.0, scaled(ui, 150.0)]).read_only(true).build();
                record(ui, "##recipe_config_preview");
            }
            ui.text_wrapped("Plugin headers/order and runtime INIs must be reviewed again before native launch. Imported recipes do not carry a validation cache or source game path.");
        }
    }

    fn draw_mappings(&mut self, ui: &Ui, candidates: &[&Candidate], available: &BTreeMap<&str, &Candidate>) {
        let height = ui.frame_height_with_spacing() + ui.text_line_height_with_spacing();
        let payloads = std::mem::take(&mut self.payloads);
        ui.child_window("recipe_mappings")
            .size([0.0, scaled(ui, 180.0)])
            .child_flags(ChildFlags::BORDERS)
            .build(ui, || {
                let mut clipper = ListClipper::new(payloads.len()).items_height(height).begin(ui);
                while clipper.step() {
                    for index in clipper.display_range() {
                        let entry = &payloads[index];
                        let _id = ui.push_id(entry.id.as_str());
                        ui.text(&entry.name);
                        ui.set_item_tooltip(format!(
                            "Recipe identity: {}\nVersion: {}\nPriority: {} | Enabled: {}\nGroup: {}",
                            entry.id,
                            if entry.version.is_empty() { "Unspecified" } else { &entry.version },
                            self.positions.get(&entry.id).copied().unwrap_or(0),
                            if entry.enabled { "True" } else { "False" },
                            if entry.group.is_empty() { "None" } else { &entry.group }
                        ));
                        let target = self.mapping.get(&entry.id).and_then(|id| available.get(id.as_str()));
                        ui.set_next_item_width(-1.0);
                        let Some(_combo) = ui.begin_combo("##recipe_mapping", target.map_or("Unmapped", |t| t.name.as_str())) else {
                            continue;
                        };
                        if ui.selectable_config("Unmapped").selected(target.is_none()).build() {
                            self.mapping.remove(&entry.id);
                        }
                        let mut choices = ListClipper::new(candidates.len()).begin(ui);
                        while choices.step() {
                            for choice in choices.display_range() {
                                let candidate = candidates[choice];
                                let _choice = ui.push_id(candidate.id.as_str());
                                let chosen = self.mapping.get(&entry.id) == Some(&candidate.id);
                                if ui.selectable_config("##map_local_mod").selected(chosen).build() {
                                    self.mapping.insert(entry.id.clone(), candidate.id.clone());
                                }
                                ui.get_window_draw_list().add_text(ui.item_rect_min(), ui.get_color_u32(StyleColor::Text), &candidate.name);
                                ui.set_item_tooltip(format!(
                                    "{} | {}\nIdentity: {}",
                                    candidate.kind,
                                    if candidate.source.is_empty() { "Unavailable folder" } else { &candidate.source },
                                    candidate.id
                                ));
                            }
                        }
                    }
                }
            });
        self.payloads = payloads;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn export_read_review_and_import_a_recipe() {
        let mut fixture = Fixture::new();
        fixture.ctl.export_recipe().unwrap();
        fixture.settle();
        let exported = fixture.ctl.state.reviews.recipe_export.clone();
        assert!(!exported.is_empty(), "{}", fixture.ctl.state.error);
        let mut transfers = TransfersUi { path: exported.clone(), ..Default::default() };
        fixture.ctl.inspect_recipe(exported).unwrap();
        fixture.settle();
        transfers.sync(&fixture.ctl);
        assert_eq!(transfers.name, "Fixture profile (transferred)");
        assert_eq!(transfers.missing(), 0, "identity-proven suggestions map every payload");
        assert!(!transfers.same(&fixture.ctl));
        transfers.review(&mut fixture.ctl).unwrap();
        fixture.settle();
        assert!(transfers.same(&fixture.ctl), "{}", fixture.ctl.state.error);
        assert!(transfers.apply(&mut fixture.ctl).is_err(), "apply needs the acknowledgement");
        transfers.name.push('!');
        assert!(!transfers.same(&fixture.ctl), "a renamed transfer needs a new review");
        transfers.name.pop();
        transfers.ack = true;
        transfers.apply(&mut fixture.ctl).unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
        assert!(fixture.ctl.state.profiles.iter().any(|p| p.name == "Fixture profile (transferred)"));
    }
}
