mod common;

use app_mod_manager::fixtures;
use app_mod_manager::nav::Dialog;
use common::Scene;
use ui_kit::dear_app::imgui::Key;

fn rows(s: &Scene) -> Vec<app_mod_manager::testing::Item> {
    s.h.all("##select_mod").into_iter().cloned().collect()
}

fn row<'a>(s: &'a Scene, id: &str) -> &'a mod_manager::library::ModRow {
    let state = &s.ws.ctl.state;
    &state.rows[state.rows_by_id[id]]
}

#[test]
fn keyboard_selects_toggles_and_undoes() {
    let mut s = Scene::seeded();
    let first = rows(&s)[0].clone();
    s.click_item(&first);
    let top = s.ws.ctl.state.selected_id.clone();
    assert!(!top.is_empty());
    s.key(Key::DownArrow);
    assert_ne!(s.ws.ctl.state.selected_id, top);
    s.key(Key::UpArrow);
    assert_eq!(s.ws.ctl.state.selected_id, top);
    let before = row(&s, &top).enabled;
    s.key(Key::Space);
    assert_eq!(row(&s, &top).enabled, !before);
    s.chord(&[Key::ModCtrl], Key::Z);
    assert_eq!(row(&s, &top).enabled, before, "Ctrl+Z restores the toggle");
    // Typing in the search box must not toggle the row.
    s.text("##search_mods", " ");
    assert_eq!(row(&s, &top).enabled, before);
}

#[test]
fn groups_collapse_and_search_filters_rows() {
    let mut s = Scene::seeded();
    let all = rows(&s).len();
    let mut arrow = s.find("##group_node");
    // The chevron sits at the left edge of the tree node.
    arrow.rect[2] = arrow.rect[0] + 12.0;
    s.click_item(&arrow);
    assert!(rows(&s).len() < all, "collapsing the group hides its rows");
    s.click_item(&arrow);
    assert_eq!(rows(&s).len(), all);
    s.text("##search_mods", "Override");
    assert_eq!(rows(&s).len(), 1);
    s.text("##search_mods", "");
    assert_eq!(rows(&s).len(), all);
}

#[test]
fn header_sort_keeps_selection_and_ids_unique() {
    let mut s = Scene::seeded();
    s.add_menu("Create empty mod...");
    s.text("##empty_mod_name", "Base");
    s.click("Create mod");
    s.finish();
    let selected = s.ws.ctl.state.selected_id.clone();
    s.click("Mod name###sort_name");
    s.click("Mod name###sort_name");
    assert_eq!(s.ws.ctl.state.selected_id, selected);
    s.text("##search_mods", "Base");
    assert_eq!(rows(&s).len(), 2, "both rows named Base stay distinct");
    s.click("Priority###sort_priority");
    assert_eq!(s.ws.ctl.state.selected_id, selected);
}

#[test]
fn refresh_files_runs_a_job_and_f5_repeats_it() {
    let mut s = Scene::seeded();
    s.click("Refresh files");
    assert_ne!(s.scan(), "error");
    let first = s.ws.ctl.state.indexes.file_index.clone().expect("first scan result");
    s.key(Key::F5);
    assert_ne!(s.scan(), "error");
    let second = s.ws.ctl.state.indexes.file_index.clone().expect("second scan result");
    assert!(!std::sync::Arc::ptr_eq(&first, &second), "F5 runs a fresh scan instead of keeping the previous result");
}

#[test]
fn f2_renames_the_selected_mod_after_cancel() {
    let mut s = Scene::seeded();
    s.add_menu("Create empty mod...");
    s.text("##empty_mod_name", "Renamed Before");
    s.click("Create mod");
    s.finish();
    let id = s.ws.ctl.state.selected_id.clone();
    s.key(Key::F2);
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::RenameModTitle);
    s.click("Cancel title edit");
    assert_eq!(s.ws.nav.dialog, Dialog::None);
    s.key(Key::F2);
    s.finish();
    s.text("##mod_display_title", "Renamed After");
    s.click("Save display title");
    s.finish();
    assert_eq!(row(&s, &id).name, "Renamed After");
    assert_eq!(s.ws.nav.dialog, Dialog::None);
}

