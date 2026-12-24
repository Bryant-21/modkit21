use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use dear_implot::PlotContext;
use mk_core::paths::AppPaths;
use mk_core::settings::ToolkitSettings;
use serde_json::{Map, Value, json};
use toolkit_shell::addons::Addons;
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{InitCx, Workspace};
use ui_kit::dear_app::imgui::Ui;

use crate::app::VoiceChangerApp;
use crate::audio_io::{AudioBackend, CpalBackend};
use crate::panel_bulk::BulkPanel;
use crate::panel_filters::FilterBuilderPanel;
use crate::panel_presets::PresetPanel;
use crate::panel_recordings::{RecordingAction, RecordingsPanel};
use crate::presets::PresetManager;
use crate::recorder::Recorder;
use crate::vst3_host::{PluginInfo, scan_vst3_directory};

pub const RECORDER_LABEL: &str = "Recorder##voice_changer";
pub const BULK_LABEL: &str = "Bulk##voice_changer";
pub const FILTERS_LABEL: &str = "Filter Builder##voice_changer";
pub const PRESETS_LABEL: &str = "Presets##voice_changer";
pub const RECORDINGS_LABEL: &str = "Recordings##voice_changer";
pub const LABELS: [&str; 5] = [RECORDER_LABEL, BULK_LABEL, FILTERS_LABEL, PRESETS_LABEL, RECORDINGS_LABEL];

const VST3_SYSTEM_DIR: &str = r"C:\Program Files\Common Files\VST3";

const GUIDE: &str = "
Manage voice changer presets, devices, recording sources, and output folders.
Use the panels to tune filters, volume, and batch settings before export.
";

pub fn workspace(_settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let root = AppPaths::discover().app_root().to_path_buf();
    Box::new(VoiceChangerWorkspace::new(Box::new(CpalBackend::new()), &root))
}

pub struct VoiceChangerWorkspace {
    pub app: VoiceChangerApp,
    backend: Box<dyn AudioBackend>,
    pub recorder: Recorder,
    pub bulk: BulkPanel,
    pub filters: FilterBuilderPanel,
    pub presets: PresetPanel,
    pub recordings: RecordingsPanel,
    plot: Option<PlotContext>,
    vst3_dirs: Vec<PathBuf>,
    scan: Option<Receiver<Vec<PluginInfo>>>,
}

impl VoiceChangerWorkspace {
    /// User presets, recordings and the local VST3 folder live under `app_root`.
    pub fn new(backend: Box<dyn AudioBackend>, app_root: &Path) -> Self {
        let app = VoiceChangerApp::new(PresetManager::new(app_root.join("configs").join("voice_changer_presets")));
        let recordings_dir = app_root.join("output");
        let recorder = Recorder::new(recordings_dir.clone());
        Self {
            app,
            backend,
            recorder,
            bulk: BulkPanel::default(),
            filters: FilterBuilderPanel::default(),
            presets: PresetPanel::default(),
            recordings: RecordingsPanel::new(recordings_dir),
            plot: None,
            vst3_dirs: vec![PathBuf::from(VST3_SYSTEM_DIR), app_root.join("configs").join("voice_changer_vst3")],
            scan: None,
        }
    }

    /// Scan directories (the system VST3 folder and `configs/voice_changer_vst3` by default).
    pub fn set_vst3_dirs(&mut self, dirs: Vec<PathBuf>) {
        self.vst3_dirs = dirs;
    }

    pub fn start_scan(&mut self) {
        let dirs = self.vst3_dirs.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let plugins: Vec<PluginInfo> = dirs.iter().flat_map(|d| scan_vst3_directory(d)).collect();
            log::info!(target: "toolkit.voice_changer", "Voice Changer setup complete: {} VST3 plugins", plugins.len());
            let _ = tx.send(plugins);
        });
        self.scan = Some(rx);
    }

    pub fn poll_scan(&mut self) -> bool {
        let Some(plugins) = self.scan.as_ref().and_then(|rx| rx.try_recv().ok()) else { return false };
        self.app.vst3_plugins = plugins;
        self.scan = None;
        true
    }

    fn after_frame_bookkeeping(&mut self) {
        if std::mem::take(&mut self.recorder.recordings_changed) {
            self.recordings.refresh();
        }
    }
}

impl Workspace for VoiceChangerWorkspace {
    fn id(&self) -> &str {
        "voice_changer"
    }

    fn name(&self) -> &str {
        "Recorder"
    }

    fn icon(&self) -> &str {
        "VCH"
    }

    fn dock_windows(&self) -> Vec<DockWindow> {
        [(RECORDER_LABEL, DockSlot::Main), (BULK_LABEL, DockSlot::Main), (FILTERS_LABEL, DockSlot::Bottom), (PRESETS_LABEL, DockSlot::Left), (RECORDINGS_LABEL, DockSlot::Right)]
            .into_iter()
            .map(|(label, slot)| DockWindow { label: label.into(), slot, visible_by_default: true })
            .collect()
    }

