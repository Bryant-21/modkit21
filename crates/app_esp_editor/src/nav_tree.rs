use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use dear_app::imgui::{ListClipper, StyleColor, Ui};
use ui_kit::widgets::semantic_color;
use esp_authoring_core::editor::ConflictStatus;
use esp_authoring_core::plugin_api::RecordSummary;
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::record_types::record_type_display_label;

use crate::jobs::Worker;
use crate::navigation::{RECORD_SORTS, RecordIdentity, SEARCH_FIELDS, SessionSlot, matches, record_identity, session_slots, sort_records};
use crate::state::{EspEditorApp, PluginRow};

pub type GroupKey = (u64, String);
/// `(group generation, text, signature, search field, sort, descending, content revision)`.
pub type FilterStamp = (u64, String, String, String, String, bool, u64);
pub type SlotStamp = Vec<(u64, String, usize, Option<u32>)>;

/// Groups this large (or a Name search) filter on a worker.
pub const WORKER_FILTER_MIN: usize = 4096;

// No theme role is purple; partial forms need a hue distinct from the other four.
const ROLE_PARTIAL: [f32; 4] = [0.85, 0.65, 1.0, 1.0];

pub fn role_color(ui: &Ui, role: &str) -> Option<[f32; 4]> {
    match role {
        "winner" => Some(semantic_color(ui, "success")),
        "loser" => Some(semantic_color(ui, "error")),
        "override" | "uncompared" => Some(semantic_color(ui, "warning")),
        "partial" => Some(ROLE_PARTIAL),
        _ => None,
    }
}

pub fn role_tag(role: &str) -> Option<&'static str> {
    Some(match role {
        "winner" => "W",
        "loser" => "L",
        "override" => "=",
        "uncompared" => "O?",
        "partial" => "P",
        _ => return None,
    })
}

pub const ROLE_LABELS: [(&str, &str); 6] = [
    ("winner", "[W] Winning conflict"),
    ("loser", "[L] Overridden conflict"),
    ("override", "[=] Identical override"),
    ("uncompared", "[O?] Override, not compared"),
    ("partial", "[P] Partial form"),
    ("edited", "[E] Unsaved edit"),
];

pub fn role_label(role: &str) -> &'static str {
    ROLE_LABELS.iter().find(|(r, _)| *r == role).map_or("No known override", |(_, l)| l)
}

/// Text label above a full-width combo; returns the (possibly new) choice.
pub fn choice(ui: &Ui, label: &str, id: &str, options: &[String], selected: &str) -> String {
    ui.text(label);
    ui.set_next_item_width(-1.0);
    let mut out = selected.to_owned();
    if let Some(_combo) = ui.begin_combo(format!("##{id}"), selected) {
        for (i, option) in options.iter().enumerate() {
            if ui.selectable_config(format!("{option}###{id}_option_{i}")).selected(option == selected).build() {
                out = option.clone();
            }
        }
    }
    out
}

fn filter_records(records: &[RecordSummary], stamp: &FilterStamp, handle: u64, labels: &HashMap<String, String>) -> Result<Vec<RecordSummary>, String> {
    let (_, text, signature, field, order, descending, _) = stamp;
    let mut visible: Vec<RecordSummary> = if field == "Name" && !text.is_empty() {
        let rows = rt::plugin_handle_search_records_native(handle, text.clone(), "substring", true, true, None, false, None).map_err(|e| e.to_string())?;
        let found: std::collections::HashSet<u32> =
            rows.into_iter().filter(|r| r.3.as_deref().unwrap_or("").to_lowercase().contains(text.as_str())).map(|r| r.0).collect();
        records.iter().filter(|r| found.contains(&r.form_id) && (signature.is_empty() || r.signature == *signature)).cloned().collect()
    } else if text.is_empty() && signature.is_empty() {
        records.to_vec()
    } else {
        records.iter().filter(|r| matches(r, text, signature, field, Some(labels))).cloned().collect()
    };
    sort_records(&mut visible, order, *descending);
    Ok(visible)
}

