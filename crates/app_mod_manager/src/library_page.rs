use std::collections::BTreeMap;
use std::path::PathBuf;

use mod_manager::status::normalized;
use mod_manager::text::fold;
use ui_kit::dear_app::imgui::{
    Condition, MouseCursor, StyleColor, TabBarFittingPolicy, TabBarFlags, TabBarOptions, TabItemFlags, TreeNodeFlags, Ui, sys,
};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::image_inspector::TextureRegistry;
use ui_kit::widgets::{heading, scaled, status_indicator};

use crate::section::disclosure;
use crate::backup_prune::RetainedDeletion;
use crate::backups::BackupsUi;
use crate::categories::CategoriesUi;
use crate::columns_ui::ColumnsUi;
use crate::ctx::Ctx;
use crate::details_view::{DetailsRequest, DetailsView};
use crate::download_install::Prepare;
use crate::files_view::FilesView;
use crate::import::ImportUi;
use crate::install::{InstallUi, draw_stage};
use crate::launcher::LauncherUi;
use crate::metadata::MetadataUi;
use crate::metadata_notifications::MetadataNotificationsUi;
use crate::migration::MigrationUi;
use crate::mod_list::{ModList, TreeRequest};
use crate::nav::{Dialog, Page};
use crate::nexus::NexusTab;
use crate::overwrite::OverwriteUi;
use crate::panes_other::{OtherPanes, PaneRequest};
use crate::panes_plugins::PluginsPane;
use crate::profile_config::ProfileConfigUi;
use crate::profile_transfers::TransfersUi;
use crate::profiles::ProfilesUi;
use crate::recovery::RecoveryUi;
use crate::reference_sources::SourceUi;
use crate::save_inspection::SaveInspection;
use crate::saves::SavesUi;
use crate::shortcuts::Shortcuts;
use crate::shortcuts_ui::ShortcutsUi;
use crate::source_metadata::SourceMetadataUi;
use crate::target_customization::CustomizationUi;
use crate::targets::TargetsUi;
use crate::testing::record;
use crate::toolbar::{Toolbar, ToolbarRequest, button};

/// Right-pane tabs in order; "Information" shows the selected mod.
const PANES: [&str; 6] = ["Plugins", "Archives", "Data", "Saves", "Downloads", "Information"];
const SORTS: [(&str, &str); 14] = [
    ("priority", "Priority"),
    ("name", "Name"),
    ("group", "Folder"),
    ("version", "Version"),
    ("enabled", "Enabled"),
    ("category", "Category"),
    ("nexus", "Nexus ID"),
    ("notes", "Notes"),
    ("status", "Combined status"),
    ("source", "Source kind"),
    ("conflicts", "Loose conflicts"),
    ("updates", "Updates"),
    ("endorsement", "Endorsement"),
    ("tracking", "Tracking"),
];
const ORIGINS: [(&str, &str); 4] = [("", "All sources"), ("external", "MO2 references"), ("owned", "Installed"), ("separator", "Groups")];

pub fn title(dialog: Dialog) -> &'static str {
    match dialog {
        Dialog::None => "",
        Dialog::Setup => "Setup",
        Dialog::Import => "Import MO2",
        Dialog::Install | Dialog::InstallDetails => "Install",
        Dialog::Stage => "Stage",
        Dialog::CopySources | Dialog::Migration => "Copy sources",
        Dialog::Profiles => "Profiles",
        Dialog::NewProfile => "New profile",
        Dialog::NewGroup => "New group",
        Dialog::RenameProfile => "Rename profile",
        Dialog::DeleteProfile => "Delete profile",
        Dialog::RemovedProfiles => "Removed profiles",
        Dialog::ProfileConfiguration => "Profile config",
        Dialog::ProfileBackups => "Profile backups",
        Dialog::ProfileTransfers => "Profile transfers",
        Dialog::Overwrite => "Overwrite",
        Dialog::SaveCopy => "Save copy",
        Dialog::SourceSaves => "Browse saves",
        Dialog::SavePlugins => "Save plugins",
        Dialog::SaveBackups => "Save backups",
        Dialog::BackupDeletion => "Backup deletion",
        Dialog::Categories => "Categories",
        Dialog::Recovery => "Recovery",
        Dialog::Executables => "Executables",
        Dialog::Columns => "Columns",
        Dialog::Shortcuts => "Shortcuts",
        Dialog::DownloadJobs => "Downloads",
        Dialog::DownloadDestination => "Download destination",
        Dialog::BrowserDownloadDestination => "Browser download destination",
        Dialog::InstallMapping => "Install mapping",
        Dialog::InstallSources => "Install sources",
        Dialog::Launch => "Launch",
        Dialog::UnsavedPlugins => "Unsaved load order",
        Dialog::RuntimeSetup => "Runtime setup",
        Dialog::Targets | Dialog::F4seRoot => "Launch targets",
        Dialog::Customize => "Target customization",
        Dialog::Files => "Files",
        Dialog::OwnedPluginFile => "Owned plugin file",
        Dialog::EditPluginPriority => "Edit plugin priority",
        Dialog::EditModField => "Edit mod field",
        Dialog::RenameModTitle => "Rename mod title",
        Dialog::RenameGroup => "Rename group",
        Dialog::CreateEmptyMod => "Create empty mod",
        Dialog::RemoveOwnedMod => "Remove owned mod",
        Dialog::RemoveReferences => "Remove references",
        Dialog::SourceMetadataNotices => "Source metadata notices",
        Dialog::RelinkSource => "Relink source",
        Dialog::RefreshSourceMetadata => "Refresh source metadata",
        Dialog::NexusAccountRequest => "Nexus account request",
        Dialog::NexusBatchReview => "Nexus batch review",
    }
}

