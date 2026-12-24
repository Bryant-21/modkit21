//! `render_presets <out_dir> <preset_slug_or_json>... -- <input.wav>...`
//! writes `<out_dir>/<preset>/<input stem>.wav` (16-bit, -1 dB normalised, like the app).

use std::path::{Path, PathBuf};

use app_voice_changer::chain::{Node, process_chain};
use app_voice_changer::presets::PresetManager;
use app_voice_changer::wav_io::{read_first_channel, write_pcm16};
use serde_json::Value;

fn chain_of(data: &serde_json::Map<String, Value>) -> Vec<Node> {
    data.get("chain").and_then(Value::as_array).into_iter().flatten().filter_map(|n| n.as_object().cloned()).collect()
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let split = args.iter().position(|a| a == "--").ok_or("usage: render_presets <out_dir> <preset>... -- <wav>...")?;
    let out_dir = PathBuf::from(&args[0]);
    let user_dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let manager = PresetManager::new(user_dir.path());
    for preset in &args[1..split] {
        let (name, data) = if preset.ends_with(".json") {
            let text = std::fs::read_to_string(preset).map_err(|e| format!("{preset}: {e}"))?;
            let stem = Path::new(preset).file_stem().unwrap_or_default().to_string_lossy().into_owned();
            (stem, serde_json::from_str::<serde_json::Map<String, Value>>(&text).map_err(|e| format!("{preset}: {e}"))?)
        } else {
            (preset.clone(), manager.load_preset(preset).ok_or_else(|| format!("unknown preset {preset}"))?)
        };
        let chain = chain_of(&data);
        let dir = out_dir.join(&name);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for input in &args[split + 1..] {
            let input = Path::new(input);
            let (audio, sr) = read_first_channel(input)?;
            let processed = process_chain(&audio, sr, &chain, true, None);
            write_pcm16(&dir.join(input.file_name().unwrap_or_default()), &processed, sr)?;
        }
        println!("{name}: {} files", args.len() - split - 1);
    }
    Ok(())
}
