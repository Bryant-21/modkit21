use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mod_manager::controller::Controller;
use mod_manager::error::Result;
use mod_manager::mo2_inspection::ImportPreview;
use mod_manager::mo2_migration::DeletedProfiles;
use serde_json::{Value, json};
use ui_kit::dear_app::imgui::{TreeNodeFlags, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::{heading, section, status_indicator};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::profile_config::show_instance_configuration;
use crate::shared::Shared;
use crate::testing::record;

#[derive(Default)]
pub struct ImportUi {
    pub mo2_path: String,
    pub selected: BTreeSet<String>,
    /// Set after an import starts: the workspace follows the run and shows the imported profiles.
    pub one_click: bool,
    pub show_imported: bool,
    seen: Option<(String, BTreeSet<String>)>,
}

/// `Shared::source_mappings` as the controller takes it.
pub fn mappings(shared: &Shared) -> BTreeMap<String, String> {
    serde_json::from_value(shared.source_mappings.clone()).unwrap_or_default()
}

fn set_mapping(shared: &mut Shared, alias: &str, path: &str) {
    if !shared.source_mappings.is_object() {
        shared.source_mappings = json!({});
    }
    shared.source_mappings[alias] = Value::String(path.into());
}

fn destination_text(shared: &Shared) -> String {
    shared.library_path.to_string_lossy().into_owned()
}

impl ImportUi {
    /// A new preview of the same instance keeps the user's choices and selects new profiles;
    /// another instance selects everything.
    pub fn sync_selection(&mut self, preview: &ImportPreview) {
        let keys: BTreeSet<String> = preview.profiles.iter().map(|profile| profile.id.clone()).collect();
        let key = (preview.root.clone(), keys.clone());
        if self.seen.as_ref() == Some(&key) {
            return;
        }
        self.selected = match self.seen.take() {
            Some((root, old)) if root == preview.root => {
                let kept = self.selected.intersection(&keys).cloned();
                kept.chain(keys.difference(&old).cloned()).collect()
            }
            _ => keys,
        };
        self.seen = Some(key);
    }

    pub fn migrate(&mut self, ctl: &mut Controller, shared: &Shared, deleted: DeletedProfiles) -> Result<()> {
        ctl.migrate_mo2(Path::new(&self.mo2_path), &destination_text(shared), mappings(shared), deleted)?;
        self.one_click = true;
        self.show_imported = true;
        Ok(())
    }

    pub fn preview(&self, ctl: &mut Controller, shared: &Shared) -> Result<()> {
        ctl.inspect_mo2(Path::new(&self.mo2_path), mappings(shared))
    }

    pub fn import_selected(&mut self, ctl: &mut Controller, shared: &Shared, deleted: DeletedProfiles) -> Result<()> {
        let selected: Vec<String> = self.selected.iter().cloned().collect();
        ctl.import_profiles(&selected, &destination_text(shared), deleted)?;
        self.show_imported = true;
        Ok(())
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Import MO2 instance", 17.0);
        ui.text_wrapped("Import all profiles, mod order, enabled states, groups and configuration snapshots. Mods remain referenced in their original MO2 folders.");
        let busy = cx.busy();
        ui.set_next_item_width(-1.0);
        {
            let _disabled = ui.begin_disabled_with_cond(busy);
            ui.input_text("##mo2_path", &mut self.mo2_path).hint("MO2 instance directory").build();
            record(ui, "##mo2_path");
        }
        if button(ui, "Choose folder##mm_import", false, !busy)
            && let Some(path) = pick_folder("Choose your MO2 instance directory", &self.mo2_path)
        {
            self.mo2_path = path.to_string_lossy().into_owned();
        }
        ui.same_line();
        if button(ui, "Choose INI##mm_import", false, !busy)
            && let Some(path) = pick_file("Choose ModOrganizer.ini", &[("MO2 configuration", "*.ini")], "")
        {
            self.mo2_path = path.to_string_lossy().into_owned();
        }
        let destination = cx
            .ctl
            .resolve_destination(&destination_text(cx.shared))
            .map_or_else(|error| error.to_string(), |path| path.display().to_string());
        ui.text_wrapped(format!("Destination: {destination}"));
        if button(ui, "Import instance##mm_import", false, !self.mo2_path.is_empty() && !busy) {
            let migrated = self.migrate(cx.ctl, cx.shared, DeletedProfiles::Ask);
            report(cx.ctl, migrated);
        }
        self.draw_deleted_prompt(ui, cx);
        ui.text_wrapped("No mod files are copied, moved or hashed. Ordinary local mod-root links are resolved safely. Game-directory content is excluded; game launch remains unconfigured.");
        if !disclosure(ui, "Advanced import options##mm_import", TreeNodeFlags::NONE) {
            return;
        }
        section(ui, "import_destination", "Optional destination", || {
            let _disabled = ui.begin_disabled_with_cond(busy);
            let mut text = destination_text(cx.shared);
            ui.set_next_item_width(-1.0);
            if ui.input_text("##library_path", &mut text).hint("Optional destination; leave blank for automatic library").build() {
                cx.shared.library_path = PathBuf::from(text);
            }
            if button(ui, "Browse destination##mm_import", false, true)
                && let Some(path) = pick_folder("Choose a destination or an existing manager library", &destination_text(cx.shared))
            {
                cx.shared.library_path = path;
            }
            ui.same_line();
            if button(ui, "Use default location##mm_import", false, true) {
                cx.shared.library_path = cx.ctl.host.default_library();
            }
            drop(_disabled);
            ui.text_wrapped("Missing folders are created automatically. Existing files require a manager-owned library.");
        });
        if button(ui, "Preview import##mm_import", false, !self.mo2_path.is_empty() && !busy) {
            let previewed = self.preview(cx.ctl, cx.shared);
            report(cx.ctl, previewed);
        }
        let Some(preview) = cx.ctl.state.reviews.import_preview.clone() else { return };
        self.sync_selection(&preview);
        ui.spacing();
        ui.text_wrapped("Selected-profile import below stores metadata and source references only. Import instance above includes all detected profiles; mods no profile lists are added to each one disabled. MO2 overwrite output is excluded.");
        section(ui, "import_summary", "Import preview", || {
            ui.text_wrapped(format!(
                "Instance: {}\nMods: {}\nProfiles: {}\nGame: {}",
                preview.root,
                preview.mods_root,
                preview.profiles_root,
                if preview.game.is_empty() { "Not specified" } else { &preview.game }
            ));
            for profile in &preview.profiles {
                let _disabled = ui.begin_disabled_with_cond(busy);
                let _id = ui.push_id(profile.id.as_str());
                let mut value = self.selected.contains(&profile.id);
                let label = format!("{} ({} entries)###include_profile", profile.name, thousands(profile.mods.len() as u64));
                if ui.checkbox(label, &mut value) {
                    if value {
                        self.selected.insert(profile.id.clone());
                    } else {
                        self.selected.remove(&profile.id);
                    }
                }
            }
            if button(ui, "Import selected profiles##mm_import", true, !self.selected.is_empty() && !busy) {
                let imported = self.import_selected(cx.ctl, cx.shared, DeletedProfiles::Ask);
                report(cx.ctl, imported);
            }
            if self.selected.is_empty() {
                ui.text_wrapped("Select at least one profile to import.");
            }
            let pending = preview.linked_sources.iter().filter(|linked| linked.source.is_empty()).count();
            if pending > 0 {
                status_indicator(
                    ui,
                    &format!("{} linked sources need approval. Expand Linked mod sources below to review them.", thousands(pending as u64)),
                    "warning",
                );
            }
        });
        if !preview.linked_sources.is_empty()
            && disclosure(ui, 
                format!("Linked mod sources ({})###linked_sources", thousands(preview.linked_sources.len() as u64)),
                TreeNodeFlags::NONE,
            )
        {
            self.draw_source_mappings(ui, cx, &preview);
        }
        if disclosure(ui, format!("Import notes ({})##mm_import", thousands(preview.warnings.len() as u64)), TreeNodeFlags::NONE) {
            for warning in preview.warnings.iter().take(100) {
                ui.text_wrapped(warning);
            }
            if preview.warnings.len() > 100 {
                ui.text_disabled("Additional warnings are available in the import preview service result.");
            }
        }
        if disclosure(ui, "Instance configuration (review only)##mm_import", TreeNodeFlags::NONE) {
            show_instance_configuration(ui, &preview.configuration);
        }
    }

    /// Asks before an import replaces profiles the user deleted from the destination library.
    fn draw_deleted_prompt(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let title = "Re-import deleted profiles?##mm_import_deleted";
        let Some(prompt) = cx.ctl.state.reviews.deleted_reimport.clone() else { return };
        if !ui.is_popup_open(title) {
            ui.open_popup(title);
        }
        let Some(_modal) = ui.begin_modal_popup(title) else { return };
        ui.text_wrapped(format!(
            "You deleted these profiles from this library: {}. Re-importing replaces their deleted copies with a fresh import from MO2; the deleted copies can no longer be restored.",
            prompt.profiles.join(", ")
        ));
        let mut answer = None;
        if button(ui, "Re-import##mm_import_deleted", true, !cx.busy()) {
            answer = Some(DeletedProfiles::Replace);
        }
        ui.same_line();
        if button(ui, "Keep deleted##mm_import_deleted", false, !cx.busy()) {
            answer = Some(DeletedProfiles::Keep);
        }
        ui.same_line();
        let cancel = button(ui, "Cancel##mm_import_deleted", false, true);
        if let Some(deleted) = answer {
            cx.ctl.state.reviews.deleted_reimport = None;
            let result = if prompt.migrate {
                self.migrate(cx.ctl, cx.shared, deleted)
            } else {
                self.import_selected(cx.ctl, cx.shared, deleted)
            };
            report(cx.ctl, result);
        }
        if cancel {
            self.show_imported = false;
        }
        if answer.is_some() || cancel {
            cx.ctl.state.reviews.deleted_reimport = None;
            ui.close_current_popup();
        }
    }

    fn draw_source_mappings(&mut self, ui: &Ui, cx: &mut Ctx<'_>, preview: &ImportPreview) {
        section(ui, "source_mapping_review", "Linked mod sources", || {
            ui.text_wrapped("MO2 source links require your explicit approval. Review the target or choose a replacement ordinary folder. Approval creates a read-only reference; it never changes the link or copies its files. Archive links remain unsupported.");
            let _disabled = ui.begin_disabled_with_cond(cx.busy());
            for linked in &preview.linked_sources {
                let _id = ui.push_id(linked.alias.as_str());
                ui.text(&linked.name);
                ui.text_wrapped(format!(
                    "Link: {}\nTarget: {}",
                    linked.alias,
                    if linked.target.is_empty() { "Unknown" } else { &linked.target }
                ));
                status_indicator(ui, &linked.status, if linked.source.is_empty() { "warning" } else { "success" });
                if !linked.source.is_empty() {
                    ui.text_wrapped(format!("Approved source: {}", linked.source));
                }
                let mut chosen = None;
                if button(ui, "Use target read-only##mm_import", false, linked.can_use_target && linked.source != linked.target) {
                    chosen = Some(linked.target.clone());
                }
                ui.same_line();
                if button(ui, "Map another folder##mm_import", false, true)
                    && let Some(path) = pick_folder(&format!("Choose a read-only source for {}", linked.name), &linked.target)
                {
                    chosen = Some(path.to_string_lossy().into_owned());
                }
                if let Some(path) = chosen {
                    set_mapping(cx.shared, &linked.alias, &path);
                    let previewed = self.preview(cx.ctl, cx.shared);
                    report(cx.ctl, previewed);
                }
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;
    use mod_manager::mo2_inspection::ImportedProfile;

    /// The crate's `make_mo2` fixture: two profiles over three mods and a separator.
    pub(crate) fn make_mo2(directory: &Path) -> PathBuf {
        let root = directory.join("fixture-mo2");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("ModOrganizer.ini"),
            format!(
                "[General]\ngameName=Fallout 4\n[Settings]\nbase_directory={}\nmod_directory=%BASE_DIR%/mods\nprofiles_directory=%BASE_DIR%/profiles\n",
                root.display()
            ),
        )
        .unwrap();
        for (name, data) in [("Base", "base"), ("Override", "override"), ("Disabled", "disabled")] {
            let folder = root.join("mods").join(name);
            std::fs::create_dir_all(folder.join("textures")).unwrap();
            std::fs::write(folder.join("textures/shared.txt"), data).unwrap();
            std::fs::write(folder.join("meta.ini"), "[General]\nversion=1.2\n").unwrap();
        }
        std::fs::create_dir_all(root.join("mods/Visual_separator")).unwrap();
        for name in ["Default", "Alternate"] {
            let profile = root.join("profiles").join(name);
            std::fs::create_dir_all(&profile).unwrap();
            std::fs::write(profile.join("modlist.txt"), "-Visual_separator\n-Disabled\n+Override\n+Base\n").unwrap();
            std::fs::write(profile.join("plugins.txt"), "").unwrap();
            std::fs::write(profile.join("Fallout4.ini"), "[Fixture]\nvalue=unchanged\n").unwrap();
        }
        root
    }

    fn preview(root: &str, ids: &[&str]) -> ImportPreview {
        ImportPreview {
            root: root.into(),
            mods_root: String::new(),
            profiles_root: String::new(),
            game: String::new(),
            profiles: ids
                .iter()
                .map(|id| ImportedProfile {
                    id: (*id).into(),
                    name: (*id).into(),
                    source: String::new(),
                    mods: vec![],
                    files: BTreeMap::new(),
                })
                .collect(),
            warnings: vec![],
            configuration: Value::Null,
            linked_sources: vec![],
            inventory: vec![],
        }
    }

    #[test]
    fn repeated_previews_keep_choices_and_select_new_profiles() {
        let mut import = ImportUi::default();
        import.sync_selection(&preview("A", &["one", "two"]));
        assert_eq!(import.selected, BTreeSet::from(["one".into(), "two".into()]));
        import.selected.remove("two");
        import.sync_selection(&preview("A", &["one", "two", "three"]));
        assert_eq!(import.selected, BTreeSet::from(["one".into(), "three".into()]));
        import.sync_selection(&preview("B", &["x"]));
        assert_eq!(import.selected, BTreeSet::from(["x".into()]));
    }

    #[test]
    fn preview_then_import_selected_profiles_into_the_chosen_destination() {
        let mut fixture = Fixture::new();
        let mut import = ImportUi { mo2_path: make_mo2(fixture.dir.path()).to_string_lossy().into_owned(), ..Default::default() };
        fixture.shared.library_path = fixture.dir.path().join("imported library");
        import.preview(&mut fixture.ctl, &fixture.shared).unwrap();
        fixture.settle();
        let preview = fixture.ctl.state.reviews.import_preview.clone().expect("preview");
        import.sync_selection(&preview);
        assert_eq!(import.selected.len(), 2);
        import.import_selected(&mut fixture.ctl, &fixture.shared, DeletedProfiles::Ask).unwrap();
        assert!(import.show_imported);
        fixture.settle();
        assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
        assert_eq!(fixture.ctl.library.as_ref().unwrap().root(), fixture.dir.path().join("imported library"));
        assert_eq!(fixture.ctl.state.profiles.len(), 2);
    }
}