#[derive(Default)]
pub struct LibraryPage {
    pub toolbar: Toolbar,
    pub mod_list: ModList,
    pub plugins: PluginsPane,
    pub panes: OtherPanes,
    pub details: DetailsView,
    pub files: FilesView,
    pub metadata: MetadataUi,
    pub notices: MetadataNotificationsUi,
    pub sources: SourceUi,
    pub source_metadata: SourceMetadataUi,
    pub save_inspection: SaveInspection,
    pub columns: ColumnsUi,
    pub shortcuts: ShortcutsUi,
    pub profiles: ProfilesUi,
    pub categories: CategoriesUi,
    pub profile_config: ProfileConfigUi,
    pub backups: BackupsUi,
    pub transfers: TransfersUi,
    pub import: ImportUi,
    pub migration: MigrationUi,
    pub install: InstallUi,
    pub saves: SavesUi,
    pub overwrite: OverwriteUi,
    pub recovery: RecoveryUi,
    pub deletion: RetainedDeletion,
    pub nexus: NexusTab,
    pub launcher: LauncherUi,
    pub targets: TargetsUi,
    pub customization: CustomizationUi,
    /// Bindings saved in the Shortcuts dialog; the workspace installs them.
    pub new_shortcuts: Option<Shortcuts>,
    requested_pane: String,
    /// The dialog whose window last took focus; cleared so a re-requested dialog is raised again.
    pub workflow_kind: Dialog,
    category_paths: Option<((u64, usize), Vec<String>)>,
    /// The last status the footer saw and when (`ui.time()`); it shows for a few seconds after a change.
    footer_status: (String, f64),
}

fn idle(cx: &Ctx<'_>) -> bool {
    !cx.ctl.busy() && !cx.ctl.runtime_active()
}

fn progress(ui: &Ui, cx: &mut Ctx<'_>, cancel: bool) {
    let (fraction, detail) = cx.ctl.state.progress.clone();
    let fraction = fraction.map_or(-(ui.time() as f32), |f| f as f32);
    ui.progress_bar(fraction).size([-1.0, scaled(ui, 6.0)]).overlay_text("").build();
    if !detail.is_empty() {
        ui.text_disabled(detail);
    }
    if cancel && button(ui, "Cancel operation", false, true) {
        cx.ctl.cancel();
    }
}

/// Why the last launch failed, until dismissed or the next launch.
fn launch_error(ui: &Ui, cx: &mut Ctx<'_>) {
    let state = &mut cx.ctl.state;
    if state.launch_error.is_empty() {
        return;
    }
    status_indicator(ui, &format!("The game did not start: {}", state.launch_error), "error");
    if ui.small_button("Dismiss launch error") {
        if state.error == state.launch_error {
            state.error.clear();
        }
        state.launch_error.clear();
    }
    record(ui, "Dismiss launch error");
}

fn other_error(cx: &Ctx<'_>) -> bool {
    !cx.ctl.state.error.is_empty() && cx.ctl.state.error != cx.ctl.state.launch_error
}