fn plugin(s: &Scene, name: &str) -> mod_manager::plugin_state::Plugin {
    let catalog = s.ws.ctl.state.indexes.plugin_catalog.as_ref().expect("plugin catalog");
    catalog.plugins.iter().find(|p| p.name == name).cloned().expect(name)
}

#[test]
fn plugins_pane_toggles_filter_and_saves_automatically() {
    let mut s = Scene::seeded();
    s.click("Plugins");
    s.finish();
    assert!(!plugin(&s, "Disabled.esp").enabled);
    assert!(s.h.all("Save load order").is_empty(), "no manual save button");
    let toggles: Vec<_> = s.h.all("##plugin_enabled").into_iter().cloned().collect();
    assert_eq!(toggles.len(), 2);
    s.click_item(&toggles[1]);
    s.finish();
    // Unreadable fixture headers warn per plugin; the save still goes through.
    assert!(plugin(&s, "Disabled.esp").enabled, "the toggle was saved without a button");
    assert!(!s.ws.page.plugins.plugins.dirty());
    let catalog = s.ws.ctl.state.indexes.plugin_catalog.as_ref().unwrap();
    assert!(catalog.plugins.iter().all(|p| app_mod_manager::plugin_columns::unreadable(p, &catalog.issues)), "{:?}", catalog.issues);
    s.text("##plugin_filter", "Disabled");
    assert_eq!(s.h.all("##plugin_selection").len(), 1);
    let toggle = s.find("##plugin_enabled");
    s.click_item(&toggle);
    s.finish();
    assert!(!plugin(&s, "Disabled.esp").enabled);
}

#[test]
fn unchecking_a_mod_drops_its_plugin_from_the_plugin_pane_and_saves_the_order() {
    let mut s = Scene::seeded();
    s.click("Plugins");
    s.finish();
    s.finish();
    assert_eq!(s.h.all("##plugin_selection").len(), 2);
    let base = s.ws.ctl.state.rows.iter().find(|r| r.name == "Base").unwrap().id.clone();
    let change = mod_manager::library::ModChange { enabled: Some(false), ..Default::default() };
    fixtures::settle(&mut s.ws.ctl);
    s.ws.ctl.customize(&base, change).unwrap();
    s.finish();
    s.finish();
    s.finish();
    assert_eq!(s.h.all("##plugin_selection").len(), 1, "Base's Disabled.esp left the list");
    assert_eq!(plugin(&s, "Disabled.esp").path, "", "kept in the saved order without a file");
    assert!(!s.ws.page.plugins.plugins.dirty());
}

#[test]
fn refreshing_plugins_re_saves_a_plugin_rebuilt_on_disk() {
    let mut s = Scene::seeded();
    s.click("Plugins");
    s.finish();
    s.finish();
    std::fs::write(plugin(&s, "Disabled.esp").path, "a rebuilt fixture plugin of another size").unwrap();
    s.click("Refresh plugins");
    s.finish();
    s.finish();
    let library = s.ws.ctl.library.as_ref().unwrap();
    let files = library.profile_snapshot(&s.ws.ctl.state.profile_id, false).unwrap().profile.files;
    let validation: serde_json::Value = serde_json::from_str(files["_modbox_plugin_validation"].as_str().unwrap()).unwrap();
    let saved = validation["plugins"].as_array().unwrap().iter().find(|p| p["name"] == "Disabled.esp").unwrap()["fingerprint"].clone();
    assert_eq!(saved, serde_json::json!(plugin(&s, "Disabled.esp").fingerprint), "the launch check sees the rebuilt file as reviewed");
}

