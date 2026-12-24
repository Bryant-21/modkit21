//! C ABI for retargeting between any two skeletons. A skeleton is named by a Data-relative path or
//! an absolute file, as the panel's character list holds them. Header: `include/max_core.h`.

use std::collections::{BTreeSet, HashMap};
use std::ffi::{CStr, CString, c_char};
use std::sync::{Arc, Mutex};

use havok_native::animation::parsers::SkeletonRecord;
use havok_native::animation::retarget::BoneMap;

use crate::{bone_map, clip_detect, retarget, set_error};

fn text(p: *const c_char) -> String {
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn owned(result: Result<String, String>) -> *mut c_char {
    match result {
        Ok(value) => CString::new(value).unwrap_or_default().into_raw(),
        Err(message) => {
            set_error(message);
            std::ptr::null_mut()
        }
    }
}

const SKELETON_SUFFIX: &str = "/characterassets/skeleton.hkx";

/// Data-relative skeleton paths under `meshes/actors`, lowercase, loose or in the Data folder's archives.
pub fn actor_skeletons(data_dir: &str) -> Vec<String> {
    fn loose(dir: &std::path::Path, relative: &str, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let path = format!("{relative}/{name}");
            if entry.path().is_dir() {
                loose(&entry.path(), &path, out);
            } else if path.ends_with(SKELETON_SUFFIX) {
                out.insert(path);
            }
        }
    }
    let mut found = BTreeSet::new();
    for data in data_dir.split(';').filter(|d| !d.is_empty()).map(std::path::Path::new) {
        loose(&data.join("meshes").join("actors"), "meshes/actors", &mut found);
        for archive in crate::game_archives(data).unwrap_or_default() {
            for file in bsarchive_native::archive_api::list_archive_files(&archive).unwrap_or_default() {
                let key = file.replace('\\', "/").to_lowercase();
                if key.starts_with("meshes/actors/") && key.ends_with(SKELETON_SUFFIX) {
                    found.insert(key);
                }
            }
        }
    }
    found.into_iter().collect()
}

/// Skeletons are read from the archives once per session: detection looks at all of them.
fn cached_skeleton(data_dir: &str, skeleton: &str) -> Result<Arc<SkeletonRecord>, String> {
    static CACHE: Mutex<Option<HashMap<String, Arc<SkeletonRecord>>>> = Mutex::new(None);
    let key = format!("{data_dir}|{skeleton}");
    if let Some(found) = CACHE.lock().unwrap().get_or_insert_default().get(&key) {
        return Ok(found.clone());
    }
    let record = Arc::new(retarget::load_record(data_dir, skeleton)?);
    CACHE.lock().unwrap().get_or_insert_default().insert(key, record.clone());
    Ok(record)
}

/// `meshes/actors/feralghoul/characterassets/skeleton.hkx` lines; free with `mc_string_free`.
///
/// # Safety
/// `data_dir` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_actor_skeletons(data_dir: *const c_char) -> *mut c_char {
    owned(Ok(actor_skeletons(&text(data_dir)).join("\n")))
}

/// A skeleton named the panel's way as a file on disk: an absolute path as it is, a Data-relative one loose
/// or extracted into the GameFileCache. Free with `mc_string_free`.
///
/// # Safety
/// Strings must be valid and NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_game_file_on_disk(data_dir: *const c_char, path: *const c_char) -> *mut c_char {
    let path = text(path);
    owned(if std::path::Path::new(&path).is_absolute() {
        Ok(path)
    } else {
        crate::game_file_on_disk(&text(data_dir), &path).map(|p| p.to_string_lossy().into_owned())
    })
}

/// The map to use for this pair as YAML: saved, built-in, else suggested (`origin` = 2, 1, 0).
///
/// # Safety
/// Strings must be valid and NUL-terminated; `origin` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_retarget_map(data_dir: *const c_char, from: *const c_char, to: *const c_char, origin: *mut i32) -> *mut c_char {
    let (data_dir, from, to) = (text(data_dir), text(from), text(to));
    owned((|| {
        let (source, target) = (cached_skeleton(&data_dir, &from)?, cached_skeleton(&data_dir, &to)?);
        let (map, found) = bone_map::resolve_map(&from, &to, &source, &target)?;
        unsafe { *origin = found as i32 };
        map.to_yaml()
    })())
}

/// `source\ttarget` lines of a map.
///
/// # Safety
/// `yaml` must be valid and NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_retarget_map_pairs(yaml: *const c_char) -> *mut c_char {
    owned(BoneMap::from_yaml(&text(yaml)).map(|map| bone_map::pairs_text(&map)))
}

/// `yaml` with its pairs replaced; null when two source bones drive one target (see `mc_last_error`).
///
/// # Safety
/// Both must be valid and NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_retarget_map_with_pairs(yaml: *const c_char, pairs: *const c_char) -> *mut c_char {
    let pairs = text(pairs);
    owned(BoneMap::from_yaml(&text(yaml)).and_then(|map| bone_map::with_pairs(map, &pairs)).and_then(|map| map.to_yaml()))
}

