use std::path::Path;

use ui_kit::widgets::{icon_button, toolbar_separator};
use mk_core::settings::ToolkitSettings;
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{InitCx, Workspace};
use ui_kit::dear_app::imgui::{FontId, Key as ImKey, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::image_inspector::TextureRegistry;

use crate::archive_model::{ArchiveDocument, FileFilter, is_audio_member, is_texture_member, normalize_archive_path, thousands};
use crate::panel_archives::ArchivesAction;
use crate::panel_files::StatusLine;
use crate::panel_preview::{AudioAction, AudioPreview, TexturePreview};
use crate::preview_jobs::{Key, PreviewJobs};
use crate::{panel_archives, panel_files, panel_preview};

const ARCHIVES_LABEL: &str = "Archives##bsa_viewer";
const FILES_LABEL: &str = "Files##bsa_viewer";
const PREVIEW_LABEL: &str = "Preview##bsa_viewer";

const USER_GUIDE: &str = "
Open a BSA or BA2 archive, browse its files, and filter the contents list.
Preview audio or textures, then extract selected files or full archives as needed.
";

// Font Awesome 6 glyphs, merged into the body font.
const ICON_OPEN: &str = "\u{f07c}";
const ICON_FIND: &str = "\u{f002}";
const ICON_NEXT: &str = "\u{f15d}";
const ICON_PLAY: &str = "\u{f04b}";
const ICON_PAUSE: &str = "\u{f04c}";
const ICON_STOP: &str = "\u{f04d}";
const ICON_EXTRACT_FILE: &str = "\u{f56e}";
const ICON_EXTRACT_ARCHIVE: &str = "\u{f187}";
const ICON_CLOSE: &str = "\u{f00d}";
const ICON_CLOSE_ALL: &str = "\u{f51a}";

#[derive(Default)]
pub struct BsaViewerWorkspace {
    pub archives: Vec<ArchiveDocument>,
    pub selected: Option<usize>,
    pub filter: FileFilter,
    pub jobs: PreviewJobs,
    texture: TexturePreview,
    audio: AudioPreview,
    initialized: bool,
    pending_open: Option<String>,
    /// `(archive path, member)` last handed to the texture sync.
    synced_selection: (String, String),
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let _ = settings;
    Box::new(BsaViewerWorkspace::default())
}

impl BsaViewerWorkspace {
    fn archive(&self) -> Option<&ArchiveDocument> {
        self.selected.and_then(|i| self.archives.get(i))
    }

    fn selected_key(&self, wanted: fn(&str) -> bool) -> Option<Key> {
        let archive = self.archive()?;
        (!self.filter.selected.is_empty() && wanted(&self.filter.selected)).then(|| (archive.path.clone(), self.filter.selected.clone()))
    }

    fn select_archive(&mut self, idx: Option<usize>) {
        self.selected = idx;
        self.filter.selected.clear();
        self.filter.mark_dirty();
    }

    fn sync_selection(&mut self) {
        let current = (self.archive().map(|a| a.path.clone()).unwrap_or_default(), self.filter.selected.clone());
        if current != self.synced_selection {
            self.synced_selection = current;
            self.jobs.sync_texture(self.selected_key(is_texture_member));
        }
    }

    pub fn load_archive(&mut self, path: &str) {
        let normalized = normalize_archive_path(path);
        if let Some(idx) = self.archives.iter().position(|a| a.path == normalized) {
            self.select_archive(Some(idx));
            self.jobs.status_msg = format!("{} is already open.", self.archives[idx].archive_name);
            return;
        }
        self.jobs.open_archive(&normalized);
    }

    fn open_archive_dialog(&mut self) {
        if let Some(path) = pick_file("Open BSA/BA2 Archive", &[("Bethesda Archives", "*.bsa *.ba2"), ("All files", "*.*")], "") {
            self.load_archive(&path.to_string_lossy());
        }
    }

    fn extract_selected_file(&mut self) {
        let Some(archive) = self.archive().map(|a| a.path.clone()).filter(|_| !self.filter.selected.is_empty()) else { return };
        if let Some(dir) = pick_folder("Extract selected file to", "") {
            let member = self.filter.selected.clone();
            self.jobs.extract_file(&archive, &member, &dir);
        }
    }

    fn extract_selected_archive(&mut self) {
        let Some(archive) = self.archive().cloned() else { return };
        if let Some(dir) = pick_folder("Extract archive to", "") {
            self.jobs.extract_archive(&archive, &dir);
        }
    }

    fn toggle_selected_audio(&mut self) {
        if let Some(key) = self.selected_key(is_audio_member) {
            self.audio.toggle(&mut self.jobs, key);
        }
    }

    pub fn close_selected_archive(&mut self) {
        let Some(idx) = self.selected.filter(|&i| i < self.archives.len()) else { return };
        let removed = self.archives.remove(idx);
        if self.jobs.drop_archive(&removed.path) {
            self.audio.player.clear();
        }
        self.select_archive((!self.archives.is_empty()).then(|| idx.min(self.archives.len() - 1)));
        self.jobs.status_msg = format!("Closed {}.", removed.archive_name);
        self.jobs.result_msg.clear();
        self.jobs.error_msg.clear();
    }

    pub fn close_all_archives(&mut self) {
        let count = self.archives.len();
        self.archives.clear();
        self.select_archive(None);
        self.filter.search_text.clear();
        self.jobs.clear_all();
        self.audio.player.clear();
        self.jobs.status_msg = if count > 0 { format!("Closed {count} archive(s).") } else { "No archives were open.".into() };
        self.jobs.result_msg.clear();
        self.jobs.error_msg.clear();
    }

    pub fn poll(&mut self) {
        let texture_key = self.selected_key(is_texture_member);
        let polled = self.jobs.poll(&self.archives, texture_key.as_ref());
        if let Some(doc) = polled.opened {
            self.archives.push(doc);
            self.select_archive(Some(self.archives.len() - 1));
        }
        if let Some((key, path, autoplay)) = polled.audio_ready {
            self.audio.load(&mut self.jobs, key, &path, autoplay);
        }
        self.sync_selection();
    }

    /// Ctrl+O is handled because the menu shows it.
    fn handle_shortcuts(&mut self, ui: &Ui) {
        let io = ui.io();
        if io.want_text_input() {
            return;
        }
        if io.key_ctrl() && ui.is_key_pressed(ImKey::O) {
            self.open_archive_dialog();
        } else if io.key_ctrl() && ui.is_key_pressed(ImKey::F) {
            self.filter.focus_requested = true;
        } else if ui.is_key_pressed(ImKey::F3) {
            let delta = if io.key_shift() { -1 } else { 1 };
            let archive = self.selected.and_then(|i| self.archives.get(i));
            self.filter.advance(archive, delta);
        } else if ui.is_key_pressed(ImKey::Escape) {
            self.filter.clear_search();
        }
    }

}

impl Workspace for BsaViewerWorkspace {
    fn id(&self) -> &str {
        "bsa_viewer"
    }
    fn name(&self) -> &str {
        "BSA Viewer"
    }
    fn icon(&self) -> &str {
        "BSA"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        vec![
            DockWindow { label: ARCHIVES_LABEL.into(), slot: DockSlot::Left, visible_by_default: true },
            DockWindow { label: FILES_LABEL.into(), slot: DockSlot::Main, visible_by_default: true },
            DockWindow { label: PREVIEW_LABEL.into(), slot: DockSlot::Right, visible_by_default: true },
        ]
    }
    fn initialize(&mut self, _cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        self.initialized = true;
        Ok(())
    }
    fn on_activate(&mut self) {
        if let Some(path) = self.pending_open.take() {
            self.load_archive(&path);
        }
    }
    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        let path = normalize_archive_path(&path.to_string_lossy());
        if self.initialized {
            self.load_archive(&path);
        } else {
            self.pending_open = Some(path);
        }
        Ok(true)
    }
    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        self.poll();
        self.handle_shortcuts(ui);
        self.sync_selection();
        Ok(())
    }
    fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        self.texture.sync(textures, &self.jobs);
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            ARCHIVES_LABEL => {
                let busy = self.jobs.is_busy().then_some(self.jobs.job_label.as_str());
                match panel_archives::draw(ui, &self.archives, self.selected, busy) {
                    Some(ArchivesAction::OpenDialog) => self.open_archive_dialog(),
                    Some(ArchivesAction::Select(idx)) => self.select_archive(Some(idx)),
                    None => {}
                }
            }
            FILES_LABEL => {
                let archive = self.selected.and_then(|i| self.archives.get(i));
                let jobs = &self.jobs;
                let status = StatusLine {
                    busy: jobs.is_busy().then_some(jobs.job_label.as_str()),
                    error: &jobs.error_msg,
                    result: &jobs.result_msg,
                    status: &jobs.status_msg,
                };
                let member = self.filter.selected.clone();
                let audio = &mut self.audio;
                let mut audio_action = None;
                let toggle = panel_files::draw(ui, archive, &mut self.filter, status, |ui| {
                    audio_action = panel_preview::draw_audio_section(ui, archive, &member, jobs, audio);
                });
                match audio_action {
                    _ if toggle => self.toggle_selected_audio(),
                    Some(AudioAction::Toggle) => self.toggle_selected_audio(),
                    Some(AudioAction::Stop) => self.audio.stop(),
                    None => {}
                }
            }
            PREVIEW_LABEL => panel_preview::draw(ui, self.archive(), &self.filter.selected, &self.jobs, &self.texture),
            _ => {}
        }
        Ok(())
    }
    fn draw_menu(&mut self, ui: &Ui) {
        let has_archive = self.archive().is_some();
        let has_file = has_archive && !self.filter.selected.is_empty();
        if let Some(_menu) = ui.begin_menu("File") {
            if ui.menu_item_enabled_selected("Open Archive...", Some("Ctrl+O"), false, true) {
                self.open_archive_dialog();
            }
            ui.separator();
            if ui.menu_item_enabled_selected("Extract Selected File", None::<&str>, false, has_file) {
                self.extract_selected_file();
            }
            if ui.menu_item_enabled_selected("Extract Archive...", None::<&str>, false, has_archive) {
                self.extract_selected_archive();
            }
            ui.separator();
            if ui.menu_item_enabled_selected("Close Archive", None::<&str>, false, has_archive) {
                self.close_selected_archive();
            }
            if ui.menu_item_enabled_selected("Close All Archives", None::<&str>, false, has_archive) {
                self.close_all_archives();
            }
        }
        if let Some(_menu) = ui.begin_menu("Edit") {
            let has_query = self.filter.search_active();
            if ui.menu_item_enabled_selected("Find", Some("Ctrl+F"), false, true) {
                self.filter.focus_requested = true;
            }
            let archive = self.selected.and_then(|i| self.archives.get(i));
            if ui.menu_item_enabled_selected("Find Next", Some("F3"), false, has_query) {
                self.filter.advance(archive, 1);
            }
            if ui.menu_item_enabled_selected("Find Previous", Some("Shift+F3"), false, has_query) {
                self.filter.advance(archive, -1);
            }
            if ui.menu_item_enabled_selected("Clear Search", Some("Esc"), false, has_query) {
                self.filter.clear_search();
            }
        }
    }
    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        let has_archive = self.archive().is_some();
        let has_file = has_archive && !self.filter.selected.is_empty();
        let audio_key = self.selected_key(is_audio_member);
        let playing_selected = audio_key.is_some() && audio_key == self.jobs.audio_loaded && self.audio.player.is_playing();

        if icon_button(ui, Some(icon_font), ICON_OPEN, "Open archive", true) {
            self.open_archive_dialog();
        }
        toolbar_separator(ui);
        if icon_button(ui, Some(icon_font), ICON_FIND, "Find in archive (Ctrl+F)", has_archive) {
            self.filter.focus_requested = true;
        }
        ui.same_line();
        if icon_button(ui, Some(icon_font), ICON_NEXT, "Next match (F3)", self.filter.search_active()) {
            let archive = self.selected.and_then(|i| self.archives.get(i));
            self.filter.advance(archive, 1);
        }
        toolbar_separator(ui);
        let play_icon = if playing_selected { ICON_PAUSE } else { ICON_PLAY };
        if icon_button(ui, Some(icon_font), play_icon, "Play or pause selected audio", audio_key.is_some()) {
            self.toggle_selected_audio();
        }
        ui.same_line();
        if icon_button(ui, Some(icon_font), ICON_STOP, "Stop audio preview", self.audio.player.has_audio()) {
            self.audio.stop();
        }
        toolbar_separator(ui);
        if icon_button(ui, Some(icon_font), ICON_EXTRACT_FILE, "Extract selected file", has_file) {
            self.extract_selected_file();
        }
        ui.same_line();
        if icon_button(ui, Some(icon_font), ICON_EXTRACT_ARCHIVE, "Extract selected archive", has_archive) {
            self.extract_selected_archive();
        }
        toolbar_separator(ui);
        if icon_button(ui, Some(icon_font), ICON_CLOSE, "Close selected archive", has_archive) {
            self.close_selected_archive();
        }
        ui.same_line();
        if icon_button(ui, Some(icon_font), ICON_CLOSE_ALL, "Close all archives", !self.archives.is_empty()) {
            self.close_all_archives();
        }
        toolbar_separator(ui);
        match self.archive() {
            None => ui.text_disabled("No archive loaded"),
            Some(a) => ui.text(format!("{}  {} files  {} ({})", a.archive_name, thousands(a.file_count), a.format, a.backend)),
        }
        true
    }
    fn cleanup(&mut self) {
        self.audio.stop();
        self.jobs.clear_all();
        self.jobs.remove_temp_roots();
    }
    fn user_guide(&self) -> Option<UserGuide> {
        UserGuide::from_body(self.name(), self.id(), USER_GUIDE)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use bsarchive_native::pack::{PackEntrySpec, pack_archive_entries};

    use super::*;

    fn packed(dir: &Path, name: &str) -> String {
        let src = dir.join("a.nif");
        std::fs::write(&src, b"nif").unwrap();
        let out = dir.join(name);
        let entry = PackEntrySpec { source_path: src, archive_path: "Meshes/A.nif".into(), source_size: None };
        pack_archive_entries(&[entry], &out, "fo4", false, 0, false, None, Some(1)).unwrap();
        out.to_string_lossy().into_owned()
    }

    fn settle(ws: &mut BsaViewerWorkspace) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while ws.jobs.is_busy() {
            ws.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn open_reopen_close_and_close_all_messages() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (packed(dir.path(), "One.ba2"), packed(dir.path(), "Two.ba2"));
        let mut ws = BsaViewerWorkspace::default();
        assert_eq!(ws.user_guide().unwrap().window_id, "user_guide_bsa_viewer");

        ws.open_file(Path::new(&a)).unwrap();
        assert!(!ws.jobs.is_busy(), "not initialized: the open waits for activation");
        ws.initialized = true;
        ws.on_activate();
        settle(&mut ws);
        ws.load_archive(&b);
        settle(&mut ws);
        assert_eq!(ws.archives.len(), 2);
        assert_eq!((ws.selected, ws.jobs.status_msg.as_str()), (Some(1), "Opened Two.ba2."));

        ws.load_archive(&a);
        assert_eq!((ws.selected, ws.jobs.status_msg.as_str()), (Some(0), "One.ba2 is already open."));

        ws.close_selected_archive();
        assert_eq!((ws.selected, ws.jobs.status_msg.as_str()), (Some(0), "Closed One.ba2."));
        assert_eq!(ws.archives[0].archive_name, "Two.ba2");
        ws.close_all_archives();
        assert_eq!((ws.selected, ws.jobs.status_msg.as_str()), (None, "Closed 1 archive(s)."));
        ws.close_all_archives();
        assert_eq!(ws.jobs.status_msg, "No archives were open.");
        ws.close_selected_archive();
    }
}
