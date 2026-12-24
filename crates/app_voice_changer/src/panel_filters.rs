use std::collections::HashSet;
use std::path::Path;

use dear_implot::PlotContext;
use serde_json::{Map, Value, json};
use ui_kit::dear_app::imgui::{
    Condition, DragDropTargetFlags, NumericFormat, TableColumnFlags, TableFlags, TableOptions, TableSizingPolicy, TreeNodeFlags, Ui,
};

use crate::app::VoiceChangerApp;
use crate::chain::{Node, enabled, node_type};
use crate::vst3_host::PluginInfo;
use crate::vst3_host::editor::{EditorMessage, EditorSession, helper_path, merge_params};

/// The "Add Effect" menu: category -> (type, default params).
pub fn effect_categories() -> Vec<(&'static str, Vec<(&'static str, Value)>)> {
    vec![
        ("Filters", vec![
            ("HighpassFilter", json!({"cutoff_frequency_hz": 300.0, "rolloff_db_per_oct": 12.0})),
            ("LowpassFilter", json!({"cutoff_frequency_hz": 4000.0, "rolloff_db_per_oct": 12.0})),
            ("PeakFilter", json!({"cutoff_frequency_hz": 1000.0, "gain_db": 0.0, "q": 1.0})),
            ("LowShelfFilter", json!({"cutoff_frequency_hz": 200.0, "gain_db": 0.0, "q": 0.707})),
            ("HighShelfFilter", json!({"cutoff_frequency_hz": 8000.0, "gain_db": 0.0, "q": 0.707})),
            ("LadderFilter", json!({"cutoff_hz": 1000.0, "resonance": 0.0, "drive": 1.0})),
        ]),
        ("Dynamics", vec![
            ("Compressor", json!({"threshold_db": -20.0, "ratio": 4.0, "attack_ms": 1.0, "release_ms": 100.0})),
            ("Limiter", json!({"threshold_db": -1.0, "release_ms": 100.0})),
            ("NoiseGate", json!({"threshold_db": -40.0, "ratio": 10.0, "attack_ms": 1.0, "release_ms": 100.0})),
            ("Gain", json!({"gain_db": 0.0})),
        ]),
        ("Modulation", vec![
            ("PitchShift", json!({"semitones": 0.0})),
            ("Chorus", json!({"rate_hz": 1.0, "depth": 0.25, "centre_delay_ms": 7.0, "feedback": 0.0, "mix": 0.5})),
            ("Phaser", json!({"rate_hz": 1.0, "depth": 0.5, "feedback": 0.0, "mix": 0.5})),
            ("Tremolo", json!({"frequency_hz": 50.0, "wet_level": 0.45})),
            ("Delay", json!({"delay_seconds": 0.25, "feedback": 0.0, "mix": 0.5})),
            ("Reverb", json!({"room_size": 0.5, "damping": 0.5, "wet_level": 0.33, "dry_level": 0.4, "width": 1.0, "freeze_mode": 0.0})),
        ]),
        ("Distortion", vec![
            ("Distortion", json!({"drive_db": 5.0})),
            ("Clipping", json!({"threshold_db": -6.0})),
            ("Bitcrush", json!({"bit_depth": 8.0})),
        ]),
        ("Robot", vec![
            ("Robotize", json!({"pitch_hz": 100.0, "intonation": 0.0, "quantize_st": 0.0, "noise": 0.1, "formant_ratio": 1.0, "mix": 1.0})),
            ("RingModulator", json!({"carrier_hz": 30.0, "mix": 1.0})),
            ("Downsample", json!({"target_rate_hz": 11025.0})),
        ]),
        ("Creature", vec![("FormantShift", json!({"formant_ratio": 0.85})), ("Subharmonic", json!({"mix": 0.4, "cutoff_hz": 300.0}))]),
        ("Custom", vec![
            ("CombFilter", json!({"delay_seconds": 0.015, "decay": 0.6, "feedback": 0.0})),
            ("WhiteNoiseMix", json!({"amplitude": 0.05})),
            ("MP3Compressor", json!({"vbr_quality": 2.0})),
            ("GSMFullRateCompressor", json!({})),
        ]),
    ]
}

