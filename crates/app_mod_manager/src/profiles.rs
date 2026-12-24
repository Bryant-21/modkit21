use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::instances;
use mod_manager::library::Profile;
use mod_manager::mo2_migration::DeletedProfiles;
use ui_kit::dear_app::imgui::{StyleColor, Ui};
use ui_kit::dialogs::pick_folder;
use ui_kit::widgets::{heading, scaled, semantic_color};

use crate::ctx::Ctx;
use crate::nav::{Dialog, Nav};
use crate::shared::Deferred;
use crate::nexus::{button, report};
use crate::shared::Shared;
use crate::testing::record;
use crate::toolbar::menu_item;

pub struct ProfilesUi {
    pub setup_game: String,
    pub setup_root: String,
    pub setup_name: String,
    /// Toolkit game folders by instance game id; the workspace fills it from the shell settings.
    pub known_roots: BTreeMap<String, String>,
    pub profile_name: String,
    pub clone_current: bool,
    pub group_name: String,
    pub delete_id: String,
    pub delete_ack: bool,
    /// Set by the profiles shortcut: opens the actions menu next frame.
    pub open_menu: bool,
    detected: Arc<Mutex<Option<Option<String>>>>,
}

impl Default for ProfilesUi {
    fn default() -> Self {
        Self {
            setup_game: "fo4".into(),
            setup_root: String::new(),
            setup_name: "Default".into(),
            known_roots: BTreeMap::new(),
            profile_name: String::new(),
            clone_current: true,
            group_name: String::new(),
            delete_id: String::new(),
            delete_ack: false,
            open_menu: false,
            detected: Arc::default(),
        }
    }
}

/// `(instance id, label, first profile id)` per game instance in profile order; a second
/// instance of the same game is numbered.
fn game_instances(profiles: &[Profile]) -> Vec<(String, String, String)> {
    let mut result: Vec<(String, String, String)> = Vec::new();
    let mut per_game = BTreeMap::<&str, usize>::new();
    for profile in profiles {
        let instance = profile.files["_modbox_instance_id"].as_str().unwrap_or("");
        if result.iter().any(|(id, ..)| id == instance) {
            continue;
        }
        let game = profile.files["_modbox_game"].as_str().filter(|g| !g.is_empty()).unwrap_or("Unknown game");
        let count = per_game.entry(game).or_default();
        *count += 1;
        let label = if *count == 1 { game.to_owned() } else { format!("{game} ({count})") };
        result.push((instance.to_owned(), label, profile.id.clone()));
    }
    result
}

fn library_input(ui: &Ui, id: &str, hint: &str, shared: &mut Shared) {
    let mut text = shared.library_path.to_string_lossy().into_owned();
    ui.set_next_item_width(-1.0);
    if ui.input_text(id, &mut text).hint(hint).build() {
        shared.library_path = PathBuf::from(text);
    }
    record(ui, id);
}

impl ProfilesUi {
    pub fn select_game(&mut self, game: &str) {
        self.setup_game = game.into();
        self.setup_root = self.known_roots.get(game).cloned().unwrap_or_default();
    }

    pub fn detect_game(&self, ctl: &mut Controller) -> Result<()> {
        let (game, slot) = (self.setup_game.clone(), self.detected.clone());
        ctl.submit(
            "Detecting game installation",
            false,
            move |_| Ok(mk_core::path_detector::detect_game_path(&game)),
            move |ctl, path| {
                ctl.state.status = if path.is_some() {
                    "Game installation detected. Review the path before creating your instance."
                } else {
                    "Game installation was not found. Choose its folder manually."
                }
                .into();
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(path);
                Ok(())
            },
        )
    }

    pub fn poll(&mut self) {
        if let Some(Some(path)) = self.detected.lock().unwrap_or_else(PoisonError::into_inner).take() {
            self.setup_root = path;
        }
    }

    pub fn create_instance(&self, ctl: &mut Controller, nav: &mut Nav, library: &Path) -> Result<()> {
        let created = ctl.create_instance(&self.setup_game, Path::new(&self.setup_root), &library.to_string_lossy(), &self.setup_name);
        nav.dialog = Dialog::None;
        created
    }

