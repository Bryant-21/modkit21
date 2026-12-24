use std::path::PathBuf;

use app_voice_browser::logic::{filter_lines, group_lines, plugin_filter_options, safe_path_component, voice_group_label};
use app_voice_browser::state::VoiceBrowser;
use audio_native::voice_reference::{VoiceLine, VoiceReferenceIndex};
use serde_json::{Value, json};
use ui_kit::audio_player::InlineAudioPlayer;

fn line(character: &str, voice: &str, text: &str, plugin: &str) -> VoiceLine {
    VoiceLine {
        game: "fo4".into(),
        plugin: plugin.into(),
        info_form_id: "00000001".into(),
        response_number: 1,
        response_text: text.into(),
        response_filename: "00000001_1.fuz".into(),
        voice_type: voice.into(),
        characters: if character.is_empty() { vec![] } else { vec![character.into()] },
        ..VoiceLine::default()
    }
}

fn index(lines: Vec<VoiceLine>) -> VoiceReferenceIndex {
    VoiceReferenceIndex { game: "fo4".into(), language: "English".into(), lines, ..VoiceReferenceIndex::default() }
}

fn browser() -> VoiceBrowser {
    VoiceBrowser::new(PathBuf::from("DB"), InlineAudioPlayer::default())
}

#[test]
fn voice_browser_ignores_saved_language_setting() {
    let mut b = browser();
    b.apply_settings(json!({"language": "French"}).as_object().unwrap());
    assert_eq!(b.language, "English");
}

#[test]
fn settings_round_trip() {
    let mut b = browser();
    b.apply_settings(json!({"game": "skyrimse", "plugin": "Dawnguard.esm", "available_only": true}).as_object().unwrap());
    assert_eq!(Value::Object(b.collect_settings()), json!({"game": "skyrimse", "plugin": "Dawnguard.esm", "available_only": true}));
    b.apply_settings(json!({"game": "nope"}).as_object().unwrap());
    assert_eq!(b.selected_game(), "skyrimse", "an unknown game keeps the current one");
}

#[test]
fn voice_line_search_filters_by_dialogue_text_not_character_name() {
    let i = index(vec![
        line("Nick Valentine", "DetectiveVoice", "The missing person was here.", "Fallout4.esm"),
        line("Piper", "PiperVoice", "Valentine is waiting outside.", "Fallout4.esm"),
    ]);
    assert_eq!(filter_lines(&i, "Valentine", "", "", false), [1]);
    assert_eq!(group_lines(&i, "Valentine", "", false), [("PiperVoice".to_string(), 1)]);
}

#[test]
fn voice_browser_filters_by_plugin() {
    let i = index(vec![
        line("Nick Valentine", "DetectiveVoice", "The case is closed.", "Fallout4.esm"),
        line("Nick Valentine", "DetectiveVoice", "The case is open.", "DLCNukaWorld.esm"),
    ]);
    assert_eq!(filter_lines(&i, "case", "", "DLCNukaWorld.esm", false), [1]);
    assert_eq!(group_lines(&i, "case", "DLCNukaWorld.esm", false), [("DetectiveVoice".to_string(), 1)]);
}

fn golden() -> Option<Value> {
    let root = PathBuf::from(std::env::var_os("MK_PARITY_DIR").unwrap_or_default());
    let path = root.join("a1").join("voice_browser").join("logic.json");
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(serde_json::from_str(&text).unwrap()),
        Err(_) if std::env::var_os("MK_PARITY_DIR").is_some() => panic!("MK_PARITY_DIR is set but {} is missing", path.display()),
        Err(_) => {
            eprintln!("SKIP: {} not found (set MK_PARITY_DIR to require it)", path.display());
            None
        }
    }
}

