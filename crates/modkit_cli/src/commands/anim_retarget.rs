use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ck_native::anim_text_data::behavior_index::clip_leaf;
use havok_native::animation::mapper_mt::retarget_batch;
use havok_native::behavior_clip_names::collect_behavior_clip_names_from_dir;
use max_core::retarget::{ClipRetargeter, actor_dir};
use serde_json::{Value, json};

use crate::error::CliError;

/// Loose extracted data first, then the installed game's Data (BA2s).
pub(super) fn data_dirs() -> Result<String, CliError> {
    let extracted = super::ck::env_or_dotenv("FO4_EXTRACTED_DIR");
    let game = super::ck::env_or_dotenv("FO4_DIR");
    let game_data = if game.is_empty() { game } else { format!("{game}/Data") };
    let dirs: Vec<String> = [extracted, game_data].into_iter().filter(|d| !d.is_empty()).collect();
    if dirs.is_empty() {
        return Err(CliError::failed("set FO4_EXTRACTED_DIR (or FO4_DIR) so FO4's data can be found"));
    }
    Ok(dirs.join(";"))
}

fn load(data: &str, from: &str, to: &str, map: Option<&Path>, pose: Option<&[PathBuf]>) -> Result<ClipRetargeter, CliError> {
    let text = map.map(std::fs::read_to_string).transpose().map_err(CliError::io)?;
    let mut retargeter = ClipRetargeter::load_with_map(data, from, to, text.as_deref()).map_err(CliError::failed)?;
    if let Some([source, target]) = pose {
        let (s, t) = (std::fs::read(source).map_err(CliError::io)?, std::fs::read(target).map_err(CliError::io)?);
        retargeter.calibrate(&s, &t).map_err(CliError::failed)?;
    }
    Ok(retargeter)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub(super) fn retarget_clip(
    clip: &Path,
    from: &str,
    to: &str,
    out: &Path,
    map: Option<&Path>,
    pose: Option<&[PathBuf]>,
    (clearance_right, clearance): (Option<f32>, Option<f32>),
    elbow_out: Option<f32>,
) -> Result<Value, CliError> {
    let mut retargeter = load(&data_dirs()?, from, to, map, pose)?;
    if clearance.is_some() || clearance_right.is_some() {
        retargeter.clear_weapon(clearance_right.unwrap_or(0.0), clearance.unwrap_or(0.0)).map_err(CliError::failed)?;
    }
    if let Some(degrees) = elbow_out {
        retargeter.swing_elbows_out(degrees).map_err(CliError::failed)?;
    }
    let bytes = std::fs::read(clip).map_err(CliError::io)?;
    let result = retargeter.retarget(&bytes).map_err(|e| CliError::failed(format!("{}: {e}", clip.display())))?;
    write(out, &result.hkx).map_err(CliError::failed)?;
    Ok(json!({
        "input": clip.display().to_string(),
        "output": out.display().to_string(),
        "from": from,
        "to": to,
        "tracks": retargeter.target.bone_count,
        "frames": result.frames,
        "events": result.events,
        "additive": result.additive,
        "warnings": result.warnings,
    }))
}

pub(super) fn composite_clip(base: &Path, body: &Path, skeleton: &Path, out: &Path, left_arm: Option<&Path>, warp: bool, two_handed: bool, loose_gun_arm: bool) -> Result<Value, CliError> {
    let record = max_core::retarget::load_record(&data_dirs()?, &skeleton.to_string_lossy()).map_err(CliError::failed)?;
    let (base_bytes, body_bytes) = (std::fs::read(base).map_err(CliError::io)?, std::fs::read(body).map_err(CliError::io)?);
    let left_arm_bytes = left_arm.map(std::fs::read).transpose().map_err(CliError::io)?;
    let result = max_core::composite::composite(&record, &base_bytes, &body_bytes, left_arm_bytes.as_deref(), warp, two_handed, loose_gun_arm).map_err(|e| CliError::failed(format!("{}: {e}", base.display())))?;
    write(out, &result.hkx).map_err(CliError::failed)?;
    Ok(json!({"base": base.display().to_string(), "body": body.display().to_string(), "output": out.display().to_string(), "frames": result.frames, "events": result.events}))
}

/// One clip, or every base clip (recursively) whose file name is one of the first-person folder's own clips.
pub(super) fn to_third_person(clip: &Path, base: &Path, out: &Path) -> Result<Value, CliError> {
    let data = data_dirs()?;
    let character = "Meshes/Actors/Character";
    let first = max_core::retarget::load_record(&data, &format!("{character}/_1stPerson/CharacterAssets/skeleton.hkx")).map_err(CliError::failed)?;
    let third = max_core::retarget::load_record(&data, &format!("{character}/CharacterAssets/skeleton.hkx")).map_err(CliError::failed)?;
    let convert = |clip: &Path, base: &Path, out: &Path| -> Result<Value, String> {
        let (clip_bytes, base_bytes) = (std::fs::read(clip).map_err(|e| format!("{}: {e}", clip.display()))?, std::fs::read(base).map_err(|e| format!("{}: {e}", base.display()))?);
        let result = max_core::third_person::to_third_person(&first, &third, &clip_bytes, &base_bytes)?;
        write(out, &result.hkx)?;
        Ok(json!({"clip": clip.display().to_string(), "base": base.display().to_string(), "output": out.display().to_string(),
                  "frames": result.frames, "events": result.events, "warnings": result.warnings}))
    };
    if !clip.is_dir() {
        if base.is_dir() {
            return Err(CliError::failed("a single clip needs a single base clip (--base <file>.hkx)"));
        }
        return convert(clip, base, out).map_err(CliError::failed);
    }
    if !base.is_dir() {
        return Err(CliError::failed("a folder of clips needs a base folder (--base <folder>)"));
    }
    let own: HashMap<String, PathBuf> = std::fs::read_dir(clip)
        .map_err(CliError::io)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("hkx")))
        .filter_map(|p| Some((p.file_name()?.to_string_lossy().to_lowercase(), p)))
        .collect();
    let (mut converted, mut failed, mut used) = (Vec::new(), Vec::new(), HashSet::new());
    for relative in hkx_under(base) {
        let name = relative.rsplit('/').next().unwrap_or(&relative).to_lowercase();
        let Some(source) = own.get(&name) else { continue };
        used.insert(name);
        match convert(source, &base.join(&relative), &out.join(&relative)) {
            Ok(report) => converted.push(report),
            Err(e) => failed.push(json!({"clip": source.display().to_string(), "base": relative, "error": e})),
        }
    }
    let mut unmatched: Vec<&String> = own.keys().filter(|name| !used.contains(*name)).collect();
    unmatched.sort();
    Ok(json!({"converted": converted, "failed": failed, "no_base": unmatched}))
}