/// Slider `(min, max, format)` per parameter name.
pub fn param_range(key: &str) -> (f32, f32, &'static str) {
    match key {
        "cutoff_frequency_hz" | "cutoff_hz" => (20.0, 20000.0, "%.0f Hz"),
        "rolloff_db_per_oct" => (6.0, 48.0, "%.0f dB/oct"),
        "gain_db" => (-24.0, 24.0, "%.1f dB"),
        "q" => (0.1, 10.0, "%.2f"),
        "threshold_db" => (-60.0, 0.0, "%.1f dB"),
        "ratio" => (1.0, 20.0, "%.1f:1"),
        "attack_ms" => (0.1, 100.0, "%.1f ms"),
        "release_ms" => (1.0, 1000.0, "%.0f ms"),
        "drive_db" => (0.0, 40.0, "%.1f dB"),
        "drive" => (0.0, 10.0, "%.2f"),
        "rate_hz" => (0.1, 100.0, "%.1f Hz"),
        "centre_delay_ms" => (0.1, 50.0, "%.1f ms"),
        "delay_seconds" => (0.001, 2.0, "%.3f s"),
        "frequency_hz" => (1.0, 100.0, "%.1f Hz"),
        "amplitude" => (0.0, 0.05, "%.4f"),
        "semitones" => (-24.0, 24.0, "%.1f st"),
        "formant_ratio" => (0.50, 1.50, "%.2f x"),
        "bit_depth" => (1.0, 32.0, "%.1f bit"),
        "vbr_quality" => (0.0, 10.0, "%.1f"),
        "pitch_hz" => (30.0, 400.0, "%.0f Hz"),
        "intonation" => (0.0, 1.0, "%.2f"),
        "quantize_st" => (0.0, 12.0, "%.1f st"),
        "noise" => (0.0, 1.0, "%.2f"),
        "carrier_hz" => (1.0, 4000.0, "%.0f Hz"),
        "target_rate_hz" => (1000.0, 44100.0, "%.0f Hz"),
        "decay" => (-1.0, 1.0, "%.2f"),
        "depth" | "feedback" | "mix" | "room_size" | "damping" | "wet_level" | "dry_level" | "resonance" | "width" | "freeze_mode" => {
            (0.0, 1.0, "%.2f")
        }
        _ => (0.0, 1.0, "%.3f"),
    }
}

