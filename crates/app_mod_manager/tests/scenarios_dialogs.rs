mod common;

use app_mod_manager::nav::Dialog;
use common::Scene;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::Key;

#[test]
fn dropped_fomod_package_is_reviewed_cancelled_then_installed() {
    let mut s = Scene::seeded();
    let package = s.package.clone();
    s.ws.open_file(&package).unwrap();
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::Install);
    s.click("Close installer##mm_install");
    assert!(s.ws.ctl.state.install.prepared.is_none());
    assert!(s.has("Open archive##mm_install"));
    s.click("Back to Library");
    assert_eq!(s.ws.nav.dialog, Dialog::None);

    assert!(s.ws.handle_file_drop(&[package], [10.0, 10.0]));
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::Install);
    s.click("High###choose_option");
    s.click("Next##mm_install");
    s.click("Review destination files##mm_install");
    s.finish();
    let count = s.ws.ctl.state.rows.len();
    s.click("Install into library##mm_install");
    s.finish();
    assert_eq!(s.ws.ctl.state.rows.len(), count + 1);
    assert_eq!(s.ws.nav.dialog, Dialog::None);
}

fn open_profile_menu(s: &mut Scene) {
    s.click("Profiles##mm_profiles");
    assert!(s.h.popup_open());
}

fn profile_named(s: &Scene, name: &str) -> Vec<String> {
    s.ws.ctl.state.profiles.iter().filter(|p| p.name == name).map(|p| p.id.clone()).collect()
}

#[test]
fn profiles_create_clone_switch_delete_and_restore() {
    let mut s = Scene::seeded();
    let original = profile_named(&s, "Default")[0].clone();
    let before: Vec<_> = s.ws.ctl.state.rows.iter().map(|r| (r.name.clone(), r.kind.clone(), r.enabled)).collect();
    open_profile_menu(&mut s);
    s.click("New profile");
    assert_eq!(s.ws.nav.dialog, Dialog::NewProfile);
    s.text("##profile_name", "Default");
    assert!(s.ws.page.profiles.clone_current, "cloning is the default");
    s.click("Create profile##mm_profiles");
    s.finish();
    let twins = profile_named(&s, "Default");
    assert_eq!(twins.len(), 2, "a duplicate name is a separate profile");
    let clone = twins.iter().find(|id| **id != original).unwrap().clone();
    // Switch by the combo row of the clone, not by name.
    s.click("##profile");
    let items: Vec<_> = s.h.all("Default##choose_profile").into_iter().cloned().collect();
    assert_eq!(items.len(), 2);
    for item in items {
        s.click_item(&item);
        if s.ws.ctl.state.profile_id == clone {
            break;
        }
        s.click("##profile");
    }
    assert_eq!(s.ws.ctl.state.profile_id, clone);
    let after: Vec<_> = s.ws.ctl.state.rows.iter().map(|r| (r.name.clone(), r.kind.clone(), r.enabled)).collect();
    assert_eq!(after, before, "the clone keeps the organization");

    open_profile_menu(&mut s);
    s.click("Delete profile...");
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::DeleteProfile);
    s.click("Cancel##mm_delete_profile");
    assert_eq!(profile_named(&s, "Default").len(), 2);
    open_profile_menu(&mut s);
    s.click("Delete profile...");
    s.finish();
    s.click("Remove only this local profile##mm_profiles");
    s.click("Delete local profile##mm_profiles");
    s.finish();
    assert_eq!(profile_named(&s, "Default"), vec![original.clone()]);
    open_profile_menu(&mut s);
    s.click("Removed profiles");
    assert_eq!(s.ws.nav.dialog, Dialog::RemovedProfiles);
    s.click("Restore profile##mm_profiles");
    s.finish();
    assert_eq!(profile_named(&s, "Default").len(), 2);
}

#[test]
fn first_run_creates_an_instance_then_installs_a_package() {
    let mut s = Scene::new(app_mod_manager::fixtures::empty(), [1280.0, 800.0]);
    let game = s.dir.path().join("Fallout 4");
    std::fs::create_dir_all(game.join("Data")).unwrap();
    std::fs::write(game.join("Fallout4.exe"), b"").unwrap();
    let library = s.dir.path().join("first-library");
    s.text("##instance_game_root", &game.to_string_lossy());
    s.text("##instance_library_root", &library.to_string_lossy());
    s.text("##instance_profile", "Main");
    s.click("Create instance##mm_setup");
    s.finish();
    assert!(s.ws.ctl.library.is_some(), "{}", s.ws.ctl.state.error);
    assert_eq!(profile_named(&s, "Main").len(), 1);
    assert!(s.has("Install"));
    let package = s.package.clone();
    s.ws.open_file(&package).unwrap();
    s.finish();
    s.click("Next##mm_install");
    s.click("Review destination files##mm_install");
    s.finish();
    s.click("Install into library##mm_install");
    s.finish();
    assert_eq!(s.ws.ctl.state.rows.len(), 1);
}

