//! Ports `test_state_roundtrip.py` (3) and the preset half of `test_app_logic.py`, plus the
//! `fo4_default_settings()` recorded golden.

use app_lodgen::state::{LodgenState, default_settings};
use lodgen_native::settings::LodSettings;
use serde_json::{Value, json};

#[test]
fn state_default_settings_match_baseline_golden() {
    let golden_path = std::path::PathBuf::from(std::env::var_os("MK_PARITY_DIR").unwrap_or_default()).join("a1/lodgen/default_settings.json");
    let Ok(text) = std::fs::read_to_string(&golden_path) else {
        eprintln!("SKIP: {} not found", golden_path.display());
        return;
    };
    let golden: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(Value::Object(default_settings()), golden);
}

#[test]
fn state_settings_json_round_trips_into_lod_settings() {
    let st = LodgenState::default();
    let parsed: Value = serde_json::from_str(&st.settings_json()).unwrap();
    assert_eq!(parsed, Value::Object(default_settings()));
    let typed: LodSettings = serde_json::from_str(&st.settings_json()).unwrap();
    assert_eq!(serde_json::to_value(typed).unwrap(), serde_json::to_value(LodSettings::fo4_default()).unwrap());
}

#[test]
fn state_preset_collect_then_apply_is_identity() {
    let mut st = LodgenState { worldspace: "DLC03FarHarbor".into(), output_dir: "C:/out".into(), ..Default::default() };
    st.settings["terrain"]["skirts"] = json!(128);
    let preset = st.collect_preset();
    assert_eq!(preset["worldspace"], "DLC03FarHarbor");
    assert_eq!(preset["settings"]["terrain"]["skirts"], 128);

    let mut st2 = LodgenState::default();
    st2.apply_preset(&preset);
    assert_eq!(st2.worldspace, "DLC03FarHarbor");
    assert_eq!(st2.output_dir, "C:/out");
    assert_eq!(st2.settings["terrain"]["skirts"], 128);
}

#[test]
fn state_preset_settings_replace_top_level_keys_wholesale() {
    let mut st = LodgenState::default();
    st.apply_preset(&json!({"settings": {"terrain": {"skirts": 7}}, "game": null}));
    assert_eq!(st.settings["terrain"], json!({"skirts": 7}), "shallow merge: the whole terrain object is replaced");
    assert_eq!(st.settings["objects"], default_settings()["objects"], "missing keys keep defaults");
    assert_eq!(st.game, "fo4");
    st.worldspace = "Commonwealth".into();
    st.apply_preset(&json!({"settings": "not a dict"}));
    assert_eq!(st.worldspace, "Commonwealth", "missing keys keep the current value");
    assert_eq!(st.settings["terrain"], json!({"skirts": 7}), "non-dict settings are ignored");
}