impl EspEditorApp {
    /// Schema display label for a signature ("Weapon" for WEAP): this game first, then any loaded game.
    pub fn record_label(&self, signature: &str, game: Option<&str>) -> String {
        if signature.is_empty() {
            return String::new();
        }
        let fallback = record_type_display_label(signature, None);
        let mut games: Vec<&str> = game.into_iter().collect();
        games.extend(self.active_plugin().map(|p| p.game.as_str()));
        games.extend(self.plugins.iter().map(|p| p.game.as_str()));
        let mut seen = BTreeSet::new();
        games
            .into_iter()
            .filter(|g| seen.insert(*g))
            .map(|g| record_type_display_label(signature, Some(g)))
            .find(|l| *l != fallback)
            .unwrap_or(fallback)
    }

    /// Engine-style slots for this session; a game is projected only once every plugin of it has flags.
    pub fn session_slots(&mut self) -> HashMap<u64, SessionSlot> {
        let stamp: SlotStamp = self.plugins.iter().map(|p| (p.handle, p.game.clone(), p.load_order_index, self.plugin_flags.get(&p.handle).copied())).collect();
        if let Some((cached, slots)) = &self.p.slots_cache
            && *cached == stamp
        {
            return slots.clone();
        }
        let ready: Vec<_> = self
            .plugins
            .iter()
            .filter(|p| self.plugins.iter().filter(|q| q.game == p.game).all(|q| self.plugin_flags.contains_key(&q.handle)))
            .map(PluginRow::info)
            .collect();
        let slots = session_slots(&ready, &self.plugin_flags);
        self.p.slots_cache = Some((stamp, slots.clone()));
        slots
    }

    pub fn record_identity_of(&mut self, handle: u64, form_id: u32) -> Option<RecordIdentity> {
        self.plugin(handle)?;
        let masters = self.plugin_masters.get(&handle).cloned().or_else(|| self.selection.document().filter(|d| d.handle == handle).map(|d| d.masters.clone()));
        let Some(masters) = masters else {
            return Some(RecordIdentity { file_id: format!("{form_id:08X}"), owner: None, object_id: form_id & 0xFF_FFFF, session_id: None });
        };
        let slots = self.session_slots();
        let plugin = self.plugin(handle)?.info();
        Some(record_identity(&plugin, form_id, &masters, &self.plugin_infos(), &slots))
    }