/// Stores `yaml` as this pair's map in the user's AppData. Returns 1, or 0 on failure.
///
/// # Safety
/// All must be valid and NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_retarget_map_save(from: *const c_char, to: *const c_char, yaml: *const c_char) -> i32 {
    match bone_map::save_map(&text(from), &text(to), &text(yaml)) {
        Ok(()) => 1,
        Err(message) => {
            set_error(message);
            0
        }
    }
}

/// Retargets `clip_path` to `out_path`. An empty `yaml` uses the pair's saved, built-in or suggested
/// map. Returns the target's track count, 0 on failure; `warnings` gets a string to free (may be empty).
///
/// # Safety
/// Strings must be valid and NUL-terminated; `warnings` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_retarget_map(
    data_dir: *const c_char,
    from: *const c_char,
    to: *const c_char,
    yaml: *const c_char,
    clip_path: *const c_char,
    out_path: *const c_char,
    warnings: *mut *mut c_char,
) -> i32 {
    let (data_dir, from, to, yaml, clip_path, out_path) = (text(data_dir), text(from), text(to), text(yaml), text(clip_path), text(out_path));
    unsafe { *warnings = std::ptr::null_mut() };
    let result: Result<(i32, String), String> = (|| {
        let (source, target) = (retarget::load_record(&data_dir, &from)?, retarget::load_record(&data_dir, &to)?);
        let map = if yaml.is_empty() { bone_map::resolve_map(&from, &to, &source, &target)?.0 } else { BoneMap::from_yaml(&yaml)? };
        let retargeter = retarget::ClipRetargeter::new(source, target, map)?;
        let bytes = std::fs::read(&clip_path).map_err(|e| format!("{clip_path}: {e}"))?;
        let out = retargeter.retarget(&bytes).map_err(|e| format!("{clip_path}: {e}"))?;
        std::fs::write(&out_path, out.hkx).map_err(|e| format!("{out_path}: {e}"))?;
        Ok((retargeter.target.bone_count as i32, out.warnings.join("\n")))
    })();
    match result {
        Ok((tracks, notes)) => {
            unsafe { *warnings = CString::new(notes).unwrap_or_default().into_raw() };
            tracks
        }
        Err(message) => {
            set_error(message);
            0
        }
    }
}

/// Converts a first-person human clip onto the third-person `base_path` clip's stance
/// (`third_person::to_third_person`). Returns frames written, 0 on failure; `warnings` gets a string
/// to free (may be empty).
///
/// # Safety
/// Strings must be valid and NUL-terminated; `warnings` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_to_third_person(
    data_dir: *const c_char,
    clip_path: *const c_char,
    base_path: *const c_char,
    out_path: *const c_char,
    warnings: *mut *mut c_char,
) -> i32 {
    let (data_dir, clip_path, base_path, out_path) = (text(data_dir), text(clip_path), text(base_path), text(out_path));
    unsafe { *warnings = std::ptr::null_mut() };
    let result: Result<(i32, String), String> = (|| {
        let character = "meshes/actors/character";
        let first = cached_skeleton(&data_dir, &format!("{character}/_1stperson/characterassets/skeleton.hkx"))?;
        let third = cached_skeleton(&data_dir, &format!("{character}/characterassets/skeleton.hkx"))?;
        let read = |path: &str| std::fs::read(path).map_err(|e| format!("{path}: {e}"));
        let out = crate::third_person::to_third_person(&first, &third, &read(&clip_path)?, &read(&base_path)?)?;
        std::fs::write(&out_path, out.hkx).map_err(|e| format!("{out_path}: {e}"))?;
        Ok((out.frames as i32, out.warnings.join("\n")))
    })();
    match result {
        Ok((frames, notes)) => {
            unsafe { *warnings = CString::new(notes).unwrap_or_default().into_raw() };
            frames
        }
        Err(message) => {
            set_error(message);
            0
        }
    }
}

/// Which of `candidates` (newline-separated skeletons) `clip_path` fits. First line `1` or `0` =
/// confident or not, then `skeleton\tscore` lines, best first.
///
/// # Safety
/// All must be valid and NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_clip_detect_source(data_dir: *const c_char, clip_path: *const c_char, candidates: *const c_char) -> *mut c_char {
    let (data_dir, clip_path, candidates) = (text(data_dir), text(clip_path), text(candidates));
    owned((|| {
        let bytes = std::fs::read(&clip_path).map_err(|e| format!("{clip_path}: {e}"))?;
        // A candidate that won't load can't be the source; the rest still rank.
        let loaded: Vec<(String, Arc<SkeletonRecord>)> = candidates
            .lines()
            .filter(|c| !c.is_empty())
            .filter_map(|c| cached_skeleton(&data_dir, c).ok().map(|r| (c.to_string(), r)))
            .collect();
        let borrowed: Vec<(String, &SkeletonRecord)> = loaded.iter().map(|(c, r)| (c.clone(), r.as_ref())).collect();
        let detection = clip_detect::detect_source(&bytes, Some(&clip_path), &borrowed)?;
        let lines = detection.ranked.iter().map(|c| format!("{}\t{:.3}", c.skeleton, c.score)).collect::<Vec<_>>().join("\n");
        Ok(format!("{}\n{lines}", i32::from(detection.confident)))
    })())
}

