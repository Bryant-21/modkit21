//! Animation event names an actor's behavior graphs listen for: the vocabulary for clip timings
//! (annotations may add a `.payload` suffix, e.g. `SoundPlay.WPNSwing`).

use std::collections::BTreeMap;
use std::path::Path;

use havok_native::hkx::read_packfile;
use havok_native::hkx::types::HkxValue;

fn collect_event_names(bytes: &[u8], names: &mut BTreeMap<String, String>) {
    let Ok(hkx) = read_packfile(bytes) else { return };
    for object in hkx.objects().iter().filter(|o| o.class_name == "hkbBehaviorGraphStringData") {
        let Some(HkxValue::Array(values)) = object.members.iter().find(|m| m.name == "eventNames").map(|m| &m.value) else {
            continue;
        };
        for value in values {
            if let HkxValue::String { value, .. } = value
                && !value.is_empty()
            {
                names.entry(value.to_lowercase()).or_insert_with(|| value.clone());
            }
        }
    }
}

/// Event names from every behavior under `<actor_dir>/Behaviors`, loose files first, then the
/// Data folder's BA2s. `actor_dir` is Data-relative (`Meshes/Actors/Character`) or absolute
/// (loose files only). Sorted case-insensitively, first spelling wins.
pub fn behavior_event_names(data_dir: &Path, actor_dir: &str) -> Result<Vec<String>, String> {
    let mut names = BTreeMap::new();
    let loose = data_dir.join(actor_dir).join("Behaviors");
    for entry in std::fs::read_dir(&loose).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("hkx"))
            && let Ok(bytes) = std::fs::read(&path)
        {
            collect_event_names(&bytes, &mut names);
        }
    }
    let prefix = format!("{}/behaviors/", actor_dir.to_lowercase().replace('\\', "/").trim_end_matches('/'));
    if !Path::new(actor_dir).is_absolute() && data_dir.is_dir() {
        for archive in crate::game_archives(data_dir)? {
            let Ok(files) = bsarchive_native::archive_api::list_archive_files(&archive) else { continue };
            for file in files {
                let key = file.to_lowercase().replace('\\', "/");
                if key.starts_with(&prefix) && key.ends_with(".hkx")
                    && let Ok(bytes) = bsarchive_native::archive_api::extract_one_impl(&archive, &key)
                {
                    collect_event_names(&bytes, &mut names);
                }
            }
        }
    }
    if names.is_empty() {
        return Err(format!("no behavior event names under {actor_dir}/Behaviors"));
    }
    Ok(names.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_behaviors_list_footstep_and_weapon_events() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_default();
        let data = std::env::var("FO4_DATA_DIR").unwrap_or_default();
        for dir in [root, data].into_iter().filter(|d| Path::new(d).join("Meshes").is_dir() || Path::new(d).join("Fallout4 - Animations.ba2").is_file()) {
            let started = std::time::Instant::now();
            let names = behavior_event_names(Path::new(&dir), "Meshes/Actors/Character").unwrap();
            eprintln!("{dir}: {} event names in {:?}", names.len(), started.elapsed());
            for expected in ["FootLeft", "weaponFire"] {
                assert!(names.iter().any(|n| n.eq_ignore_ascii_case(expected)), "{dir}: {expected} missing");
            }
        }
    }
}
