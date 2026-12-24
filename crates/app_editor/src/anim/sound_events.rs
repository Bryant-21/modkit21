//! Sound text keys on NiControllerSequence: a cue resolves to a sound path in loose dirs, then archives,
//! is decoded to WAV and played through the shared inline player.

use std::fs;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use bsarchive_native::manager::BA2Manager;
use indexmap::IndexMap;
use sha1::{Digest, Sha1};
use ui_kit::audio_player::InlineAudioPlayer;

const MAX_CACHE: usize = 256;

/// The cue of a `Sound: <cue>` text key, case-insensitive and trimmed.
pub fn parse_sound_text_key(value: &str) -> Option<String> {
    let trimmed = value.trim_start();
    let prefix = trimmed.get(..5).filter(|p| p.eq_ignore_ascii_case("sound"))?;
    let rest = trimmed[prefix.len()..].trim_start().strip_prefix(':')?;
    let cue = rest.trim();
    (!cue.is_empty()).then(|| cue.to_owned())
}

pub fn format_sound_text_key(cue: &str) -> String {
    format!("Sound: {}", cue.trim())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSound {
    pub cue: String,
    pub path: Option<PathBuf>,
    pub error: String,
}

impl ResolvedSound {
    fn found(cue: &str, path: PathBuf) -> Self {
        Self { cue: cue.into(), path: Some(path), error: String::new() }
    }
    fn failed(cue: &str, error: String) -> Self {
        Self { cue: cue.into(), path: None, error }
    }
}

/// Where archived audio comes from; `BA2Manager` in the app, a map in tests.
pub trait ArchiveLookup {
    fn find_file(&mut self, path: &str) -> Option<Vec<u8>>;
    fn archive_count(&self) -> usize;
}

impl ArchiveLookup for BA2Manager {
    fn find_file(&mut self, path: &str) -> Option<Vec<u8>> {
        self.find(path).unwrap_or_else(|e| {
            log::debug!("Archive sound lookup failed for {path}: {e}");
            None
        })
    }
    fn archive_count(&self) -> usize {
        BA2Manager::archive_count(self)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SoundContext {
    pub game_id: String,
    /// Texture-style loose dirs, or `fallback_audio_dirs` when there are none.
    pub loose_dirs: Vec<PathBuf>,
    pub preview_dir: PathBuf,
}

impl SoundContext {
    pub fn new(game_id: &str, loose_dirs: Vec<PathBuf>) -> Self {
        Self {
            game_id: game_id.into(),
            loose_dirs: loose_dirs.into_iter().filter(|d| d.is_dir()).collect(),
            preview_dir: std::env::temp_dir().join("modkit21_nif_sound_preview"),
        }
    }
}

fn push_unique(dirs: &mut Vec<PathBuf>, p: PathBuf) {
    if !dirs.contains(&p) {
        dirs.push(p);
    }
}

fn push_with_data(dirs: &mut Vec<PathBuf>, p: &Path) {
    push_unique(dirs, p.to_path_buf());
    if p.join("Data").is_dir() {
        push_unique(dirs, p.join("Data"));
    }
}

/// Loose dirs when no texture dirs are configured: additional paths (+Data), the NIF's folder and
/// its `Data` ancestor, then the extracted game dir.
pub fn fallback_audio_dirs(additional: &[PathBuf], nif_path: Option<&Path>, extracted_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for p in additional {
        push_with_data(&mut dirs, p);
    }
    if let Some(dir) = nif_path.and_then(Path::parent) {
        push_unique(&mut dirs, dir.to_path_buf());
        for ancestor in dir.ancestors().skip(1).take(8) {
            if ancestor.parent().is_none() {
                break;
            }
            if ancestor.file_name().is_some_and(|n| n.eq_ignore_ascii_case("data")) && ancestor.join("Meshes").is_dir() {
                push_unique(&mut dirs, ancestor.to_path_buf());
                break;
            }
        }
    }
    if let Some(extracted) = extracted_dir.filter(|d| d.is_dir()) {
        push_with_data(&mut dirs, extracted);
    }
    dirs.retain(|d| d.is_dir());
    dirs
}

type FileKey = (PathBuf, u128, u64);
type CacheKey = (String, String, Vec<PathBuf>, Option<usize>);

/// LRU cache of resolved cues, keyed by everything that can change the answer; also caches WAV previews.
#[derive(Default)]
pub struct SoundResolver {
    resolutions: IndexMap<CacheKey, ResolvedSound>,
    wav_previews: IndexMap<FileKey, PathBuf>,
}

fn file_key(path: &Path) -> FileKey {
    let meta = fs::metadata(path).ok();
    let mtime = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    (path.to_path_buf(), mtime, meta.map_or(0, |m| m.len()))
}

/// A hit moves to the back; entries failing `valid` are dropped.
fn lru_get<K: Hash + Eq + Clone, V: Clone>(cache: &mut IndexMap<K, V>, key: &K, valid: impl Fn(&V) -> bool) -> Option<V> {
    let value = cache.shift_remove(key).filter(valid)?;
    cache.insert(key.clone(), value.clone());
    Some(value)
}

fn lru_put<K: Hash + Eq, V>(cache: &mut IndexMap<K, V>, key: K, value: V) {
    cache.shift_remove(&key);
    cache.insert(key, value);
    while cache.len() > MAX_CACHE {
        cache.shift_remove_index(0);
    }
}

impl SoundResolver {
    pub fn clear(&mut self) {
        self.resolutions.clear();
        self.wav_previews.clear();
    }

    pub fn resolve(&mut self, cue: &str, ctx: &SoundContext, mut archives: Option<&mut dyn ArchiveLookup>) -> ResolvedSound {
        let cue = cue.trim();
        if cue.is_empty() {
            return ResolvedSound::failed(cue, "Empty sound cue".into());
        }
        let key: CacheKey = (
            cue.to_lowercase(),
            ctx.game_id.clone(),
            ctx.loose_dirs.clone(),
            archives.as_ref().map(|a| a.archive_count()),
        );
        if let Some(hit) = lru_get(&mut self.resolutions, &key, |r| r.path.as_ref().is_none_or(|p| p.is_file())) {
            return hit;
        }

        let candidates = [cue.to_owned()];
        let mut found = candidates.iter().find_map(|p| ctx.loose_dirs.iter().find_map(|dir| resolve_audio_path(dir, p)));
        if found.is_none()
            && let Some(archives) = archives.as_deref_mut()
        {
            found = candidates.iter().find_map(|p| resolve_archive_audio_path(archives, p, &ctx.preview_dir));
        }
        let resolved = match found {
            Some(path) => ResolvedSound::found(cue, path),
            None => ResolvedSound::failed(cue, format!("Sound asset not found for {cue}")),
        };
        lru_put(&mut self.resolutions, key, resolved.clone());
        resolved
    }

    pub fn play(&mut self, cue: &str, ctx: &SoundContext, archives: Option<&mut dyn ArchiveLookup>, player: &mut InlineAudioPlayer) -> ResolvedSound {
        let mut resolved = self.resolve(cue, ctx, archives);
        let Some(path) = resolved.path.clone() else { return resolved };
        let result = self
            .to_wav_for_preview(&path, &ctx.preview_dir, |src, out| audio_native::extract::decode_to_wav(src, out, false, None))
            .and_then(|wav| player.load_file(&wav, cue))
            .and_then(|()| player.play(Some(0.0)));
        if let Err(e) = result {
            log::warn!("Failed to play sound cue {cue}: {e}");
            resolved.error = e;
        }
        resolved
    }

    /// `.wav` passes through; anything else decodes once per (path, mtime, size).
    pub fn to_wav_for_preview(&mut self, path: &Path, preview_dir: &Path, decode: impl FnOnce(&Path, &Path) -> Result<PathBuf, String>) -> Result<PathBuf, String> {
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) {
            return Ok(path.to_path_buf());
        }
        let key = file_key(path);
        if let Some(hit) = lru_get(&mut self.wav_previews, &key, |p| p.is_file()) {
            return Ok(hit);
        }
        let out_dir = preview_dir.join("wav").join(digest16(&path.to_string_lossy()));
        fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
        let wav = decode(path, &out_dir)?;
        lru_put(&mut self.wav_previews, key, wav.clone());
        Ok(wav)
    }
}

fn digest16(text: &str) -> String {
    Sha1::digest(text.to_lowercase().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Relative paths to try for a sound path: with and without a `Sound/` root, then `.xwm`/`.wav`/`.fuz`.
pub fn audio_path_candidates(sound_path: &str) -> Vec<String> {
    let mut rel = sound_path.replace('\\', "/").trim().trim_matches('"').trim_matches('\'').to_owned();
    if rel.is_empty() {
        return Vec::new();
    }
    for prefix in ["data/", "./"] {
        if rel.to_lowercase().starts_with(prefix) {
            rel = rel[prefix.len()..].to_owned();
        }
    }
    let mut roots = vec![rel.clone()];
    if !rel.to_lowercase().starts_with("sound/") {
        roots.push(format!("Sound/{rel}"));
    }
    let mut out: Vec<String> = Vec::new();
    for root in roots {
        let path = Path::new(&root);
        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
        let suffixes: Vec<String> = match ext.as_deref() {
            Some(e) if e.eq_ignore_ascii_case("wav") => vec!["xwm".into(), "wav".into(), "fuz".into()],
            Some(e) => vec![e.into(), "xwm".into(), "wav".into(), "fuz".into()],
            None => vec![String::new(), "xwm".into(), "wav".into(), "fuz".into()],
        };
        for suffix in suffixes {
            let candidate = path.with_extension(&suffix).to_string_lossy().replace('\\', "/");
            if !candidate.is_empty() && !out.iter().any(|c| c.eq_ignore_ascii_case(&candidate)) {
                out.push(candidate);
            }
        }
    }
    out
}

fn resolve_audio_path(base: &Path, sound_path: &str) -> Option<PathBuf> {
    audio_path_candidates(sound_path).iter().find_map(|rel| case_insensitive_resolve(base, rel))
}

fn case_insensitive_resolve(base: &Path, rel: &str) -> Option<PathBuf> {
    let direct = base.join(rel);
    if direct.is_file() {
        return Some(direct);
    }
    let mut current = base.to_path_buf();
    for segment in rel.split('/').filter(|s| !s.is_empty()) {
        let child = fs::read_dir(&current).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(segment))?;
        current = child.path();
    }
    current.is_file().then_some(current)
}

fn resolve_archive_audio_path(archives: &mut dyn ArchiveLookup, sound_path: &str, preview_dir: &Path) -> Option<PathBuf> {
    audio_path_candidates(sound_path).into_iter().find_map(|rel| {
        let data = archives.find_file(&rel)?;
        let suffix = Path::new(&rel).extension().map_or_else(|| "xwm".into(), |e| e.to_string_lossy().into_owned());
        let out = preview_dir.join(format!("archive-{}.{suffix}", digest16(&rel)));
        if let Err(e) = fs::create_dir_all(preview_dir).and_then(|()| fs::write(&out, data)) {
            log::debug!("Archive sound preview write failed: {e}");
            return None;
        }
        Some(out)
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn parses_sound_keys() {
        assert_eq!(parse_sound_text_key("  sound : Door Open  ").as_deref(), Some("Door Open"));
        assert_eq!(parse_sound_text_key("Sound:"), None);
        assert_eq!(parse_sound_text_key("start"), None);
        assert_eq!(format_sound_text_key(" X "), "Sound: X");
    }

    #[test]
    fn cue_resolves_as_a_loose_path_and_rechecks_vanished_hits() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("extracted");
        fs::create_dir_all(data.join("sound/fx/door")).unwrap();
        fs::write(data.join("sound/fx/door/open.xwm"), b"xwm").unwrap();
        let ctx = SoundContext::new("fo4", vec![data.clone()]);
        let mut resolver = SoundResolver::default();
        let hit = resolver.resolve(r"FX\Door\Open.wav", &ctx, None);
        let found = hit.path.unwrap().to_string_lossy().replace('\\', "/").to_lowercase();
        assert_eq!(found, data.join("sound/fx/door/open.xwm").to_string_lossy().replace('\\', "/").to_lowercase());

        fs::remove_file(data.join("sound/fx/door/open.xwm")).unwrap();
        let miss = resolver.resolve(r"FX\Door\Open.wav", &ctx, None);
        assert_eq!(miss.error, r"Sound asset not found for FX\Door\Open.wav", "a cached path that vanished is re-resolved");
    }

    struct MapArchive(HashMap<String, Vec<u8>>, usize);
    impl ArchiveLookup for MapArchive {
        fn find_file(&mut self, path: &str) -> Option<Vec<u8>> {
            self.1 += 1;
            self.0.get(&path.to_lowercase()).cloned()
        }
        fn archive_count(&self) -> usize {
            1
        }
    }

    #[test]
    fn archive_fallback_writes_preview_and_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = SoundContext::new("fo4", Vec::new());
        ctx.preview_dir = tmp.path().join("preview");
        let mut archive = MapArchive(HashMap::from([("sound/fx/door/open.xwm".to_owned(), b"RIFF".to_vec())]), 0);
        let mut resolver = SoundResolver::default();
        let path = resolver.resolve(r"FX\Door\Open.wav", &ctx, Some(&mut archive)).path.unwrap();
        assert!(path.starts_with(&ctx.preview_dir) && path.extension().unwrap() == "xwm");
        assert_eq!(fs::read(&path).unwrap(), b"RIFF");
        let lookups = archive.1;
        resolver.resolve(r"fx\door\open.wav", &ctx, Some(&mut archive));
        assert_eq!(archive.1, lookups, "second resolve is served from the cache");
    }

    #[test]
    fn wav_preview_is_cached_per_source() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a.xwm");
        fs::write(&src, b"x").unwrap();
        let mut resolver = SoundResolver::default();
        let mut calls = 0;
        let mut decode = |_: &Path, out: &Path| {
            calls += 1;
            let wav = out.join("a.wav");
            fs::write(&wav, b"wav").map_err(|e| e.to_string())?;
            Ok(wav)
        };
        let first = resolver.to_wav_for_preview(&src, tmp.path(), &mut decode).unwrap();
        let second = resolver.to_wav_for_preview(&src, tmp.path(), &mut decode).unwrap();
        assert_eq!((first, calls), (second, 1));
        let wav = tmp.path().join("b.wav");
        assert_eq!(resolver.to_wav_for_preview(&wav, tmp.path(), |_, _| unreachable!()).unwrap(), wav);
    }

    #[test]
    fn fallback_dirs_find_nif_data_ancestor() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Mod/Data");
        fs::create_dir_all(data.join("Meshes/Sub")).unwrap();
        let nif = data.join("Meshes/Sub/x.nif");
        assert_eq!(fallback_audio_dirs(&[], Some(&nif), None), [data.join("Meshes/Sub"), data]);
    }
}