    pub fn draw_setup(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.poll();
        heading(ui, "Create your game instance", 22.0);
        ui.text_wrapped("Create a local profile and game executables to install and organize mods.");
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        let games = instances::games();
        let mut index = games.iter().position(|game| game.id == self.setup_game).unwrap_or(0);
        ui.text("Game");
        ui.set_next_item_width(-1.0);
        let names: Vec<&str> = games.iter().map(|game| game.name.as_str()).collect();
        if ui.combo_simple_string("##instance_game", &mut index, &names) {
            self.select_game(&games[index].id);
        }
        ui.set_next_item_width(-1.0);
        ui.input_text("##instance_game_root", &mut self.setup_root).hint("Game installation folder").build();
        record(ui, "##instance_game_root");
        if button(ui, "Choose game folder##mm_setup", false, true)
            && let Some(path) = pick_folder("Choose the folder containing the game executable and Data", &self.setup_root)
        {
            self.setup_root = path.to_string_lossy().into_owned();
        }
        ui.same_line();
        if button(ui, "Detect game##mm_setup", false, true) {
            let detected = self.detect_game(cx.ctl);
            report(cx.ctl, detected);
        }
        library_input(ui, "##instance_library_root", "Manager library (leave blank for automatic location)", cx.shared);
        ui.set_item_tooltip(format!("Automatic library: {}", cx.ctl.host.default_library().display()));
        if button(ui, "Choose library folder##mm_setup", false, true)
            && let Some(path) = pick_folder("Choose an empty folder or a manager-owned library", &cx.shared.library_path.to_string_lossy())
        {
            cx.shared.library_path = path;
        }
        ui.text("Initial profile");
        ui.set_next_item_width(-1.0);
        ui.input_text("##instance_profile", &mut self.setup_name).build();
        record(ui, "##instance_profile");
        if button(ui, "Create instance##mm_setup", true, !self.setup_root.is_empty() && !self.setup_name.trim().is_empty()) {
            let library = cx.shared.library_path.clone();
            let created = self.create_instance(cx.ctl, cx.nav, &library);
            report(cx.ctl, created);
        }
        ui.same_line();
        if button(ui, "Import from MO2...##mm_setup", false, true) {
            cx.nav.dialog = Dialog::Import;
        }
        ui.text_wrapped("Game setup is read only. Mods and profile metadata stay in the manager library.");
        ui.text_wrapped(if games[index].native {
            "Native launch uses this project's virtual filespace; initial INIs require launch review."
        } else {
            "Native modded launch for this game remains unavailable."
        });
    }

    pub fn begin_rename(&mut self, ctl: &Controller, nav: &mut Nav) {
        if let Some(profile) = ctl.state.profiles.iter().find(|p| p.id == ctl.state.profile_id) {
            self.profile_name = profile.name.clone();
            nav.dialog = Dialog::RenameProfile;
        }
    }

    pub fn begin_delete(&mut self, ctl: &Controller, nav: &mut Nav) {
        if !ctl.state.profile_id.is_empty() {
            self.delete_id = ctl.state.profile_id.clone();
            self.delete_ack = false;
            nav.dialog = Dialog::DeleteProfile;
        }
    }

