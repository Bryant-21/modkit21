use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mod_manager::combined_data::{self, Entry};
use mod_manager::conflicts::{FileIndex, reveal};
use mod_manager::text::fold;
use mod_manager::trees::{DataRow, DataTree};
use ui_kit::dear_app::imgui::{Condition, ListClipper, Ui};
use ui_kit::image_inspector::TextureRegistry;
use ui_kit::widgets::scaled;

use crate::archive_preview::ArchivePreviewUi;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::testing::record;
use crate::toolbar::button;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneRequest {
    /// The conflicts and providers view, with this file selected (empty for none).
    Files(String),
    InstallDownload { path: PathBuf, imported: bool },
    SavePlugins(String),
    SaveCopy { path: String, target: String },
    SaveBackups,
    BrowseSaves,
}

type ArchiveIdentity = (String, String, i64);
type MemberKey = (usize, String, Option<ArchiveIdentity>, bool);
/// `(tree address, expanded folders, query)` the overlap rows were filtered for.
type OverlapKey = (usize, Vec<String>, String);

pub struct OtherPanes {
    pub requests: Vec<PaneRequest>,
    pub downloads_table: crate::panes_downloads::DownloadsTable,
    pub file_selected: String,
    pub data_query: String,
    pub data_expanded: BTreeSet<String>,
    pub data_combined: bool,
    pub data_overlaps: bool,
    /// The browsed index's address and a copy of its tree; `visible` needs the tree mutable.
    data_tree: Option<(usize, DataTree)>,
    data_overlap: Option<(OverlapKey, Vec<DataRow>)>,
    pub archive_query: String,
    pub archive_source: Option<ArchiveIdentity>,
    pub archive_conflicts: bool,
    pub archive_selected: String,
    archive_members: Option<(MemberKey, Vec<usize>)>,
    pub archive_preview: ArchivePreviewUi,
    pub save_query: String,
    pub save_selected: String,
}

impl Default for OtherPanes {
    fn default() -> Self {
        Self {
            requests: vec![],
            downloads_table: Default::default(),
            file_selected: String::new(),
            data_query: String::new(),
            data_expanded: BTreeSet::new(),
            data_combined: true,
            data_overlaps: false,
            data_tree: None,
            data_overlap: None,
            archive_query: String::new(),
            archive_source: None,
            archive_conflicts: false,
            archive_selected: String::new(),
            archive_members: None,
            archive_preview: ArchivePreviewUi::default(),
            save_query: String::new(),
            save_selected: String::new(),
        }
    }
}

fn idle(cx: &Ctx<'_>) -> bool {
    !cx.ctl.busy() && !cx.ctl.runtime_active()
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.into())
}

fn owned(identity: (&str, &str, i64)) -> ArchiveIdentity {
    (identity.0.into(), identity.1.into(), identity.2)
}

fn fits(ui: &Ui, width: f32, label: &str) -> bool {
    width >= ui.item_rect_size()[0] + ui.calc_text_size(label)[0] + scaled(ui, 36.0) + ui.clone_style().item_spacing()[0]
}

