//! Recorded outputs, replayed in the same order.
use std::path::PathBuf;

use app_cloth_maker::app::{ClothMakerApp, RecentFiles};
use app_cloth_maker::edit::{RegionBrush, build_bend_quads};
use app_cloth_maker::scene::{ClothScene, resolve_collidable_bone};
use app_cloth_maker::sim::{NativeSimState, SimConfig};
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

fn golden() -> Value {
    serde_json::from_str(&std::fs::read_to_string(parity().join("cloth_maker.json")).unwrap()).unwrap()
}

fn fixture(name: &str) -> String {
    parity().join("fixtures").join(name).to_string_lossy().into_owned()
}

fn v3(v: &Value) -> [f32; 3] {
    [0, 1, 2].map(|i| v[i].as_f64().unwrap() as f32)
}

fn close3(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= tol * (1.0 + b[i].abs()))
}

fn assert_points(actual: &[[f32; 3]], expected: &Value, tol: f32, what: &str) {
    let exp = expected.as_array().unwrap();
    assert_eq!(actual.len(), exp.len(), "{what} count");
    for (i, (a, e)) in actual.iter().zip(exp).enumerate() {
        assert!(close3(*a, v3(e), tol), "{what}[{i}]: {a:?} vs {e}");
    }
}

fn floats(v: &Value) -> Vec<f32> {
    v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect()
}

fn assert_floats(actual: &[f32], expected: &Value, tol: f32, what: &str) {
    let exp = floats(expected);
    assert_eq!(actual.len(), exp.len(), "{what} count");
    for (i, (a, e)) in actual.iter().zip(&exp).enumerate() {
        assert!((a - e).abs() <= tol * (1.0 + e.abs()), "{what}[{i}]: {a} vs {e}");
    }
}

fn bools(v: &Value) -> Vec<bool> {
    v.as_array().unwrap().iter().map(|x| x.as_bool().unwrap()).collect()
}

fn app() -> (ClothMakerApp, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = ClothMakerApp::default();
    app.recent = RecentFiles { path: dir.path().join("recent.json") };
    (app, dir)
}

fn assert_capsules(app: &ClothMakerApp, expected: &Value, tol: f32) {
    let exp = expected.as_array().unwrap();
    assert_eq!(app.scene.capsules.len(), exp.len());
    for (c, e) in app.scene.capsules.iter().zip(exp) {
        assert!(close3(c.start, v3(&e["start"]), tol), "{c:?} vs {e}");
        assert!(close3(c.end, v3(&e["end"]), tol), "{c:?} vs {e}");
        assert!((c.radius - e["radius"].as_f64().unwrap() as f32).abs() < 1e-4);
        if let Some(bone) = e["bone"].as_str() {
            assert_eq!(c.bone_name, bone);
        }
    }
}

#[test]
fn scene_without_mesh_matches_baseline() {
    if parity_missing() { return; }
    let g = &golden()["scene_only"];
    let mut s = ClothScene::default();
    s.load_from_nif(&fixture("vanilla_cape_outfitm.nif"));
    assert!((s.z_offset - g["z_offset"].as_f64().unwrap()).abs() < 1e-3);
    assert_eq!(s.data_version, 1);
    assert_points(&s.particle_data.as_ref().unwrap().positions, &g["particles"], 1e-4, "particles");
    let exp = g["capsules"].as_array().unwrap();
    assert_eq!(s.capsules.len(), exp.len());
    for (c, e) in s.capsules.iter().zip(exp) {
        assert!(close3(c.start, v3(&e["start"]), 1e-4) && close3(c.end, v3(&e["end"]), 1e-4), "{c:?} vs {e}");
    }
    let c = &s.capsules[0];
    let (ls, le) = s.world_segment_to_bone_local(&c.bone_name, c.start, c.end);
    let f = |p: [f64; 3]| p.map(|v| v as f32);
    assert!(close3(f(ls), v3(&g["capsule0_local"][0]), 1e-3));
    assert!(close3(f(le), v3(&g["capsule0_local"][1]), 1e-3));
    for (name, tr) in g["bones"].as_object().unwrap() {
        let (t, _) = s.bone_world_transforms[name];
        assert!(close3(t, v3(&tr[0]), 1e-4), "{name}");
    }
}

