use std::path::PathBuf;

use mod_manager::library::{ModChange, ModRow};
use mod_manager::nexus_links::{browse, file_page, shell_open};
use serde_json::Value;
use ui_kit::dear_app::imgui::{FocusedFlags, Key, TreeNodeFlags, Ui};
use ui_kit::dialogs::pick_file;
use ui_kit::widgets::{heading, scaled, section, status_indicator};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::files_view::FilesView;
use crate::nav::{Dialog, Page};
use crate::recovery::show_owned_review;
use crate::testing::record;
use crate::mod_list::reveal_mod_folder;
use crate::toolbar::button;
use crate::tree_state::TreeState;

/// Information actions owned by other panels; the library page routes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailsRequest {
    Reinstall { path: PathBuf, mod_id: String },
    NexusAccount { mod_id: String, action: String },
    NexusBulk(Vec<String>),
}

#[derive(Default)]
pub struct DetailsView {
    pub requests: Vec<DetailsRequest>,
    detail_key: Option<(String, String)>,
    pub group: String,
    pub tags: String,
    pub notes: String,
    pub priority: i64,
    category_key: Option<(String, String, Vec<String>)>,
    pub category: String,
    pub categories: String,
    lifecycle_token: String,
    pub lifecycle_ack: bool,
}

fn input(ui: &Ui, id: &str, value: &mut String) {
    ui.set_next_item_width(-1.0);
    ui.input_text(id, value).build();
    record(ui, id);
}

/// Muted label at the left edge of a label/value row; the field starts at a fixed column.
fn label(ui: &Ui, text: &str) {
    ui.align_text_to_frame_padding();
    ui.text_disabled(text);
    ui.same_line_with_pos(scaled(ui, 84.0));
}

fn button_width(ui: &Ui, text: &str) -> f32 {
    ui.calc_text_size(text)[0] + 2.0 * ui.clone_style().frame_padding()[0]
}

/// Negative width that fills the row but leaves room for one trailing button.
fn field_width(ui: &Ui, trailing: &str) -> f32 {
    -(button_width(ui, trailing) + ui.clone_style().item_spacing()[0])
}

fn targets(cx: &Ctx<'_>, id: &str) -> Vec<String> {
    if cx.shared.selected_mods.contains(id) {
        cx.shared.selected_mods.iter().cloned().collect()
    } else {
        vec![id.to_owned()]
    }
}

/// PageUp/PageDown step through the visible mods while Information is focused.
pub fn handle_information_keys(ui: &Ui, cx: &mut Ctx<'_>, tree: &mut TreeState) {
    let io = ui.io();
    if !ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS)
        || io.want_text_input()
        || io.key_ctrl()
        || io.key_alt()
        || io.key_super()
        || cx.ctl.busy()
    {
        return;
    }
    let (up, down) = (ui.is_key_pressed_with_repeat(Key::PageUp, false), ui.is_key_pressed_with_repeat(Key::PageDown, false));
    if !up && !down {
        return;
    }
    let query = tree.query(cx);
    let Some(visible) = cx.act(|c| Ok(c.filtered(&query)?)) else { return };
    let rows = &cx.ctl.state.rows;
    let ids: Vec<&str> = visible.iter().map(|&i| &rows[i]).filter(|r| r.kind != "separator").map(|r| r.id.as_str()).collect();
    if ids.is_empty() {
        return;
    }
    let current = ids.iter().position(|id| *id == cx.ctl.state.selected_id).map_or(-1, |i| i as i64);
    let target = (current + if down { 1 } else { -1 }).clamp(0, ids.len() as i64 - 1) as usize;
    let target = ids[target].to_owned();
    cx.shared.selected_mods = [target.clone()].into();
    cx.shared.selection_anchor = Some(target.clone());
    cx.ctl.state.selected_id = target;
    tree.scroll_selected = true;
}