#[test]
fn overwrite_lists_what_it_hides_and_removes_only_the_picked_files() {
    let mut s = Scene::seeded();
    let row = s.ws.ctl.state.rows.iter().find(|r| r.enabled && r.kind != "separator").unwrap().clone();
    let folder = s.ws.ctl.overwrite_root().unwrap();
    std::fs::create_dir_all(folder.join("F4SE")).unwrap();
    std::fs::write(std::path::Path::new(&row.source).join("Shared.esl"), b"the mod's own").unwrap();
    std::fs::write(folder.join("Shared.esl"), b"stale").unwrap();
    std::fs::write(folder.join("F4SE/Settings.toml"), b"changed in game").unwrap();
    s.ws.ctl.state.launch_error = "fixture reason".into();
    s.warm();
    let dismiss = s.h.find_in("Dismiss launch error", "Library##mod_manager");
    s.click_item(&dismiss);
    assert!(s.ws.ctl.state.launch_error.is_empty() && !s.has("Dismiss launch error"));
    s.click("##overwrite_row");
    s.finish();
    let entries = &s.ws.ctl.state.reviews.overwrite_review.as_ref().expect("opening the dialog lists the files").entries;
    assert_eq!((entries[0].path.as_str(), &entries[0].hides), ("Shared.esl", &row.name));
    s.click("Select plugins and archives that replace a mod's##mm_overwrite");
    assert_eq!(s.ws.page.overwrite.files.iter().collect::<Vec<_>>(), ["Shared.esl"]);
    s.click("##overwrite_file F4SE/Settings.toml");
    s.click("##overwrite_file F4SE/Settings.toml");
    s.click("Remove selected##mm_overwrite");
    s.finish();
    assert!(!folder.join("Shared.esl").exists() && folder.join("F4SE/Settings.toml").is_file());
    assert_eq!(s.ws.ctl.state.overwrite_history.len(), 1, "the removed file is listed as a backup");

    let session = folder.ancestors().nth(3).unwrap().join("sessions/finished");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("status.json"), r#"{"state":"failed","error":"fixture reason"}"#).unwrap();
    s.click("Refresh##mm_overwrite");
    s.finish();
    assert_eq!(s.ws.ctl.state.finished_sessions[0].error, "fixture reason");
    s.click("Permanently delete these launch folders##mm_overwrite");
    s.click("Delete past launches##mm_overwrite");
    s.finish();
    assert!(!session.exists() && s.ws.ctl.state.finished_sessions.is_empty());
}

#[test]
fn checking_a_mod_activates_its_new_plugin_in_the_load_order() {
    let mut s = Scene::seeded();
    s.click("Plugins");
    s.finish();
    s.finish();
    let disabled = s.ws.ctl.state.rows.iter().find(|r| r.name == "Disabled").unwrap().clone();
    std::fs::write(std::path::Path::new(&disabled.source).join("Fresh.esp"), "synthetic fixture; not a game plugin").unwrap();
    let change = mod_manager::library::ModChange { enabled: Some(true), ..Default::default() };
    s.ws.ctl.customize(&disabled.id, change).unwrap();
    s.finish();
    s.finish();
    s.finish();
    assert!(plugin(&s, "Fresh.esp").enabled, "a plugin the profile never saw starts active");
    assert!(!plugin(&s, "Disabled.esp").enabled, "a plugin saved inactive stays inactive");
    assert!(!s.ws.page.plugins.plugins.dirty());
    for enabled in [false, true] {
        let change = mod_manager::library::ModChange { enabled: Some(enabled), ..Default::default() };
        s.ws.ctl.customize(&disabled.id, change).unwrap();
        s.finish();
        s.finish();
        s.finish();
    }
    assert!(plugin(&s, "Fresh.esp").enabled, "re-checking the mod (after the pane auto-saved without it) activates it again");
}

