use std::collections::HashMap;
use std::path::PathBuf;

use mod_manager::download_files::{self, Status};
use mod_manager::nexus_links::{browse, file_page, shell_open};
use ui_kit::dear_app::imgui::{
    MouseButton, SortDirection, TableColumnFlags, TableFlags, TableRowFlags, TableOptions, TableSizingPolicy, Ui,
};
use ui_kit::widgets::{dense_cells, scaled};

use crate::ctx::Ctx;
use crate::nav::NavRequest;
use crate::panes_other::PaneRequest;
use crate::testing::record;
use crate::toolbar::{button, menu_item};

const COLUMNS: [&str; 5] = ["Name", "Size", "Status", "File time", "Nexus"];

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    title: String,
    size: u64,
    status: Status,
    modified: u64,
    game: String,
    mod_id: i64,
    file_id: i64,
    version: String,
    hidden: bool,
    /// A download the MO2 import found; the archive stays in MO2, so it is read-only here.
    imported: bool,
}

pub enum Confirm {
    One(PathBuf),
    Installed,
}

#[derive(Default)]
pub struct DownloadsTable {
    pub filter: String,
    pub show_hidden: bool,
    sort: (usize, bool),
    info_cache: HashMap<PathBuf, download_files::ArchiveInfo>,
    confirm: Option<Confirm>,
}

fn modified_secs(meta: Option<&std::fs::Metadata>) -> u64 {
    meta.and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs())
}

fn matches_library_mod(rows: &[mod_manager::library::ModRow], game: &str, mod_id: i64, file_id: i64) -> bool {
    mod_id > 0
        && rows.iter().any(|r| {
            r.nexus_mod_id == mod_id
                && (file_id == 0 || r.nexus_file_id == 0 || r.nexus_file_id == file_id)
                && (game.is_empty() || r.nexus_game.eq_ignore_ascii_case(game))
        })
}

fn imported_entries(cx: &Ctx<'_>, cache: &mut HashMap<PathBuf, download_files::ArchiveInfo>) -> Vec<Entry> {
    let inventory = cx.ctl.state.instance_configuration["download_inventory"].as_array().map_or(&[][..], |a| a.as_slice());
    inventory.iter().map(|d| {
        let source = d["source"].as_str().unwrap_or_default();
        let path = PathBuf::from(source);
        let meta = std::fs::metadata(&path).ok();
        let info = cache.entry(path.clone()).or_insert_with(|| download_files::archive_info(&path)).clone();
        let installed = matches_library_mod(&cx.ctl.state.rows, &info.game, info.mod_id, info.file_id);
        let name = d["name"].as_str().map(str::to_owned).unwrap_or_else(|| source.to_owned());
        Entry {
            title: if info.name.is_empty() { name.clone() } else { info.name },
            name,
            size: meta.as_ref().map_or_else(|| d["bytes"].as_u64().unwrap_or_default(), |m| m.len()),
            status: if installed { Status::Installed } else { Status::Downloaded },
            modified: modified_secs(meta.as_ref()),
            game: info.game,
            mod_id: info.mod_id,
            file_id: info.file_id,
            version: info.version,
            hidden: false,
            imported: true,
            path,
        }
    }).collect()
}

fn status_label(e: &Entry) -> &'static str {
    if e.imported && e.status != Status::Installed { "MO2" } else { e.status.label() }
}

fn entries(cx: &Ctx<'_>, cache: &mut HashMap<PathBuf, download_files::ArchiveInfo>) -> Vec<Entry> {
    let rows = &cx.ctl.state.rows;
    let mut all: Vec<Entry> = cx.ctl.state.nexus.download_records.iter().map(|d| {
        let path = PathBuf::from(&d.path);
        let installed = rows.iter().any(|r| {
            r.nexus_file_id == d.file_id && r.nexus_mod_id == d.mod_id && r.nexus_game.eq_ignore_ascii_case(&d.game)
        });
        let meta = std::fs::metadata(&path).ok();
        let modified = modified_secs(meta.as_ref());
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| d.path.clone());
        Entry {
            title: name.clone(),
            name,
            size: meta.map_or(0, |m| m.len()),
            status: download_files::status(&path, installed),
            modified,
            game: d.game.clone(),
            mod_id: d.mod_id,
            file_id: d.file_id,
            version: d.version.clone(),
            hidden: download_files::is_hidden(&path),
            imported: false,
            path,
        }
    }).collect();
    all.extend(imported_entries(cx, cache));
    all
}

fn nexus_text(e: &Entry) -> String {
    let version = if e.version.is_empty() { String::new() } else { format!(" v{}", e.version) };
    match (e.mod_id, e.file_id) {
        (0, _) => String::new(),
        (m, 0) => format!("{m}{version}"),
        (m, f) => format!("{m} / {f}{version}"),
    }
}

