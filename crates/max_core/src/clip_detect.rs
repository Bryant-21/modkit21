//! Works out which skeleton a clip was authored for.
//!
//! Vanilla clips carry no per-track bone names (`trackName` is empty on every track; tracks are
//! bound by index), so "track name overlap" has nothing to read. What does identify the skeleton
//! is that most bones don't translate: a track's first-frame translation equals that bone's
//! reference translation on the right skeleton only.

use havok_native::animation::clip::extract_clip;
use havok_native::animation::parsers::SkeletonRecord;
use havok_native::api::havok_hkx_to_xml;

const TOLERANCE: f32 = 0.3;
const MIN_SCORE: f32 = 0.5;
const MIN_LEAD: f32 = 0.05;
/// How far behind the best score a clip's own actor folder may be and still win.
const FOLDER_LEAD: f32 = 0.15;

#[derive(Debug, Clone)]
pub struct Candidate {
    pub skeleton: String,
    /// Share of the skeleton's bones the clip's tracks sit on, 0..1.
    pub score: f32,
    pub name_matches: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Detection {
    pub ranked: Vec<Candidate>,
    /// The first entry is a clear winner; otherwise the user must choose.
    pub confident: bool,
}

/// `meshes/actors/character/_1stperson/characterassets/skeleton.hkx` -> `actors/character/_1stperson/animations/`.
fn animations_folder(skeleton: &str) -> Option<String> {
    let key = skeleton.replace('\\', "/").to_lowercase();
    let start = key.find("actors/")?;
    Some(format!("{}animations/", key[start..].strip_suffix("characterassets/skeleton.hkx")?))
}

/// Ranks `skeletons` (name, record) for this clip. `clip_path` breaks ties: human 3rd person, 1st
/// person and power armor 1st person share bone proportions, so a clip fits all three.
pub fn detect_source(hkx: &[u8], clip_path: Option<&str>, skeletons: &[(String, &SkeletonRecord)]) -> Result<Detection, String> {
    let xml = havok_hkx_to_xml(hkx).map_err(|e| e.to_string())?;
    let clip = extract_clip(&xml, None).map_err(|e| e.to_string())?;
    let tracks = clip.channels.len();
    let bone_of = |track: usize| clip.track_to_bone_indices.get(track).map_or(track, |b| *b as usize);

    let mut ranked: Vec<Candidate> = skeletons
        .iter()
        .filter(|(_, skeleton)| tracks > 0 && tracks <= skeleton.bone_count && (0..tracks).all(|t| bone_of(t) < skeleton.bone_count))
        .map(|(name, skeleton)| {
            // An additive clip's translations are deltas, which fit every skeleton: only the count tells.
            let matched = if clip.is_additive {
                if tracks == skeleton.bone_count { tracks } else { 0 }
            } else {
                clip.channels
                    .iter()
                    .enumerate()
                    .filter(|(track, channel)| {
                        channel.translations.first().is_some_and(|key| {
                            let reference = skeleton.reference_pose[bone_of(*track)].t;
                            (0..3).all(|i| (key.value[i] - reference[i]).abs() < TOLERANCE)
                        })
                    })
                    .count()
            };
            Candidate {
                skeleton: name.clone(),
                score: matched as f32 / skeleton.bone_count as f32,
                name_matches: clip.original_skeleton_name.as_deref() == Some(skeleton.name.as_str()),
            }
        })
        .collect();
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));

    let path_key = clip_path.map(|p| p.replace('\\', "/").to_lowercase());
    let in_own_folder = |c: &Candidate| {
        path_key.as_deref().zip(animations_folder(&c.skeleton)).is_some_and(|(path, folder)| path.contains(&folder))
    };
    if let Some(index) = ranked.iter().position(|c| in_own_folder(c) && ranked[0].score - c.score < FOLDER_LEAD) {
        ranked.swap(0, index);
        return Ok(Detection { ranked, confident: true });
    }

    let confident = if clip.is_additive {
        ranked.iter().filter(|c| c.score > 0.0).count() == 1
    } else {
        let close: Vec<&Candidate> = ranked.iter().filter(|c| ranked[0].score - c.score < MIN_LEAD).collect();
        ranked.first().is_some_and(|best| best.score >= MIN_SCORE)
            && (close.len() == 1 || close.iter().filter(|c| c.name_matches).count() == 1)
    };
    // The recorded name only breaks ties among the close scores.
    if confident
        && let Some(index) = ranked.iter().position(|c| c.name_matches && ranked[0].score - c.score < MIN_LEAD)
    {
        ranked.swap(0, index);
    }
    Ok(Detection { ranked, confident })
}
