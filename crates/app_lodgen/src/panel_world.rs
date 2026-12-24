use serde_json::{Value, json};
use ui_kit::dear_app::imgui::Ui;

use crate::app::LodgenApp;
use crate::panels::common::section;

const GAMES: [&str; 1] = ["fo4"];
const LEVEL_OPTIONS: [i64; 4] = [4, 8, 16, 32];

pub fn draw(ui: &Ui, app: &mut LodgenApp) {
    let state = &mut app.state;
    let mut game_idx = GAMES.iter().position(|g| *g == state.game).unwrap_or(0);
    if ui.combo_simple_string("Game##lodgen_world_game", &mut game_idx, &GAMES) {
        state.game = GAMES[game_idx].into();
    }
    ui.separator();

    ui.input_text("Worldspace##lodgen_world_ws", &mut state.worldspace).build();
    let listing = app.is_listing();
    {
        let _disabled = ui.begin_disabled_with_cond(listing);
        if ui.button("List Worldspaces##lodgen_world_list") {
            app.load_worldspaces();
        }
    }
    if listing {
        ui.same_line();
        ui.text_disabled("reading plugins...");
    }
    let state = &mut app.state;
    if !state.worldspaces.is_empty() {
        let mut idx = state.worldspaces.iter().position(|w| *w == state.worldspace).unwrap_or(0);
        if ui.combo_simple_string("##lodgen_world_ws_combo", &mut idx, &state.worldspaces) {
            state.worldspace = state.worldspaces[idx].clone();
        }
    }
    ui.separator();

    ui.input_text("Output Dir##lodgen_world_outdir", &mut state.output_dir).build();
    ui.separator();

    let global = section(&mut state.settings, "global");
    let mut has_chunk = global.get("chunk").is_some_and(|c| !c.is_null());
    if ui.checkbox("Specific Chunk##lodgen_world_chunk", &mut has_chunk) {
        let chunk = if has_chunk { json!({"level": 4, "w": 0, "s": 0, "e": 0, "n": 0}) } else { Value::Null };
        global.insert("chunk".into(), chunk);
    }
    if has_chunk && let Some(Value::Object(chunk)) = global.get_mut("chunk") {
        let level = chunk.get("level").and_then(Value::as_i64).unwrap_or(4);
        let mut level_idx = LEVEL_OPTIONS.iter().position(|l| *l == level).unwrap_or(0);
        let labels: Vec<String> = LEVEL_OPTIONS.iter().map(i64::to_string).collect();
        if ui.combo_simple_string("Level##lodgen_world_chunk_level", &mut level_idx, &labels) {
            chunk.insert("level".into(), json!(LEVEL_OPTIONS[level_idx]));
        }
        for axis in ["w", "s", "e", "n"] {
            let mut value = chunk.get(axis).and_then(Value::as_i64).unwrap_or(0) as i32;
            if ui.slider_config(format!("{}##lodgen_world_chunk_{axis}", axis.to_uppercase()), -512, 512).build(&mut value) {
                chunk.insert(axis.into(), json!(value));
            }
        }
    }

    if !state.error_message.is_empty() {
        ui.text_wrapped(&state.error_message);
    }
}