fn row_named<'a>(s: &'a Scene, name: &str) -> Option<&'a mod_manager::library::ModRow> {
    s.ws.ctl.state.rows.iter().find(|r| r.name == name)
}

#[test]
fn profile_ini_saves_reloads_and_restores_the_previous_text() {
    let mut s = Scene::seeded();
    s.menu("Profile configuration");
    assert_eq!(s.ws.nav.dialog, Dialog::ProfileConfiguration);
    let original = s.ws.page.profile_config.ini_text.clone();
    s.text("##profile_ini_editor", "[Display]");
    s.click("Save local INI##mm_profile_config");
    s.finish();
    let saved = s.ws.page.profile_config.ini_text.clone();
    assert!(saved.starts_with("[Display]"), "{saved:?}");
    s.text("##profile_ini_editor", "unsaved");
    s.click("Reload INI##mm_profile_config");
    assert_eq!(s.ws.page.profile_config.ini_text, saved, "reload drops the unsaved edit");
    s.click("Restore previous INI##mm_profile_config");
    s.finish();
    assert_eq!(s.ws.page.profile_config.ini_text, original);
}

#[test]
fn profile_backup_restore_needs_review_and_ack_then_removes() {
    let mut s = Scene::seeded();
    s.menu("Profile backups...");
    s.click("Back up current profile##mm_backups");
    s.finish();
    assert_eq!(s.ws.ctl.state.profile_backups.len(), 1);
    s.click("Review backup restore##mm_backups");
    s.finish();
    s.click("Cancel backup restore##mm_backups");
    assert!(s.ws.ctl.state.reviews.profile_restore.is_none());
    s.click("Review backup restore##mm_backups");
    s.finish();
    s.click("Restore reviewed profile backup##mm_backups");
    assert!(s.ws.ctl.state.reviews.profile_restore.is_some(), "restore waits for the acknowledgement");
    s.click("Replace this local profile's configuration and organization##mm_backups");
    s.click("Restore reviewed profile backup##mm_backups");
    s.finish();
    let backups = s.ws.ctl.state.profile_backups.len();
    s.click("Remove the selected metadata backup##mm_backups");
    s.click("Remove selected backup##mm_backups");
    s.finish();
    assert_eq!(s.ws.ctl.state.profile_backups.len(), backups - 1);
}

#[test]
fn run_opens_launch_review_and_cancel_returns() {
    let mut s = Scene::seeded();
    let game = s.dir.path().join("Fallout 4");
    std::fs::create_dir_all(game.join("Data")).unwrap();
    let exe = game.join("Fallout4.exe");
    std::fs::write(&exe, b"").unwrap();
    s.menu("Configure executables...");
    s.click("Add##mm_executables");
    s.text("##exe_binary", &exe.to_string_lossy());
    let cwd = game.to_string_lossy().into_owned();
    s.text("##exe_cwd", &cwd);
    s.click("Save and close##mm_executables");
    s.finish();
    s.click("Run##mm_launcher");
    // The stub Fallout4.exe is not a real binary, so preparation fails and nothing can start.
    app_mod_manager::fixtures::settle(&mut s.ws.ctl);
    s.warm();
    assert_eq!(s.ws.nav.dialog, Dialog::Launch);
    assert!(s.ws.ctl.state.reviews.launch_review.is_none());
    assert!(!s.has("Start reviewed executable##mm_launcher"));
    s.click("Cancel launch##mm_launcher");
    assert_eq!(s.ws.nav.dialog, Dialog::None);
    s.click("##launch_options_mm_launcher");
    s.click("FO4 folders##mm_targets");
    assert_eq!(s.ws.nav.dialog, Dialog::Targets);
    assert!(s.has("Review FO4 folder##mm_targets"));
}

#[test]
fn referenced_sources_are_copied_into_owned_mods_after_review() {
    let mut s = Scene::seeded();
    s.ws.nav.request = Some(app_mod_manager::nav::NavRequest::Dialog(Dialog::CopySources));
    s.warm();
    s.click("Select available sources##mm_migration");
    s.click("Review selected copies##mm_migration");
    s.finish();
    s.click("Copy into owned library##mm_migration");
    assert!(s.ws.ctl.state.rows.iter().all(|r| r.kind != "owned"), "copy waits for the acknowledgement");
    s.click("Copy these sources and preserve every profile reference##mm_migration");
    s.click("Copy into owned library##mm_migration");
    s.finish();
    assert!(row_named(&s, "Base").is_some_and(|r| r.kind == "owned"), "{}", s.ws.ctl.state.error);
}

