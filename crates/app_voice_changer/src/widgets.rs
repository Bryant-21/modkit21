use dear_implot::{AxisFlags, DragToolFlags, DragToolId, PlotContext, PlotCond, StyleVar};
use serde_json::{Map, Value, json};
use ui_kit::dear_app::imgui::Ui;

use crate::effects::filters::Biquad;

const WAVEFORM_HEIGHT: f32 = 80.0;
const EQ_HEIGHT: f32 = 150.0;

/// Shaded waveform with a draggable playhead; returns the new 0..1 position when dragged.
pub fn waveform(ui: &Ui, plot: Option<&PlotContext>, id: &str, wave: &[f32], pos: f64, duration: f64) -> Option<f64> {
    let height = ui_kit::widgets::scaled(ui, WAVEFORM_HEIGHT);
    let (Some(plot), false) = (plot, wave.is_empty()) else {
        ui.dummy([0.0, height]);
        return None;
    };
    let plot_ui = plot.get_plot_ui(ui);
    let _pad = plot_ui.push_style_var_vec2(StyleVar::PlotPadding, [0.0, 0.0]);
    let _token = plot_ui.begin_plot_with_size(&format!("##waveform_{id}"), [-1.0, height])?;
    plot_ui.setup_axes(None, None, AxisFlags::NO_DECORATIONS, AxisFlags::NO_DECORATIONS);
    plot_ui.setup_axes_limits(0.0, wave.len() as f64, -1.0, 1.0, PlotCond::Always);
    let xs: Vec<f64> = (0..wave.len()).map(|i| i as f64).collect();
    let ys: Vec<f64> = wave.iter().map(|&s| f64::from(s)).collect();
    let _ = plot_ui.shaded_plot(&format!("##wave_{id}"), &xs, &ys);
    if duration <= 0.0 {
        return None;
    }
    let mut x = pos * wave.len() as f64;
    let drag = plot_ui.drag_line_x(DragToolId::new(0), &mut x, [1.0, 0.9, 0.2, 1.0], ui_kit::widgets::scaled(ui, 2.0), DragToolFlags::NONE);
    drag.changed.then(|| (x / wave.len() as f64).clamp(0.0, 1.0))
}

/// The card's display rate; the chain runs at the clip's rate, which shifts only the curve's top octave.
const EQ_DISPLAY_RATE: f64 = 44100.0;

/// Combined magnitude response in dB of the peak biquads the bands expand to (`expand_chain`).
pub fn eq_response(bands: &[Map<String, Value>], freqs: &[f64]) -> Vec<f64> {
    let filters: Vec<Biquad> = bands
        .iter()
        .map(|b| {
            let get = |k: &str, d: f64| b.get(k).and_then(Value::as_f64).unwrap_or(d);
            Biquad::peak(EQ_DISPLAY_RATE, get("freq", 1000.0), get("q", 1.0), get("gain", 0.0))
        })
        .collect();
    freqs.iter().map(|&f| filters.iter().map(|b| b.magnitude_db(EQ_DISPLAY_RATE, f.min(EQ_DISPLAY_RATE / 2.0 - 1.0))).sum()).collect()
}

/// Response curve on a log-frequency axis with one draggable point per band; true when a band moved.
pub fn eq_curve(ui: &Ui, plot: Option<&PlotContext>, bands: &mut [Map<String, Value>]) -> bool {
    let height = ui_kit::widgets::scaled(ui, EQ_HEIGHT);
    let Some(plot) = plot else {
        ui.dummy([0.0, height]);
        return false;
    };
    let plot_ui = plot.get_plot_ui(ui);
    let Some(_token) = plot_ui.begin_plot_with_size("##eq_curve", [-1.0, height]) else { return false };
    plot_ui.setup_axes(Some("Frequency (Hz)"), Some("Gain (dB)"), AxisFlags::NONE, AxisFlags::NONE);
    plot_ui.setup_axes_limits(20f64.log10(), 20000f64.log10(), -24.0, 24.0, PlotCond::Once);
    let freqs: Vec<f64> = (0..500).map(|i| 10f64.powf(20f64.log10() + (20000f64.log10() - 20f64.log10()) * i as f64 / 499.0)).collect();
    let response = eq_response(bands, &freqs);
    let xs: Vec<f64> = freqs.iter().map(|f| f.log10()).collect();
    plot_ui.plot_line("##response", &xs, &response);
    let mut changed = false;
    for (i, band) in bands.iter_mut().enumerate() {
        let mut x = band.get("freq").and_then(Value::as_f64).unwrap_or(1000.0).log10();
        let mut y = band.get("gain").and_then(Value::as_f64).unwrap_or(0.0);
        if plot_ui.drag_point(DragToolId::new(i as i32), &mut x, &mut y, [1.0, 0.5, 0.1, 1.0], ui_kit::widgets::scaled(ui, 6.0), DragToolFlags::NONE).changed {
            band.insert("freq".into(), json!(10f64.powf(x).clamp(20.0, 20000.0)));
            band.insert("gain".into(), json!(y.clamp(-24.0, 24.0)));
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_response_matches_the_filter_it_draws() {
        let bands = vec![
            json!({"freq": 300.0, "gain": -9.0, "q": 2.0}).as_object().unwrap().clone(),
            json!({"freq": 2500.0, "gain": 12.0, "q": 4.0}).as_object().unwrap().clone(),
        ];
        let (sr, f) = (44100.0, 2000.0);
        let mut sine: Vec<f32> = (0..44100).map(|i| (2.0 * std::f64::consts::PI * f * i as f64 / sr).sin() as f32).collect();
        for b in &bands {
            Biquad::peak(sr, b["freq"].as_f64().unwrap(), b["q"].as_f64().unwrap(), b["gain"].as_f64().unwrap()).run(&mut sine);
        }
        let tail = &sine[22050..];
        let measured = 20.0 * (tail.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / tail.len() as f64 * 2.0).sqrt().log10();
        assert!((measured - eq_response(&bands, &[f])[0]).abs() < 0.05, "{measured}");
    }
}