    fn required_addons(&self) -> Addons {
        Addons::IMPLOT
    }

    fn attach_plot_context(&mut self, plot: PlotContext) {
        self.plot = Some(plot);
    }

    fn initialize(&mut self, _cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        self.recorder.refresh_devices(self.backend.as_ref());
        self.recordings.refresh();
        self.presets.refresh(&self.app);
        self.start_scan();
        log::info!(target: "toolkit.voice_changer", "Voice Changer workspace initialized");
        Ok(())
    }

    fn draw(&mut self, _ui: &Ui) -> anyhow::Result<()> {
        self.poll_scan();
        self.filters.poll_editors(&mut self.app);
        Ok(())
    }

    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        let plot = self.plot.as_ref();
        match label {
            RECORDER_LABEL => crate::panel_recorder::draw(ui, plot, &mut self.recorder, &mut self.app, self.backend.as_ref()),
            BULK_LABEL => self.bulk.draw(ui, &mut self.app),
            FILTERS_LABEL => {
                if std::mem::take(&mut self.app.focus_filter_builder) {
                    ui.set_window_focus(Some(&format!("###{FILTERS_LABEL}"))); // the shell registers windows by WindowKey, so the ID is the ### form
                }
                self.filters.draw(ui, plot, &mut self.app);
            }
            PRESETS_LABEL => self.presets.draw(ui, &mut self.app),
            RECORDINGS_LABEL => match self.recordings.draw(ui) {
                Some(RecordingAction::Load(path)) => {
                    self.recorder.load_audio(&mut self.app, &path);
                    self.app.log(format!("Loaded recording: {}", path.file_name().unwrap_or_default().to_string_lossy()));
                }
                Some(RecordingAction::Delete(path)) => {
                    match std::fs::remove_file(&path) {
                        Ok(()) => self.app.log(format!("Deleted recording: {}", path.file_name().unwrap_or_default().to_string_lossy())),
                        Err(e) => log::error!(target: "toolkit.voice_changer.recordings", "Delete failed: {e}"),
                    }
                    self.recordings.refresh();
                }
                None => {}
            },
            _ => {}
        }
        self.after_frame_bookkeeping();
        Ok(())
    }

    fn user_guide(&self) -> Option<UserGuide> {
        UserGuide::from_body(self.name(), self.id(), GUIDE)
    }

    fn on_activate(&mut self) {
        log::info!(target: "toolkit.voice_changer", "Voice Changer workspace activated");
    }

    fn on_deactivate(&mut self) {
        log::info!(target: "toolkit.voice_changer", "Voice Changer workspace deactivated");
    }

    fn cleanup(&mut self) {
        self.filters.cleanup();
    }

    fn settings_defaults(&self) -> Map<String, Value> {
        json!({
            "active_preset": "",
            "active_presets": [],
            "input_device": 0,
            "output_device": 0,
            "volume": 1.0,
            "last_input_folder": "",
            "last_output_folder": "",
            "filter_builder_expanded": {},
        })
        .as_object()
        .cloned()
        .unwrap_or_default()
    }

    fn apply_settings(&mut self, s: &Map<String, Value>) {
        let str_of = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let presets: Vec<String> = s.get("active_presets").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        self.presets.restore(&mut self.app, &str_of("active_preset"), &presets);
        let index = |k: &str| s.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
        self.recorder.in_device = index("input_device");
        self.recorder.out_device = index("output_device");
        self.recorder.volume = s.get("volume").and_then(Value::as_f64).unwrap_or(1.0) as f32;
        self.recorder.end_trim_ms = s.get("end_trim_ms").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        self.bulk.restore(&mut self.app, &str_of("last_input_folder"), &str_of("last_output_folder"));
        self.filters.restore(&s.get("filter_builder_expanded").and_then(Value::as_object).cloned().unwrap_or_default());
    }

    fn collect_settings(&self) -> Map<String, Value> {
        let mut out = self.settings_defaults();
        out.insert("active_presets".into(), json!(self.app.active_preset_slugs));
        out.insert("input_device".into(), json!(self.recorder.in_device));
        out.insert("output_device".into(), json!(self.recorder.out_device));
        out.insert("volume".into(), json!(f64::from(self.recorder.volume)));
        out.insert("end_trim_ms".into(), json!(f64::from(self.recorder.end_trim_ms)));
        out.insert("last_input_folder".into(), json!(self.bulk.input_folder));
        out.insert("last_output_folder".into(), json!(self.bulk.output_folder));
        out.insert("filter_builder_expanded".into(), Value::Object(self.filters.expanded.clone()));
        out
    }
}
