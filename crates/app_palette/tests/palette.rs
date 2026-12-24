use std::path::{Path, PathBuf};
use std::time::Duration;

use app_palette::adjust::{AdjustParams, adjust_row};
use app_palette::app::{FROM_RESULT, PaletteApp};
use ndarray::Array3;
use serde_json::{Value, json};

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn parity_dir() -> PathBuf {
    PathBuf::from(std::env::var("MK_PARITY_DIR").unwrap_or_default())
}

#[test]
fn settings_round_trip_keeps_every_key() {
    let mut app = PaletteApp::default();
    let Value::Object(input) = json!({
        "last_source_path": "a.png", "last_output_path": "out", "n_zones": 9, "gradient_width": 64,
        "active_tab": "variants", "debug_preview": true, "gradient_banded": true, "paint_index": 0.25,
        "variant_remap_path": "r.png", "variant_output_path": "vo", "adjust_palette_path": "p.png",
        "adjust_output_path": "ao",
    }) else { unreachable!() };
    app.apply_settings(&input);
    assert_eq!(app.collect_settings(), input);

    app.apply_settings(&serde_json::Map::new());
    let collected = app.collect_settings();
    assert_eq!(collected["active_tab"], "auto");
    assert_eq!(collected["n_zones"], 6);
}

#[test]
fn width_change_clamps_zone_count() {
    let mut app = PaletteApp { n_zones: 30, ..PaletteApp::default() };
    app.set_gradient_width(32);
    assert_eq!(app.n_zones, 14);
    app.n_zones = 30;
    app.set_gradient_width(128);
    assert_eq!(app.n_zones, 30);
}

#[test]
fn adjust_matches_baseline() {
    if parity_missing() { return; }
    let path = parity_dir().join("a1/3d/palette/adjust.json");
    let golden: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("golden")).unwrap();
    let to_array = |v: &Value| {
        let rows = v.as_array().unwrap();
        let (h, w) = (rows.len(), rows[0].as_array().unwrap().len());
        let flat: Vec<u8> = rows
            .iter()
            .flat_map(|r| r.as_array().unwrap().iter())
            .flat_map(|px| px.as_array().unwrap().iter().map(|c| c.as_u64().unwrap() as u8))
            .collect();
        Array3::from_shape_vec((h, w, 4), flat).unwrap()
    };
    let row = to_array(&golden["row"]);
    for case in golden["cases"].as_array().unwrap() {
        let mut p = AdjustParams::default();
        for (k, v) in case["params"].as_object().unwrap() {
            let f = || v.as_f64().unwrap() as f32;
            let i = || v.as_i64().unwrap() as i32;
            match k.as_str() {
                "hue_shift" => p.hue_shift = f(),
                "sat_scale" => p.sat_scale = f(),
                "vibrance" => p.vibrance = f(),
                "val_scale" => p.val_scale = f(),
                "temperature" => p.temperature = f(),
                "tint" => p.tint = f(),
                "luminosity" => p.luminosity = f(),
                "exposure" => p.exposure = f(),
                "brightness" => p.brightness = f(),
                "contrast" => p.contrast = f(),
                "gamma" => p.gamma = f(),
                "input_black" => p.input_black = i(),
                "input_white" => p.input_white = i(),
                "output_black" => p.output_black = i(),
                "output_white" => p.output_white = i(),
                "overlay_strength" => p.overlay_strength = f(),
                "overlay_mode" => p.overlay_mode = v.as_u64().unwrap() as usize,
                "overlay_color" => {
                    let c = v.as_array().unwrap();
                    p.overlay_color = [0, 1, 2].map(|i| c[i].as_f64().unwrap() as f32);
                }
                other => panic!("unknown param {other}"),
            }
        }
        let actual = adjust_row(&row, &p);
        let expected = to_array(&case["out"]);
        let worst = actual.iter().zip(expected.iter()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        // float32 pow/sqrt last-ulp differences can flip a .5 rounding
        assert!(worst <= 1, "{:?}: max diff {worst}", case["params"]);
    }
}

