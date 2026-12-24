//! Recordings storage: auto-saved WAVs in `<app_root>/output`, newest ten kept.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const MAX_RECORDINGS: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub path: PathBuf,
    pub name: String,
    pub size_kb: f64,
    pub mtime: SystemTime,
}

fn wavs_by_mtime(dir: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut wavs: Vec<(PathBuf, SystemTime, u64)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "wav"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), m.modified().ok()?, m.len()))
        })
        .collect();
    wavs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    wavs
}

/// Newest first, at most [`MAX_RECORDINGS`].
pub fn list(dir: &Path) -> Vec<Recording> {
    wavs_by_mtime(dir)
        .into_iter()
        .take(MAX_RECORDINGS)
        .map(|(path, mtime, len)| Recording {
            name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            path,
            size_kb: len as f64 / 1024.0,
            mtime,
        })
        .collect()
}

/// Write `<prefix>_<YYYYmmdd_HHMMSS>.wav` and prune the oldest beyond the limit.
pub fn auto_save(dir: &Path, audio: &[f32], sample_rate: u32, prefix: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{prefix}_{}.wav", chrono::Local::now().format("%Y%m%d_%H%M%S")));
    crate::wav_io::write_pcm16(&path, audio, sample_rate)?;
    for (old, _, _) in wavs_by_mtime(dir).into_iter().skip(MAX_RECORDINGS) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

/// `Ns ago` / `Nm ago` / `Nh ago`, else `mm/dd HH:MM` local time.
pub fn age_label(mtime: SystemTime, now: SystemTime) -> String {
    let age = now.duration_since(mtime).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    if age < 60.0 {
        format!("{}s ago", age as u64)
    } else if age < 3600.0 {
        format!("{}m ago", (age / 60.0) as u64)
    } else if age < 86400.0 {
        format!("{}h ago", (age / 3600.0) as u64)
    } else {
        chrono::DateTime::<chrono::Local>::from(mtime).format("%m/%d %H:%M").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn auto_save_prunes_to_ten() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..12 {
            std::fs::write(dir.path().join(format!("old_{i:02}.wav")), b"x").unwrap();
            let t = SystemTime::now() - Duration::from_secs(1000 - i);
            std::fs::File::options().write(true).open(dir.path().join(format!("old_{i:02}.wav"))).unwrap().set_modified(t).unwrap();
        }
        let path = auto_save(dir.path(), &[0.0; 10], 44100, "rec").unwrap();
        let listed = list(dir.path());
        assert_eq!(listed.len(), 10);
        assert_eq!(listed[0].path, path);
        assert!(listed[0].name.starts_with("rec_"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 10);
        assert!(!dir.path().join("old_00.wav").exists());
    }
}
