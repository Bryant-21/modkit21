use std::path::{Path, PathBuf};

/// Copies `target` to `<target>.bak`, or `<target>.bak-<timestamp>` when that exists. A missing
/// target needs no backup; a failed copy is an error so the save does not go ahead.
pub fn make_backup(target: &Path) -> std::io::Result<Option<PathBuf>> {
    if !target.is_file() {
        return Ok(None);
    }
    let with_suffix = |suffix: &str| {
        let mut name = target.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let mut bak = with_suffix(".bak");
    if bak.exists() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        bak = with_suffix(&format!(".bak-{}-{:06}", now.as_secs(), now.subsec_micros()));
    }
    std::fs::copy(target, &bak)?;
    log::info!("Backup: {} -> {}", target.display(), bak.display());
    Ok(Some(bak))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_backup_is_bak_then_timestamped() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("A.esp");
        assert_eq!(make_backup(&target).unwrap(), None);
        std::fs::write(&target, b"one").unwrap();
        assert_eq!(make_backup(&target).unwrap().unwrap(), dir.path().join("A.esp.bak"));
        std::fs::write(&target, b"two").unwrap();
        let second = make_backup(&target).unwrap().unwrap();
        assert!(second.file_name().unwrap().to_string_lossy().starts_with("A.esp.bak-"));
        assert_eq!(std::fs::read(second).unwrap(), b"two");
        assert_eq!(std::fs::read(dir.path().join("A.esp.bak")).unwrap(), b"one");
    }
}