/// Identifies a skeleton's exact bones and proportions; rigs carry it as a marker.
///
/// # Safety
/// `skeleton` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_skeleton_fingerprint(skeleton: *const crate::McSkeleton) -> *mut c_char {
    let record = &unsafe { &*skeleton }.record;
    let mut text = String::new();
    for bone in 0..record.bone_count {
        let t = record.reference_pose[bone].t;
        text += &format!("{}|{}|{:.2},{:.2},{:.2};", record.bone_names[bone], record.parent_indices[bone], t[0], t[1], t[2]);
    }
    let hash = text.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    owned(Ok(format!("{}:{hash:016x}", record.bone_count)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `FO4_DIR` = the installed game: its archives list the actors without any extracted files.
    #[test]
    fn actor_skeletons_come_from_the_archives_when_installed() {
        let Ok(game) = std::env::var("FO4_DIR") else { return };
        let data = format!("{game}/Data");
        let started = std::time::Instant::now();
        let skeletons = actor_skeletons(&data);
        eprintln!("{} skeletons listed in {:?}", skeletons.len(), started.elapsed());
        assert!(skeletons.iter().any(|s| s.contains("/feralghoul/")), "{skeletons:?}");
        retarget::load_record(&data, &skeletons[0]).unwrap();
    }

    #[test]
    fn vanilla_clips_detect_their_skeleton_when_extracted() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let skeletons = actor_skeletons(&root);
        assert!(skeletons.len() >= 39, "{} skeletons", skeletons.len());
        let loaded: Vec<(String, SkeletonRecord)> =
            skeletons.iter().map(|s| (s.clone(), retarget::load_record(&root, s).unwrap())).collect();
        let borrowed: Vec<(String, &SkeletonRecord)> = loaded.iter().map(|(s, r)| (s.clone(), r)).collect();

        fn clips(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    clips(&path, out);
                } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("hkx")) {
                    out.push(path);
                }
            }
        }
        let (mut right, mut wrong, mut unsure, mut blind_right, mut blind_unsure) = (0, Vec::new(), Vec::new(), 0, 0);
        for (actor, spec) in [
            ("Character", "meshes/actors/character/characterassets/skeleton.hkx"),
            ("Character/_1stperson", "meshes/actors/character/_1stperson/characterassets/skeleton.hkx"),
            ("SuperMutant", "meshes/actors/supermutant/characterassets/skeleton.hkx"),
            ("PowerArmor", "meshes/actors/powerarmor/characterassets/skeleton.hkx"),
            ("FeralGhoul", "meshes/actors/feralghoul/characterassets/skeleton.hkx"),
            ("Deathclaw", "meshes/actors/deathclaw/characterassets/skeleton.hkx"),
            ("Dogmeat", "meshes/actors/dogmeat/characterassets/skeleton.hkx"),
        ] {
            let mut files = Vec::new();
            clips(&std::path::Path::new(&root).join("Meshes/Actors").join(actor).join("Animations"), &mut files);
            files.sort();
            assert!(!files.is_empty(), "{actor}");
            for path in files.iter().step_by((files.len() / 12).max(1)) {
                let bytes = std::fs::read(path).unwrap();
                let found = clip_detect::detect_source(&bytes, Some(&path.to_string_lossy()), &borrowed).unwrap();
                let top = found.ranked.first().map(|c| (c.skeleton.clone(), c.score));
                if !found.confident {
                    unsure.push(format!("{}: {:?}", path.display(), found.ranked.iter().take(3).collect::<Vec<_>>()));
                } else if top.as_ref().is_some_and(|t| t.0 == spec) {
                    right += 1;
                } else {
                    wrong.push(format!("{}: {top:?}", path.display()));
                }
                // Without the folder hint a clip may stay undecided, but must never name a different family.
                let blind = clip_detect::detect_source(&bytes, None, &borrowed).unwrap();
                if !blind.confident {
                    blind_unsure += 1;
                } else if blind.ranked[0].skeleton == spec {
                    blind_right += 1;
                } else {
                    wrong.push(format!("blind {}: {:?}", path.display(), blind.ranked[0]));
                }
            }
        }
        eprintln!("detection: {right} right, {} wrong, {} not confident; no folder hint: {blind_right} right, {blind_unsure} not confident", wrong.len(), unsure.len());
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(unsure.len() * 10 <= right, "{}", unsure.join("\n"));
    }
}
