//! `modkit cloth` against the baseline tool on a small temp fixture (a blank FO4 NIF carrying the havok crate's
//! synthetic cape cloth). Skipped when the baseline checkout is absent (set `MK_BASELINE_DIR` to override).
//! `template apply` and `region generate` are not compared: the baseline tool always fails there (stale native API
//! signature, unbound name), so they are checked on their own.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn baseline_dir() -> Option<PathBuf> {
    let dir = std::env::var("MK_BASELINE_DIR").ok()?;
    Path::new(&dir).join("cli").is_dir().then(|| PathBuf::from(dir))
}

fn finish(out: std::process::Output) -> Run {
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        stderr: String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    }
}

fn rust(dir: &Path, args: &[&str]) -> Run {
    finish(Command::new(env!("CARGO_BIN_EXE_modkit")).args(args).current_dir(dir).output().unwrap())
}

fn baseline(baseline: &Path, dir: &Path, args: &[&str]) -> Run {
    finish(
        Command::new("uv")
            .args(["run", "--project"])
            .arg(baseline)
            .args(["python", "-m", "cli.main"])
            .args(args)
            .current_dir(dir)
            .env("PYTHONPATH", baseline)
            .output()
            .unwrap(),
    )
}

fn workdir() -> tempfile::TempDir {
    let blank = nif_core_native::model::NifFile::new("fo4").to_bytes().unwrap();
    let cape = nif_core_native::cloth::pack_cloth_blob(&blank, &havok_native::test_support::cape_cloth_hkx()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("cape.nif"), cape).unwrap();
    dir
}

fn same(args: &[&str], files: &[&str], prepare: impl Fn(&Path)) {
    let Some(baseline_root) = baseline_dir() else { return };
    let (a, b) = (workdir(), workdir());
    prepare(a.path());
    prepare(b.path());
    let mut full = vec!["cloth"];
    full.extend_from_slice(args);
    let (got, want) = (rust(a.path(), &full), baseline(&baseline_root, b.path(), &full));
    assert_eq!(got.code, want.code, "exit code for {args:?}\nrust: {}\nbaseline: {}", got.stderr, want.stderr);
    assert_eq!(got.stdout, want.stdout, "stdout for {args:?}");
    assert_eq!(got.stderr, want.stderr, "stderr for {args:?}");
    for file in files {
        let (g, w) = (std::fs::read(a.path().join(file)).unwrap(), std::fs::read(b.path().join(file)).unwrap());
        assert!(g == w, "{file} differs for {args:?}");
    }
}

fn nothing(_: &Path) {}

fn with_hkx_and_setup(dir: &Path) {
    let fmt = |args: &[&str]| assert_eq!(rust(dir, args).code, 0);
    fmt(&["cloth", "extract", "cape.nif", "-o", "cape.hkx"]);
    fmt(&["cloth", "import", "cape.nif", "-o", "setup.json"]);
}

#[test]
fn read_only_leaves_match_baseline() {
    same(&["inspect", "cape.nif"], &[], nothing);
    same(&["validate", "cape.nif"], &[], nothing);
    same(&["template", "list"], &[], nothing);
    same(&["template", "show", "Cape"], &[], nothing);
    same(&["template", "show", "Nope"], &[], nothing);
    same(&["region", "topologies"], &[], nothing);
    same(&["region", "show", "thin_cloth"], &[], nothing);
    same(&["region", "show", "nope"], &[], nothing);
}