fn visible(table: &DownloadsTable, mut all: Vec<Entry>) -> Vec<Entry> {
    let needle = table.filter.to_lowercase();
    all.retain(|e| (table.show_hidden || !e.hidden) && (needle.is_empty() || (e.name.to_lowercase().contains(&needle) || e.title.to_lowercase().contains(&needle))));
    all.sort_by(|a, b| {
        let order = match table.sort.0 {
            1 => a.size.cmp(&b.size),
            2 => status_label(a).cmp(status_label(b)),
            3 => a.modified.cmp(&b.modified),
            4 => (a.mod_id, a.file_id).cmp(&(b.mod_id, b.file_id)),
            _ => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
        };
        if table.sort.1 { order.reverse() } else { order }
    });
    all
}

/// Pixels from the last item to the window's right content edge.
fn room_after_item(ui: &Ui) -> f32 {
    ui.window_pos()[0] + ui.window_size()[0] - ui.clone_style().window_padding()[0] - ui.item_rect_max()[0]
}

pub(crate) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

/// Clipped, vertically centred cell text with the full text as tooltip.
pub(crate) fn cell(ui: &Ui, text: &str, lift: f32, right: bool) {
    let width = ui.content_region_avail()[0];
    let shown = crate::mod_list::fit(ui, text, width);
    let [x, y] = ui.cursor_pos();
    let offset = if right { (width - ui.calc_text_size(&shown)[0]).max(0.0) } else { 0.0 };
    ui.set_cursor_pos([x + offset, y + lift]);
    ui.text(&*shown);
    if shown.len() != text.len() && ui.is_item_hovered() {
        ui.tooltip_text(text);
    }
}