    pub fn draw_selector(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let profile = cx.ctl.state.profiles.iter().find(|p| p.id == cx.ctl.state.profile_id).cloned();
        let _disabled = ui.begin_disabled_with_cond(cx.busy());
        let style = ui.clone_style();
        let buttons = ui.calc_text_size("SyncProfiles")[0] + 4.0 * style.frame_padding()[0] + 3.0 * style.item_spacing()[0];
        let half = (ui.content_region_avail()[0] - buttons) * 0.5;
        // Game, profile and their buttons share one row when both names still fit.
        let one_row = half >= scaled(ui, 130.0);
        let width = if one_row { half } else { (half * 2.0).max(scaled(ui, 100.0)) }.min(scaled(ui, 260.0));
        let instances = game_instances(&cx.ctl.state.profiles);
        let current = profile.as_ref().and_then(|p| p.files["_modbox_instance_id"].as_str()).unwrap_or("").to_owned();
        let game = instances.iter().find(|(id, ..)| *id == current).map_or("No game", |(_, label, _)| label.as_str());
        ui.set_next_item_width(width);
        let combo = ui.begin_combo("##game_instance", format!("Game: {game}"));
        record(ui, "##game_instance");
        ui.set_item_tooltip("Switch game instance: opens that instance's first profile.");
        if let Some(_combo) = combo {
            for (id, label, first) in &instances {
                let _id = ui.push_id(id.as_str());
                if ui.selectable_config(label).selected(*id == current).build()
                    && *id != current
                    && crate::unsaved::proceed(cx, &Deferred::Profile(first.clone()))
                {
                    cx.act(|ctl| Ok(ctl.select_profile(first)?));
                }
            }
            if ui.selectable("Create game instance...") {
                cx.nav.dialog = Dialog::Setup;
            }
        }
        if one_row {
            ui.same_line();
        }
        ui.set_next_item_width(width);
        let preview = profile.as_ref().map_or_else(|| "No profile".to_owned(), |p| format!("Profile: {}", p.name));
        let combo = ui.begin_combo("##profile", preview);
        record(ui, "##profile");
        if let Some(_combo) = combo {
            let profiles = cx.ctl.state.profiles.clone();
            for item in profiles {
                let _id = ui.push_id(item.id.as_str());
                let chosen = ui.selectable_config("##choose_profile").selected(item.id == cx.ctl.state.profile_id).build();
                record(ui, &format!("{}##choose_profile", item.name));
                if chosen && item.id != cx.ctl.state.profile_id && crate::unsaved::proceed(cx, &Deferred::Profile(item.id.clone())) {
                    cx.act(|ctl| Ok(ctl.select_profile(&item.id)?));
                }
                ui.get_window_draw_list().add_text(ui.item_rect_min(), ui.get_color_u32(StyleColor::Text), &item.name);
                ui.set_item_tooltip(format!(
                    "{}\nLocal identity: {}\nSource metadata: {}",
                    item.name,
                    item.id,
                    if item.source.is_empty() { "Local profile" } else { &item.source }
                ));
            }
        }
        if profile.as_ref().is_some_and(|p| !p.source.is_empty()) {
            ui.same_line();
            if button(ui, "Sync##mm_profiles", false, true) {
                let mappings: BTreeMap<String, String> =
                    serde_json::from_value(cx.shared.source_mappings.clone()).unwrap_or_default();
                cx.act(|ctl| Ok(ctl.sync_mo2_profile(mappings)?));
            }
            ui.set_item_tooltip("Pull the latest mods, order, enabled states and plugin files from the original MO2 profile. MO2 wins, also over the selected launch target's own mod switches; mods added here stay after the MO2 list. The current state is backed up first.");
        }
        ui.same_line();
        if button(ui, "Profiles##mm_profiles", false, true) || std::mem::take(&mut self.open_menu) {
            ui.open_popup("profile_actions");
        }
        if let Some(_popup) = ui.begin_popup("profile_actions") {
            if menu_item(ui, "New profile", "", cx.ctl.library.is_some()) {
                cx.nav.dialog = Dialog::NewProfile;
            }
            if menu_item(ui, "Rename profile...", "", profile.is_some()) {
                self.begin_rename(cx.ctl, cx.nav);
            }
            if menu_item(ui, "Delete profile...", "", profile.is_some()) {
                self.begin_delete(cx.ctl, cx.nav);
            }
            if menu_item(ui, "Removed profiles", "", !cx.ctl.state.deleted_profiles.is_empty()) {
                cx.nav.dialog = Dialog::RemovedProfiles;
            }
        }
    }