fn write_source(dir: &Path) -> PathBuf {
    let img = image::RgbaImage::from_fn(48, 32, |x, y| {
        let band = (x / 16) as u8;
        let shade = (y / 4) as u8 * 6;
        match band {
            0 => image::Rgba([200 - shade, 30, 30, 255]),
            1 => image::Rgba([30, 180 - shade, 40, 255]),
            _ => image::Rgba([40, 50, 220 - shade, 255]),
        }
    });
    let path = dir.join("armor_d.png");
    img.save(&path).unwrap();
    path
}

fn wait_for_result(app: &mut PaletteApp) {
    for _ in 0..2000 {
        app.poll_job();
        if app.job.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("auto run did not finish");
}

#[test]
fn auto_save_variants_and_adjust_flow() {
    let dir = tempfile::tempdir().unwrap();
    let src = write_source(dir.path());
    let out = dir.path().join("out");
    let mut app = PaletteApp { n_zones: 3, ..PaletteApp::default() };

    app.run_auto();
    assert_eq!(app.error_msg, "Select a valid source texture first.");
    app.set_source(src.to_string_lossy().into_owned());
    app.output_path = out.to_string_lossy().into_owned();
    app.run_auto();
    wait_for_result(&mut app);
    assert_eq!(app.error_msg, "");
    assert_eq!(app.status_msg, "Done — 3 zones");

    let written = app.save(true, true);
    assert_eq!(written, vec![out.join("armor_remap_d.png"), out.join("armor_grad_d.png")]);
    assert!(written.iter().all(|p| p.is_file()));

    app.load_remap_from_file(&written[0].to_string_lossy());
    assert_eq!(app.variant_zones.as_ref().unwrap().len(), 3);
    app.add_variant(&src.to_string_lossy());
    app.add_variant(&src.to_string_lossy());
    app.build_variant_gradient();
    assert_eq!(app.variant_gradient.as_ref().unwrap().dim(), (8, 32, 4));
    assert_eq!(app.save_variant_gradient(), Some(out.join("armor_grad_d.png")));

    app.use_result_for_variants();
    assert_eq!(app.remap_path, FROM_RESULT);
    assert!(app.variants.is_empty());

    app.use_result_for_adjust();
    assert_eq!(app.adjust_palette_count(), 1);
    app.adjust.params.hue_shift = 90.0;
    app.append_adjust_palette();
    assert_eq!((app.adjust_palette_count(), app.adjust.base_index), (2, 1));
    app.adjust.output_path = dir.path().join("adj").to_string_lossy().into_owned();
    assert_eq!(app.save_adjust_palette(), Some(dir.path().join("adj").join("armor_d_hsv.png")));

    app.set_adjust_palette(Array3::zeros((3, 32, 4)), "x.png");
    assert_eq!(app.error_msg, "Palette height must be a multiple of 4 pixels.");
}

#[test]
fn manual_zones_regenerate_from_reordered_list() {
    let dir = tempfile::tempdir().unwrap();
    let src = write_source(dir.path());
    let mut app = PaletteApp { n_zones: 3, ..PaletteApp::default() };
    app.set_source(src.to_string_lossy().into_owned());
    app.detect_manual_zones();
    assert_eq!(app.manual_zones.len(), 3);
    app.manual_zones.swap(0, 2);
    app.run_manual();
    let result = app.result.as_ref().expect("manual result");
    assert_eq!(result.remap.dim(), (32, 48));
    assert_eq!(result.zones.len(), 3);
}

#[test]
fn out_of_range_adjust_base_index_does_not_panic() {
    let mut app = PaletteApp::default();
    app.set_adjust_palette(Array3::zeros((8, 32, 4)), "x.png");
    app.adjust.base_index = 99;
    app.refresh_adjust_preview();
    assert!(app.adjust.preview.is_none());
    app.adjust.base_index = 1;
    app.refresh_adjust_preview();
    assert!(app.adjust.preview.is_some());
}