impl DownloadsTable {
    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, requests: &mut Vec<PaneRequest>) {
        let installable = !cx.ctl.state.profile_id.is_empty() && !cx.ctl.busy() && !cx.ctl.runtime_active();
        let all = entries(cx, &mut self.info_cache);
        ui.set_next_item_width(scaled(ui, 130.0));
        ui.input_text("##downloads_filter", &mut self.filter).hint("Filter downloads").build();
        ui.same_line();
        ui.checkbox("Show hidden", &mut self.show_hidden);
        ui.same_line();
        if button(ui, "Delete installed...", false, all.iter().any(|e| e.status == Status::Installed && !e.imported)) {
            self.confirm = Some(Confirm::Installed);
        }
        if room_after_item(ui) > scaled(ui, 150.0) {
            ui.same_line();
        }
        crate::download_jobs::slots_input(ui, cx);
        if room_after_item(ui) > scaled(ui, 230.0) {
            ui.same_line();
        }
        if button(ui, "Nexus connection and requests", false, true) {
            cx.nav.request = Some(NavRequest::Nexus);
        }
        crate::download_jobs::draw_queue(ui, cx);
        let rows = visible(self, all.clone());
        let _dense = dense_cells(ui);
        let flags = TableFlags::ROW_BG | TableFlags::RESIZABLE | TableFlags::SCROLL_Y | TableFlags::SORTABLE | TableFlags::BORDERS_INNER_V;
        let options = TableOptions::new().flags(flags).sizing_policy(TableSizingPolicy::StretchProp);
        if let Some(_table) = ui.begin_table_with_sizing("downloads_table", 5, options, [0.0, 0.0], 0.0) {
            ui.table_setup_column_stretch_weight("Name", TableColumnFlags::DEFAULT_SORT, 3.5);
            ui.table_setup_column_stretch_weight("Size", TableColumnFlags::PREFER_SORT_DESCENDING, 1.0);
            ui.table_setup_column_stretch_weight("Status", TableColumnFlags::NONE, 1.1);
            ui.table_setup_column_stretch_weight("File time", TableColumnFlags::PREFER_SORT_DESCENDING, 2.0);
            ui.table_setup_column_stretch_weight("Nexus", TableColumnFlags::NONE, 2.4);
            ui.table_setup_scroll_freeze(0, 1);
            ui.table_headers_row();
            if let Some(mut specs) = ui.table_get_sort_specs() {
                if specs.is_dirty()
                    && let Some(spec) = specs.iter().next()
                {
                    self.sort = (spec.column_index.get().min(COLUMNS.len() - 1), spec.sort_direction == SortDirection::Descending);
                }
                specs.clear_dirty(ui);
            }
            let pitch = (cx.shared.row_height as f32).max(ui.frame_height());
            let lift = ((pitch - ui.text_line_height()) / 2.0).max(0.0);
            for entry in &rows {
                let _id = ui.push_id(entry.path.to_string_lossy().as_ref());
                ui.table_next_row_with_flags(TableRowFlags::NONE, pitch);
                ui.table_next_column();
                let mut label = entry.title.clone();
                if entry.hidden {
                    label.push_str(" (hidden)");
                }
                let shown = crate::mod_list::fit(ui, &label, ui.content_region_avail()[0]);
                ui.selectable_config(format!("{shown}##row")).span_all_columns(true).size([0.0, pitch]).build();
                record(ui, "##row");
                if ui.is_item_hovered() {
                    ui.tooltip_text(&entry.name);
                }
                if ui.is_item_hovered() && ui.is_mouse_double_clicked(MouseButton::Left) && installable && entry.status != Status::Missing {
                    requests.push(PaneRequest::InstallDownload { path: entry.path.clone(), imported: entry.imported });
                }
                self.menu(ui, cx, entry, installable, requests);
                ui.table_next_column();
                cell(ui, &human_size(entry.size), lift, true);
                ui.table_next_column();
                cell(ui, status_label(entry), lift, false);
                ui.table_next_column();
                cell(ui, &if entry.modified == 0 { String::new() } else { download_files::format_time(entry.modified) }, lift, false);
                ui.table_next_column();
                cell(ui, &nexus_text(entry), lift, false);
            }
        }
        self.confirmation(ui, cx, &all);
    }

    fn menu(&mut self, ui: &Ui, cx: &mut Ctx<'_>, e: &Entry, installable: bool, requests: &mut Vec<PaneRequest>) {
        let Some(_popup) = ui.begin_popup_context_item_with_label(Some("download_actions")) else { return };
        let present = e.status != Status::Missing;
        let install = installable && present;
        if menu_item(ui, "Install", "Double-click", install) || menu_item(ui, "Reinstall", "", install && e.status == Status::Installed) {
            requests.push(PaneRequest::InstallDownload { path: e.path.clone(), imported: e.imported });
        }
        if e.imported {
            if menu_item(ui, "Reveal in Explorer", "", e.path.exists()) {
                cx.act(|_| Ok(drop(std::process::Command::new("explorer.exe").arg(format!("/select,{}", e.path.display())).spawn()?)));
            }
            return;
        }
        if menu_item(ui, "Visit on Nexus", "", e.mod_id > 0) {
            cx.act(|_| Ok(browse(&file_page(&e.game, e.mod_id as u64, e.file_id as u64)?, &shell_open)?));
        }
        let root = cx.ctl.library.as_ref().map(|l| l.root().to_path_buf());
        if menu_item(ui, "Reveal in Explorer", "", present && root.is_some()) {
            cx.act(|_| Ok(download_files::reveal(root.as_deref().unwrap_or(&e.path), &e.path)?));
        }
        if menu_item(ui, if e.hidden { "Unhide" } else { "Hide" }, "", present && root.is_some()) {
            cx.act(|_| Ok(download_files::set_hidden(root.as_deref().unwrap_or(&e.path), &e.path, !e.hidden)?));
        }
        if menu_item(ui, "Delete...", "", present) {
            self.confirm = Some(Confirm::One(e.path.clone()));
        }
    }

    fn confirmation(&mut self, ui: &Ui, cx: &mut Ctx<'_>, all: &[Entry]) {
        let title = "Delete downloads##mm_downloads_confirm";
        if self.confirm.is_some() {
            ui.open_popup(title);
        }
        let Some(_modal) = ui.begin_modal_popup(title) else { return };
        let targets: Vec<PathBuf> = match &self.confirm {
            Some(Confirm::One(path)) => vec![path.clone()],
            Some(Confirm::Installed) => all.iter().filter(|e| e.status == Status::Installed && !e.imported).map(|e| e.path.clone()).collect(),
            None => vec![],
        };
        ui.text_wrapped(format!("Delete {} archive(s) and their .meta files? Installed mods are not touched.", targets.len()));
        let (mut yes, mut no) = (false, false);
        if button(ui, "Delete##mm_downloads_yes", false, !targets.is_empty()) {
            yes = true;
        }
        ui.same_line();
        if button(ui, "Cancel##mm_downloads_no", false, true) {
            no = true;
        }
        if yes {
            cx.act(|c| {
                let library = c.library.as_ref().ok_or_else(|| anyhow::anyhow!("Open a library first."))?;
                for path in &targets {
                    download_files::delete(library, path)?;
                }
                c.state.nexus.download_records = library.downloads()?;
                Ok(())
            });
        }
        if yes || no {
            self.confirm = None;
            ui.close_current_popup();
        }
    }
}