    pub fn draw_new_profile(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Create local profile", 17.0);
        ui.set_next_item_width(-1.0);
        ui.input_text("##profile_name", &mut self.profile_name).hint("New profile name").build();
        record(ui, "##profile_name");
        ui.checkbox("Clone current profile##mm_profiles", &mut self.clone_current);
        record(ui, "Clone current profile##mm_profiles");
        ui.text_wrapped("Clone copies mod organization and manager profile settings, including saved launch-target settings. Save and output folders stay separate; use the save copy/backup controls to transfer saves.");
        let enabled = cx.ctl.library.is_some() && !self.profile_name.is_empty() && !cx.busy();
        if button(ui, "Create profile##mm_profiles", false, enabled) {
            let clone = self.clone_current && !cx.ctl.state.profile_id.is_empty();
            cx.act(|ctl| Ok(ctl.create_profile(&self.profile_name, clone)?));
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn draw_new_group(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Create an organization group", 17.0);
        ui.set_next_item_width(-1.0);
        ui.input_text("##new_group_name", &mut self.group_name).hint("Group or nested path, such as Visual/Textures").build();
        record(ui, "##new_group_name");
        if button(ui, "Create group##mm_profiles", true, !self.group_name.trim().is_empty() && !cx.busy()) {
            let name = self.group_name.rsplit('/').next().unwrap_or("").to_owned();
            cx.act(|ctl| Ok(ctl.create_group(&name, &self.group_name)?));
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn draw_rename(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Rename local profile", 17.0);
        ui.set_next_item_width(-1.0);
        ui.input_text("##rename_profile", &mut self.profile_name).build();
        record(ui, "##rename_profile");
        if button(ui, "Save profile name##mm_profiles", true, !self.profile_name.trim().is_empty() && !cx.busy()) {
            cx.act(|ctl| Ok(ctl.rename_profile(&self.profile_name)?));
            cx.nav.dialog = Dialog::None;
        }
        ui.same_line();
        if button(ui, "Cancel rename##mm_profiles", false, true) {
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn delete(&mut self, ctl: &mut Controller, nav: &mut Nav) -> Result<()> {
        if !self.delete_ack {
            return Err(Error::invalid("Confirm removing only this local profile."));
        }
        nav.dialog = Dialog::None;
        ctl.delete_profile(&self.delete_id)
    }

    pub fn draw_delete(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Remove local profile", 17.0);
        let Some(target) = cx.ctl.state.profiles.iter().find(|p| p.id == self.delete_id).cloned() else {
            ui.text_wrapped("This local profile is no longer available.");
            return;
        };
        ui.text_wrapped(format!("Delete local profile: {}\nIdentity: {}", target.name, target.id));
        ui.text_wrapped("Only this manager's profile metadata and organization are removed. Its MO2 profile, mod folders, shared mods and game files stay unchanged. Restore is available from Profiles > Removed profiles. Repeat MO2 import will keep it removed.");
        ui.checkbox("Remove only this local profile##mm_profiles", &mut self.delete_ack);
        record(ui, "Remove only this local profile##mm_profiles");
        if button(ui, "Delete local profile##mm_profiles", false, self.delete_ack && !cx.busy()) {
            let deleted = self.delete(cx.ctl, cx.nav);
            report(cx.ctl, deleted);
        }
        ui.same_line();
        if button(ui, "Cancel##mm_delete_profile", false, true) {
            self.delete_ack = false;
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn draw_removed(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Removed local profiles", 17.0);
        ui.text_wrapped("Restore saved local organization. Source MO2 folders are never changed.");
        let removed = cx.ctl.state.deleted_profiles.clone();
        for profile in removed {
            let _id = ui.push_id(profile.id.as_str());
            ui.text(&profile.name);
            if button(ui, "Restore profile##mm_profiles", false, !cx.busy()) {
                cx.act(|ctl| Ok(ctl.restore_profile(&profile.id)?));
                cx.nav.dialog = Dialog::None;
            }
        }
    }

    /// Returns true when an interrupted migration was resumed (the import panel then follows it).
    pub fn draw_migration_summary(&mut self, ui: &Ui, cx: &mut Ctx<'_>) -> bool {
        let mut dismissed = false;
        if let Some(result) = &cx.ctl.state.reviews.instance_migration {
            let summary = format!(
                "MO2 import: {} profiles, {} folder references, {} unavailable",
                result.original_profiles,
                result.referenced.len(),
                result.unavailable.len()
            );
            ui.align_text_to_frame_padding();
            if result.unavailable.is_empty() && result.issues.is_empty() && result.warnings.is_empty() {
                ui.text_disabled(summary);
            } else {
                ui.text_colored(semantic_color(ui, "warning"), summary);
            }
            ui.same_line();
            if ui.small_button("Details...##mm_migration") {
                ui.open_popup("migration_details");
            }
            record(ui, "Details...##mm_migration");
            ui.same_line();
            dismissed = ui.small_button("Dismiss##mm_migration");
            record(ui, "Dismiss##mm_migration");
            ui.set_item_tooltip("Hide this import summary.");
            if !result.warnings.is_empty() {
                let _colour = ui.push_style_color(StyleColor::Text, semantic_color(ui, "warning"));
                for warning in &result.warnings {
                    ui.text_wrapped(warning);
                }
            }
            if ui.is_popup_open("migration_details") {
                // SAFETY: inside a frame; sizes the popup begun next (height fits its contents).
                unsafe {
                    ui_kit::dear_app::imgui::sys::igSetNextWindowSize(
                        ui_kit::dear_app::imgui::sys::ImVec2 { x: scaled(ui, 560.0), y: 0.0 },
                        ui_kit::dear_app::imgui::sys::ImGuiCond_Appearing as i32,
                    );
                }
            }
        }
        if let Some(result) = &cx.ctl.state.reviews.instance_migration
            && let Some(_popup) = ui.begin_popup("migration_details")
        {
            heading(ui, "Migration coverage and details", 17.0);
            ui.text_wrapped(format!(
                "{} source profiles | {} original folder references | {} unavailable. No mod payloads copied or hashed.",
                result.original_profiles,
                result.referenced.len(),
                result.unavailable.len()
            ));
            ui.text_wrapped(format!("Download metadata: {} items. Mods missing from every MO2 profile list are added to each profile disabled, as MO2 shows them. MO2 overwrite output is excluded; create a named source mod if needed.", result.downloads));
            if !result.game_content.is_empty() {
                ui.text_wrapped(format!(
                    "{} game-directory entries excluded from managed mods. Original plugin/order snapshots are preserved.",
                    result.game_content.len()
                ));
            }
            if !result.retired_profiles.is_empty() {
                ui.text_wrapped(format!("Locally removed profiles stay removed: {}", result.retired_profiles.join(", ")));
            }
            for issue in result.issues.iter().take(100) {
                ui.text_wrapped(issue);
            }
            for name in result.unavailable.iter().take(100) {
                ui.text_wrapped(format!("Unavailable: {name}"));
            }
            ui.text_wrapped("Excluded from import: game/DLC/unmanaged files, download archive payloads, caches, saves, credentials and MO2 plugins. Configure executables for the bounded x64 FO4 runtime; Run prepares this project's native virtual filespace.");
        }
        if dismissed {
            cx.ctl.state.reviews.instance_migration = None;
        }
        let unfinished = cx
            .ctl
            .state
            .migration_runs
            .iter()
            .find(|run| ["importing", "cancelled", "failed", "partial"].contains(&run.state.as_str()))
            .map(|run| run.source.clone());
        let Some(source) = unfinished.filter(|_| !cx.busy()) else { return false };
        ui.text_wrapped(format!("Import needs attention: {source}. Retry preserves local organization and source folders."));
        if !button(ui, "Resume migration##mm_profiles", false, true) {
            return false;
        }
        resume_migration(cx, &source)
    }
}

pub fn resume_migration(cx: &mut Ctx<'_>, source: &str) -> bool {
    let mappings: BTreeMap<String, String> = serde_json::from_value(cx.shared.source_mappings.clone()).unwrap_or_default();
    let root = cx.ctl.library.as_ref().map(|library| library.root().to_string_lossy().into_owned()).unwrap_or_default();
    cx.act(|ctl| Ok(ctl.migrate_mo2(Path::new(source), &root, mappings, DeletedProfiles::Ask)?)).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn delete_needs_ack_then_removes_and_restore_brings_it_back() {
        let mut fixture = Fixture::new();
        let mut profiles = ProfilesUi::default();
        profiles.begin_delete(&fixture.ctl, &mut fixture.nav);
        let refused = profiles.delete(&mut fixture.ctl, &mut fixture.nav).unwrap_err().to_string();
        assert_eq!(refused, "Confirm removing only this local profile.");
        assert_eq!(fixture.nav.dialog, Dialog::DeleteProfile);
        profiles.delete_ack = true;
        profiles.delete(&mut fixture.ctl, &mut fixture.nav).unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.profiles.is_empty(), "{}", fixture.ctl.state.error);
        assert_eq!(fixture.ctl.state.deleted_profiles.len(), 1);
        fixture.ctl.restore_profile(&fixture.profile.clone()).unwrap();
        fixture.settle();
        assert_eq!(fixture.ctl.state.profiles.len(), 1);
    }

    #[test]
    fn game_switcher_lists_each_instance_once_with_its_first_profile() {
        let profile = |id: &str, instance: &str, game: &str| Profile {
            id: id.into(),
            name: id.into(),
            source: String::new(),
            files: serde_json::json!({"_modbox_instance_id": instance, "_modbox_game": game}),
        };
        let listed = game_instances(&[
            profile("a", "1", "Fallout 4"),
            profile("b", "2", "Starfield"),
            profile("c", "1", "Fallout 4"),
            profile("d", "3", "Starfield"),
        ]);
        let expected = [("1", "Fallout 4", "a"), ("2", "Starfield", "b"), ("3", "Starfield (2)", "d")]
            .map(|(id, label, first)| (id.to_owned(), label.to_owned(), first.to_owned()));
        assert_eq!(listed, expected);
    }

    #[test]
    fn create_instance_rejects_a_missing_game_folder() {
        let mut fixture = Fixture::new();
        let profiles = ProfilesUi { setup_root: fixture.dir.path().join("nothing").to_string_lossy().into_owned(), ..Default::default() };
        fixture.nav.dialog = Dialog::Setup;
        let library = fixture.dir.path().join("library");
        assert!(profiles.create_instance(&mut fixture.ctl, &mut fixture.nav, &library).is_err());
        assert_eq!(fixture.nav.dialog, Dialog::None);
        assert!(!fixture.ctl.busy());
    }
}
