//! Build receipt baked in by build.rs. An executable is fresh when the workspace HEAD matches the commit
//! it was built from.

use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

pub const VERSION: &str = env!("MODKIT_VERSION");
const GIT_REVISION: &str = env!("MODKIT_GIT_REVISION");
const BUILT_AT: &str = env!("MODKIT_BUILT_AT");

pub fn receipt() -> Value {
    json!({
        "built_at": BUILT_AT,
        "git_revision": if GIT_REVISION.is_empty() { Value::Null } else { json!(GIT_REVISION) },
        "version": VERSION,
    })
}

pub fn workspace_revision(root: &Path) -> Option<String> {
    let out = Command::new("git").args(["rev-parse", "HEAD"]).current_dir(root).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// "current" / "stale" when both revisions are known, else "unknown".
pub fn freshness(root: &Path) -> &'static str {
    match (workspace_revision(root), GIT_REVISION) {
        (Some(head), built) if !built.is_empty() => if head == built { "current" } else { "stale" },
        _ => "unknown",
    }
}
