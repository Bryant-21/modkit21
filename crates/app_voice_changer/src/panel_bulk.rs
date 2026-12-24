use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use ui_kit::dear_app::imgui::{ChildFlags, TableColumnFlags, TableFlags, Ui};
use ui_kit::widgets::scaled;

use crate::app::VoiceChangerApp;
use crate::bulk::{BulkFile, Progress, run_batch, scan_folder};

#[derive(Default)]
pub struct BulkPanel {
    pub input_folder: String,
    pub output_folder: String,
    pub files: Vec<BulkFile>,
    pub progress: Arc<Mutex<Progress>>,
    log_rx: Option<Receiver<String>>,
}

impl BulkPanel {
    pub fn scan(&mut self, app: &mut VoiceChangerApp) {
        self.files = scan_folder(Path::new(&self.input_folder));
        if Path::new(&self.input_folder).is_dir() {
            app.log(format!("Found {} audio files in {}", self.files.len(), self.input_folder));
        }
    }

    pub fn processing(&self) -> bool {
        self.progress.lock().unwrap_or_else(|e| e.into_inner()).processing
    }

    pub fn start(&mut self, app: &VoiceChangerApp) {
        let files: Vec<PathBuf> = self.files.iter().filter(|f| f.checked).map(|f| f.path.clone()).collect();
        if files.is_empty() || self.output_folder.is_empty() {
            return;
        }
        self.progress.lock().unwrap_or_else(|e| e.into_inner()).processing = true;
        let (tx, rx) = channel();
        self.log_rx = Some(rx);
        let (out, chain, progress) = (PathBuf::from(&self.output_folder), app.active_chain.clone(), self.progress.clone());
        std::thread::spawn(move || run_batch(files, out, chain, progress, tx));
    }

    pub fn drain_log(&mut self, app: &mut VoiceChangerApp) {
        if let Some(rx) = &self.log_rx {
            for line in rx.try_iter() {
                app.log(line);
            }
        }
    }

    pub fn restore(&mut self, app: &mut VoiceChangerApp, input: &str, output: &str) {
        self.input_folder = input.to_owned();
        self.output_folder = output.to_owned();
        if !input.is_empty() && Path::new(input).is_dir() {
            self.scan(app);
        }
    }

    pub fn draw(&mut self, ui: &Ui, app: &mut VoiceChangerApp) {
        self.drain_log(app);
        let browse_w = scaled(ui, 80.0);
        ui.text("Input Folder:");
        ui.set_next_item_width(-browse_w);
        ui.input_text("##input_dir", &mut self.input_folder).build();
        ui.same_line();
        if ui.button("Browse##in")
            && let Some(folder) = ui_kit::dialogs::pick_folder("Select Input Folder", &self.input_folder)
        {
            self.input_folder = folder.to_string_lossy().into_owned();
            if self.output_folder.is_empty() {
                self.output_folder = folder.join("processed").to_string_lossy().into_owned();
            }
            self.scan(app);
        }
        ui.text("Output Folder:");
        ui.set_next_item_width(-browse_w);
        ui.input_text("##output_dir", &mut self.output_folder).build();
        ui.same_line();
        if ui.button("Browse##out")
            && let Some(folder) = ui_kit::dialogs::pick_folder("Select Output Folder", &self.output_folder)
        {
            self.output_folder = folder.to_string_lossy().into_owned();
        }
        ui.separator();

        let list_height = (ui.content_region_avail()[1] - scaled(ui, 80.0)).max(scaled(ui, 60.0));
        ui.child_window("##file_list").size([0.0, list_height]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let Some(_t) = ui.begin_table_with_flags("##files", 4, TableFlags::ROW_BG | TableFlags::BORDERS_INNER_H) else { return };
            ui.table_setup_column_fixed_width("", TableColumnFlags::NONE, scaled(ui, 30.0));
            ui.table_setup_column_stretch_weight("File", TableColumnFlags::NONE, 1.0);
            ui.table_setup_column_fixed_width("Format", TableColumnFlags::NONE, scaled(ui, 50.0));
            ui.table_setup_column_fixed_width("Duration", TableColumnFlags::NONE, scaled(ui, 60.0));
            ui.table_headers_row();
            for (i, f) in self.files.iter_mut().enumerate() {
                ui.table_next_row();
                ui.table_next_column();
                ui.checkbox(format!("##chk_{i}"), &mut f.checked);
                ui.table_next_column();
                ui.text(&f.name);
                ui.table_next_column();
                ui.text(&f.ext);
                ui.table_next_column();
                if f.duration > 0.0 {
                    ui.text(format!("{:.1}s", f.duration));
                } else {
                    ui.text_disabled("\u{2014}");
                }
            }
        });

        if ui.button("Select All") {
            self.files.iter_mut().for_each(|f| f.checked = true);
        }
        ui.same_line();
        if ui.button("Deselect All") {
            self.files.iter_mut().for_each(|f| f.checked = false);
        }
        ui.same_line();
        if app.active_preset_names.is_empty() {
            ui.text("Presets: (none)");
        } else {
            ui.text(format!("Presets: {}", app.active_preset_names.join(" + ")));
        }
        ui.same_line();
        let checked = self.files.iter().filter(|f| f.checked).count();
        let processing = self.processing();
        {
            let _d = ui.begin_disabled_with_cond(processing);
            if ui.button(format!("Process Selected ({checked})")) {
                self.start(app);
            }
        }
        let p = self.progress.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if p.processing && p.total > 0 {
            ui.progress_bar(p.done as f32 / p.total as f32).size([-1.0, 0.0]).overlay_text(format!("{}/{}  {}", p.done, p.total, p.file)).build();
        }
    }
}