impl DetailsView {
    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, files: &mut FilesView, tree: &mut TreeState) {
        if cx.nav.page == Page::Settings {
            ui.text_wrapped("Preferences apply to your library. Return to Library to inspect or organize a mod.");
            return;
        }
        handle_information_keys(ui, cx, tree);
        let state = &cx.ctl.state;
        let Some(row) = state.rows_by_id.get(&state.selected_id).map(|&i| state.rows[i].clone()) else {
            heading(ui, "Make it yours", 17.0);
            ui.text_wrapped("Select a mod to edit its group, tags, notes, or priority. Organization is saved independently from your MO2 profiles.");
            return;
        };
        let profile_id = state.profile_id.clone();
        let _profile = ui.push_id(&profile_id);
        let _row = ui.push_id(&row.id);
        let detail_key = (profile_id, row.id.clone());
        if self.detail_key.as_ref() != Some(&detail_key) {
            self.detail_key = Some(detail_key);
            (self.group, self.tags, self.notes, self.priority) = (row.group.clone(), row.tags.clone(), row.notes.clone(), row.priority);
        }
        let category_key = (row.id.clone(), row.category.clone(), row.categories.clone());
        if self.category_key.as_ref() != Some(&category_key) {
            self.category_key = Some(category_key);
            self.category = row.category.clone();
            self.categories = row.categories.iter().skip(1).cloned().collect::<Vec<_>>().join("\n");
        }
        heading(ui, &row.name, 17.0);
        let kind = if row.kind == "external" { "Original folder reference".into() } else { title_case(&row.kind) };
        status_indicator(ui, &kind, "muted");
        if row.source.is_empty() {
            ui.text_wrapped("This entry contains profile metadata only.");
        } else {
            label(ui, "Source");
            let mut source = row.source.clone();
            ui.set_next_item_width(field_width(ui, "Open"));
            ui.input_text("##source_folder", &mut source).read_only(true).build();
            ui.set_item_tooltip(&row.source);
            ui.same_line();
            if button(ui, "Open", false, !cx.ctl.busy()) {
                reveal_mod_folder(cx);
            }
            ui.set_item_tooltip("Reveal the mod folder in Explorer");
        }
        self.category_section(ui, cx, &row, files);
        let _disabled = ui.begin_disabled_with_cond(cx.ctl.busy());
        if let Some(origin) = cx.ctl.state.origins.get(&row.id)
            && disclosure(ui, "History", TreeNodeFlags::empty())
        {
            ui.text_wrapped(format!(
                "Copied from: {}\nSource identity retained: {}\nCopied: {}",
                origin.source, row.id, origin.copied
            ));
        }
        self.organize(ui, cx, &row);
        if row.kind == "owned" {
            self.owned(ui, cx, &row);
        }
        if disclosure(ui, "Profile files", TreeNodeFlags::empty()) {
            if button(ui, "Profile config", false, true) {
                cx.nav.dialog = Dialog::ProfileConfiguration;
            }
            let state = &cx.ctl.state;
            if let Some(Value::Object(files)) = state.profiles.iter().find(|p| p.id == state.profile_id).map(|p| &p.files) {
                for key in files.keys().filter(|k| !k.starts_with('_')) {
                    ui.text(key);
                }
            }
        }
        if !row.nexus_game.is_empty() && row.nexus_mod_id != 0 {
            self.nexus(ui, cx, &row);
        }
    }

    fn category_section(&mut self, ui: &Ui, cx: &mut Ctx<'_>, row: &ModRow, files: &mut FilesView) {
        label(ui, "Category");
        ui.set_next_item_width(-1.0);
        ui.input_text("##mod_category", &mut self.category).hint("Uncategorized (shared path; empty clears)").build();
        record(ui, "##mod_category");
        if button(ui, "Assign category", false, !cx.ctl.busy() && !cx.ctl.runtime_active()) {
            let values: Vec<String> = (!self.category.is_empty())
                .then(|| self.category.clone())
                .into_iter()
                .chain(self.categories.lines().map(String::from))
                .collect();
            let ids = targets(cx, &row.id);
            cx.act(|c| Ok(c.assign_category(ids, Value::from(values))?));
        }
        if matches!(row.kind.as_str(), "external" | "owned") {
            ui.same_line();
            if button(ui, "Inspect mod files", false, !cx.ctl.busy()) {
                files.inspect_mod(cx, &row.id);
            }
        }
        if disclosure(ui, "Additional categories", TreeNodeFlags::empty()) {
            ui.text_disabled("One path per line, after the primary category; shared across local profiles.");
            ui.input_text_multiline("##mod_categories", &mut self.categories, [-1.0, scaled(ui, 52.0)]).build();
            record(ui, "##mod_categories");
        }
    }

    fn organize(&mut self, ui: &Ui, cx: &mut Ctx<'_>, row: &ModRow) {
        ui.spacing();
        ui.text_disabled("ORGANIZE");
        label(ui, "Group");
        input(ui, "##group", &mut self.group);
        label(ui, "Tags");
        input(ui, "##tags", &mut self.tags);
        label(ui, "Priority");
        let last = cx.ctl.state.rows.len().saturating_sub(1) as i64;
        ui.set_next_item_width(scaled(ui, 110.0));
        ui.drag_config("##priority").range(0, last).speed(0.2).build(ui, &mut self.priority);
        record(ui, "##priority");
        ui.set_item_tooltip("Higher numbers override lower numbers; affects file conflicts within the current profile.");
        ui.same_line();
        if button(ui, "Move###move_to_priority", false, true) {
            let priority = self.priority;
            cx.act(|c| Ok(c.reorder(&row.id, priority)?));
        }
        ui.set_item_tooltip("Move this mod to the chosen priority");
        label(ui, "Notes");
        ui.input_text_multiline("##notes", &mut self.notes, [-1.0, scaled(ui, 56.0)]).build();
        record(ui, "##notes");
        let dirty = (&self.group, &self.tags, &self.notes) != (&row.group, &row.tags, &row.notes);
        let width = button_width(ui, "Save organization");
        let [x, y] = ui.cursor_pos();
        ui.set_cursor_pos([x + (ui.content_region_avail()[0] - width).max(0.0), y]);
        if button(ui, "Save organization", dirty, true) {
            let change = ModChange {
                enabled: None,
                group: Some(self.group.clone()),
                tags: Some(self.tags.clone()),
                notes: Some(self.notes.clone()),
            };
            cx.act(|c| Ok(c.customize(&row.id, change)?));
        }
    }

    fn owned(&mut self, ui: &Ui, cx: &mut Ctx<'_>, row: &ModRow) {
        section(ui, "owned_lifecycle", "Owned content", || {
            if button(ui, "Reinstall archive", false, true)
                && let Some(path) = pick_file("Choose replacement mod archive", &[("Mod archives", "*.zip *.7z *.rar *.fomod")], "")
            {
                self.requests.push(DetailsRequest::Reinstall { path, mod_id: row.id.clone() });
            }
            if button(ui, "Review uninstall", false, true) {
                cx.act(|c| Ok(c.review_owned(&row.id)?));
            }
            let reviews = &cx.ctl.state.reviews;
            let review = reviews.lifecycle_review.clone().filter(|r| r.mod_id == row.id && reviews.restore_preview.is_none());
            if let Some(review) = review {
                if self.lifecycle_token != review.token {
                    (self.lifecycle_token, self.lifecycle_ack) = (review.token.clone(), false);
                }
                show_owned_review(ui, &review);
                ui.text_wrapped("Remove this mod from every affected profile and retain its folder in Recovery.");
                ui.checkbox("Confirm", &mut self.lifecycle_ack);
                record(ui, "Confirm");
                if button(ui, "Uninstall mod", true, self.lifecycle_ack) {
                    cx.act(|c| Ok(c.uninstall()?));
                }
            }
        });
    }

    fn nexus(&mut self, ui: &Ui, cx: &mut Ctx<'_>, row: &ModRow) {
        ui.text_wrapped(format!("Nexus: {} / mod {}", row.nexus_game, row.nexus_mod_id));
        let identity = (row.nexus_game.clone(), row.nexus_mod_id as u64);
        if let Some(latest) = cx.ctl.updates.updates.get(&identity) {
            let installed = if row.version.is_empty() { "Unknown" } else { &row.version };
            ui.text_wrapped(format!("Nexus mod version: {latest}\nInstalled version: {installed}"));
            if *latest != row.version {
                ui.text_wrapped("Versions differ. Review Nexus files; this does not verify which file replaces this install.");
            }
        }
        let client = cx.ctl.state.nexus.nexus_client.as_ref();
        let connected = client.is_some();
        let premium = client.and_then(|c| c.user.as_ref()).is_some_and(|u| u.premium);
        if button(ui, "Refresh Nexus files and account", false, connected) {
            cx.act(|c| Ok(c.inspect_nexus_mod(&row.id)?));
        }
        let state = cx.ctl.updates.states.get(&identity).cloned();
        if let Some(state) = &state {
            let tracking = match state.tracked {
                Some(true) => "Tracked",
                Some(false) => "Untracked",
                None => "Unknown",
            };
            ui.text_wrapped(format!("Endorsement: {} | Tracking: {tracking}", state.endorsement));
            let replacements = state.replacements(row.nexus_file_id as u64);
            if replacements.is_empty() {
                ui.text_wrapped("No published replacement mapping for this installed file. Mod version differences alone do not establish an update.");
            }
            for file in replacements {
                let id = file.id.to_string();
                let _id = ui.push_id(&id);
                ui.text_wrapped(format!("Replacement file {}: {} | {}", file.id, file.name, file.version));
                if button(ui, "Open replacement file on Nexus", false, true) {
                    cx.act(|_| Ok(browse(&file_page(&state.game, state.mod_id, file.id)?, &shell_open)?));
                }
                if button(ui, "Queue replacement download", false, premium) {
                    let link = format!("nxm://{}/mods/{}/files/{}", state.game, state.mod_id, file.id);
                    cx.act(|c| Ok(c.accept_nxm(&link, None).map(drop)?));
                }
                ui.set_item_tooltip("Free accounts need a fresh Mod Manager Download link from the Nexus file page.");
            }
        }
        let endorsed = state.as_ref().is_some_and(|s| s.endorsement == "Endorsed");
        for (label, action, enabled) in [("Endorse on Nexus", "endorse", connected && !endorsed), ("Unendorse on Nexus", "unendorse", connected)] {
            if button(ui, label, false, enabled) {
                self.requests.push(DetailsRequest::NexusAccount { mod_id: row.id.clone(), action: action.into() });
            }
        }
        if button(ui, "Review selected Nexus account actions", false, connected) {
            self.requests.push(DetailsRequest::NexusBulk(targets(cx, &row.id)));
        }
        ui.same_line();
        let tracked = state.as_ref().is_some_and(|s| s.tracked == Some(true));
        let (label, action) = if tracked { ("Untrack on Nexus", "untrack") } else { ("Track on Nexus", "track") };
        if button(ui, label, false, connected) {
            self.requests.push(DetailsRequest::NexusAccount { mod_id: row.id.clone(), action: action.into() });
        }
    }
}

