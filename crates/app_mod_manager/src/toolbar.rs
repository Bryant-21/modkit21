//! Also holds the small button helpers every panel shares; the list keys live in `mod_list`.

use ui_kit::dear_app::imgui::{FocusedFlags, Ui};
use ui_kit::widgets::action_button;

use crate::ctx::Ctx;
use crate::mod_list::{reveal_mod_folder, visit_nexus};
use crate::nav::{Dialog, NavRequest, Page};
use crate::panes_plugins::PluginsPane;
use crate::shortcuts_ui::pressed;
use crate::testing::record;

/// `action_button` that the headless harness can find.
pub fn button(ui: &Ui, label: &str, primary: bool, enabled: bool) -> bool {
    let clicked = action_button(ui, label, primary, 0.0, 0.0, "", enabled);
    record(ui, label);
    clicked
}

/// Fills the row but leaves room for the widget's visible label (width -1 pushes it off screen).
pub fn fill_width(ui: &Ui, label: &str) {
    let text = label.split("##").next().unwrap_or_default();
    ui.set_next_item_width(-(ui.calc_text_size(text)[0] + ui.clone_style().item_inner_spacing()[0]));
}

/// Wraps commands when the host is narrow; never puts an action off screen.
pub fn next_button(ui: &Ui, label: &str) {
    let style = ui.clone_style();
    let right = ui.window_pos()[0] + ui.window_size()[0] - style.window_padding()[0] - style.scrollbar_size();
    let needed = ui.calc_text_size(label)[0] + style.frame_padding()[0] * 2.0 + style.item_spacing()[0];
    if ui.item_rect_max()[0] + needed <= right {
        ui.same_line();
    }
}

/// Toolbar work owned by other panels; the library page routes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolbarRequest {
    NewMod,
    RemoveReferences,
    Profiles,
    Executables,
    PickPackage,
    /// Escape: close the open workflow (its running job is already cancelled).
    CloseWorkflow,
    SourceNotices,
}

#[derive(Default)]
pub struct Toolbar {
    pub requests: Vec<ToolbarRequest>,
    /// Set by the search shortcut; the library search box takes focus next frame.
    pub focus_search: bool,
}

fn allowed(cx: &Ctx<'_>) -> bool {
    !cx.ctl.busy() && !cx.ctl.runtime_active()
}

pub(crate) fn menu_item(ui: &Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let clicked = ui.menu_item_enabled_selected_with_shortcut(label, shortcut, false, enabled);
    record(ui, label);
    clicked
}

impl Toolbar {
    fn destination(&mut self, cx: &mut Ctx<'_>, target: Dialog) {
        match target {
            Dialog::Profiles => {
                self.requests.push(ToolbarRequest::Profiles);
                cx.nav.dialog = Dialog::None;
            }
            Dialog::Executables => {
                self.requests.push(ToolbarRequest::Executables);
                cx.nav.dialog = target;
            }
            _ => cx.nav.dialog = target,
        }
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if cx.ctl.library.is_none() || cx.ctl.state.profiles.is_empty() {
            return;
        }
        let allowed = allowed(cx);
        let commands = [
            ("Install", format!("Open the installer ({} opens the archive picker)", cx.keys.label("install_picker"))),
            (
                "Refresh files",
                format!(
                    "Refresh local loose-file and applicable archive conflicts in a worker ({})",
                    cx.keys.label("refresh")
                ),
            ),
            ("Undo", format!("Undo the last local organization operation ({} in the mod tree)", cx.keys.label("mod_undo"))),
            ("Actions", "Profiles, executables, backups, export and recovery".into()),
        ];
        for (index, (label, hint)) in commands.iter().enumerate() {
            if index > 0 {
                next_button(ui, label);
            }
            if button(ui, label, false, allowed) {
                match *label {
                    "Install" => cx.nav.dialog = Dialog::Install,
                    "Refresh files" => cx.ctl.refresh_conflicts(0.0),
                    "Undo" => {
                        cx.act(|c| Ok(c.undo_organization()?));
                    }
                    _ => {
                        ui.open_popup("manager_toolbar_actions");
                    }
                }
            }
            ui.set_item_tooltip(hint);
        }
        next_button(ui, "Add mod");
        if button(ui, "Add mod", false, allowed) {
            ui.open_popup("manager_add_mod");
        }
        if let Some(_popup) = ui.begin_popup("manager_add_mod") {
            if menu_item(ui, "Create empty mod...", "", true) {
                self.requests.push(ToolbarRequest::NewMod);
            }
            if menu_item(ui, "Install package...", "", true) {
                cx.nav.dialog = Dialog::Install;
            }
            if menu_item(ui, "Import MO2 instance...", "", true) {
                cx.nav.dialog = Dialog::Import;
            }
            if menu_item(ui, "Create group...", "", true) {
                cx.nav.dialog = Dialog::NewGroup;
            }
        }
        next_button(ui, "Filters");
        if button(ui, "Filters", cx.shared.show_filters, true) {
            cx.shared.show_filters = !cx.shared.show_filters;
        }
        if let Some(index) = cx.ctl.observer.index().filter(|i| i.count > 0) {
            let label = format!("Source metadata changed ({})", index.count);
            next_button(ui, &label);
            if button(ui, &label, false, true) {
                self.requests.push(ToolbarRequest::SourceNotices);
            }
            ui.set_item_tooltip(format!(
                "Read-only source observation; review or dismiss changes without overwriting local fields. {}/{} files observed; large libraries rotate in bounded batches.",
                index.visited,
                index.targets.len()
            ));
        }
        ui.separator();
        if let Some(_popup) = ui.begin_popup("manager_toolbar_actions") {
            self.actions(ui, cx, allowed);
        }
    }

