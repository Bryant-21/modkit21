use std::collections::BTreeSet;
use std::path::PathBuf;

use app_cloth_maker::app::{ClothMakerApp, RecentFiles};
use app_cloth_maker::overlays::capsule::{capsule_mesh, sphere_mesh};
use app_cloth_maker::overlays::constraint::constraint_vertices;
use app_cloth_maker::overlays::particle::{mass_color, particle_rows, point_size};
use app_cloth_maker::overlays::region::{pin_triangles, region_vertices};
use app_cloth_maker::overlays::velocity::velocity_vertices;
use serde_json::Value;

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn parity() -> PathBuf {
    PathBuf::from(std::env::var("MK_PARITY_DIR").unwrap_or_default())
        .join("a1/3d/cloth_maker")
}

fn overlays_golden() -> Value {
    let g: Value =
        serde_json::from_str(&std::fs::read_to_string(parity().join("cloth_maker.json")).unwrap()).unwrap();
    g["overlays"].clone()
}

fn assert_rows<const N: usize>(actual: &[[f32; N]], expected: &Value, tol: f32, what: &str) {
    let exp = expected.as_array().unwrap();
    assert_eq!(actual.len(), exp.len(), "{what} count");
    for (i, (a, e)) in actual.iter().zip(exp).enumerate() {
        for k in 0..N {
            let e = e[k].as_f64().unwrap() as f32;
            assert!((a[k] - e).abs() <= tol * (1.0 + e.abs()), "{what}[{i}][{k}]: {} vs {e}", a[k]);
        }
    }
}

fn cape() -> (ClothMakerApp, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = ClothMakerApp::default();
    app.recent = RecentFiles { path: dir.path().join("recent.json") };
    app.import_nif(&parity().join("fixtures/vanilla_cape_outfitm.nif").to_string_lossy());
    (app, dir)
}

#[test]
fn overlays_capsule_and_sphere_meshes_match_baseline() {
    if parity_missing() { return; }
    let g = overlays_golden();
    let (app, _d) = cape();
    let c = &app.scene.capsules[0];
    let (tri, wire) = capsule_mesh(c.start, c.end, c.radius);
    assert_rows(&tri, &g["capsule0"]["tri"], 1e-4, "capsule tri");
    assert_rows(&wire, &g["capsule0"]["wire"], 1e-4, "capsule wire");
    let (tri, wire) = capsule_mesh([1.0, 2.0, 3.0], [1.0, 2.0, 3.0], 2.0);
    assert_rows(&tri, &g["degenerate"]["tri"], 1e-5, "degenerate tri");
    assert_rows(&wire, &g["degenerate"]["wire"], 1e-5, "degenerate wire");
    let (tri, wire) = sphere_mesh([0.0, 0.0, 5.0], 3.0);
    assert_rows(&tri, &g["sphere"]["tri"], 1e-5, "sphere tri");
    assert_rows(&wire, &g["sphere"]["wire"], 1e-5, "sphere wire");
    let (tri, wire) = capsule_mesh([0.0; 3], [0.0, 0.0, 10.0], 1.5);
    assert_rows(&tri, &g["vertical"]["tri"], 1e-5, "vertical tri");
    assert_rows(&wire, &g["vertical"]["wire"], 1e-5, "vertical wire");
}

#[test]
fn overlays_constraint_particle_velocity_buffers_match_baseline() {
    if parity_missing() { return; }
    let g = overlays_golden();
    let (app, _d) = cape();
    let pd = app.scene.particle_data.as_ref().unwrap();
    let rows = constraint_vertices(&app.scene.constraint_links, &pd.positions);
    assert_rows(&rows, &g["constraint_buf"], 1e-4, "constraints");
    assert_rows(&particle_rows(pd), &g["particle_buf"], 1e-4, "particles");
    let pos = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0]];
    let vel = [[0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, -5.0], [1e-5, 0.0, 0.0]];
    assert_rows(&velocity_vertices(&pos, &vel, 0.05), &g["velocity_buf"], 1e-6, "velocity");
}

#[test]
fn overlays_particle_sprites_and_region_lists() {
    // Pins: max(radius * 8 * 2.2, 14); others max(radius * 8, 4); pins-only shrinks non-pins.
    assert_eq!(point_size(&[0.0, 0.0, 0.0, 0.5, 1.4, 1.0], true, false), 1.4 * 8.0 * 2.2);
    assert_eq!(point_size(&[0.0, 0.0, 0.0, 0.5, 1.0, 1.0], false, false), 14.0);
    assert_eq!(point_size(&[0.0, 0.0, 0.0, 0.5, 0.2, 0.0], true, false), 4.0);
    assert_eq!(point_size(&[0.0, 0.0, 0.0, 0.5, 9.0, 0.0], true, true), 4.0);
    assert_eq!(mass_color(0.0), [0.0, 0.0, 1.0]);
    assert_eq!(mass_color(1.0), [1.0, 0.0, 0.0]);
    let verts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]];
    let tris = [[0, 1, 2], [1, 3, 2]];
    let picked: BTreeSet<usize> = [1, 9].into();
    assert_eq!(region_vertices(&verts, &tris, &picked), vec![verts[1], verts[3], verts[2]]);
    assert_eq!(pin_triangles(&tris, &[3].into()), BTreeSet::from([1]));
    assert_eq!(pin_triangles(&tris, &[2].into()), BTreeSet::from([0, 1]));
}
