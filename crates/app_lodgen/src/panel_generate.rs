use std::path::Path;

use serde_json::Value;
use ui_kit::dear_app::imgui::{ChildFlags, StyleColor, Ui};
use ui_kit::dialogs::{pick_file, pick_save_file};
use ui_kit::widgets::semantic_color;

use crate::app::LodgenApp;
use crate::state::LodgenState;

const JSON_FILES: [(&str, &str); 1] = [("JSON Files", "*.json")];
const LOG_TAIL: usize = 200;

fn save_preset(state: &LodgenState, path: &Path) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&state.collect_preset()).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

fn load_preset(state: &mut LodgenState, path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let preset: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    state.apply_preset(&preset);
    Ok(())
}

/// Preset I/O errors stay off screen but are logged.
pub fn draw(ui: &Ui, app: &mut LodgenApp) {
    let state = &mut app.state;
    if ui.button("Save Preset##lodgen_pre_save")
        && let Some(path) = pick_save_file("Save LOD Preset", &JSON_FILES, "json", "preset.json", "")
        && let Err(e) = save_preset(state, &path)
    {
        log::warn!("saving LOD preset {}: {e}", path.display());
    }
    ui.same_line();
    if ui.button("Load Preset##lodgen_pre_load")
        && let Some(path) = pick_file("Load LOD Preset", &JSON_FILES, ".")
        && let Err(e) = load_preset(state, &path)
    {
        log::warn!("loading LOD preset {}: {e}", path.display());
    }
    ui.same_line();
    if ui.button("Reset to Defaults##lodgen_pre_reset") {
        state.reset_to_defaults();
    }
    ui.separator();

    let generate = {
        let _disabled = ui.begin_disabled_with_cond(state.running);
        ui.button("Generate##lodgen_pre_gen")
    };
    if generate {
        app.start_generate();
    }
    let state = &app.state;
    ui.progress_bar(state.progress_frac).size([-1.0, 0.0]).overlay_text(state.progress_msg.as_str()).build();
    if !state.error_message.is_empty() {
        let _color = ui.push_style_color(StyleColor::Text, semantic_color(ui, "error"));
        ui.text_wrapped(&state.error_message);
    }
    ui.separator();

    ui.child_window("##lodgen_pre_log").size([0.0, 0.0]).child_flags(ChildFlags::BORDERS).build(ui, || {
        let start = state.log_lines.len().saturating_sub(LOG_TAIL);
        for line in &state.log_lines[start..] {
            ui.text(line);
        }
        if state.running {
            ui.set_scroll_here_y(1.0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_file_round_trip_and_bad_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preset.json");
        let mut state = LodgenState { worldspace: "W".into(), ..LodgenState::default() };
        save_preset(&state, &path).unwrap();
        state.worldspace.clear();
        load_preset(&mut state, &path).unwrap();
        assert_eq!(state.worldspace, "W");
        std::fs::write(&path, "not json").unwrap();
        assert!(load_preset(&mut state, &path).is_err());
    }
}