pub fn title_label(key: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for c in key.replace('_', " ").chars() {
        if c.is_alphabetic() {
            if start { out.extend(c.to_uppercase()) } else { out.extend(c.to_lowercase()) }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

pub fn fmt_g3(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return if v == 0.0 { "0".into() } else { v.to_string() };
    }
    let exp = v.abs().log10().floor() as i32;
    let rounded: f64 = format!("{v:.2e}").parse().unwrap_or(v);
    let exp = if rounded.abs() >= 10f64.powi(exp + 1) { exp + 1 } else { exp };
    if !(-4..3).contains(&exp) {
        let s = format!("{v:.2e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = m.trim_end_matches('0').trim_end_matches('.');
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let decimals = (2 - exp).max(0) as usize;
    let s = format!("{v:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

pub struct FilterBuilderPanel {
    pub expanded: Map<String, Value>,
    seen: HashSet<String>,
    editors: Vec<EditorSession>,
    editor_open: HashSet<String>,
}

impl Default for FilterBuilderPanel {
    fn default() -> Self {
        Self { expanded: Map::new(), seen: HashSet::new(), editors: Vec::new(), editor_open: HashSet::new() }
    }
}

impl FilterBuilderPanel {
    pub fn restore(&mut self, expanded: &Map<String, Value>) {
        self.expanded = expanded.clone();
        self.seen.clear();
    }

    pub fn cleanup(&mut self) {
        self.editors.iter_mut().for_each(EditorSession::kill);
        self.editors.clear();
        self.editor_open.clear();
    }

    pub fn is_editor_open(&self, plugin_path: &str) -> bool {
        self.editor_open.contains(plugin_path)
    }

    /// The open state is kept in `expanded[key]` and applied once per key.
    fn section(&mut self, ui: &Ui, key: &str, label: &str, flags: TreeNodeFlags) -> bool {
        if self.seen.insert(key.to_owned()) {
            let open = self.expanded.get(key).and_then(Value::as_bool).unwrap_or(false);
            ui.set_next_item_open_with_cond(open, Condition::Always);
        }
        let open = ui.collapsing_header(label, flags);
        self.expanded.insert(key.to_owned(), json!(open));
        open
    }

    fn set_all_groups(&mut self, groups: &[(String, usize, usize)], open: bool) {
        for (name, _, _) in groups {
            let key = format!("grp_{name}");
            self.expanded.insert(key.clone(), json!(open));
            self.seen.remove(&key);
        }
    }

    /// Editor snapshots flow back into the first VST3 node with that plugin path.
    pub fn poll_editors(&mut self, app: &mut VoiceChangerApp) {
        for session in &mut self.editors {
            for msg in session.drain() {
                match msg {
                    EditorMessage::Params(update) => {
                        let node = app.active_chain.iter_mut().find(|n| node_type(n) == "VST3" && n.get("plugin_path").and_then(Value::as_str) == Some(session.plugin_path.as_str()));
                        if let Some(Value::Object(params)) = node.and_then(|n| n.get_mut("params")) {
                            merge_params(params, &update);
                        }
                    }
                    EditorMessage::Error(e) => app.log(format!("Plugin editor: {e}")),
                }
            }
        }
        let open = &mut self.editor_open;
        self.editors.retain(|s| {
            if s.finished() {
                open.remove(&s.plugin_path);
            }
            !s.finished()
        });
    }

    fn open_editor(&mut self, app: &mut VoiceChangerApp, plugin_path: &str, params: &Map<String, Value>) {
        match EditorSession::spawn(&helper_path(), &[], plugin_path, params) {
            Ok(session) => {
                self.editor_open.insert(plugin_path.to_owned());
                self.editors.push(session);
            }
            Err(e) => app.log(format!("Plugin editor failed to start: {e}")),
        }
    }

    pub fn draw(&mut self, ui: &Ui, plot: Option<&PlotContext>, app: &mut VoiceChangerApp) {
        self.poll_editors(app);
        if app.preview_preset_slug.is_some() {
            self.draw_preview(ui, app);
            ui.separator();
        }
        if ui.button("+ Add Effect") {
            ui.open_popup("add_effect_popup");
        }
        let groups = app.active_chain_groups.clone();
        if !groups.is_empty() {
            ui.same_line();
            if ui.small_button("Expand All") {
                self.set_all_groups(&groups, true);
            }
            ui.same_line();
            if ui.small_button("Collapse All") {
                self.set_all_groups(&groups, false);
            }
        }
        self.draw_add_popup(ui, app);
        ui.separator();

        let mut swap: Option<(usize, usize)> = None;
        let mut delete: Option<usize> = None;
        let len = app.active_chain.len();
        let mut card = |this: &mut Self, app: &mut VoiceChangerApp, i: usize, range: Option<(usize, usize)>| {
            let _id = ui.push_id(i as i32);
            let (s, d) = this.draw_card(ui, plot, app, i);
            if let Some((a, b)) = s
                && range.is_none_or(|(start, end)| (start..end).contains(&a) && (start..end).contains(&b))
            {
                swap = Some((a, b));
            }
            if d {
                delete = Some(i);
            }
            ui.spacing();
        };
        if groups.is_empty() {
            for i in 0..len {
                card(self, app, i, None);
            }
        } else {
            let grouped: HashSet<usize> = groups.iter().flat_map(|(_, s, c)| *s..s + c).collect();
            for (name, start, count) in &groups {
                if self.section(ui, &format!("grp_{name}"), &format!("{name} ({count})##grp_{name}"), TreeNodeFlags::NONE) {
                    for i in *start..(start + count).min(len) {
                        card(self, app, i, Some((*start, start + count)));
                    }
                }
            }
            let ungrouped: Vec<usize> = (0..len).filter(|i| !grouped.contains(i)).collect();
            if !ungrouped.is_empty() {
                ui.spacing();
                ui.text_disabled("Custom Effects");
                ui.separator();
                for i in ungrouped {
                    card(self, app, i, None);
                }
            }
        }
        if let Some((a, b)) = swap
            && a < app.active_chain.len()
            && b < app.active_chain.len()
        {
            app.active_chain.swap(a, b);
        }
        if let Some(i) = delete.filter(|i| *i < app.active_chain.len()) {
            app.active_chain.remove(i);
        }
    }

    fn draw_preview(&mut self, ui: &Ui, app: &mut VoiceChangerApp) {
        let slug = app.preview_preset_slug.clone().unwrap_or_default();
        ui.text_colored(ui_kit::widgets::semantic_color(ui, "accent"), format!("Preview: {}", app.preview_preset_name));
        ui.same_line();
        if ui.small_button("Enable##preview") {
            app.add_preset(&slug);
            return;
        }
        ui.same_line();
        if ui.small_button("X##close_preview") {
            app.clear_preview();
            return;
        }
        let _d = ui.begin_disabled();
        for (i, node) in app.preview_chain.iter().enumerate() {
            let mut display = node_type(node).to_owned();
            if display == "VST3" {
                let path = node.get("plugin_path").and_then(Value::as_str).unwrap_or("");
                display = Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or("VST3".into());
            }
            if ui.collapsing_header(format!("{display}##preview_{i}"), TreeNodeFlags::NONE) {
                for (key, value) in node.get("params").and_then(Value::as_object).into_iter().flatten() {
                    let shown = match value {
                        Value::Number(n) if n.is_f64() => fmt_g3(n.as_f64().unwrap_or(0.0)),
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    ui.text(format!("  {}: {shown}", title_label(key)));
                }
            }
        }
    }

    fn draw_add_popup(&mut self, ui: &Ui, app: &mut VoiceChangerApp) {
        let Some(_popup) = ui.begin_popup("add_effect_popup") else { return };
        for (category, effects) in effect_categories() {
            if let Some(_menu) = ui.begin_menu(category) {
                for (ty, defaults) in effects {
                    if ui.menu_item(ty) {
                        app.active_chain.push(node(json!({"type": ty, "enabled": true, "params": defaults})));
                    }
                }
            }
        }
        if ui.menu_item("Parametric EQ") {
            app.active_chain.push(node(json!({"type": "ParametricEQ", "enabled": true, "params": {}, "bands": [{"freq": 1000.0, "gain": 0.0, "q": 1.0}]})));
        }
        if !app.vst3_plugins.is_empty()
            && let Some(_menu) = ui.begin_menu("VST3 Plugins")
        {
            for plugin in app.vst3_plugins.clone() {
                if ui.menu_item(&plugin.name) {
                    app.active_chain.push(node(json!({
                        "type": "VST3", "enabled": true, "plugin_path": plugin.path, "backend": plugin.backend, "params": plugin.default_params(),
                    })));
                }
            }
        }
    }

    /// Returns `(swap, delete)` for card `idx`.
    fn draw_card(&mut self, ui: &Ui, plot: Option<&PlotContext>, app: &mut VoiceChangerApp, idx: usize) -> (Option<(usize, usize)>, bool) {
        let ty = node_type(&app.active_chain[idx]).to_owned();
        let is_enabled = enabled(&app.active_chain[idx]);
        let display = if ty == "VST3" {
            let path = app.active_chain[idx].get("plugin_path").and_then(Value::as_str).unwrap_or("");
            app.vst3_plugins
                .iter()
                .find(|p| p.path == path)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or("VST3".into()))
        } else {
            ty.clone()
        };
        let open = self.section(ui, &format!("card_{idx}"), &format!("{display}##card_{idx}"), TreeNodeFlags::ALLOW_OVERLAP);
        let mut swap = None;
        if let Some(_src) = ui.drag_drop_source_config("effect_idx").begin_payload(idx) {
            ui.text(&ty);
        }
        if let Some(target) = ui.drag_drop_target()
            && let Some(Ok(payload)) = target.accept_payload::<usize, _>("effect_idx", DragDropTargetFlags::empty())
            && payload.data != idx
        {
            swap = Some((payload.data, idx));
        }
        let frame = ui.frame_height();
        let actions_width = frame * 2.0 + ui.clone_style().item_spacing()[0];
        ui.same_line();
        let [x, y] = ui.cursor_pos();
        ui.set_cursor_pos([(x + ui.content_region_avail()[0] - actions_width).max(x), y]);
        let mut en = is_enabled;
        if ui.checkbox(format!("##en_{idx}"), &mut en) {
            app.active_chain[idx].insert("enabled".into(), json!(en));
        }
        ui.same_line();
        let delete = ui.button(format!("X##del_{idx}"));
        if open {
            let _d = ui.begin_disabled_with_cond(!is_enabled);
            match ty.as_str() {
                "ParametricEQ" => draw_eq(ui, plot, &mut app.active_chain[idx]),
                "VST3" => self.draw_vst3(ui, app, idx),
                _ => draw_params(ui, idx, &mut app.active_chain[idx]),
            }
        }
        (swap, delete)
    }

    fn draw_vst3(&mut self, ui: &Ui, app: &mut VoiceChangerApp, idx: usize) {
        let path = app.active_chain[idx].get("plugin_path").and_then(Value::as_str).unwrap_or("").to_owned();
        ui.text_disabled(format!("Plugin: {path}"));
        let Some(info): Option<PluginInfo> = app.vst3_plugins.iter().find(|p| p.path == path).cloned() else {
            ui.text_colored(ui_kit::widgets::semantic_color(ui, "error"), "Plugin not found");
            return;
        };
        let open = self.is_editor_open(&path);
        {
            let _d = ui.begin_disabled_with_cond(open);
            if ui.button("Open Editor##vst_editor") {
                let params = app.active_chain[idx].get("params").and_then(Value::as_object).cloned().unwrap_or_default();
                self.open_editor(app, &path, &params);
            }
        }
        if open {
            ui.same_line();
            ui.text_disabled("(editor open)");
        }
        ui.separator();
        let n = info.parameters.len();
        let flags = if n <= 20 { TreeNodeFlags::DEFAULT_OPEN } else { TreeNodeFlags::NONE };
        if !ui.collapsing_header(format!("Parameters ({n})##vst_param_header"), flags) {
            return;
        }
        let Some(_t) = ui.begin_table_with_flags("##vst_params", 2, TableOptions::new().flags(TableFlags::NO_BORDERS_IN_BODY).sizing_policy(TableSizingPolicy::FixedFit)) else { return };
        ui.table_setup_column_fixed_width("##lbl", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 90.0));
        ui.table_setup_column_stretch_weight("##val", TableColumnFlags::NONE, 1.0);
        let Some(Value::Object(params)) = app.active_chain[idx].get_mut("params") else { return };
        for (name, meta) in &info.parameters {
            ui.table_next_row();
            ui.table_set_column_index(0);
            ui.align_text_to_frame_padding();
            ui.text(title_label(name));
            ui.table_set_column_index(1);
            ui.set_next_item_width(-1.0);
            match &meta.valid_values {
                Some(values) => {
                    let current = params.get(name).and_then(Value::as_str).map(str::to_owned).or_else(|| meta.default.as_str().map(str::to_owned)).unwrap_or_default();
                    let mut i = values.iter().position(|v| *v == current).unwrap_or(0);
                    if ui.combo_simple_string(format!("##vst_{name}"), &mut i, values) {
                        params.insert(name.clone(), json!(values[i]));
                    }
                }
                None => {
                    let mut v = params.get(name).and_then(Value::as_f64).or_else(|| meta.default.as_f64()).unwrap_or(0.0) as f32;
                    if ui.slider(format!("##vst_{name}"), meta.min as f32, meta.max as f32, &mut v) {
                        params.insert(name.clone(), json!(f64::from(v)));
                    }
                }
            }
        }
    }
}

fn node(v: Value) -> Node {
    v.as_object().cloned().unwrap_or_default()
}

fn draw_params(ui: &Ui, idx: usize, node: &mut Node) {
    let Some(Value::Object(params)) = node.get_mut("params") else { return };
    let Some(_t) = ui.begin_table_with_flags(format!("##params_{idx}"), 2, TableOptions::new().flags(TableFlags::NO_BORDERS_IN_BODY).sizing_policy(TableSizingPolicy::FixedFit)) else { return };
    ui.table_setup_column_fixed_width("##lbl", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 90.0));
    ui.table_setup_column_stretch_weight("##val", TableColumnFlags::NONE, 1.0);
    let keys: Vec<String> = params.keys().cloned().collect();
    for key in keys {
        let (lo, hi, fmt) = param_range(&key);
        ui.table_next_row();
        ui.table_set_column_index(0);
        ui.align_text_to_frame_padding();
        ui.text(title_label(&key));
        ui.table_set_column_index(1);
        ui.set_next_item_width(-1.0);
        let mut v = params.get(&key).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        if ui.slider_config(format!("##param_{idx}_{key}"), lo, hi).display_format(NumericFormat::<f32>::new(fmt).expect("format")).build(&mut v) {
            params.insert(key, json!(f64::from(v)));
        }
    }
}

fn draw_eq(ui: &Ui, plot: Option<&PlotContext>, node: &mut Node) {
    let mut bands: Vec<Map<String, Value>> = node.get("bands").and_then(Value::as_array).map(|a| a.iter().filter_map(|b| b.as_object().cloned()).collect()).unwrap_or_default();
    crate::widgets::eq_curve(ui, plot, &mut bands);
    let mut remove = None;
    if let Some(_t) = ui.begin_table_with_flags("##eq_bands", 4, TableOptions::new().flags(TableFlags::NO_BORDERS_IN_BODY).sizing_policy(TableSizingPolicy::StretchSame)) {
        ui.table_setup_column_stretch_weight("Freq", TableColumnFlags::NONE, 1.0);
        ui.table_setup_column_stretch_weight("Gain", TableColumnFlags::NONE, 1.0);
        ui.table_setup_column_fixed_width("Q", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 60.0));
        ui.table_setup_column_fixed_width("##del", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 24.0));
        for (i, band) in bands.iter_mut().enumerate() {
            let _id = ui.push_id(i as i32);
            ui.table_next_row();
            for (col, (key, lo, hi, fmt, default)) in
                [("freq", 20.0, 20000.0, "%.0f Hz", 1000.0), ("gain", -24.0, 24.0, "%.1f dB", 0.0), ("q", 0.1, 10.0, "%.1f", 1.0)].into_iter().enumerate()
            {
                ui.table_set_column_index(col);
                ui.set_next_item_width(-1.0);
                let mut v = band.get(key).and_then(Value::as_f64).unwrap_or(default) as f32;
                if ui.slider_config(format!("##{key}"), lo, hi).display_format(NumericFormat::<f32>::new(fmt).expect("format")).build(&mut v) {
                    band.insert(key.into(), json!(f64::from(v)));
                }
            }
            ui.table_set_column_index(3);
            if ui.small_button("X##band") {
                remove = Some(i);
            }
        }
    }
    if let Some(i) = remove {
        bands.remove(i);
    }
    if ui.button("+ Add Band") {
        bands.push(json!({"freq": 1000.0, "gain": 0.0, "q": 1.0}).as_object().cloned().unwrap_or_default());
    }
    node.insert("bands".into(), Value::Array(bands.into_iter().map(Value::Object).collect()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_category_effect_is_an_engine_effect() {
        for (_, effects) in effect_categories() {
            for (ty, _) in effects {
                assert!(crate::effects::NATIVE_EFFECTS.contains(&ty) || crate::effects::CUSTOM_EFFECTS.contains(&ty) || crate::effects::ROBOT_EFFECTS.contains(&ty), "{ty}");
            }
        }
        assert_eq!(param_range("q"), (0.1, 10.0, "%.2f"));
        assert_eq!(param_range("unknown"), (0.0, 1.0, "%.3f"));
    }
}
