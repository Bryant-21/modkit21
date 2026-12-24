use mod_manager::controller::Controller;
use mod_manager::error::Result;
use mod_manager::target_removal::removed;
use mod_manager::target_settings::Target;
use ui_kit::dear_app::imgui::{InputTextFlags, TreeNodeFlags, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::{heading, scaled};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::f4se_root::{RootSetupUi, flag};
use crate::nav::Dialog;
use crate::nexus::{button, report};
use crate::target_customization::{CustomizationUi, Mode};
use crate::testing::record;
use crate::toolbar::fill_width;

#[derive(Default)]
pub struct TargetsUi {
    pub name: String,
    pub folder: String,
    pub edit_id: String,
    /// Cached official F4SE archive.
    pub archive: String,
    /// One-use session browser link; cleared once handed to a preparation.
    pub nxm: String,
    pub root: RootSetupUi,
}

fn selected_target(ctl: &Controller) -> Option<Target> {
    ctl.state.targets.iter().find(|item| item.id == ctl.state.target_id).cloned()
}

impl TargetsUi {
    pub fn switcher(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let selected = selected_target(cx.ctl);
        let _disabled = ui.begin_disabled_with_cond(cx.busy());
        ui.set_next_item_width(scaled(ui, 300.0).min(scaled(ui, 120.0).max(ui.content_region_avail()[0] - scaled(ui, 150.0))));
        let preview = selected.as_ref().map_or("Original executables", |item| item.name.as_str());
        if let Some(_combo) = ui.begin_combo("##launch_target", preview) {
            if ui.selectable_config("Original executables##target_original").selected(cx.ctl.state.target_id.is_empty()).build() {
                cx.act(|ctl| Ok(ctl.select_target("")?));
            }
            for item in cx.ctl.state.targets.clone() {
                let _id = ui.push_id(item.id.as_str());
                if ui.selectable_config(format!("{}##target_choice", item.name)).selected(item.id == cx.ctl.state.target_id).build() {
                    cx.act(|ctl| Ok(ctl.select_target(&item.id)?));
                }
                ui.set_item_tooltip(format!("{}\n{}", item.game_root, item.f4se["reason"].as_str().unwrap_or("")));
            }
        }
        ui.same_line();
        if button(ui, "FO4 folders##mm_targets", false, cx.ctl.library.is_some()) {
            cx.nav.dialog = Dialog::Targets;
            ui.close_current_popup();
        }
    }

    pub fn edit(&mut self, ctl: &mut Controller, target: Option<&Target>) {
        (self.name, self.folder, self.edit_id) = match target {
            Some(target) => (target.name.clone(), target.game_root.clone(), target.id.clone()),
            None => Default::default(),
        };
        ctl.state.reviews.target_review = None;
    }

    pub fn review(&self, ctl: &mut Controller) -> Result<()> {
        ctl.review_target(&self.name, &self.folder, &self.edit_id)
    }

    pub fn use_folder(&mut self, ctl: &mut Controller) -> Result<()> {
        let nxm = std::mem::take(&mut self.nxm);
        ctl.apply_target(true, &self.archive, &nxm)
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, customization: &mut CustomizationUi) {
        heading(ui, "FO4 launch folders", 22.0);
        ui.text_wrapped("One modlist, several Steam FO4 folders. Each keeps local INIs, plugins, saves and output; matching F4SE is prepared privately with optional recoverable root placement.");
        let selected = selected_target(cx.ctl);
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        let rooted = cx.ctl.state.reviews.root_setup_review.is_some();
        let footer = ui.frame_height_with_spacing() * if rooted { 3.5 } else { 2.5 };
        ui.child_window("launch_target_details").size([0.0, -footer]).build(ui, || self.details(ui, cx, selected.as_ref(), customization));
        if cx.ctl.state.reviews.root_setup_review.is_some() {
            self.root.footer(ui, cx);
        } else {
            self.folder_footer(ui, cx, selected.as_ref());
        }
    }

    fn folder_footer(&mut self, ui: &Ui, cx: &mut Ctx<'_>, selected: Option<&Target>) {
        if button(ui, "Review FO4 folder##mm_targets", true, !self.name.is_empty() && !self.folder.is_empty()) {
            let reviewed = self.review(cx.ctl);
            report(cx.ctl, reviewed);
        }
        if cx.ctl.state.reviews.target_review.is_some() {
            ui.same_line();
            if button(ui, "Use FO4 folder##mm_targets", true, true) {
                let applied = self.use_folder(cx.ctl);
                report(cx.ctl, applied);
            }
            ui.same_line();
            if button(ui, "Cancel folder review##mm_targets", false, true) {
                cx.ctl.state.reviews.target_review = None;
            }
            return;
        }
        let Some(selected) = selected else { return };
        ui.same_line();
        let f4se = &selected.f4se;
        if flag(&f4se["managed"]) && f4se["state"] == "ready" && !flag(&f4se["root_setup"]) {
            if button(ui, "Review game-root F4SE setup##mm_targets", true, true) {
                cx.act(|ctl| Ok(ctl.review_target_root_setup(false)?));
            }
        } else if button(ui, "Prepare matching F4SE##mm_targets", true, !flag(&f4se["root_setup"])) {
            let (archive, nxm) = (self.archive.clone(), std::mem::take(&mut self.nxm));
            cx.act(|ctl| Ok(ctl.prepare_target_f4se(&archive, &nxm)?));
        }
    }

    fn details(&mut self, ui: &Ui, cx: &mut Ctx<'_>, selected: Option<&Target>, customization: &mut CustomizationUi) {
        let idle = !cx.busy() && !cx.ctl.runtime_active();
        if let Some(selected) = selected {
            if cx.ctl.state.reviews.root_setup_review.is_some() {
                self.root.details(ui, cx, selected, &self.archive, &mut self.nxm);
                return;
            }
            ui.text(format!("Selected: {}", selected.name));
            ui.text_wrapped(&selected.game_root);
            ui.text_wrapped(selected.f4se["reason"].as_str().unwrap_or(""));
            if button(ui, "Edit selected folder##mm_targets", false, idle) {
                self.edit(cx.ctl, Some(selected));
            }
            self.root.details(ui, cx, selected, &self.archive, &mut self.nxm);
            for (label, mode) in [
                ("Edit launch arguments", Mode::Arguments),
                ("Mod source for this target", Mode::Source),
                ("INI and save preferences", Mode::Preferences),
                ("Remove launch target", Mode::Remove),
            ] {
                let enabled = idle && (mode != Mode::Source || !cx.ctl.state.selected_id.is_empty());
                if button(ui, &format!("{label}##mm_targets"), false, enabled) {
                    let opened = customization.open(cx.ctl, cx.nav, mode, "");
                    report(cx.ctl, opened);
                }
            }
        }
        if let Some(library) = cx.ctl.library.clone()
            && disclosure(ui, "Removed launch targets##mm_targets", TreeNodeFlags::NONE)
            && let Some(items) = report(cx.ctl, removed(&library))
        {
            for item in items {
                let _id = ui.push_id(item.id.as_str());
                if button(ui, &format!("Review restore {}##mm_targets", item.name), false, idle) {
                    let opened = customization.open(cx.ctl, cx.nav, Mode::Remove, &item.id);
                    report(cx.ctl, opened);
                }
            }
        }
        if button(ui, "New FO4 folder##mm_targets", false, idle) {
            self.edit(cx.ctl, None);
        }
        let _disabled = ui.begin_disabled_with_cond(!idle);
        for (label, id) in [("Target name", "name"), ("FO4 folder", "folder")] {
            ui.text(label);
            ui.set_next_item_width(-1.0);
            let value = if id == "name" { &mut self.name } else { &mut self.folder };
            let field = format!("##target_{id}");
            if ui.input_text(&field, value).build() {
                cx.ctl.state.reviews.target_review = None;
            }
            record(ui, &field);
        }
        if button(ui, "Browse FO4 folder##mm_targets", false, true)
            && let Some(path) = pick_folder("Choose a FO4 installation folder", &self.folder)
        {
            self.folder = path.display().to_string();
            if self.name.is_empty() {
                self.name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            }
            cx.ctl.state.reviews.target_review = None;
        }
        if let Some(plan) = &cx.ctl.state.reviews.target_review {
            let runtime = &plan.target.f4se;
            let build: Vec<String> = runtime["build"].as_array().into_iter().flatten().map(|part| part.to_string()).collect();
            ui.separator();
            ui.text(format!("Detected FO4 build: {}", if build.is_empty() { "unknown".into() } else { build.join(".") }));
            ui.text(format!("Matching F4SE: {}", runtime["version"].as_str().unwrap_or("unavailable")));
            ui.text_wrapped(runtime["reason"].as_str().unwrap_or(""));
            ui.text_wrapped("Use folder saves this local target, then prepares missing F4SE. An offline or entitlement failure leaves a saved, unready target for retry. No game is started by setup.");
        }
        if disclosure(ui, "Cached archive or Nexus browser link##mm_targets", TreeNodeFlags::NONE) {
            ui.text_wrapped("Legacy 1.10.163 uses the official direct download. Newer releases use Nexus; Premium can prepare directly with the connected session account. Free accounts need the exact official file's Mod Manager Download link. No entitlement is bypassed.");
            fill_width(ui, "Cached official archive##f4se_archive");
            ui.input_text("Cached official archive##f4se_archive", &mut self.archive).build();
            record(ui, "Cached official archive##f4se_archive");
            if button(ui, "Browse F4SE archive##mm_targets", false, true)
                && let Some(path) = pick_file("Choose official F4SE archive", &[("Archives", "*.7z;*.zip")], "")
            {
                self.archive = path.display().to_string();
            }
            fill_width(ui, "Session browser link##f4se_nxm");
            ui.input_text("Session browser link##f4se_nxm", &mut self.nxm).flags(InputTextFlags::PASSWORD).build();
            record(ui, "Session browser link##f4se_nxm");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn editing_resets_the_review_and_use_drops_the_browser_link() {
        let mut fixture = Fixture::new();
        let mut targets = TargetsUi { name: "Old".into(), ..Default::default() };
        targets.edit(&mut fixture.ctl, None);
        assert!(fixture.ctl.state.reviews.target_review.is_none() && targets.name.is_empty());
        // Without a review, Use refuses before any preparation and still drops the link.
        targets.nxm = "nxm://fallout4/mods/42/files/1".into();
        assert!(targets.use_folder(&mut fixture.ctl).is_err());
        assert!(targets.nxm.is_empty());
    }
}