#[test]
fn logic_matches_baseline_goldens() {
    let Some(g) = golden() else { return };
    let lines: Vec<VoiceLine> = g["lines"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let s = |k: &str| d[k].as_str().unwrap_or_default().to_string();
            VoiceLine {
                archive_path: s("archive"),
                member_path: s("member"),
                topic_text: s("topic"),
                info_form_id: format!("{i:08X}"),
                response_filename: format!("{i:08X}_1.fuz"),
                ..line(&s("character"), &s("voice_type"), &s("text"), &s("plugin"))
            }
        })
        .collect();
    let i = index(lines);
    for case in g["filters"].as_array().unwrap() {
        let a = &case["args"];
        let (q, grp, p, avail) = (a[0].as_str().unwrap(), a[1].as_str().unwrap(), a[2].as_str().unwrap(), a[3].as_bool().unwrap());
        assert_eq!(json!(filter_lines(&i, q, grp, p, avail)), case["lines"], "filter {a}");
        assert_eq!(json!(group_lines(&i, q, p, avail)), case["groups"], "groups {a}");
    }
    assert_eq!(json!(i.lines.iter().map(voice_group_label).collect::<Vec<_>>()), g["labels"]);
    for (raw, safe) in g["safe"].as_object().unwrap() {
        assert_eq!(safe_path_component(raw), safe.as_str().unwrap(), "{raw:?}");
    }
    assert_eq!(json!(plugin_filter_options(Some(&i))), g["plugin_options"]);
    let games: Vec<Value> = mk_core::game_profiles::PROFILES.iter().map(|p| json!([p.id, p.display_name])).collect();
    assert_eq!(json!(games), g["games"]);
    assert_eq!(Value::Object(VoiceBrowser::settings_defaults()), g["defaults"]);
}

#[test]
fn loaded_index_filters_groups_and_resets_on_game_change() {
    let mut b = browser();
    b.selected_plugin = "Gone.esm".into();
    b.set_index(index(vec![
        line("Nick", "DetectiveVoice", "The case is closed.", "Fallout4.esm"),
        line("Piper", "PiperVoice", "Hi.", "Fallout4.esm"),
    ]));
    assert!(!b.busy && b.selected_plugin.is_empty(), "a plugin the index lacks is cleared");
    assert_eq!(b.result_msg, "Loaded 2 voice line(s).");
    b.ensure_filtered();
    assert_eq!((b.results.len(), b.groups.len(), b.all_line_count()), (2, 2, 2));
    b.group_query = "piper".into();
    assert_eq!(b.filtered_groups(), [("PiperVoice".to_string(), 1)]);
    b.selected_line_idx = Some(1);
    assert_eq!(b.selected_line().unwrap().response_text, "Hi.");
    assert!(b.group_export_lines("PiperVoice").is_none(), "no archive member");
    assert_eq!(b.error_msg, "No available voice files found for PiperVoice.");
    b.set_game("skyrimse");
    assert!(b.index.is_none() && b.selected_line_idx.is_none() && b.error_msg.is_empty());
    b.set_game("not-a-game");
    assert_eq!(b.selected_game(), "skyrimse");
}

#[test]
fn missing_root_dir_is_reported_and_retried_later() {
    let mut b = browser();
    b.maybe_start_cached_index_load();
    assert_eq!(b.error_msg, "No root directory configured for Fallout 4.");
    assert!(!b.busy);
    let dir = tempfile::tempdir().unwrap();
    b.game_paths.insert("fo4".into(), (dir.path().display().to_string(), String::new()));
    b.error_msg.clear();
    b.maybe_start_cached_index_load();
    assert!(b.error_msg.is_empty(), "the 5 s retry delay holds");
}

#[test]
fn missing_index_reports_how_to_build_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Data")).unwrap();
    let mut b = VoiceBrowser::new(dir.path().join("db"), InlineAudioPlayer::default());
    b.game_paths.insert("fo4".into(), (dir.path().display().to_string(), String::new()));
    b.maybe_start_cached_index_load();
    assert!(b.busy);
    for _ in 0..200 {
        b.poll_jobs();
        if !b.busy {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(b.status_msg, "No voice reference index found. Build it from Settings > Indexes.");
}
