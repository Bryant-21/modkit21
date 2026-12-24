use dear_implot::PlotContext;
use ui_kit::dear_app::imgui::{NumericFormat, Ui};
use ui_kit::widgets::{scaled, semantic_color};

use crate::app::VoiceChangerApp;
use crate::audio_io::AudioBackend;
use crate::recorder::{Recorder, Which};

const WAV_FILTERS: &[(&str, &str)] = &[("WAV files", "*.wav"), ("All files", "*.*")];

pub fn draw(ui: &Ui, plot: Option<&PlotContext>, rec: &mut Recorder, app: &mut VoiceChangerApp, backend: &dyn AudioBackend) {
    if rec.is_recording() {
        if ui.button("Stop Recording") {
            rec.stop_recording(app);
        }
        ui.same_line();
        ui.text_colored(semantic_color(ui, "error"), format!("REC {:.1}s", rec.recording_seconds()));
    } else if ui.button("Record") {
        rec.start_recording(app, backend);
    }
    ui.same_line();
    if ui.button("Load File")
        && let Some(path) = ui_kit::dialogs::pick_file("Load Audio File", WAV_FILTERS, "")
    {
        rec.load_audio(app, &path);
    }
    ui.same_line();
    ui.set_next_item_width(scaled(ui, 120.0));
    ui.slider_config("End trim##vc", 0.0, 500.0).display_format(NumericFormat::<f32>::new("%.0f ms").expect("format")).build(&mut rec.end_trim_ms);
    if ui.is_item_hovered() {
        ui.tooltip_text("Trim milliseconds from end of recording to remove click artifacts");
    }
    ui.same_line();
    ui.set_next_item_width(scaled(ui, 350.0));
    if !rec.input_devices.is_empty() {
        ui.combo_simple_string("Input##vc_in", &mut rec.in_device, &rec.input_devices);
    }
    ui.separator();

    for (which, title) in [(Which::Orig, "Original"), (Which::Proc, "Processed")] {
        rec.update_position(which);
        ui.text(title);
        transport(ui, rec, app, backend, which);
        let t = rec.track(which);
        let id = if which == Which::Orig { "orig" } else { "proc" };
        if let Some(pos) = crate::widgets::waveform(ui, plot, id, &t.wave, t.pos, t.duration) {
            rec.seek(which, pos, backend, app.sample_rate);
        }
        if which == Which::Orig {
            ui.spacing();
            ui.separator();
            ui.spacing();
        }
    }
    ui.separator();

    rec.poll_worker(app, backend);
    ui.same_line();
    {
        let _d = ui.begin_disabled_with_cond(rec.proc.data.is_none());
        if ui.button("Save Processed WAV")
            && let Some(path) = ui_kit::dialogs::pick_save_file("Save Processed Audio", &[("WAV files", "*.wav")], ".wav", "", "")
        {
            rec.save_processed(app, &path);
        }
    }
    ui.same_line();
    ui.set_next_item_width(scaled(ui, 100.0));
    ui.slider("Volume##vc", 0.0, 1.0, &mut rec.volume);
    ui.same_line();
    ui.set_next_item_width(scaled(ui, 350.0));
    if !rec.output_devices.is_empty() {
        ui.combo_simple_string("Output##vc_out", &mut rec.out_device, &rec.output_devices);
    }
}

fn transport(ui: &Ui, rec: &mut Recorder, app: &mut VoiceChangerApp, backend: &dyn AudioBackend, which: Which) {
    let processing = rec.is_processing();
    let disabled = rec.orig.data.is_none() || (which == Which::Proc && processing);
    let _d = ui.begin_disabled_with_cond(disabled);
    let key = if which == Which::Orig { "orig" } else { "proc" };
    let (playing, pos, duration) = {
        let t = rec.track(which);
        (t.playing, t.pos, t.duration)
    };
    if playing {
        if ui.button(format!("Pause##{key}")) {
            rec.pause(which);
        }
    } else {
        let label = if which == Which::Proc && processing { "Applying...##proc".to_owned() } else { format!("Play##{key}") };
        if ui.button(label) {
            if which == Which::Orig {
                rec.play(which, Some(pos), backend, app.sample_rate);
            } else {
                rec.start_apply(app);
            }
        }
    }
    ui.same_line();
    if ui.button(format!("Stop##{key}")) {
        rec.stop(which);
    }
    ui.same_line();
    ui.text(format!("{:.1}s / {duration:.1}s", pos * duration));
}