#[test]
fn removed_owned_mod_is_restored_from_recovery() {
    let mut s = Scene::seeded();
    s.add_menu("Create empty mod...");
    s.text("##empty_mod_name", "Recoverable");
    s.click("Create mod");
    s.finish();
    let row = s.row_of("Recoverable");
    s.click_item(&row);
    s.key(Key::Delete);
    s.finish();
    s.click("Keep complete recovery content and remove this owned mod");
    s.click("Remove reviewed owned mod");
    s.finish();
    assert!(row_named(&s, "Recoverable").is_none());
    s.menu("Recovery");
    assert_eq!(s.ws.nav.dialog, Dialog::Recovery);
    s.click("Review restoration##mm_recovery");
    s.finish();
    s.click("Restore this owned content and retain backups##mm_recovery");
    s.click("Restore into library##mm_recovery");
    s.finish();
    assert!(row_named(&s, "Recoverable").is_some(), "{}", s.ws.ctl.state.error);
}

#[test]
fn reference_removal_from_the_context_menu_cancels_applies_and_undoes() {
    let mut s = Scene::seeded();
    let row = s.row_of("Override");
    s.right_click(&row);
    s.click("Remove references / separators from profile");
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::RemoveReferences);
    s.click("Cancel reference removal");
    assert!(row_named(&s, "Override").is_some());
    let row = s.row_of("Override");
    s.right_click(&row);
    s.click("Remove references / separators from profile");
    s.finish();
    s.click("Remove these reviewed profile entries; retain source content");
    s.click("Remove reviewed references");
    s.finish();
    assert!(row_named(&s, "Override").is_none());
    s.click("Undo");
    s.finish();
    assert!(row_named(&s, "Override").is_some(), "{}", s.ws.ctl.state.error);
}

#[test]
fn source_relink_and_metadata_refresh_open_from_the_context_menu() {
    let mut s = Scene::seeded();
    let row = s.row_of("Base");
    s.right_click(&row);
    s.click("Relink source folder...");
    assert_eq!(s.ws.nav.dialog, Dialog::RelinkSource);
    s.click("Review referenced source");
    s.finish();
    s.click("Apply reviewed source relink");
    assert!(s.ws.ctl.state.reviews.relink_review.is_some(), "apply waits for the identity acknowledgement");
    s.click("Cancel source relink");
    assert!(s.ws.ctl.state.reviews.relink_review.is_none());
    let row = s.row_of("Base");
    s.right_click(&row);
    s.click("Refresh source metadata...");
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::RefreshSourceMetadata);
    s.click("Cancel metadata refresh");
    assert_eq!(s.ws.nav.dialog, Dialog::None);
}

#[test]
fn first_use_import_reads_an_mo2_instance_into_a_new_library() {
    let mut s = Scene::new(app_mod_manager::fixtures::empty(), [1280.0, 800.0]);
    let mo2 = app_mod_manager::fixtures::make_mo2(s.dir.path());
    s.menu("Import MO2 instance...");
    assert_eq!(s.ws.nav.dialog, Dialog::Import);
    s.text("##mo2_path", &mo2.to_string_lossy());
    s.click("Import instance##mm_import");
    s.finish();
    assert!(s.ws.ctl.library.is_some(), "{}", s.ws.ctl.state.error);
    assert!(!s.ws.ctl.state.profiles.is_empty());
}

#[test]
fn a_new_fo4_folder_review_failure_saves_nothing() {
    let mut s = Scene::seeded();
    let game = s.dir.path().join("Target FO4");
    std::fs::create_dir_all(game.join("Data")).unwrap();
    std::fs::write(game.join("Fallout4.exe"), b"").unwrap();
    s.click("##launch_options_mm_launcher");
    s.click("FO4 folders##mm_targets");
    s.click("New FO4 folder##mm_targets");
    s.text("##target_name", "Scenario target");
    s.text("##target_folder", &game.to_string_lossy());
    s.click("Review FO4 folder##mm_targets");
    app_mod_manager::fixtures::settle(&mut s.ws.ctl);
    s.warm();
    // The stub Fallout4.exe has no version resource: the review fails and nothing is saved.
    assert!(!s.ws.ctl.state.error.is_empty());
    assert!(s.ws.ctl.state.reviews.target_review.is_none());
    assert!(!s.has("Use FO4 folder##mm_targets"));
    assert!(!format!("{:?}", s.ws.ctl.state.targets).contains("Scenario target"));
}

#[test]
fn a_fomod_package_reopens_in_manual_layout() {
    let mut s = Scene::seeded();
    let package = s.package.clone();
    s.ws.open_file(&package).unwrap();
    s.finish();
    s.click("Review destination files##mm_install");
    s.finish();
    assert!(s.ws.ctl.state.install.install_plan.is_some());
    s.click("Reopen in manual layout##mm_install");
    s.finish();
    assert!(s.ws.ctl.state.install.install_plan.is_none(), "a new layout drops the reviewed plan");
    assert!(!s.has("Next##mm_install"), "manual layout skips the FOMOD steps");
    // Re-preparing re-requests the Install dialog; its window must stay in front to be clickable.
    s.click("Close installer##mm_install");
    s.finish();
    assert!(s.ws.ctl.state.install.prepared.is_none());
}
