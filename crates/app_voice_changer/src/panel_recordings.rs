use std::path::PathBuf;
use std::time::SystemTime;

use ui_kit::dear_app::imgui::Ui;

use crate::recordings::{Recording, age_label, list};

pub enum RecordingAction {
    Load(PathBuf),
    Delete(PathBuf),
}

pub struct RecordingsPanel {
    pub dir: PathBuf,
    pub recordings: Vec<Recording>,
}

impl RecordingsPanel {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, recordings: Vec::new() }
    }

    pub fn refresh(&mut self) {
        self.recordings = list(&self.dir);
    }

    pub fn draw(&mut self, ui: &Ui) -> Option<RecordingAction> {
        let mut action = None;
        ui.text("Recent Recordings");
        ui.same_line();
        if ui.small_button("Refresh") {
            self.refresh();
        }
        ui.separator();
        if self.recordings.is_empty() {
            ui.text_disabled("No recordings yet");
            ui.text_disabled("Record or process audio \u{2014}");
            ui.text_disabled("it auto-saves here.");
            return None;
        }
        let now = SystemTime::now();
        for (i, rec) in self.recordings.iter().enumerate() {
            let _id = ui.push_id(i as i32);
            if ui.button("Load") {
                action = Some(RecordingAction::Load(rec.path.clone()));
            }
            ui.same_line();
            if ui.small_button("X") {
                action = Some(RecordingAction::Delete(rec.path.clone()));
            }
            ui.same_line();
            ui.text_wrapped(&rec.name);
            ui.text_disabled(format!("({:.0}KB, {})", rec.size_kb, age_label(rec.mtime, now)));
        }
        action
    }
}
