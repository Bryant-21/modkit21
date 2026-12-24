use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

#[path = "src/timefmt.rs"]
mod timefmt;

// Read at run time: checkouts sharing one target dir reuse the compiled build script, and `env!` would keep the
// path of whichever checkout compiled it.
fn manifest_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).current_dir(manifest_dir()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    let manifest = &manifest_dir();
    let version_file = manifest.join("../../VERSION");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", version_file.display());
    // Worktrees keep HEAD outside ./.git, so ask git where it is; a commit appends to logs/HEAD.
    for git_path in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", git_path]) {
            println!("cargo:rerun-if-changed={}", manifest.join(path).display());
        }
    }
    let version = std::fs::read_to_string(&version_file).unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=MODKIT_VERSION={}", version.trim());
    println!("cargo:rustc-env=MODKIT_GIT_REVISION={}", git(&["rev-parse", "HEAD"]).unwrap_or_default());
    println!("cargo:rustc-env=MODKIT_BUILT_AT={}", timefmt::iso_utc(SystemTime::now()));
    #[cfg(windows)]
    {
        let icon = manifest.join("../../resource/icon.ico");
        let manifest = manifest.join("../../creation-lib-rs/crates/ui_kit/assets/dpi_aware.manifest");
        println!("cargo:rerun-if-changed={}", icon.display());
        println!("cargo:rerun-if-changed={}", manifest.display());
        let path = |p: &Path| p.display().to_string().replace('\\', "/");
        let rc = Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("icon.rc");
        std::fs::write(&rc, format!("1 ICON \"{}\"\n1 24 \"{}\"\n", path(&icon), path(&manifest))).expect("write icon.rc");
        embed_resource::compile(&rc, embed_resource::NONE).manifest_required().expect("embed icon and manifest");
    }
}