#[test]
fn settings_page_preferences_persist_and_open_dialogs() {
    use toolkit_shell::workspace::Workspace;
    let mut s = Scene::seeded();
    s.click("Use Toolkit text size");
    assert_eq!(s.ws.collect_settings()["list_font_size"], 20);
    s.click("Configure mod columns");
    assert_eq!(s.ws.nav.dialog, Dialog::Columns);
    s.click("Back to Library");
    s.click("Manage categories");
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::Categories);
    let saved = s.ws.collect_settings();
    drop(s); // one headless imgui context at a time
    let mut fresh = Scene::seeded();
    fresh.ws.apply_settings(&saved);
    assert_eq!(fresh.ws.shared.list_font_size, 20);
}

#[test]
fn dragging_a_row_reorders_and_ctrl_z_restores() {
    let mut s = Scene::seeded();
    let order = |s: &Scene| s.ws.ctl.state.rows.iter().map(|r| (r.id.clone(), r.priority)).collect::<Vec<_>>();
    let before = order(&s);
    let shown = rows(&s);
    s.click_item(&shown[0]);
    let below = [shown[2].center()[0], shown[2].rect[3] - 2.0];
    for (pos, down) in [(shown[0].center(), true), (below, true), (below, true), (below, false)] {
        let ws = &mut s.ws;
        s.h.mouse(pos, Some(down), |ui| common::draw(ws, ui));
    }
    s.finish();
    assert_ne!(order(&s), before);
    s.chord(&[Key::ModCtrl], Key::Z);
    s.finish();
    assert_eq!(order(&s), before);
}

#[test]
fn double_click_opens_information_and_files_inspection_lists_paths() {
    let mut s = Scene::seeded();
    s.ws.shared.right_pane = "Plugins".into();
    s.warm();
    let first = rows(&s)[0].clone();
    s.double_click_item(&first);
    assert_eq!(s.ws.shared.right_pane, "Information");
    s.click("Inspect mod files");
    s.finish();
    assert_eq!(s.ws.nav.dialog, Dialog::Files);
    let files: Vec<_> = s.h.items.iter().filter(|i| i.label.starts_with("##select_file ")).cloned().collect();
    assert!(!files.is_empty(), "{}", s.ws.ctl.state.error);
    s.click_item(&files[0]);
    assert!(s.has("Copy path###provider_copy"));
}

#[test]
fn information_priority_moves_the_selected_mod() {
    let mut s = Scene::seeded();
    let last = rows(&s).last().cloned().unwrap();
    s.click_item(&last);
    let id = s.ws.ctl.state.selected_id.clone();
    s.click("Mod info");
    s.slider("##priority", "0");
    s.click("Move###move_to_priority");
    s.finish();
    assert_eq!(rows(&s).len(), 3);
    assert_eq!(s.ws.ctl.state.rows.iter().min_by_key(|r| r.priority).unwrap().id, id, "{}", s.ws.ctl.state.error);
}

#[test]
fn f2_over_a_group_renames_it_after_cancel() {
    let mut s = Scene::seeded();
    let group = s.find("##group_node");
    let first = rows(&s)[0].clone();
    s.click_item(&first); // focus the tree
    let f2_over_group = |s: &mut Scene| {
        let ws = &mut s.ws;
        s.h.mouse(group.center(), None, |ui| common::draw(ws, ui));
        s.key(Key::F2);
        s.finish();
    };
    f2_over_group(&mut s);
    assert_eq!(s.ws.nav.dialog, Dialog::RenameGroup);
    s.click("Cancel group rename");
    assert_eq!(s.ws.nav.dialog, Dialog::None);
    f2_over_group(&mut s);
    s.text("##local_group_path", "Scenery");
    s.click("Rename reviewed group");
    s.finish();
    assert!(s.ws.ctl.state.rows.iter().any(|r| r.group == "Scenery"), "{}", s.ws.ctl.state.error);
    assert!(!s.ws.ctl.state.rows.iter().any(|r| r.group == "Visual"));
}