#[test]
fn writing_leaves_match_baseline() {
    same(&["extract", "cape.nif", "-o", "out/cape.hkx"], &["out/cape.hkx"], nothing);
    same(&["import", "cape.nif", "-o", "setup.json"], &["setup.json"], nothing);
    same(&["pack", "cape.hkx", "--into", "cape.nif", "-o", "packed.nif"], &["packed.nif"], with_hkx_and_setup);
    // Bake writes the vanilla FO4 cloth structure, which the baseline tool's bake does not, so it is
    // only checked on its own.
    for extra in [&[][..], &["--material", "Silk"][..]] {
        let dir = workdir();
        with_hkx_and_setup(dir.path());
        let mut args = vec!["cloth", "bake", "setup.json", "--into", "cape.nif", "-o", "baked.nif"];
        args.extend_from_slice(extra);
        let got = rust(dir.path(), &args);
        assert_eq!(got.code, 0, "{args:?}: {}", got.stderr);
        assert!(got.stdout.starts_with("Baked setup.json: 1 sim cloth(s), "), "{}", got.stdout);
        assert!(dir.path().join("baked.nif").is_file());
    }
    same(
        &["tweak", "cape.nif", "-o", "t.nif", "--mass", "0.08", "--stiffness-scale", "0.5", "--gravity-z", "-400"],
        &["t.nif"],
        nothing,
    );
    same(
        &["tweak", "cape.nif", "-o", "t.nif", "--damping", "0.2", "--substeps", "3", "--iterations", "5"],
        &["t.nif"],
        nothing,
    );
    same(
        &["tweak", "cape.nif", "-o", "t.nif", "--radius", "0.5", "--friction", "0.3", "--capsule-radius-scale", "1.5"],
        &["t.nif"],
        nothing,
    );
    same(&["tweak", "cape.nif", "-o", "t.nif", "--stiffness-scale", "0.3", "--stiffness-class", "bend"], &["t.nif"], nothing);
    same(&["tweak", "cape.nif", "-o", "t.nif"], &[], nothing);
}

#[test]
fn solve_matches_baseline_apart_from_timing() {
    let Some(root) = baseline_dir() else { return };
    let (a, b) = (workdir(), workdir());
    let args = ["cloth", "solve", "cape.nif", "-n", "20", "--wind", "100", "0", "0", "-o"];
    for (name, ext) in [("obj", "obj"), ("csv", "csv")] {
        let out = format!("trace.{ext}");
        let mut full = args.to_vec();
        full.push(&out);
        let (got, want) = (rust(a.path(), &full), baseline(&root, b.path(), &full));
        assert_eq!(got.code, want.code, "{name}");
        let stable = |r: &Run| r.stdout.lines().take(2).chain(r.stdout.lines().last()).map(String::from).collect::<Vec<_>>();
        assert_eq!(stable(&got), stable(&want), "{name}");
        assert_eq!(
            std::fs::read_to_string(a.path().join(&out)).unwrap(),
            std::fs::read_to_string(b.path().join(&out)).unwrap(),
            "{name} output"
        );
    }
}

#[test]
fn template_apply_and_region_generate_produce_valid_cloth() {
    let dir = workdir();
    let run = rust(dir.path(), &["cloth", "template", "apply", "Cape", "--into", "cape.nif", "-o", "applied.nif"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.starts_with("Applied template 'Cape' -> applied.nif"), "{}", run.stdout);
    assert_eq!(rust(dir.path(), &["cloth", "inspect", "applied.nif"]).code, 0);

    std::fs::write(
        dir.path().join("region.json"),
        r#"{"name":"R","positions":[[0,0,0,0],[1,0,0,0],[0,1,0,0],[1,1,0,0]],"triangles":[[0,1,2],[1,3,2]],"fixed_indices":[0]}"#,
    )
    .unwrap();
    let run = rust(
        dir.path(),
        &["cloth", "region", "generate", "region.json", "--into", "cape.nif", "-o", "region.nif", "--bone-rows", "2", "--bone-cols", "2"],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("Region 'R': 4 particles, 2 triangles, 1 fixed"), "{}", run.stdout);
    let inspected = rust(dir.path(), &["cloth", "inspect", "region.nif"]);
    assert_eq!(inspected.code, 0, "{}", inspected.stderr);
    assert!(inspected.stdout.contains("\"total_particles\":4"), "{}", inspected.stdout);
}

#[test]
fn dump_matches_baseline() {
    let Some(root) = baseline_dir() else { return };
    let (a, b) = (workdir(), workdir());
    let args = ["cloth", "dump", "cape.nif"];
    let (got, want) = (rust(a.path(), &args), baseline(&root, b.path(), &args));
    assert_eq!(got.code, want.code);
    assert_eq!(got.stdout, want.stdout);
}