impl LibraryPage {
    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry, ctl: &mod_manager::controller::Controller) {
        self.save_inspection.pre_frame(textures, ctl);
        self.panes.pre_frame(textures);
        self.install.pre_frame(textures, ctl);
    }

    /// Closes the workflow; Nexus dialogs drop their pending state first.
    pub fn close_workflow(&mut self, cx: &mut Ctx<'_>) {
        self.nexus.close_workflow(cx);
        cx.nav.dialog = Dialog::None;
    }

    pub fn draw_header(&mut self, ui: &Ui, cx: &mut Ctx<'_>, page: Page) {
        self.toolbar.handle_keys(ui, cx, &mut self.plugins);
        if page == Page::Library {
            self.toolbar.draw(ui, cx);
        }
        if let Some(package) = cx.shared.incoming_package.clone() {
            let name = package.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.text_wrapped(format!("Pending package: {name}"));
            ui.set_item_tooltip(package.to_string_lossy());
            if button(ui, "Discard pending package", false, true) {
                cx.shared.incoming_package = None;
            }
        }
        let busy = cx.ctl.busy();
        let setup = cx.ctl.library.is_none() || cx.ctl.state.profiles.is_empty();
        if page == Page::Library && setup {
            if cx.ctl.state.job_state != mod_manager::controller::JobState::Idle {
                status_indicator(ui, &cx.ctl.state.status, if busy { "accent_text" } else { "muted" });
            }
        } else if busy && page != Page::Library {
            status_indicator(ui, &cx.ctl.state.status, "accent_text");
        }
        // The Library's footer shows the running job once the mod list is up.
        if busy && (page != Page::Library || setup) {
            progress(ui, cx, cx.nav.dialog == Dialog::None);
        }
        if cx.nav.dialog == Dialog::None {
            launch_error(ui, cx);
        }
        if other_error(cx) && cx.nav.dialog == Dialog::None {
            status_indicator(ui, &cx.ctl.state.error, "error");
            if ui.small_button("Dismiss error") {
                cx.ctl.state.error.clear();
            }
            record(ui, "Dismiss error");
        }
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        crate::unsaved::tick(cx, &mut self.launcher, &mut self.plugins);
        self.draw_header(ui, cx, Page::Library);
        if self.profiles.draw_migration_summary(ui, cx) {
            (self.import.one_click, self.import.show_imported) = (true, true);
        }
        if cx.ctl.library.is_none() || cx.ctl.state.profiles.is_empty() {
            self.profiles.draw_setup(ui, cx);
        } else {
            self.layout(ui, cx);
            self.footer(ui, cx);
        }
        self.route(cx);
    }

    fn layout(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let footer = ui.frame_height_with_spacing();
        let height = |ui: &Ui| scaled(ui, 140.0).max(ui.content_region_avail()[1] - footer);
        if cx.shared.show_filters {
            let width = scaled(ui, 210.0).min(ui.content_region_avail()[0] * 0.24);
            ui.child_window("filter_sidebar").size([width, height(ui)]).build(ui, || self.filters(ui, cx));
            ui.same_line();
        }
        let available = [ui.content_region_avail()[0], height(ui)];
        let gutter = scaled(ui, 6.0);
        let usable = scaled(ui, 160.0).max(available[0] - gutter);
        let (left_min, right_min) = (scaled(ui, 390.0).min(usable * 0.48), scaled(ui, 420.0).min(usable * 0.48));
        let left = left_min.max((usable - right_min).min(usable * cx.shared.pane_ratio));
        ui.child_window("modlist_pane").size([left, available[1]]).build(ui, || {
            self.profiles.draw_selector(ui, cx);
            if !cx.shared.show_filters {
                ui.set_next_item_width(-1.0);
                self.toolbar.focus_search(ui);
                ui.input_text("##search_mods", &mut cx.shared.query).hint("Search mods...").build();
                record(ui, "##search_mods");
            }
            self.mod_list.footer = 0.0;
            self.mod_list.draw(ui, cx);
        });
        ui.same_line_with_spacing(0.0, 0.0);
        ui.invisible_button("##pane_splitter", [gutter, available[1]]);
        record(ui, "##pane_splitter");
        ui.set_item_tooltip("Drag to resize mod and information panes");
        if ui.is_item_hovered() || ui.is_item_active() {
            ui.set_mouse_cursor(Some(MouseCursor::ResizeEW));
        }
        let (min, max) = (ui.item_rect_min(), ui.item_rect_max());
        let center = (min[0] + max[0]) * 0.5;
        ui.get_window_draw_list()
            .add_line([center, min[1] + scaled(ui, 8.0)], [center, max[1] - scaled(ui, 8.0)], ui.get_color_u32(StyleColor::Separator))
            .thickness(scaled(ui, 2.0))
            .build();
        if ui.is_item_active() && available[0] > 0.0 {
            let ratio = cx.shared.pane_ratio + ui.io().mouse_delta()[0] / usable;
            cx.shared.pane_ratio = (left_min / usable).max(ratio.min(1.0 - right_min / usable));
        }
        ui.same_line_with_spacing(0.0, 0.0);
        ui.child_window("information_pane").size([0.0, available[1]]).build(ui, || self.right_pane(ui, cx));
    }

    fn right_pane(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.launcher.draw_controls(ui, cx, &mut self.targets);
        let requested = cx.shared.right_pane.clone();
        let applying = requested != self.requested_pane;
        let mut opened = None;
        {
            if let Some(_bar) =
                ui.tab_bar_with_flags("manager_panes", TabBarOptions::new().flags(TabBarFlags::TAB_LIST_POPUP_BUTTON).fitting_policy(TabBarFittingPolicy::Scroll))
            {
                for name in PANES {
                    let flags = if applying && name == requested { TabItemFlags::SET_SELECTED } else { TabItemFlags::empty() };
                    let label = if name == "Information" { "Mod info" } else { name };
                    let shown = if name == "Plugins" { if cx.shared.plugins_dirty { "Plugins*###plugins_tab" } else { "Plugins###plugins_tab" } } else { label };
                    let tab = ui.tab_item_with_flags(shown, None, flags);
                    record(ui, label);
                    if let Some(_tab) = tab {
                        opened = Some(name);
                        match name {
                            "Plugins" => self.plugins.draw(ui, cx),
                            "Archives" => self.panes.archives(ui, cx),
                            "Data" => self.panes.data(ui, cx),
                            "Saves" => self.panes.saves(ui, cx),
                            "Downloads" => self.panes.downloads(ui, cx),
                            _ => self.details.draw(ui, cx, &mut self.files, &mut self.mod_list.tree),
                        }
                    }
                }
            }
        }
        if let Some(name) = opened
            && !applying
            && cx.shared.right_pane == requested
        {
            cx.shared.right_pane = name.into();
        }
        self.requested_pane = requested;
    }

    fn footer(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let state = &cx.ctl.state;
        let indexes = &state.indexes;
        ui.align_text_to_frame_padding();
        ui.text_disabled(format!(
            "{} mods | {} enabled | Local conflicts: {}",
            crate::download_jobs::thousands(state.mod_count as u64),
            crate::download_jobs::thousands(state.enabled_count as u64),
            indexes.conflict_scan_state
        ));
        let detail = if state.error.is_empty() { &state.status } else { &state.error };
        let partial = if indexes.conflict_scan_state == "partial" {
            "Partial: the scan finished, but some mods have no readable source or some archive members could not be ordered, so their conflict status shows Unknown.\n"
        } else {
            ""
        };
        ui.set_item_tooltip(format!(
            "{partial}{detail}\n{}\n{}\nDiagnostics are in the Toolkit Log (View > Log).",
            indexes.conflict_scan_progress.1, indexes.conflict_scan_error
        ));
        // A fresh result (drop, move, install) shows here briefly instead of only in the tooltip.
        if state.status != self.footer_status.0 {
            self.footer_status = (state.status.clone(), ui.time());
        }
        if cx.ctl.busy() {
            let (fraction, detail) = state.progress.clone();
            let status = state.status.clone();
            ui.same_line();
            ui.text_disabled("|");
            ui.same_line();
            let fraction = fraction.map_or(-(ui.time() as f32), |f| f as f32);
            let bar = ui.text_line_height() * 0.5;
            let cursor = ui.cursor_pos();
            ui.set_cursor_pos([cursor[0], cursor[1] + (ui.frame_height() - bar) * 0.5]);
            ui.progress_bar(fraction).size([scaled(ui, 140.0), bar]).overlay_text("").build();
            ui.same_line();
            ui.align_text_to_frame_padding();
            ui.text_colored(ui_kit::widgets::semantic_color(ui, "accent_text"), &status);
            if !detail.is_empty() {
                ui.same_line();
                ui.text_disabled(&detail);
            }
            if cx.nav.dialog == Dialog::None {
                ui.same_line();
                if button(ui, "Cancel operation", false, true) {
                    cx.ctl.cancel();
                }
            }
        } else if !state.status.is_empty() && ui.time() - self.footer_status.1 < 8.0 {
            ui.same_line();
            ui.text_disabled("|");
            ui.same_line();
            ui.text(&state.status);
        }
    }

    fn filters(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Search and filter", 17.0);
        ui.set_next_item_width(-1.0);
        self.toolbar.focus_search(ui);
        ui.input_text("##search_mods", &mut cx.shared.query).hint("Search mods...").build();
        record(ui, "##search_mods");
        let tree = &mut self.mod_list.tree;
        ui.checkbox("Enabled only", &mut tree.enabled_only);
        record(ui, "Enabled only");
        if disclosure(ui, "Filter options", TreeNodeFlags::empty()) {
            let groups = cx.ctl.state.groups.clone();
            let mut index = groups.iter().position(|g| *g == cx.shared.group).unwrap_or_else(|| {
                cx.shared.group.clear();
                0
            });
            let labels: Vec<&str> = std::iter::once("All groups").chain(groups.iter().skip(1).map(String::as_str)).collect();
            ui.set_next_item_width(-1.0);
            if ui.combo_simple_string("##group_filter", &mut index, &labels) {
                cx.shared.group = groups[index].clone();
            }
            record(ui, "##group_filter");
            let rows = &cx.ctl.state.rows;
            let key = (cx.ctl.state.rows_revision, rows.len());
            if self.category_paths.as_ref().is_none_or(|(k, _)| *k != key) {
                let mut values = BTreeMap::new();
                for row in rows {
                    let own = if row.categories.is_empty() && !row.category.is_empty() { vec![row.category.clone()] } else { vec![] };
                    for category in row.categories.iter().chain(&own) {
                        let parts: Vec<&str> = category.split('/').collect();
                        for depth in 1..=parts.len() {
                            let value = parts[..depth].join("/");
                            values.entry(fold(&value)).or_insert(value);
                        }
                    }
                }
                self.category_paths = Some((key, values.into_values().collect()));
            }
            let paths = &self.category_paths.as_ref().expect("filled above").1;
            let mut choices: Vec<Option<&str>> = vec![None, Some("")];
            choices.extend(paths.iter().map(|p| Some(p.as_str())));
            let mut index = choices.iter().position(|c| *c == cx.prefs.category_filter.as_deref()).unwrap_or_else(|| {
                cx.prefs.category_filter = None;
                0
            });
            let labels: Vec<&str> = ["All categories", "Uncategorized"].into_iter().chain(paths.iter().map(String::as_str)).collect();
            ui.text("Category");
            ui.set_next_item_width(-1.0);
            if ui.combo_simple_string("##category_filter", &mut index, &labels) {
                cx.prefs.category_filter = choices[index].map(String::from);
            }
            record(ui, "##category_filter");
            let mut index = SORTS.iter().position(|(k, _)| *k == cx.shared.sort_by).unwrap_or(0);
            ui.set_next_item_width(-1.0);
            if ui.combo_simple_string("##display_sort", &mut index, &SORTS.map(|(_, l)| l)) {
                cx.shared.sort_by = SORTS[index].0.into();
            }
            record(ui, "##display_sort");
            ui.checkbox("Reverse", &mut cx.shared.descending);
            record(ui, "Reverse");
            let mut index = ORIGINS.iter().position(|(k, _)| *k == tree.origin).unwrap_or(0);
            ui.set_next_item_width(-1.0);
            if ui.combo_simple_string("##source_filter", &mut index, &ORIGINS.map(|(_, l)| l)) {
                tree.origin = ORIGINS[index].0.into();
            }
            record(ui, "##source_filter");
            crate::status_filters::draw(ui, cx);
            if button(ui, "Clear filters", false, true) {
                cx.shared.query.clear();
                cx.shared.group.clear();
                tree.origin.clear();
                tree.enabled_only = false;
                cx.prefs.category_filter = None;
                cx.shared.status_filters = normalized(None).unwrap_or_default();
            }
        }
        ui.text_wrapped("Groups organize the view. Priority determines file overrides.");
    }

    pub fn draw_library_destination(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let _disabled = ui.begin_disabled_with_cond(!idle(cx));
        let mut path = cx.shared.library_path.to_string_lossy().into_owned();
        ui.set_next_item_width(-1.0);
        if ui.input_text("##library_path", &mut path).hint("Optional destination folder").build() {
            cx.shared.library_path = PathBuf::from(&path);
        }
        record(ui, "##library_path");
        if button(ui, "Browse folder", false, true)
            && let Some(chosen) = pick_folder("Choose an empty folder or an existing manager library", &path)
        {
            cx.shared.library_path = chosen;
        }
        let path = cx.shared.library_path.to_string_lossy().into_owned();
        if button(ui, "Create library", true, true) {
            cx.act(|c| Ok(c.open_library(&path, true)?));
        }
        ui.same_line();
        if button(ui, "Open", false, !path.is_empty()) {
            cx.act(|c| Ok(c.open_library(&path, false)?));
        }
    }

    /// The workflow window hosting the open dialog; call once per frame after the pages.
    pub fn draw_workflow(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let dialog = cx.nav.dialog;
        if dialog == Dialog::None {
            self.workflow_kind = Dialog::None;
            return;
        }
        let display = ui.io().display_size();
        let small = matches!(
            dialog,
            Dialog::CreateEmptyMod
                | Dialog::NewGroup
                | Dialog::NewProfile
                | Dialog::RenameProfile
                | Dialog::RenameModTitle
                | Dialog::EditPluginPriority
                | Dialog::UnsavedPlugins
        );
        let size = if small {
            [scaled(ui, 560.0).min(display[0] * 0.9), scaled(ui, 350.0).min(display[1] * 0.8)]
        } else {
            [scaled(ui, 1050.0).min(display[0] * 0.8), scaled(ui, 850.0).min(display[1] * 0.85)]
        };
        if self.workflow_kind != dialog {
            // SAFETY: inside a frame of the current context; applies to the next window only.
            unsafe {
                sys::igSetNextWindowScroll(sys::ImVec2 { x: 0.0, y: 0.0 });
                sys::igSetNextWindowFocus();
            }
            self.workflow_kind = dialog;
        }
        let mut open = true;
        let name = format!("{}###manager_workflow##mod_manager", title(dialog));
        ui.window(&name)
            .size(size, Condition::Appearing)
            .position([(display[0] - size[0]) / 2.0, (display[1] - size[1]) / 2.0], Condition::Appearing)
            .opened(&mut open)
            .build(|| self.workflow_body(ui, cx, dialog));
        if !open {
            if cx.ctl.busy() {
                cx.ctl.cancel();
            }
            self.close_workflow(cx);
        }
        self.route(cx);
    }

    fn workflow_body(&mut self, ui: &Ui, cx: &mut Ctx<'_>, dialog: Dialog) {
        if crate::toolbar::dismiss_workflow(ui, cx) {
            self.close_workflow(cx);
            return;
        }
        launch_error(ui, cx);
        if other_error(cx) {
            status_indicator(ui, &cx.ctl.state.error, "error");
        }
        if cx.ctl.busy() {
            progress(ui, cx, true);
        }
        let installing = matches!(dialog, Dialog::Install | Dialog::InstallDetails) && cx.ctl.state.install.prepared.is_some();
        if dialog != Dialog::Executables && !installing && button(ui, "Back to Library", false, true) {
            self.close_workflow(cx);
            return;
        }
        match dialog {
            Dialog::Setup => self.profiles.draw_setup(ui, cx),
            Dialog::Import => self.import.draw(ui, cx),
            Dialog::ProfileConfiguration => self.profile_config.draw(ui, cx),
            Dialog::Install | Dialog::InstallDetails => self.install.draw(ui, cx),
            Dialog::CopySources | Dialog::Migration => self.migration.draw(ui, cx),
            Dialog::Files => self.files.draw(ui, cx),
            Dialog::Stage => draw_stage(ui, cx),
            Dialog::Recovery => self.recovery.draw(ui, cx),
            Dialog::NewProfile => self.profiles.draw_new_profile(ui, cx),
            Dialog::DeleteProfile => self.profiles.draw_delete(ui, cx),
            Dialog::RemovedProfiles => self.profiles.draw_removed(ui, cx),
            Dialog::RenameProfile => self.profiles.draw_rename(ui, cx),
            Dialog::Executables => self.launcher.draw_editor(ui, cx),
            Dialog::Launch => self.launcher.draw_review(ui, cx),
            Dialog::UnsavedPlugins => crate::unsaved::draw(ui, cx, &mut self.launcher, &mut self.plugins),
            Dialog::RuntimeSetup => self.launcher.draw_setup(ui, cx),
            Dialog::Targets | Dialog::F4seRoot => self.targets.draw(ui, cx, &mut self.customization),
            Dialog::Customize => self.customization.draw(ui, cx, &mut self.profile_config),
            Dialog::Columns => self.columns.draw(ui, cx),
            Dialog::Shortcuts => {
                if let Some(keys) = self.shortcuts.draw(ui, cx) {
                    self.new_shortcuts = Some(keys);
                }
            }
            Dialog::SourceMetadataNotices => {
                if let Some(category_file) = self.notices.draw(ui, cx) {
                    let opened = self.source_metadata.open(cx, &category_file);
                    cx.act(|_| opened);
                }
            }
            Dialog::OwnedPluginFile => self.plugins.draw_file(ui, cx),
            Dialog::NewGroup => self.profiles.draw_new_group(ui, cx),
            Dialog::CreateEmptyMod => self.metadata.draw_empty(ui, cx),
            Dialog::ProfileBackups => self.backups.draw(ui, cx),
            Dialog::ProfileTransfers => self.transfers.draw(ui, cx),
            Dialog::RenameModTitle => self.metadata.draw_rename(ui, cx),
            Dialog::EditModField => self.metadata.draw_field(ui, cx),
            Dialog::RenameGroup => self.metadata.draw_group(ui, cx),
            Dialog::RelinkSource => self.sources.draw(ui, cx),
            Dialog::RefreshSourceMetadata => self.source_metadata.draw(ui, cx),
            Dialog::EditPluginPriority => self.plugins.draw_priority(ui, cx),
            Dialog::RemoveOwnedMod => self.metadata.draw_remove(ui, cx),
            Dialog::RemoveReferences => self.metadata.draw_reference_removal(ui, cx),
            Dialog::SaveCopy => self.saves.draw_copy(ui, cx),
            Dialog::SaveBackups => self.saves.draw_backups(ui, cx, &mut self.deletion),
            Dialog::BackupDeletion => self.deletion.draw(ui, cx),
            Dialog::SavePlugins => self.save_inspection.draw(ui, cx),
            Dialog::SourceSaves => self.saves.draw_source(ui, cx),
            Dialog::Categories => self.categories.draw(ui, cx),
            Dialog::Overwrite => self.overwrite.draw(ui, cx, &mut self.deletion),
            Dialog::DownloadDestination => {
                if let Some(request) = self.nexus.installer.draw(ui, cx) {
                    self.install.prepare(cx.ctl, cx.nav, request);
                }
            }
            Dialog::NexusAccountRequest => self.nexus.draw_account(ui, cx),
            Dialog::BrowserDownloadDestination => self.nexus.draw_router(ui, cx),
            Dialog::NexusBatchReview => self.nexus.draw_bulk(ui, cx),
            Dialog::DownloadJobs => crate::download_jobs::draw(ui, cx),
            Dialog::InstallMapping => self.install.mapping.draw(ui, cx.ctl),
            Dialog::InstallSources => self.install.sources.draw(ui, cx),
            Dialog::Profiles => self.profiles.draw_selector(ui, cx),
            Dialog::None => {}
        }
    }

    pub fn route(&mut self, cx: &mut Ctx<'_>) {
        for request in std::mem::take(&mut self.mod_list.requests) {
            let result = match request {
                TreeRequest::NewMod(after) => {
                    self.metadata.new_mod(cx, after.as_deref().unwrap_or_default());
                    Ok(())
                }
                TreeRequest::RenameGroup(group) => self.metadata.rename_group(cx, &group),
                TreeRequest::EditField(id, field) => self.metadata.edit_field(cx, &id, &field),
                TreeRequest::RenameTitle => self.metadata.rename(cx),
                TreeRequest::RemoveOwned => self.metadata.remove(cx),
                TreeRequest::RemoveReferences(ids) => self.metadata.remove_references(cx, ids),
                TreeRequest::RelinkSource => self.sources.open(cx),
                TreeRequest::RefreshSourceMetadata => self.source_metadata.open(cx, ""),
                TreeRequest::InspectFiles(id) => {
                    self.files.inspect_mod(cx, &id);
                    Ok(())
                }
                TreeRequest::ConfigureColumns => {
                    self.columns.open(cx);
                    Ok(())
                }
            };
            cx.act(|_| result);
        }
        for request in std::mem::take(&mut self.toolbar.requests) {
            let result = match request {
                ToolbarRequest::NewMod => {
                    let after = cx.ctl.state.selected_id.clone();
                    self.metadata.new_mod(cx, &after);
                    Ok(())
                }
                ToolbarRequest::RemoveReferences => self.metadata.remove_references(cx, vec![]),
                ToolbarRequest::Profiles => {
                    self.profiles.open_menu = true;
                    Ok(())
                }
                ToolbarRequest::Executables => LauncherUi::selected(cx.ctl, cx.prefs)
                    .and_then(|selected| self.launcher.editor.open(cx.ctl, selected.as_ref()))
                    .map_err(Into::into),
                ToolbarRequest::PickPackage => {
                    if let Some(path) = pick_file("Open mod archive", &[("Mod archives", "*.zip *.7z *.rar *.fomod")], "") {
                        self.prepare(cx, path, "");
                    }
                    Ok(())
                }
                ToolbarRequest::CloseWorkflow => {
                    self.close_workflow(cx);
                    Ok(())
                }
                ToolbarRequest::SourceNotices => {
                    self.notices.open(cx);
                    Ok(())
                }
            };
            cx.act(|_| result);
        }
        for request in std::mem::take(&mut self.panes.requests) {
            let result = match request {
                PaneRequest::Files(path) => {
                    if !path.is_empty() {
                        self.files.selected = path;
                    }
                    cx.nav.dialog = Dialog::Files;
                    Ok(())
                }
                PaneRequest::InstallDownload { path, imported } => {
                    self.nexus.installer.open(cx.ctl, cx.nav, &path, imported).map_err(Into::into)
                }
                PaneRequest::SavePlugins(path) => {
                    self.save_inspection.open(cx, &path);
                    Ok(())
                }
                PaneRequest::SaveCopy { path, target } => {
                    self.saves.open_copy(cx.ctl, &path);
                    if !target.is_empty() {
                        self.saves.choose_target(cx.ctl, &target);
                    }
                    cx.nav.dialog = Dialog::SaveCopy;
                    Ok(())
                }
                PaneRequest::SaveBackups => {
                    self.saves.backup_ack = false;
                    cx.nav.dialog = Dialog::SaveBackups;
                    Ok(())
                }
                PaneRequest::BrowseSaves => {
                    cx.nav.dialog = Dialog::SourceSaves;
                    Ok(())
                }
            };
            cx.act(|_| result);
        }
        for request in std::mem::take(&mut self.details.requests) {
            let result = match request {
                DetailsRequest::Reinstall { path, mod_id } => {
                    self.prepare(cx, path, &mod_id);
                    Ok(())
                }
                DetailsRequest::NexusAccount { mod_id, action } => {
                    self.nexus.account.open(cx.ctl, cx.nav, &mod_id, &action).map_err(Into::into)
                }
                DetailsRequest::NexusBulk(ids) => self.nexus.bulk.open_account(cx.ctl, &ids).map(|()| {
                    cx.nav.dialog = Dialog::NexusBatchReview;
                }).map_err(Into::into),
            };
            cx.act(|_| result);
        }
    }

    /// `_prepare`: reviews a package (a replacement of `replace_id` when set) in the installer.
    pub fn prepare(&mut self, cx: &mut Ctx<'_>, path: PathBuf, replace_id: &str) {
        let request = Prepare { path, replace_id: replace_id.into(), download_review: None, overlay_id: None };
        self.install.prepare(cx.ctl, cx.nav, request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};

    #[test]
    fn requests_reach_their_dialogs() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut page = LibraryPage::default();
        page.panes.requests.push(PaneRequest::BrowseSaves);
        page.route(&mut p.cx(&mut f.controller));
        assert_eq!(p.nav.dialog, Dialog::SourceSaves);
        page.mod_list.requests.push(TreeRequest::ConfigureColumns);
        page.route(&mut p.cx(&mut f.controller));
        assert_eq!(p.nav.dialog, Dialog::Columns);
        page.toolbar.requests.push(ToolbarRequest::CloseWorkflow);
        page.route(&mut p.cx(&mut f.controller));
        assert_eq!(p.nav.dialog, Dialog::None);
        page.toolbar.requests.push(ToolbarRequest::Profiles);
        page.route(&mut p.cx(&mut f.controller));
        assert!(page.profiles.open_menu);
        assert_eq!(title(Dialog::ProfileTransfers), "Profile transfers");
    }
}
