//! File-backed sessions that persist between CLI invocations (`~/.modkit/sessions/<id>/`). The nif group
//! stores its working NIF as `state.nif`; this module only owns layout, metadata and expiry.

use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub fn session_root() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    home.join(".modkit").join("sessions")
}

fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

pub struct SessionStore {
    root: PathBuf,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self { root: session_root() }
    }
}

impl SessionStore {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn dir(&self, sid: &str) -> PathBuf {
        self.root.join(sid)
    }

    pub fn state_path(&self, sid: &str) -> PathBuf {
        self.dir(sid).join("state.nif")
    }

    /// Creates a session, lets `save_state` write `state.nif`, and returns the new 8-hex-char id.
    pub fn open(&self, original_path: &str, save_state: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<String> {
        let sid = new_session_id();
        fs::create_dir_all(self.dir(&sid))?;
        save_state(&self.state_path(&sid))?;
        // Older modkit builds expire sessions by `created` and delete those without it.
        fs::write(self.dir(&sid).join("meta.json"), json!({"path": original_path, "created": now_secs()}).to_string())?;
        Ok(sid)
    }

    /// Returns `(state path, original path)`; errors with NotFound when the session has no state.
    pub fn load(&self, sid: &str) -> io::Result<(PathBuf, String)> {
        let state = self.state_path(sid);
        if !state.is_file() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("No session '{sid}'")));
        }
        let original = fs::read_to_string(self.dir(sid).join("meta.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|meta| meta["path"].as_str().map(String::from))
            .unwrap_or_default();
        Ok((state, original))
    }

    pub fn close(&self, sid: &str) -> bool {
        fs::remove_dir_all(self.dir(sid)).is_ok()
    }

    /// Goes by the folder dates, which come with the listing: this runs before every `nif` command, and antivirus
    /// scans each meta.json that is opened.
    pub fn cleanup_stale(&self) {
        let Ok(entries) = fs::read_dir(&self.root) else { return };
        for entry in entries.flatten() {
            let Ok(folder) = entry.metadata() else { continue };
            let age = folder.modified().ok().and_then(|m| m.elapsed().ok());
            if folder.is_dir() && age.is_some_and(|a| a > MAX_AGE) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

fn new_session_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mix = nanos ^ (u128::from(std::process::id()) << 64) ^ (&nanos as *const u128 as u128);
    format!("{:08x}", (mix.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_load_close_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::at(dir.path());
        let sid = store.open("C:/in.nif", |p| fs::write(p, b"nif")).unwrap();
        assert_eq!(sid.len(), 8);
        let (state, original) = store.load(&sid).unwrap();
        assert_eq!((fs::read(state).unwrap(), original.as_str()), (b"nif".to_vec(), "C:/in.nif"));
        assert!(store.close(&sid) && store.load(&sid).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_removes_only_expired() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::at(dir.path());
        let fresh = store.open("a", |p| fs::write(p, b"")).unwrap();
        let old = store.open("b", |p| fs::write(p, b"")).unwrap();
        let old_dir = fs::File::options().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir.path().join(&old));
        old_dir.unwrap().set_modified(UNIX_EPOCH).unwrap();
        store.cleanup_stale();
        assert!(store.load(&fresh).is_ok() && store.load(&old).is_err());
    }
}