impl OtherPanes {
    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        self.archive_preview.pre_frame(textures);
    }

    pub fn data(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let enabled = !cx.ctl.state.profile_id.is_empty() && idle(cx);
        if button(ui, "Refresh Data", false, enabled) {
            cx.act(|c| Ok(c.inspect_files(false)?));
        }
        ui.same_line();
        if button(ui, "Read loose + archives", false, enabled) {
            cx.act(|c| Ok(c.inspect_combined_data()?));
        }
        ui.set_item_tooltip("Background combined provenance. Archive and loose override winners are explicit profile predictions; unresolved cases are marked.");
        if cx.ctl.state.indexes.combined_index.is_some() {
            ui.checkbox("Include archive members", &mut self.data_combined);
            record(ui, "Include archive members");
            ui.same_line();
            ui.checkbox("Overlaps only", &mut self.data_overlaps);
            record(ui, "Overlaps only");
        }
        let combined = cx.ctl.state.indexes.combined_index.clone().filter(|_| self.data_combined);
        let loose = cx.ctl.state.indexes.file_index.clone();
        if loose.is_none() && combined.is_none() {
            ui.text_wrapped("Index providers to browse this profile's virtual loose files.");
            return;
        }
        ui.same_line();
        if button(ui, "Conflicts and providers", false, true) {
            self.requests.push(PaneRequest::Files(String::new()));
        }
        let (key, tree) = match (&combined, &loose) {
            (Some(index), _) => (Arc::as_ptr(index) as usize, Some(&index.tree)),
            (None, Some(index)) => (Arc::as_ptr(index) as usize, index.tree.as_ref()),
            (None, None) => unreachable!("checked above"),
        };
        let Some(tree) = tree else {
            ui.text_wrapped("Refresh Data to build this inventory's folder hierarchy.");
            return;
        };
        if self.data_tree.as_ref().is_none_or(|(k, _)| *k != key) {
            self.data_tree = Some((key, tree.clone()));
        }
        ui.set_next_item_width(-1.0);
        ui.input_text("##data_filter", &mut self.data_query).hint("Filter virtual file paths").build();
        record(ui, "##data_filter");
        let expanded: Vec<String> = self.data_expanded.iter().cloned().collect();
        let tree = &mut self.data_tree.as_mut().expect("filled above").1;
        let mut rows = tree.visible(&expanded, &self.data_query);
        if let (Some(index), true) = (&combined, self.data_overlaps) {
            let overlap_key = (key, expanded, self.data_query.clone());
            if self.data_overlap.as_ref().is_none_or(|(k, _)| *k != overlap_key) {
                let kept = rows.iter().filter(|r| r.entry.is_none_or(|e| index.active_count(e) > 1)).cloned().collect();
                self.data_overlap = Some((overlap_key, kept));
            }
            rows = &self.data_overlap.as_ref().expect("filled above").1;
        }
        let rows = rows.to_vec();
        ui.child_window("data_files").build(ui, || {
            let mut clipper = ListClipper::new(rows.len()).begin(ui);
            while clipper.step() {
                for row in &rows[clipper.display_range()] {
                    self.data_row(ui, cx, row, combined.as_deref(), loose.as_deref());
                }
            }
        });
    }

    fn data_row(
        &mut self,
        ui: &Ui,
        cx: &mut Ctx<'_>,
        row: &DataRow,
        combined: Option<&combined_data::Index>,
        loose: Option<&FileIndex>,
    ) {
        let indent = scaled(ui, 16.0) * row.depth as f32;
        if indent > 0.0 {
            ui.indent_by(indent);
        }
        let folded = fold(&row.path);
        let id = format!("{}{folded}", if row.entry.is_some() { "file/" } else { "folder/" });
        let id = ui.push_id(&id);
        match row.entry {
            None => {
                let open = !self.data_query.is_empty() || self.data_expanded.contains(&folded);
                let label = format!("{}###data_folder", file_name(&row.path));
                let opened = ui
                    .tree_node_config(&label)
                    .no_tree_push_on_open(true)
                    .span_avail_width(true)
                    .opened(open, Condition::Always)
                    .push()
                    .is_some();
                record(ui, &label);
                if self.data_query.is_empty() {
                    if opened {
                        self.data_expanded.insert(folded);
                    } else {
                        self.data_expanded.remove(&folded);
                    }
                }
            }
            Some(entry) => {
                let (path, winner, providers, reason) = match (combined, loose) {
                    (Some(index), _) => {
                        let e = index.entry(entry);
                        (e.path.clone(), e.winner.as_ref().map(|w| w.name()), e.providers().len(), Some(e.reason.clone()))
                    }
                    (None, Some(index)) => {
                        let e = &index.files[entry];
                        (e.path.clone(), e.winner().map(|w| w.name.clone()), e.providers.len(), None)
                    }
                    (None, None) => unreachable!("a tree comes from an index"),
                };
                let label = format!("{}###data_file", file_name(&path));
                if ui.selectable_config(&label).selected(self.file_selected == path).build() {
                    self.file_selected = path.clone();
                    if combined.is_some() {
                        ui.open_popup("combined_providers");
                    } else {
                        self.requests.push(PaneRequest::Files(path.clone()));
                    }
                }
                record(ui, &label);
                let prefix = if combined.is_some() { "Predicted winner: " } else { "Winner: " };
                let winner = winner.unwrap_or_else(|| "Unresolved / inactive".into());
                let reason = reason.map(|r| format!("\n{r}")).unwrap_or_default();
                ui.set_item_tooltip(format!("{path}\n{prefix}{winner}\n{providers} providers{reason}"));
                if let Some(index) = combined
                    && let Some(_popup) = ui.begin_popup("combined_providers")
                {
                    self.providers_popup(ui, cx, &index.entry(entry));
                }
            }
        }
        drop(id);
        if indent > 0.0 {
            ui.unindent_by(indent);
        }
    }

    fn providers_popup(&mut self, ui: &Ui, cx: &mut Ctx<'_>, entry: &Entry) {
        ui.text_wrapped(&entry.path);
        ui.text_wrapped(&entry.reason);
        ui.text_disabled("Metadata prediction; actual engine resolution unverified");
        for candidate in entry.active() {
            let id = format!("{}{}", candidate.kind.as_str(), candidate.provider.path);
            let _id = ui.push_id(&id);
            ui.text_wrapped(candidate.name());
            ui.set_item_tooltip(&candidate.provider.path);
            if let Some(archive) = &candidate.archive {
                let clicked = ui.menu_item("Show archive");
                record(ui, "Show archive");
                if clicked {
                    self.archive_source = Some(owned(archive.identity()));
                    self.archive_query = entry.path.clone();
                    cx.shared.right_pane = "Archives".into();
                }
            }
        }
        if entry.loose.is_some() {
            let clicked = ui.menu_item("Inspect loose providers");
            record(ui, "Inspect loose providers");
            if clicked {
                self.requests.push(PaneRequest::Files(entry.path.clone()));
            }
        }
    }

    pub fn archives(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if button(ui, "Refresh archives", false, !cx.ctl.state.profile_id.is_empty() && idle(cx)) {
            cx.act(|c| Ok(c.inspect_archives()?));
        }
        let Some(index) = cx.ctl.state.indexes.archive_index.clone() else {
            ui.text_wrapped("Refresh to read archive member inventories through modkit. Game Data, mod and owned overwrite containers are inspected in the background; no member is extracted.");
            return;
        };
        if self.archive_source.as_ref().is_some_and(|s| !index.archives.iter().any(|a| owned(a.identity()) == *s)) {
            self.archive_source = None;
        }
        ui.text_disabled(format!(
            "{} containers | {} member paths",
            thousands(index.archives.len() as u64),
            thousands(index.members.len() as u64)
        ));
        ui.text_wrapped("Profile load-plan preview: INI-listed archives and matching active-plugin candidates. Engine member precedence remains unverified.");
        ui.set_next_item_width(-1.0);
        ui.input_text("##archive_filter", &mut self.archive_query).hint("Filter archive members").build();
        record(ui, "##archive_filter");
        ui.checkbox("Overlapping archive candidates", &mut self.archive_conflicts);
        record(ui, "Overlapping archive candidates");
        let height = scaled(ui, 60.0).max(ui.content_region_avail()[1] * 0.3);
        ui.child_window("archive_inventory").size([0.0, height]).build(ui, || {
            let mut clipper = ListClipper::new(index.archives.len() + 1).begin(ui);
            while clipper.step() {
                for position in clipper.display_range() {
                    if position == 0 {
                        if ui.selectable_config("All archive members").selected(self.archive_source.is_none()).build() {
                            self.archive_source = None;
                        }
                        record(ui, "All archive members");
                        continue;
                    }
                    let archive = &index.archives[position - 1];
                    let identity = owned(archive.identity());
                    let id = format!("{identity:?}");
                    let _id = ui.push_id(&id);
                    let count = if archive.selected { thousands(archive.members.len() as u64) } else { "Not inspected".into() };
                    let label = format!("{} | {} | {count}###archive_container", archive.name, archive.activation);
                    if ui.selectable_config(&label).selected(self.archive_source.as_ref() == Some(&identity)).build() {
                        self.archive_source = Some(identity);
                    }
                    record(ui, &label);
                    ui.set_item_tooltip(format!("{}\n{}\n{}", archive.provider.name, archive.reason, archive.provider.path));
                }
            }
        });
        let selected = index.archives.iter().find(|a| self.archive_source.as_ref() == Some(&owned(a.identity())));
        if let Some(archive) = selected {
            ui.text_wrapped(format!("{} | Provider: {}", archive.reason, archive.provider.name));
            if button(ui, "Reveal archive container", false, true) {
                cx.act(|_| Ok(reveal(&archive.provider)?));
            }
        }
        let key = (Arc::as_ptr(&index) as usize, fold(&self.archive_query), self.archive_source.clone(), self.archive_conflicts);
        if self.archive_members.as_ref().is_none_or(|(k, _)| *k != key) {
            let members = index
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| key.1.is_empty() || fold(&m.path).contains(&key.1))
                .filter(|(_, m)| key.2.as_ref().is_none_or(|s| m.archives.iter().any(|a| owned(a.identity()) == *s)))
                .filter(|(_, m)| !key.3 || m.candidates().len() > 1)
                .map(|(i, _)| i)
                .collect();
            self.archive_members = Some((key, members));
        }
        let members = &self.archive_members.as_ref().expect("filled above").1;
        let member_selected = members.iter().copied().find(|&i| index.members[i].path == self.archive_selected);
        let height = if member_selected.is_some() { scaled(ui, 70.0).max(ui.content_region_avail()[1] - scaled(ui, 240.0)) } else { 0.0 };
        let mut chosen = None;
        ui.child_window("archive_members").size([0.0, height]).build(ui, || {
            let mut clipper = ListClipper::new(members.len()).begin(ui);
            while clipper.step() {
                for &i in &members[clipper.display_range()] {
                    let member = &index.members[i];
                    let id = fold(&member.path);
                    let _id = ui.push_id(&id);
                    let label = format!("{} | {} providers###archive_member", member.path, member.archives.len());
                    if ui.selectable_config(&label).selected(self.archive_selected == member.path).build() {
                        chosen = Some(member.path.clone());
                    }
                    record(ui, &label);
                    let lines: Vec<String> =
                        member.archives.iter().map(|a| format!("{} | {} | {}", a.name, a.provider.name, a.activation)).collect();
                    ui.set_item_tooltip(lines.join("\n"));
                }
            }
        });
        if let Some(path) = chosen {
            self.archive_selected = path;
        }
        if let Some(i) = member_selected {
            self.archive_preview.draw(ui, cx, &index, &index.members[i]);
        }
    }

    pub fn saves(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if cx.ctl.library.is_none() || cx.ctl.state.profile_id.is_empty() {
            ui.text_wrapped("Choose a profile to browse its local saves.");
            return;
        }
        let width = ui.content_region_avail()[0];
        let index = cx.ctl.state.indexes.save_index.clone();
        let external = index.as_ref().is_some_and(|i| i.external);
        let ready = idle(cx);
        if button(ui, if external { "Refresh source saves" } else { "Refresh owned saves" }, false, ready) {
            match &index {
                Some(index) if external => {
                    let root = index.root.clone();
                    cx.act(|c| Ok(c.inspect_source_saves(root)?));
                }
                _ => {
                    cx.act(|c| Ok(c.inspect_saves()?));
                }
            }
        }
        let Some(index) = index else {
            if fits(ui, width, "Save locations") {
                ui.same_line();
            }
            self.save_locations(ui, cx);
            ui.text_wrapped("Refresh to list this profile's owned saves in the background. Source MO2 and global saves are not included.");
            return;
        };
        if !index.files.iter().any(|s| s.path == self.save_selected) {
            self.save_selected.clear();
        }
        let label = "Inspect save header";
        if fits(ui, width, label) {
            ui.same_line();
        }
        let selected = self.save_selected.clone();
        let readable = index.game == "fallout4" && !selected.is_empty() && ready;
        if button(ui, label, false, readable) {
            cx.act(|c| Ok(c.inspect_save_header(&selected)?));
        }
        ui.set_item_tooltip("Read bounded FO4 basic display fields. Save-body validity and plugin compatibility remain unverified.");
        if button(ui, "Inspect saved plugins", false, readable) {
            self.requests.push(PaneRequest::SavePlugins(selected.clone()));
        }
        ui.set_item_tooltip("Read bounded FO4 regular/light plugin tables, then compare with this profile or another displayed save.");
        let copy = if external { "Import / back up source save" } else { "Copy / back up save" };
        if button(ui, copy, false, !selected.is_empty() && ready) {
            cx.ctl.state.reviews.save_transfer_plan = None;
            let target = if external { cx.ctl.state.profile_id.clone() } else { String::new() };
            self.requests.push(PaneRequest::SaveCopy { path: selected.clone(), target });
        }
        if fits(ui, width, "Save locations") {
            ui.same_line();
        }
        self.save_locations(ui, cx);
        let hint = format!(
            "{} {} saves | Filter names or characters",
            thousands(index.files.len() as u64),
            if external { "source" } else { "owned" }
        );
        ui.set_next_item_width(-1.0);
        ui.input_text("##save_filter", &mut self.save_query).hint(&hint).build();
        record(ui, "##save_filter");
        ui.set_item_tooltip(&index.root);
        let details = &cx.ctl.state.saves.save_details;
        let query = fold(&self.save_query);
        let files: Vec<_> = index
            .files
            .iter()
            .filter(|s| {
                let player = details.get(&s.path).map(|h| h.player.as_str()).unwrap_or_default();
                query.is_empty() || fold(&format!("{} {player}", s.name)).contains(&query)
            })
            .collect();
        let detail = details.get(&self.save_selected).cloned();
        let detail_height = if detail.is_some() { ui.text_line_height_with_spacing() * 8.0 } else { 0.0 };
        let height = scaled(ui, 40.0).max(ui.content_region_avail()[1] - detail_height);
        ui.child_window("owned_saves").size([0.0, height]).build(ui, || {
            let mut clipper = ListClipper::new(files.len()).begin(ui);
            while clipper.step() {
                for save in &files[clipper.display_range()] {
                    let _id = ui.push_id(&save.path);
                    let label = format!("{}###owned_save", save.name);
                    if ui.selectable_config(&label).selected(self.save_selected == save.path).build() {
                        self.save_selected = save.path.clone();
                    }
                    record(ui, &label);
                    let companion = if save.companion.is_empty() { "None".into() } else { file_name(&save.companion) };
                    ui.set_item_tooltip(format!("{} bytes | Companion: {companion}\n{}", thousands(save.size), save.path));
                }
            }
        });
        if let Some(data) = detail {
            ui.text_wrapped(format!(
                "{} | Level {} | Save #{}\n{}\n{}",
                data.player, data.level, data.number, data.location, data.created
            ));
            ui.set_item_tooltip(format!(
                "Played: {}\nRace: {}\nHeader version: {}\n{}",
                data.played, data.race, data.header_version, data.coverage
            ));
            ui.text_disabled("Basic FO4 header; compatibility unverified.");
        }
    }

    fn save_locations(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if button(ui, "Save locations", false, idle(cx)) {
            ui.open_popup("save_locations");
        }
        let Some(_popup) = ui.begin_popup("save_locations") else { return };
        let item = |label: &str, enabled: bool| {
            let clicked = ui.menu_item_enabled_selected_no_shortcut(label, false, enabled);
            record(ui, label);
            clicked
        };
        if item("Owned profile saves", true) {
            cx.act(|c| Ok(c.inspect_saves()?));
        }
        if item("Default global FO4 saves", !cx.ctl.state.profile_id.is_empty()) {
            cx.act(|c| Ok(c.inspect_global_saves()?));
        }
        if item("Browse source/global folder...", true) {
            self.requests.push(PaneRequest::BrowseSaves);
        }
        let state = &cx.ctl.state;
        let source = state.profiles.iter().find(|p| p.id == state.profile_id).map(|p| p.source.clone()).unwrap_or_default();
        if item("MO2 profile source saves", !source.is_empty()) {
            cx.act(|c| Ok(c.inspect_source_saves(Path::new(&source).join("saves"))?));
        }
        if item("Save backups", true) {
            cx.ctl.state.reviews.save_transfer_plan = None;
            self.requests.push(PaneRequest::SaveBackups);
        }
    }

    pub fn downloads(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.downloads_table.draw(ui, cx, &mut self.requests);
    }
}