    fn actions(&mut self, ui: &Ui, cx: &mut Ctx<'_>, allowed: bool) {
        let kind = cx.ctl.state.rows_by_id.get(&cx.ctl.state.selected_id).map(|&i| cx.ctl.state.rows[i].kind.clone());
        let folder = kind.as_deref().is_some_and(|k| k != "separator");
        if menu_item(ui, "Open selected mod folder", cx.keys.label("mod_folder"), allowed && folder) {
            reveal_mod_folder(cx);
        }
        if menu_item(ui, "Open library folder", "", allowed) {
            cx.act(|c| {
                let library = c.library.as_ref().ok_or_else(|| anyhow::anyhow!("Open a library first."))?;
                Ok(mod_manager::folder_actions::reveal_library(library)?)
            });
        }
        if menu_item(ui, "Game on Nexus", cx.keys.label("nexus_game"), allowed) {
            visit_nexus(cx, false);
        }
        let removable = matches!(kind.as_deref(), Some("external" | "separator"));
        if menu_item(ui, "Remove selected reference / separator", "", allowed && removable) {
            self.requests.push(ToolbarRequest::RemoveReferences);
        }
        ui.separator();
        let profiles = cx.keys.label("profiles").to_owned();
        let executables = cx.keys.label("executables").to_owned();
        for (label, shortcut, target) in [
            ("Manage profiles", profiles.as_str(), Dialog::Profiles),
            ("Executables", executables.as_str(), Dialog::Executables),
            ("Profile configuration", "", Dialog::ProfileConfiguration),
            ("Profile backups", "", Dialog::ProfileBackups),
            ("Profile recipes", "", Dialog::ProfileTransfers),
            ("Owned overwrite", "", Dialog::Overwrite),
            ("Stage profile export", "", Dialog::Stage),
            ("Recovery", "", Dialog::Recovery),
        ] {
            if menu_item(ui, label, shortcut, allowed) {
                self.destination(cx, target);
            }
        }
    }

    /// Escape and the library-wide shortcuts while either manager window is focused.
    pub fn handle_keys(&mut self, ui: &Ui, cx: &mut Ctx<'_>, plugins: &mut PluginsPane) {
        if !ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS) {
            return;
        }
        if cx.nav.dialog != Dialog::None {
            if dismiss_workflow(ui, cx) {
                self.requests.push(ToolbarRequest::CloseWorkflow);
            }
            return;
        }
        if cx.ctl.library.is_none() || cx.ctl.state.profile_id.is_empty() || !allowed(cx) {
            return;
        }
        // Keep the conventional search override without stealing other text-edit chords.
        if ui.io().want_text_input() && (cx.keys.get("search") != "Ctrl+F" || !pressed(ui, cx.keys, "search")) {
            return;
        }
        if pressed(ui, cx.keys, "search") {
            if cx.shared.right_pane == "Plugins" && plugins.focused {
                plugins.focus_filter = true;
            } else {
                self.focus_search = true;
            }
            cx.nav.request = Some(NavRequest::Page(Page::Library));
        } else if pressed(ui, cx.keys, "refresh") {
            cx.ctl.refresh_conflicts(0.0);
        } else if pressed(ui, cx.keys, "executables") {
            self.destination(cx, Dialog::Executables);
        } else if pressed(ui, cx.keys, "profiles") {
            self.destination(cx, Dialog::Profiles);
        } else if pressed(ui, cx.keys, "settings") {
            cx.nav.request = Some(NavRequest::Page(Page::Settings));
        } else if pressed(ui, cx.keys, "nexus_game") {
            visit_nexus(cx, false);
        } else if pressed(ui, cx.keys, "install_picker") {
            self.requests.push(ToolbarRequest::PickPackage);
        }
    }

    pub fn focus_search(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.focus_search) {
            ui.set_keyboard_focus_here();
        }
    }
}

/// Escape from either manager window: cancels a running job; the caller closes the workflow.
pub fn dismiss_workflow(ui: &Ui, cx: &mut Ctx<'_>) -> bool {
    if ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS)
        && !ui.io().want_text_input()
        && pressed(ui, cx.keys, "dismiss")
    {
        if cx.ctl.busy() {
            cx.ctl.cancel();
        }
        return true;
    }
    false
}
