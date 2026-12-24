use std::path::PathBuf;
use std::sync::OnceLock;

use app_materials::document::FileType;
use app_materials::preview::MaterialPreview;
use renderer::{AssetContext, GameId, Gpu, SceneRenderer, read_rgba};
use serde_json::{Map, Value};

const SIZE: u32 = 320;
const CHANNEL_TOLERANCE: u8 = 8;
const MAX_DIFFERING_FRACTION: f64 = 0.005;

// Concurrent Gpu::headless() calls in one process stall on this driver (renderer tests/common).
fn headless_gpu() -> Option<Gpu> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    GPU.get_or_init(|| {
        Gpu::headless()
            .map_err(|e| eprintln!("skipping GPU test: {e}"))
            .ok()
    })
    .clone()
}

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn parity() -> PathBuf {
    PathBuf::from(
        std::env::var("MK_PARITY_DIR").unwrap_or_default(),
    )
}

fn fields(case: &str) -> (FileType, i32, Map<String, Value>) {
    let path = parity()
        .join("a1/3d/materials/golden")
        .join(format!("{case}.json"));
    let Value::Object(mut map) =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    else {
        panic!("{case}: not an object")
    };
    let file_type = FileType::parse(map.remove("file_type").unwrap().as_str().unwrap()).unwrap();
    let version = map.remove("version").unwrap().as_i64().unwrap() as i32;
    (file_type, version, map)
}

#[test]
// `MK_BLESS=1` re-captures the baseline.
fn preview_renders_and_status_match_baseline() {
    if parity_missing() { return; }
    let Some(gpu) = headless_gpu() else { return };
    let root = parity().join("a1/3d/materials/preview");
    let status: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("status.json")).unwrap()).unwrap();
    let assets = AssetContext {
        texture_dirs: vec![parity().join("u2/fixture/fo4")],
        archives: Vec::new(),
        game: GameId::Fo4,
    };
    let out = std::env::temp_dir().join("app_materials_preview");
    std::fs::create_dir_all(&out).unwrap();
    let mut failures = Vec::new();
    for case in [
        "cryo_gun_01.bgsm",
        "smoketrail.bgem",
        "sample_v22.bgsm",
        "new_bgsm",
    ] {
        let (file_type, version, fields) = fields(case);
        let mut preview = MaterialPreview::default();
        let mut renderer = SceneRenderer::new(&gpu);
        renderer.ensure_fbo(&gpu, SIZE, SIZE);
        for _ in 0..2 {
            preview.prepare(
                &gpu,
                &mut renderer,
                "fo4",
                file_type,
                version,
                &fields,
                &assets,
                0.0,
            );
            renderer.render(&gpu, &preview.camera, &preview.lighting);
        }
        let expected: Vec<String> = status[case]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().replace('\\', "/"))
            .collect();
        let actual: Vec<String> = preview
            .status_lines
            .iter()
            .map(|l| l.replace('\\', "/"))
            .collect();
        assert_eq!(actual, expected, "{case} status");

        // The baseline frame renders an FO76 material like new_bgsm; this port draws real FO76 shading. Status lines are still checked.
        if case == "sample_v22.bgsm" {
            continue;
        }
        let actual_path = out.join(format!("{case}.png"));
        read_rgba(&gpu, renderer.color_texture().unwrap())
            .unwrap()
            .save(&actual_path)
            .unwrap();
        let golden = root.join(format!("{case}.png"));
        if std::env::var_os("MK_BLESS").is_some() {
            std::fs::copy(&actual_path, &golden).unwrap();
            eprintln!("blessed {}", golden.display());
            continue;
        }
        let diff = parity::diff_png(
            &golden,
            &actual_path,
            CHANNEL_TOLERANCE,
        )
        .unwrap();
        let fraction = diff.differing_pixels as f64 / f64::from(SIZE * SIZE);
        eprintln!(
            "{case}: {:.3}% differ, max delta {}",
            fraction * 100.0,
            diff.max_channel_delta
        );
        if fraction > MAX_DIFFERING_FRACTION {
            failures.push(format!(
                "{case}: {:.3}% differ, first at {:?}",
                fraction * 100.0,
                diff.first_difference
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "preview parity failed ({}):\n{}",
        out.display(),
        failures.join("\n")
    );
}