#[test]
fn collidable_bone_resolution_matches_baseline() {
    if parity_missing() { return; }
    let g = &golden()["resolve_bone"];
    let names = ["LLeg_Thigh_skin", "LLeg_Thigh", "Spine2", "spine1_skin", "RArm_ForeArm1", "RArm_ForeArm2"];
    for (case, expected) in g.as_object().unwrap() {
        let got = resolve_collidable_bone(case, names.into_iter());
        assert_eq!(got.as_deref(), expected.as_str(), "{case}");
    }
}

#[test]
fn cape_session_matches_baseline() {
    if parity_missing() { return; }
    let g = golden();
    let (mut app, _dir) = app();
    let path = fixture("vanilla_cape_outfitm.nif");
    app.import_nif(&path);
    let gi = &g["import_cape"];
    assert_eq!(app.status_text, gi["status"].as_str().unwrap());
    assert_eq!(app.scene.z_offset, 0.0);
    assert_eq!(app.scene.data_version, gi["data_version"].as_u64().unwrap());
    let pd = app.scene.particle_data.clone().unwrap();
    assert_points(&pd.positions, &gi["particles"], 1e-4, "particles");
    assert_floats(&pd.masses, &gi["masses"], 1e-6, "masses");
    assert_floats(&pd.inv_masses, &gi["inv_masses"], 1e-6, "inv_masses");
    assert_floats(&pd.radii, &gi["radii"], 1e-6, "radii");
    assert_eq!(pd.is_fixed, bools(&gi["is_fixed"]));
    let links = gi["links"].as_array().unwrap();
    assert_eq!(app.scene.constraint_links.len(), links.len());
    for (l, e) in app.scene.constraint_links.iter().zip(links) {
        assert_eq!((l.particle_a, l.particle_b), (e[0].as_i64().unwrap(), e[1].as_i64().unwrap()));
        assert_eq!(l.constraint_type, e[2].as_str().unwrap());
        assert!((l.stiffness - e[3].as_f64().unwrap() as f32).abs() < 1e-6);
    }
    assert_eq!(app.scene.bend_quads.len(), gi["bend_quads"].as_array().unwrap().len());
    assert_capsules(&app, &gi["capsules"], 1e-4);
    let infos: Vec<(String, u64, u64, u64, u64, u64)> = gi["trishapes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let n = |k: &str| t[k].as_u64().unwrap();
            (t["name"].as_str().unwrap().into(), n("block"), n("nv"), n("nt"), n("t0"), n("t1"))
        })
        .collect();
    let got: Vec<_> = app
        .trishape_infos
        .iter()
        .map(|t| {
            let n = |v: usize| v as u64;
            (t.name.clone(), n(t.block_index), n(t.num_vertices), n(t.num_triangles), n(t.tri_start), n(t.tri_end))
        })
        .collect();
    assert_eq!(got, infos);
    assert_eq!(app.cloth_target_shape_id, gi["target"].as_u64().map(|v| v as usize));
    let sd = app.skin_data.as_ref().unwrap();
    assert_eq!(sd.triangles.len() as u64, gi["n_tris"].as_u64().unwrap());
    assert_points(&sd.vertices, &gi["verts"], 1e-3, "world verts");
    assert_points(&sd.normals[..50], &gi["normals_head"], 1e-3, "world normals");
    // Nearest-neighbour ties may break differently from the recording; allow 1% disagreement.
    let v2p_exp: Vec<i64> = gi["v2p"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
    let v2p = app.scene.vertex_to_particle.clone().unwrap();
    let diff = v2p.iter().zip(&v2p_exp).filter(|(a, b)| a != b).count();
    assert!(diff * 100 <= v2p.len(), "v2p differs at {diff} of {}", v2p.len());
    let p2v_exp: Vec<usize> = gi["p2v"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
    let p2v = app.scene.particle_to_vertex.clone().unwrap();
    assert!(p2v.iter().zip(&p2v_exp).filter(|(a, b)| a != b).count() * 100 <= p2v.len());
    assert!(app.region.triangles.is_empty());
    let sim = app.scene_sim_positions().unwrap();
    assert_points(&sim[..10], &gi["sim_positions_head"], 1e-5, "sim positions");

    let gp = &g["preview"];
    assert!(app.preview.ensure_solver(&app.scene));
    let solver = app.preview.solver.clone().unwrap();
    assert_eq!(solver.num_particles as u64, gp["n"].as_u64().unwrap());
    assert_eq!(solver.fixed_count as u64, gp["fixed_count"].as_u64().unwrap());
    assert_eq!(solver.fixed_mask, bools(&gp["fixed_mask"]));
    assert_points(&solver.positions, &gp["initial"], 1e-4, "initial");
    for frame in gp["frames"].as_array().unwrap() {
        app.step_preview();
        assert_points(&app.preview.solver.as_ref().unwrap().positions, frame, 1e-3, "frame");
    }
    assert!(app.status_text.starts_with("Sim frame 3 — ") && app.status_text.ends_with(" ms/step — 270 particles"));
    let velocities = app.preview.solver.as_ref().unwrap().velocities.clone();
    assert_points(&velocities, &gp["velocities"], 1e-2, "velocities");
    let before = app.skin_data.as_ref().unwrap().vertices.clone();
    app.deform_buffers_ready = true;
    let positions = app.preview.solver.as_ref().unwrap().positions.clone();
    app.deform_mesh(&positions);
    let after = app.skin_data.as_ref().unwrap().vertices.clone();
    let changed: Vec<usize> = (0..before.len()).filter(|&i| before[i] != after[i]).collect();
    let exp_changed: Vec<usize> =
        gp["deform_changed"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
    let overlap = changed.iter().filter(|i| exp_changed.binary_search(i).is_ok()).count();
    assert!(overlap * 100 >= exp_changed.len() * 99, "deformed {} vs {}", changed.len(), exp_changed.len());
    app.reset_mesh_deformation();
    assert_eq!(app.skin_data.as_ref().unwrap().vertices, before);
    app.reset_preview();
    assert_eq!(app.status_text, gp["after_reset_status"].as_str().unwrap());
    assert_points(&app.preview.solver.as_ref().unwrap().positions, &gp["after_reset_positions"], 1e-4, "reset");

    let gpm = &g["params"];
    assert!(app.ensure_params());
    let p = &app.params;
    let l = &gpm["loaded"];
    let close = |a: f32, k: &str| (a - l[k].as_f64().unwrap() as f32).abs() < 1e-4;
    assert!(close(p.mass, "mass") && close(p.particle_radius, "radius") && close(p.friction, "friction"));
    assert!(close(p.gravity_z, "gravity_z") && close(p.damping, "damping") && close(p.collision_tolerance, "tol"));
    assert_eq!((p.substeps as i64, p.iterations as i64), (l["substeps"].as_i64().unwrap(), l["iterations"].as_i64().unwrap()));
    let p = &mut app.params;
    (p.mass, p.particle_radius, p.friction) = (0.2, 2.0, 0.5);
    (p.stiffness_scale, p.stretch_stiffness_scale, p.bend_stiffness_scale) = (0.5, 2.0, 1.5);
    (p.gravity_z, p.damping, p.collision_tolerance) = (-900.0, 0.995, 10.0);
    (p.substeps, p.iterations, p.capsule_radius_scale) = (4, 2, 1.25);
    app.apply_params();
    assert_eq!(app.status_text, gpm["status"].as_str().unwrap());
    assert_eq!(app.undo_stack.undo_label(), "Apply parameters");
    assert_eq!(app.params.summary.as_ref().unwrap()["particle_count"], gpm["summary_after"]["particle_count"]);
    assert_eq!(app.params.summary.as_ref().unwrap()["operator"], gpm["summary_after"]["operator"]);
    assert_floats(&app.scene.particle_data.as_ref().unwrap().masses, &gpm["masses"], 1e-5, "param masses");
    assert_floats(&app.scene.particle_data.as_ref().unwrap().radii, &gpm["radii"], 1e-5, "param radii");
    let exp_stiff: Vec<f32> = gpm["links"].as_array().unwrap().iter().map(|l| l[3].as_f64().unwrap() as f32).collect();
    let got_stiff: Vec<f32> = app.scene.constraint_links.iter().map(|l| l.stiffness).collect();
    assert_eq!(got_stiff.len(), exp_stiff.len());
    assert!(got_stiff.iter().zip(&exp_stiff).all(|(a, b)| (a - b).abs() < 1e-4));
    for (c, e) in app.scene.capsules.iter().zip(gpm["capsules"].as_array().unwrap()) {
        assert!((c.radius - e["radius"].as_f64().unwrap() as f32).abs() < 1e-4);
    }

    let ga = &g["authoring"];
    let pd = app.scene.particle_data.as_ref().unwrap();
    let center = pd.positions[pd.positions.len() / 2];
    let a = &mut app.authoring;
    (a.brush_active, a.brush_mode_idx, a.brush_radius, a.brush_value) = (true, 0, 6.0, 0.3);
    app.authoring_brush_stroke(center, false);
    assert_eq!(app.authoring.last_affected_count as u64, ga["mass_stroke"]["count"].as_u64().unwrap());
    assert_eq!(app.status_text, ga["mass_stroke"]["status"].as_str().unwrap());
    assert_floats(&app.scene.particle_data.as_ref().unwrap().masses, &ga["mass_stroke"]["masses"], 1e-5, "mass");
    app.authoring_brush_stroke(center, true);
    assert_eq!(app.status_text, ga["mass_erase"]["status"].as_str().unwrap());
    assert_floats(&app.scene.particle_data.as_ref().unwrap().masses, &ga["mass_erase"]["masses"], 1e-5, "erase");
    (app.authoring.brush_mode_idx, app.authoring.brush_value) = (3, 2.5);
    app.authoring_brush_stroke(center, false);
    assert_eq!(app.status_text, ga["range_stroke"]["status"].as_str().unwrap());
    assert_floats(&app.scene.particle_data.as_ref().unwrap().radii, &ga["range_stroke"]["radii"], 1e-5, "range");
    app.authoring.brush_mode_idx = 4;
    app.authoring_brush_stroke(center, false);
    assert_eq!(app.status_text, ga["pin"]["status"].as_str().unwrap());
    assert_eq!(app.scene.particle_data.as_ref().unwrap().is_fixed, bools(&ga["pin"]["fixed"]));
    app.authoring_brush_stroke(center, true);
    assert_eq!(app.status_text, ga["unpin"]["status"].as_str().unwrap());
    assert_eq!(app.scene.particle_data.as_ref().unwrap().is_fixed, bools(&ga["unpin"]["fixed"]));
    let a = &mut app.authoring;
    a.brush_active = false;
    (a.add_bone, a.add_radius, a.add_start, a.add_end) = ("Spine2".into(), 4.0, [0.0; 3], [0.0, 10.0, 0.0]);
    app.add_capsule();
    assert_eq!(app.status_text, ga["add"]["status"].as_str().unwrap());
    assert_eq!(app.authoring.capsule_idx as u64, ga["add"]["idx"].as_u64().unwrap());
    assert_capsules(&app, &ga["add"]["capsules"], 1e-3);
    (app.authoring.capsule_idx, app.authoring.capsule_radius, app.authoring.capsule_length) = (0, 5.0, 20.0);
    app.apply_capsule_changes();
    assert_eq!(app.status_text, ga["modify"]["status"].as_str().unwrap());
    assert_capsules(&app, &ga["modify"]["capsules"], 1e-3);
    app.authoring.capsule_idx = app.scene.capsules.len() - 1;
    app.remove_capsule();
    assert_eq!(app.status_text, ga["remove"]["status"].as_str().unwrap());
    assert_eq!(app.authoring.capsule_idx as u64, ga["remove"]["idx"].as_u64().unwrap());
    assert_eq!(app.scene.capsules.len() as u64, ga["remove"]["n"].as_u64().unwrap());
    app.bake();
    assert_eq!(app.authoring.bake_success, ga["bake"]["success"].as_str().unwrap());
    assert_eq!(app.undo_stack.undo_label(), ga["undo_label"].as_str().unwrap());

    let gr = &g["region_brush"];
    let sd = app.skin_data.as_ref().unwrap();
    let hit = sd.vertices[sd.triangles[sd.triangles.len() / 3][0] as usize];
    (app.region.brush_mode, app.region.brush_radius) = (RegionBrush::Region, 8.0);
    app.region_brush_input(0, hit, false);
    let expect = |k: &str| -> Vec<usize> { gr[k].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect() };
    assert_eq!(app.region.triangles.iter().copied().collect::<Vec<_>>(), expect("region"));
    app.region_brush_input(0, hit.map(|c| c + 2.0), true);
    assert_eq!(app.region.triangles.iter().copied().collect::<Vec<_>>(), expect("region_erased"));
    app.region.brush_mode = RegionBrush::Pin;
    let p0 = app.scene.particle_data.as_ref().unwrap().positions[0];
    app.region_brush_input(0, p0, false);
    assert_eq!(app.scene.particle_data.as_ref().unwrap().is_fixed, bools(&gr["pin_live_fixed"]));

    let gt = &g["templates"];
    app.load_template_registry();
    let names: Vec<&str> = gt["templates"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(app.templates.templates.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), names);
    assert_eq!(app.templates.templates[0].particle_count, "66");
    assert_eq!(app.templates.templates[0].category, "General");
}

#[test]
fn bare_nif_import_and_generate() {
    if parity_missing() { return; }
    let g = &golden()["generate"];
    let (mut app, _dir) = app();
    app.import_nif(&fixture("10mmpistol.nif"));
    assert_eq!(app.status_text, g["status"].as_str().unwrap());
    assert!(!app.scene.loaded());
    assert_eq!(app.region.triangles.len() as u64, g["region"].as_u64().unwrap());
    assert_eq!(app.trishape_infos.len(), g["trishapes"].as_array().unwrap().len());
    app.generate_cloth();
    assert_eq!(app.region.generate_error, "");
    assert!(app.scene.loaded(), "generated cloth is loaded");
    assert!(app.region.generate_success.starts_with("Generated: "));
    let tris = [[0, 1, 2], [1, 3, 2], [2, 3, 4]];
    let quads = |v: &Value| -> Vec<(usize, usize, usize, usize)> {
        v.as_array().unwrap().iter().map(|q| {
            let n = |i: usize| q[i].as_u64().unwrap() as usize;
            (n(0), n(1), n(2), n(3))
        }).collect()
    };
    let got: Vec<_> = build_bend_quads(&tris, "thin_cloth").iter().map(|q| (q.0, q.1, q.2, q.3)).collect();
    assert_eq!(got, quads(&g["bend_quads_thin"]));
    assert!(build_bend_quads(&tris, "chain").is_empty() == quads(&g["bend_quads_chain"]).is_empty());
}

#[test]
fn export_matches_baseline() {
    if parity_missing() { return; }
    let g = &golden()["export"];
    let (mut app, dir) = app();
    app.import_nif(&fixture("vanilla_cape_outfitm.nif"));
    let dest = dir.path().join("out.nif");
    app.export_nif(&dest);
    assert_eq!(app.status_text, g["status"].as_str().unwrap());
    let nif = nif_core::model::NifFile::load(&dest).unwrap();
    let types: Vec<&str> = nif.blocks.iter().map(|b| b.type_name.as_str()).collect();
    let exp: Vec<&str> = g["types"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(types, exp);
}

#[test]
fn recent_files_are_newest_first_and_capped() {
    let dir = tempfile::tempdir().unwrap();
    let recent = RecentFiles { path: dir.path().join("r.json") };
    for i in 0..12 {
        recent.add(&dir.path().join(format!("{i}.nif")).to_string_lossy());
    }
    let list = recent.list();
    assert_eq!(list.len(), 10);
    assert!(list[0].ends_with("11.nif"));
    recent.remove(&list[0]);
    assert_eq!(recent.list().len(), 9);
    recent.clear();
    assert!(recent.list().is_empty());
    let (mut app, _d) = app();
    app.recent = recent;
    app.import_nif("Z:/missing/x.nif");
    assert_eq!(app.status_text, "File not found: Z:/missing/x.nif");
}

fn state() -> NativeSimState {
    let p = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
    NativeSimState::new(b"blob".to_vec(), p, 1, vec![true, false])
}

#[test]
fn native_sim_state_does_not_advance_on_native_failure() {
    let mut s = state();
    let before = s.positions.clone();
    let err = s.step_with(&SimConfig::default(), &mut |_, _, _, _| Err(anyhow::anyhow!("bad config")));
    assert!(err.unwrap_err().to_string().contains("bad config"));
    assert_eq!(s.frame_count, 0);
    assert_eq!(s.positions, before);
}

#[test]
fn native_sim_state_uses_incremental_step_api() {
    let mut s = state();
    let mut calls = Vec::new();
    s.step_with(&SimConfig::default(), &mut |blob, p, pp, c| {
        calls.push((blob.to_vec(), p.to_owned(), pp.to_owned(), c.to_owned()));
        Ok(r#"{"positions": [[0,0,0],[1,0,-1]], "prev_positions": [[0,0,0],[1,0,0]]}"#.into())
    })
    .unwrap();
    assert_eq!(s.frame_count, 1);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, b"blob");
    let cfg: Value = serde_json::from_str(&calls[0].3).unwrap();
    assert_eq!(cfg["substeps"], 2);
    assert_eq!(cfg["constraint_iterations"], 12);
    assert_eq!(s.positions, vec![[0.0, 0.0, 0.0], [1.0, 0.0, -1.0]]);
    assert_eq!(s.velocities, vec![[0.0, 0.0, 0.0], [0.0, 0.0, -1.0]]);
}

#[test]
fn apply_template_rebuilds_state_without_writing_the_source() {
    if parity_missing() { return; }
    let (mut app, dir) = app();
    let copy = dir.path().join("pistol.nif");
    std::fs::copy(fixture("10mmpistol.nif"), &copy).unwrap();
    let before = std::fs::read(&copy).unwrap();
    app.import_nif(&copy.to_string_lossy());
    assert!(!app.scene.loaded());
    app.load_template_registry();
    app.templates.selected_idx = Some(0);
    app.apply_template();
    assert_eq!(app.templates.apply_error, "");
    assert_eq!(std::fs::read(&copy).unwrap(), before, "source NIF must not be rewritten");
    assert!(app.scene.loaded());
    assert!(app.nif_file.is_some() && app.skin_data.is_some());
    assert!(app.scene.particle_data.is_some());
    assert!(app.preview.ensure_solver(&app.scene));
}