/// `.hkx` paths under `dir`, relative, `/`-separated, sorted.
fn hkx_under(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("hkx"))
                && let Ok(relative) = path.strip_prefix(root)
            {
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[derive(Debug, Default, PartialEq)]
struct Plan {
    /// (source, output path, how it maps: "mapped", "fallback" or "unmapped")
    clips: Vec<(String, String, &'static str)>,
    missing: Vec<String>,
}

/// Maps each source clip onto the target's expected clips (vanilla files plus the clip leaves its behavior graphs
/// name, lowercase, under the target `Animations`). The longest matching path suffix wins
/// (`weapon/huntingrifle/wpnfire.hkx` lands on `huntingrifle/wpnfire.hkx`). A suffix shared by several expected
/// clips stays unmapped, as does a source that loses a clip to a longer match. Leftover expected clips fall back
/// to the source minus leading folders, like a SAPT chain falling back to its base directory
/// (`wpnfire.hkx` fills `machinegun/wpnfire.hkx` and `minigun/wpnfire.hkx`).
fn translate(sources: &[String], target_files: &[String], leaves: &[String]) -> Plan {
    let mut expected: Vec<String> = target_files.to_vec();
    expected.extend(leaves.iter().filter(|l| !target_files.contains(l)).cloned());
    let mut by_suffix: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, path) in expected.iter().enumerate() {
        let parts: Vec<&str> = path.split('/').collect();
        for start in 0..parts.len() {
            by_suffix.entry(parts[start..].join("/")).or_default().push(index);
        }
    }
    let matched: Vec<Option<(usize, (usize, std::cmp::Reverse<usize>))>> = sources
        .iter()
        .map(|source| {
            let lower = source.to_lowercase();
            let parts: Vec<&str> = lower.split('/').collect();
            for start in 0..parts.len() {
                let suffix = parts[start..].join("/");
                let Some(hits) = by_suffix.get(&suffix) else { continue };
                let exact = hits.iter().find(|i| expected[**i] == suffix);
                return exact.or((hits.len() == 1).then(|| &hits[0])).map(|i| (*i, (parts.len() - start, std::cmp::Reverse(start))));
            }
            None
        })
        .collect();
    // Longest match wins; on a tie, the source with fewer unmatched leading folders.
    let mut best: HashMap<usize, (usize, (usize, std::cmp::Reverse<usize>))> = HashMap::new();
    for (source, hit) in matched.iter().enumerate() {
        if let Some((target, score)) = hit
            && best.get(target).is_none_or(|(_, kept)| score > kept)
        {
            best.insert(*target, (source, *score));
        }
    }
    let winners: HashMap<usize, usize> = best.iter().map(|(target, (source, _))| (*source, *target)).collect();
    // A leaf that is a suffix of a vanilla file names that file (resolved through SAPT), not a clip of its own.
    let mut covered: HashSet<usize> = winners.values().copied().collect();
    let by_path: HashMap<String, usize> = sources.iter().enumerate().rev().map(|(i, s)| (s.to_lowercase(), i)).collect();
    let mut fallbacks = Vec::new();
    for (target, path) in expected.iter().enumerate().filter(|(i, _)| !covered.contains(i)) {
        let parts: Vec<&str> = path.split('/').collect();
        if let Some(source) = (1..parts.len()).find_map(|start| by_path.get(&parts[start..].join("/"))) {
            fallbacks.push((*source, target));
        }
    }
    covered.extend(fallbacks.iter().map(|(_, target)| *target));
    let used: HashSet<usize> = fallbacks.iter().map(|(source, _)| *source).collect();
    let missing = expected
        .iter()
        .enumerate()
        .filter(|(i, path)| {
            !covered.contains(i) && (*i < target_files.len() || !target_files.iter().any(|f| f.ends_with(&format!("/{path}"))))
        })
        .map(|(_, path)| path.clone())
        .collect();
    let mut clips: Vec<(String, String, &'static str)> = sources
        .iter()
        .enumerate()
        .filter(|(i, _)| winners.contains_key(i) || !used.contains(i))
        .map(|(i, source)| match winners.get(&i) {
            Some(target) => (source.clone(), expected[*target].clone(), "mapped"),
            None => (source.clone(), source.clone(), "unmapped"),
        })
        .collect();
    clips.extend(fallbacks.iter().map(|(source, target)| (sources[*source].clone(), expected[*target].clone(), "fallback")));
    Plan { clips, missing }
}

/// Clip leaves named by the actor's behavior graphs, as lowercase paths under its `Animations`.
fn behavior_leaves(actor_root: &Path) -> Vec<String> {
    let mut leaves: Vec<String> = collect_behavior_clip_names_from_dir(&actor_root.join("Behaviors"))
        .iter()
        .map(|name| format!("{}.hkx", clip_leaf(name)).replace('\\', "/").to_lowercase())
        .filter(|leaf| !leaf.starts_with(".."))
        .collect();
    leaves.sort();
    leaves.dedup();
    leaves
}

pub(super) fn retarget_set(src_dir: &Path, from: &str, to: &str, out: &Path, map: Option<&Path>, pose: Option<&[PathBuf]>) -> Result<Value, CliError> {
    let data = data_dirs()?;
    let retargeter = load(&data, from, to, map, pose)?;
    let sources = hkx_under(src_dir);
    if sources.is_empty() {
        return Err(CliError::failed(format!("no .hkx clips under {}", src_dir.display())));
    }
    // shortcut: the target layout is read from loose extracted files only; point FO4_EXTRACTED_DIR at a full extract.
    let target_root = Path::new(data.split(';').next().unwrap_or_default()).join(actor_dir(to).map_err(CliError::failed)?);
    let target_files: Vec<String> = hkx_under(&target_root.join("Animations")).iter().map(|p| p.to_lowercase()).collect();
    let plan = translate(&sources, &target_files, &behavior_leaves(&target_root));
    let out_root: PathBuf = out.join(actor_dir(to).map_err(CliError::failed)?).join("Animations");

    let results = retarget_batch(&plan.clips, |(source, target, _)| {
        let path = src_dir.join(source);
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let result = retargeter.retarget(&bytes)?;
        write(&out_root.join(target), &result.hkx)?;
        Ok::<_, String>(result.warnings)
    });

    let (mut mapped, mut unmapped, mut failed, mut warned) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((source, target, kind), result) in plan.clips.iter().zip(results) {
        match result {
            Err(error) => failed.push(json!({"clip": source, "error": error})),
            Ok(warnings) => {
                if !warnings.is_empty() {
                    warned.push(json!({"clip": source, "warnings": warnings}));
                }
                match *kind {
                    "unmapped" => unmapped.push(json!(source)),
                    _ => mapped.push(json!({"source": source, "target": target, "fallback": *kind == "fallback"})),
                }
            }
        }
    }
    let counts = json!({
        "clips": sources.len(),
        "mapped": mapped.len(),
        "fallback": plan.clips.iter().filter(|c| c.2 == "fallback").count(),
        "unmapped": unmapped.len(),
        "missing": plan.missing.len(),
        "failed": failed.len(),
        "warned": warned.len(),
    });
    let report_path = out.join(format!("retarget_{from}_to_{to}.json"));
    let report = json!({
        "from": from,
        "to": to,
        "source_dir": src_dir.display().to_string(),
        "output_dir": out_root.display().to_string(),
        "counts": counts,
        "mapped": mapped,
        "unmapped": unmapped,
        "missing": plan.missing,
        "failed": failed,
        "warned": warned,
    });
    let text = serde_json::to_string_pretty(&report).map_err(|e| CliError::failed(e.to_string()))?;
    write(&report_path, text.as_bytes()).map_err(CliError::failed)?;
    Ok(json!({
        "from": from,
        "to": to,
        "output_dir": out_root.display().to_string(),
        "report": report_path.display().to_string(),
        "counts": counts,
        "failed": report["failed"],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn translate_prefers_longest_unique_suffix_and_reports_the_rest() {
        let sources = strings(&[
            "h2h/WalkForward.hkx",
            "weapon/huntingrifle/wpnfire.hkx",
            "1hm/idle.hkx",
            "dance.hkx",
            "huntingrifle/wpnfire.hkx",
            "idle.hkx",
        ]);
        let targets = strings(&["h2h/walkforward.hkx", "huntingrifle/wpnfire.hkx", "2hm/idle.hkx", "mt/idle.hkx", "huntingrifle/wpnreload.hkx"]);
        let leaves = strings(&["wpnfire.hkx", "getup.hkx"]);
        let plan = translate(&sources, &targets, &leaves);
        assert_eq!(
            plan.clips,
            vec![
                ("h2h/WalkForward.hkx".to_string(), "h2h/walkforward.hkx".to_string(), "mapped"),
                // Loses huntingrifle/wpnfire.hkx to the exact match below.
                ("weapon/huntingrifle/wpnfire.hkx".to_string(), "weapon/huntingrifle/wpnfire.hkx".to_string(), "unmapped"),
                // idle.hkx is ambiguous (2hm or mt), and 1hm/idle.hkx is not a base-dir clip.
                ("1hm/idle.hkx".to_string(), "1hm/idle.hkx".to_string(), "unmapped"),
                ("dance.hkx".to_string(), "dance.hkx".to_string(), "unmapped"),
                ("huntingrifle/wpnfire.hkx".to_string(), "huntingrifle/wpnfire.hkx".to_string(), "mapped"),
                // The base-dir idle.hkx fills both folders.
                ("idle.hkx".to_string(), "2hm/idle.hkx".to_string(), "fallback"),
                ("idle.hkx".to_string(), "mt/idle.hkx".to_string(), "fallback"),
            ]
        );
        assert_eq!(plan.missing, strings(&["huntingrifle/wpnreload.hkx", "getup.hkx"]));
    }
}