fn title_case(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Condition;

    #[test]
    fn information_saves_organization_and_routes_file_inspection() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut view = DetailsView::default();
        let mut files = FilesView::default();
        let mut tree = TreeState::default();
        let row = f.controller.state.rows.iter().find(|r| r.kind == "external").unwrap().clone();
        f.controller.state.selected_id = row.id.clone();
        let mut h = Headless::new([1024.0, 1400.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager")
                        .position([0.0, 0.0], Condition::Always)
                        .size([1000.0, 1380.0], Condition::Always)
                        .build(|| view.draw(ui, &mut p.cx(&mut f.controller), &mut files, &mut tree));
                }
            };
        }
        h.warm(draw!());
        assert_eq!(view.group, row.group);
        view.tags = "fixture-tag".into();
        h.click(&h.find("Save organization"), draw!());
        fixtures::settle(&mut f.controller);
        let saved = &f.controller.state.rows[f.controller.state.rows_by_id[&row.id]];
        assert_eq!(saved.tags, "fixture-tag", "{}", f.controller.state.error);
        h.frame(draw!());
        h.click(&h.find("Inspect mod files"), draw!());
        assert_eq!((p.nav.dialog, files.file_mod.as_str()), (Dialog::Files, row.id.as_str()));
    }
}