    /// Scoped comparison role for colors; file IDs use each file's own master table.
    pub fn record_role(&self, handle: u64, form_id: u32) -> &'static str {
        let report = self.p.conflict_scan.as_deref().and_then(|s| s.report_for(handle, form_id)).filter(|r| !r.chain.is_empty());
        let Some(report) = report else {
            let masters = self.plugin_masters.get(&handle).map_or(0, Vec::len);
            return if ((form_id >> 24) as usize) < masters { "uncompared" } else { "only" };
        };
        if report.chain.iter().any(|e| e.plugin_handle == handle && e.form_id == form_id && e.is_partial) {
            return "partial";
        }
        if report.status != ConflictStatus::Conflict {
            return "override";
        }
        if report.winner().plugin_handle == handle { "winner" } else { "loser" }
    }

    /// Per-plugin `(conflicts, winners, reports)` counts of the current scan.
    pub fn scan_counts(&mut self) -> Arc<(HashMap<u64, usize>, HashMap<u64, usize>, HashMap<u64, usize>)> {
        let Some(scan) = self.p.conflict_scan.clone() else { return Arc::default() };
        if let Some((cached, counts)) = &self.p.scan_counts_cache
            && Arc::ptr_eq(cached, &scan)
        {
            return counts.clone();
        }
        let (mut conflicts, mut winners, mut reports) = (HashMap::new(), HashMap::new(), HashMap::new());
        for report in scan.reports() {
            for entry in &report.chain {
                *reports.entry(entry.plugin_handle).or_insert(0) += 1;
                if report.status == ConflictStatus::Conflict {
                    *conflicts.entry(entry.plugin_handle).or_insert(0) += 1;
                }
            }
            if report.status == ConflictStatus::Conflict && !report.chain.is_empty() {
                *winners.entry(report.winner().plugin_handle).or_insert(0) += 1;
            }
        }
        let counts = Arc::new((conflicts, winners, reports));
        self.p.scan_counts_cache = Some((scan, counts.clone()));
        counts
    }

    pub fn plugin_tooltip(&mut self, plugin: &PluginRow) -> String {
        let records = self.plugin_record_counts.get(&plugin.handle).copied().unwrap_or(0);
        let (mut conflicts, mut wins) = ("Not scanned".to_owned(), "Not scanned".to_owned());
        if self.p.conflict_scan.is_some() {
            let counts = self.scan_counts();
            conflicts = counts.0.get(&plugin.handle).copied().unwrap_or(0).to_string();
            wins = counts.1.get(&plugin.handle).copied().unwrap_or(0).to_string();
            if !self.p.scan_complete {
                conflicts += " (partial analysis)";
                wins += " (partial analysis)";
            }
        }
        let slot = self.session_slots().get(&plugin.handle).map_or("unresolved".to_owned(), |s| s.label.clone());
        let mut lines = vec![
            plugin.plugin_name.clone(),
            format!("Position: {} (one based)", plugin.load_order_index + 1),
            format!("Session slot: {slot} (zero based)"),
            format!("Game:      {}", plugin.game),
            format!("Path:      {}", plugin.path.display()),
            format!("Records:   {records}"),
            format!("Conflicts: {conflicts}"),
            format!("Winning:   {wins}"),
        ];
        if plugin.is_master {
            lines.push("(master)".into());
        }
        lines.push("Slots follow this editor's order, not proof of the game's current order.".into());
        lines.join("\n")
    }

    fn filter_stamp(&self, key: &GroupKey) -> FilterStamp {
        let generation = self.p.group_generations.get(key).copied().unwrap_or(0);
        (
            generation,
            self.p.filter_text.trim().to_lowercase(),
            self.p.filter_signature.trim().to_uppercase(),
            self.p.search_field.clone(),
            self.p.record_sort.clone(),
            self.p.sort_descending,
            self.content_revision,
        )
    }

    /// Visible records of a group; `None` while a worker filters them.
    pub fn filter_group_records(&mut self, key: &GroupKey) -> Option<Vec<RecordSummary>> {
        let records = self.p.group_records.get(key)?;
        let stamp = self.filter_stamp(key);
        if let Some((s, visible)) = self.p.filtered.get(key)
            && *s == stamp
        {
            return Some(visible.clone());
        }
        if self.p.filter_errors.get(key).is_some_and(|(s, _)| *s == stamp) {
            return Some(Vec::new());
        }
        if self.p.filter_jobs.get(key).is_some_and(|j| j.stamp == stamp) {
            return None;
        }
        let game = self.plugin(key.0).map(|p| p.game.clone());
        let types: BTreeSet<String> =
            self.p.known_group_types.get(key).cloned().unwrap_or_else(|| records.iter().take(WORKER_FILTER_MIN).map(|r| r.signature.clone()).collect());
        let labels: HashMap<String, String> = types.into_iter().map(|sig| (sig.clone(), self.record_label(&sig, game.as_deref()))).collect();
        let handle = key.0;
        if records.len() < WORKER_FILTER_MIN && stamp.3 != "Name" {
            let visible = filter_records(records, &stamp, handle, &labels).unwrap_or_default();
            self.p.filtered.insert(key.clone(), (stamp, visible.clone()));
            return Some(visible);
        }
        let records = records.clone();
        let job_stamp = stamp.clone();
        self.p.filter_jobs.insert(key.clone(), Worker::spawn(stamp, "Record filter", move || filter_records(&records, &job_stamp, handle, &labels)));
        None
    }

    pub(crate) fn poll_nav(&mut self) {
        let done: Vec<GroupKey> = self.p.group_jobs.iter().filter(|(_, j)| j.is_done()).map(|(k, _)| k.clone()).collect();
        for key in done {
            let mut job = self.p.group_jobs.remove(&key).expect("listed above");
            match job.take().unwrap_or_else(|| Err("group fetch lost".into())) {
                Ok(records) => {
                    self.p.known_group_types.insert(key.clone(), records.iter().map(|r| r.signature.clone()).collect());
                    self.set_group_records(key, records);
                }
                Err(err) => {
                    log::error!("Failed to fetch group {} for handle {}: {err}", key.1, key.0);
                    self.set_group_records(key.clone(), Vec::new());
                    self.p.group_errors.insert(key, err);
                }
            }
        }
        let done: Vec<GroupKey> = self.p.filter_jobs.iter().filter(|(_, j)| j.is_done()).map(|(k, _)| k.clone()).collect();
        for key in done {
            let mut job = self.p.filter_jobs.remove(&key).expect("listed above");
            let result = job.take().unwrap_or_else(|| Err("filter lost".into()));
            if job.stamp != self.filter_stamp(&key) {
                continue;
            }
            match result {
                Ok(visible) => {
                    self.p.filtered.insert(key, (job.stamp.clone(), visible));
                }
                Err(err) => {
                    self.show_error(format!("Record filter failed: {err}"));
                    self.p.filter_errors.insert(key, (job.stamp.clone(), err));
                }
            }
        }
    }

    pub(crate) fn set_group_records(&mut self, key: GroupKey, records: Vec<RecordSummary>) {
        *self.p.group_generations.entry(key.clone()).or_insert(0) += 1;
        self.p.filtered.remove(&key);
        self.p.group_records.insert(key, records);
    }

    pub(crate) fn fetch_group(&mut self, key: &GroupKey) {
        if self.p.group_jobs.contains_key(key) {
            return;
        }
        let (handle, sig) = key.clone();
        self.p.group_jobs.insert(
            key.clone(),
            Worker::spawn((), "Group fetch", move || {
                let rows = rt::plugin_handle_group_record_summaries_native(handle, &sig).map_err(|e| e.to_string())?;
                Ok(rows.into_iter().map(|(form_id, signature, editor_id)| RecordSummary { form_id, signature, editor_id }).collect())
            }),
        );
    }

    pub(crate) fn forget_plugin_groups(&mut self, handle: u64) {
        let keys: Vec<GroupKey> = self.p.group_records.keys().chain(self.p.group_jobs.keys()).chain(self.p.filter_jobs.keys()).filter(|k| k.0 == handle).cloned().collect();
        for key in keys {
            self.p.group_records.remove(&key);
            self.p.group_jobs.remove(&key);
            self.p.filter_jobs.remove(&key);
            self.p.filtered.remove(&key);
            self.p.filter_errors.remove(&key);
            self.p.group_errors.remove(&key);
            self.p.known_group_types.remove(&key);
        }
    }

    pub(crate) fn refresh_group_label(&mut self, handle: u64, summary: &RecordSummary) {
        let keys: Vec<GroupKey> = self.p.group_records.keys().filter(|k| k.0 == handle).cloned().collect();
        for key in keys {
            let records = self.p.group_records.get_mut(&key).expect("listed above");
            let mut changed = false;
            for item in records.iter_mut().filter(|r| r.form_id == summary.form_id) {
                *item = summary.clone();
                changed = true;
            }
            if changed {
                *self.p.group_generations.entry(key.clone()).or_insert(0) += 1;
                self.p.filtered.remove(&key);
            }
        }
    }

    pub fn draw_role_legend(&self, ui: &Ui) {
        for (role, label) in ROLE_LABELS {
            ui.text_colored(role_color(ui, role).unwrap_or_else(|| semantic_color(ui, "accent")), label);
        }
        ui.text_wrapped("A conflict means payload bytes differ. Inspect Overrides to compare values. Uncompared chains may include partial forms.");
    }

    pub fn draw_nav_tree(&mut self, ui: &Ui) {
        let fields: Vec<String> = SEARCH_FIELDS.iter().map(|s| (*s).to_owned()).collect();
        self.p.search_field = choice(ui, "Search by", "search_field", &fields, &self.p.search_field);
        ui.set_next_item_width(-1.0);
        ui.input_text("##filter_text", &mut self.p.filter_text).hint("Case-insensitive search").build();
        ui.set_item_tooltip("All indexed fields searches Editor ID, file FormID and record type. Name searches resolved FULL text on a worker. FormID accepts an optional 0x prefix.");
        let mut types: BTreeSet<String> = self.cached_groups.values().flatten().map(|(sig, _)| sig.clone()).collect();
        types.extend(self.p.known_group_types.values().flatten().cloned());
        let labels: Vec<(String, String)> = types.into_iter().map(|sig| (format!("{} ({sig})", self.record_label(&sig, None)), sig)).collect();
        let mut choices = vec!["All record types".to_owned()];
        choices.extend(labels.iter().map(|(l, _)| l.clone()));
        let current = labels.iter().find(|(_, s)| *s == self.p.filter_signature).map_or("All record types".to_owned(), |(l, _)| l.clone());
        let picked = choice(ui, "Record type", "record_type", &choices, &current);
        self.p.filter_signature = labels.iter().find(|(l, _)| *l == picked).map(|(_, s)| s.clone()).unwrap_or_default();
        let sorts: Vec<String> = RECORD_SORTS.iter().map(|s| (*s).to_owned()).collect();
        self.p.record_sort = choice(ui, "Sort records by", "record_sort", &sorts, &self.p.record_sort);
        ui.checkbox("Descending##record_direction", &mut self.p.sort_descending);
        ui.set_item_tooltip("Display sorting only. Plugins remain in session load order; import Load Order to change their priority.");
        if ui.button_with_size("Overrides overview##open_overview", [-1.0, 0.0]) {
            self.p.show_overview = true;
        }
        if ui.collapsing_header("Color legend###nav_legend", dear_app::imgui::TreeNodeFlags::empty()) {
            self.draw_role_legend(ui);
        }
        ui.separator();
        if self.plugins.is_empty() {
            ui.text_disabled("No plugins loaded.");
        } else {
            ui.child_window("##esp_nav_scroll").size([0.0, 0.0]).build(ui, || {
                for plugin in self.plugins.clone() {
                    self.draw_plugin_node(ui, &plugin);
                }
            });
        }
        self.draw_nav_popups(ui);
    }

    /// Modal popups opened from the tree and menus (drawn in the tree's ID scope).
    pub(crate) fn draw_nav_popups(&mut self, ui: &Ui) {
        self.draw_save_popup(ui);
        self.draw_close_popup(ui);
        self.draw_master_popups(ui);
        self.draw_new_patch_popup(ui);
        self.draw_copy_popup(ui);
    }

    fn draw_plugin_node(&mut self, ui: &Ui, plugin: &PluginRow) {
        let slot = self.session_slots().get(&plugin.handle).map_or("?".to_owned(), |s| s.label.clone());
        let mut label = format!("[{slot}] {}", plugin.plugin_name);
        if self.active == Some(plugin.handle) {
            label += "  [active]";
        }
        if self.patch == Some(plugin.handle) {
            label += "  [patch]";
        }
        if plugin.is_master {
            label += "  (master)";
        }
        if self.dirty_handles.contains(&plugin.handle) {
            label = format!("* {label}");
        }
        let node = ui.tree_node_config(format!("{label}###plugin_{}", plugin.handle)).default_open(!plugin.is_master).push();
        if ui.is_item_hovered() {
            let tooltip = self.plugin_tooltip(plugin);
            ui.set_tooltip(tooltip);
        }
        if ui.is_item_clicked() && !ui.is_item_toggled_open() {
            self.active = Some(plugin.handle);
        }
        self.draw_plugin_context_menu(ui, plugin);
        if node.is_some() {
            self.draw_plugin_children(ui, plugin);
        }
    }

    fn draw_plugin_children(&mut self, ui: &Ui, plugin: &PluginRow) {
        let handle = plugin.handle;
        let Some(groups) = self.cached_groups.get(&handle).cloned() else {
            ui.text_disabled("Loading groups...");
            return;
        };
        let mut groups: Vec<(String, String, usize)> = groups.into_iter().map(|(sig, n)| (self.record_label(&sig, Some(&plugin.game)), sig, n)).collect();
        groups.sort_by(|a, b| (a.0.to_lowercase(), &a.1).cmp(&(b.0.to_lowercase(), &b.1)));
        for (display, sig, _) in groups {
            let key: GroupKey = (handle, sig.clone());
            let suffix = self.p.group_records.get(&key).map_or(String::new(), |r| format!(" ({})", r.len()));
            let Some(_node) = ui.tree_node(format!("{display}{suffix}###grp_{handle}_{sig}")) else { continue };
            if !self.p.group_records.contains_key(&key) {
                self.fetch_group(&key);
                ui.text_disabled("Loading records...");
            } else if let Some(err) = self.p.group_errors.get(&key).cloned() {
                ui.text_wrapped(format!("Unable to load records: {err}"));
                if ui.small_button(format!("Retry records##{handle}_{sig}")) {
                    self.p.group_errors.remove(&key);
                    self.p.group_records.remove(&key);
                }
            } else {
                self.draw_group_records(ui, &key);
            }
        }
    }

    fn draw_group_records(&mut self, ui: &Ui, key: &GroupKey) {
        let visible = self.filter_group_records(key);
        let stamp = self.filter_stamp(key);
        if self.p.filter_jobs.contains_key(key) {
            ui.text_disabled("Searching and sorting records...");
        } else if let Some((s, err)) = self.p.filter_errors.get(key).cloned()
            && s == stamp
        {
            ui.text_wrapped(format!("Search failed: {err}"));
            if ui.small_button(format!("Retry search##{}_{}", key.0, key.1)) {
                self.p.filter_errors.remove(key);
            }
        } else if visible.as_ref().is_none_or(Vec::is_empty) {
            ui.text_disabled("No matching records.");
        }
        let visible = visible.unwrap_or_default();
        let mut clipper = ListClipper::new(visible.len()).begin(ui);
        while clipper.step() {
            for i in clipper.display_start()..clipper.display_end() {
                self.draw_record_leaf(ui, key.0, &visible[i]);
            }
        }
    }

    fn draw_record_leaf(&mut self, ui: &Ui, handle: u64, item: &RecordSummary) {
        let game = self.plugin(handle).map(|p| p.game.clone());
        let sig_label = self.record_label(&item.signature, game.as_deref());
        let editor_id = item.editor_id.clone().unwrap_or_default();
        let selected = self.selection.plugin_handle == Some(handle) && self.selection.record.as_ref().is_some_and(|r| r.form_id == item.form_id);
        let role = self.record_role(handle, item.form_id);
        let marker = role_tag(role).map_or(String::new(), |t| format!("[{t}] "));
        let shown = if editor_id.is_empty() { sig_label.clone() } else { editor_id.clone() };
        let mut label = format!("{marker}{:08X}  {shown}", item.form_id);
        let modified = self.dirty_records.get(&handle).is_some_and(|ids| ids.contains(&item.form_id));
        let color = if modified {
            label = format!("[E] {label}");
            Some(semantic_color(ui, "accent"))
        } else {
            role_color(ui, role)
        };
        let clicked = {
            let _text = color.map(|c| ui.push_style_color(StyleColor::Text, c));
            ui.selectable_config(format!("{label}###rec_{handle}_{}", item.form_id)).selected(selected).build()
        };
        if ui.is_item_hovered() {
            let identity = self.record_identity_of(handle, item.form_id);
            let plugin_name = self.plugin(handle).map(|p| p.plugin_name.clone()).unwrap_or_default();
            let owner = identity.as_ref().map_or("Unknown".to_owned(), |i| i.owner.clone().unwrap_or_else(|| "None".into()));
            let session = identity.as_ref().map_or("Unknown".to_owned(), |i| i.session_id.clone().unwrap_or_else(|| "None".into()));
            ui.set_tooltip(format!(
                "Containing plugin: {plugin_name}\n{sig_label} ({})\n{editor_id}\nFile FormID: {:08X}\nOwner: {owner}\nSession FormID: {session}\n{}",
                item.signature,
                item.form_id,
                role_label(role)
            ));
        }
        if clicked {
            self.p.show_overview = false;
            self.select_record(handle, item.clone());
        }
        self.draw_record_context_menu(ui, handle, item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FixtureSession;

    fn wait_groups(app: &mut EspEditorApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !app.p.group_jobs.is_empty() || !app.p.filter_jobs.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll();
        }
    }

    #[test]
    fn group_fetch_filter_and_sort() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let patch = fx.handle(&app, "E1Patch.esp");
        let key: GroupKey = (patch, "MISC".into());
        app.fetch_group(&key);
        wait_groups(&mut app);
        assert_eq!(app.filter_group_records(&key).unwrap().len(), 4);
        app.p.search_field = "FormID".into();
        app.p.filter_text = "0x0803".into();
        let hits = app.filter_group_records(&key).unwrap();
        assert_eq!(hits.iter().map(|r| r.form_id).collect::<Vec<_>>(), [0x0100_0803]);
        app.p.filter_text.clear();
        app.p.sort_descending = true;
        let all = app.filter_group_records(&key).unwrap();
        assert!(all.windows(2).all(|w| w[0].form_id >= w[1].form_id));
    }

    #[test]
    fn name_search_runs_on_a_worker_against_full_text() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let third = fx.handle(&app, "E1Third.esp");
        let key: GroupKey = (third, "QUST".into());
        app.fetch_group(&key);
        wait_groups(&mut app);
        app.p.search_field = "Name".into();
        app.p.filter_text = "quest two".into();
        assert!(app.filter_group_records(&key).is_none(), "Name search is never inline");
        wait_groups(&mut app);
        let hits = app.filter_group_records(&key).unwrap();
        assert_eq!(hits.iter().map(|r| r.form_id).collect::<Vec<_>>(), [0x811]);
    }

    #[test]
    fn stale_filter_result_is_dropped() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let key: GroupKey = (fx.handle(&app, "E1Third.esp"), "QUST".into());
        app.fetch_group(&key);
        wait_groups(&mut app);
        app.p.search_field = "Name".into();
        app.p.filter_text = "quest".into();
        assert!(app.filter_group_records(&key).is_none());
        app.p.filter_text = "two".into();
        wait_groups(&mut app);
        assert!(!app.p.filtered.contains_key(&key), "result for the old query was not applied");
    }

    #[test]
    fn roles_slots_and_identity() {
        let fx = FixtureSession::new();
        let mut app = fx.app();
        let (base, patch) = (fx.handle(&app, "E1Base.esm"), fx.handle(&app, "E1Patch.esp"));
        assert_eq!(app.record_role(patch, 0x800), "uncompared");
        assert_eq!(app.record_role(patch, 0x0100_0803), "only");
        let scan = esp_authoring_core::editor::ConflictScanner.scan(&app.session().read().unwrap(), None, None).unwrap();
        app.p.conflict_scan = Some(Arc::new(scan));
        assert_eq!(app.record_role(base, 0x800), "loser");
        assert_eq!(app.record_role(patch, 0x800), "winner");
        assert_eq!(app.record_role(patch, 0x810), "partial");
        let slots = app.session_slots();
        assert_eq!(slots[&base].label, "00");
        let id = app.record_identity_of(patch, 0x0100_0803).unwrap();
        assert_eq!((id.owner.as_deref(), id.session_id.as_deref()), (Some("E1Patch.esp"), Some("01000803")));
        assert!(app.plugin_tooltip(&app.plugin(patch).unwrap().clone()).contains("Position: 2 (one based)"));
        assert_eq!(app.record_label("MISC", Some("fo4")), "Misc. Item");
    }
}
