//! Fixtures come from `MK_PARITY_DIR`.
use std::path::{Path, PathBuf};

use app_cloth_maker::app::{ClothMakerApp, RecentFiles, smooth_normals};
use app_cloth_maker::workspace::{ClothMakerWorkspace, GuardChoice, PendingAction};
use glam::{Mat3, Vec3};
use nif_core::model::NifFile;
use serde_json::Value;
use toolkit_shell::workspace::ExitVote;

fn fixture(name: &str) -> Option<String> {
    let dir = std::env::var_os("MK_PARITY_DIR").map(PathBuf::from)?;
    let path = dir.join("a1/3d/cloth_maker/fixtures").join(name);
    if !path.exists() {
        eprintln!("skipped: {} missing", path.display());
        return None;
    }
    Some(path.to_string_lossy().into_owned())
}

fn app(dir: &Path) -> ClothMakerApp {
    ClothMakerApp { recent: RecentFiles { path: dir.join("recent.json") }, ..ClothMakerApp::default() }
}

fn blob_of(path: &Path) -> Vec<u8> {
    nif_core::cloth::extract_cloth_blob(&std::fs::read(path).unwrap()).unwrap()
}

fn inspect(blob: &[u8]) -> Value {
    serde_json::from_str(&havok::api::cloth_inspect_full_json(blob).unwrap()).unwrap()
}

fn assert_valid(blob: &[u8]) {
    let v: Value = serde_json::from_str(&havok::api::cloth_validate(blob).unwrap()).unwrap();
    assert_eq!(v["valid"], true, "cloth_validate: {v}");
}

fn exported(app: &ClothMakerApp) -> bool {
    app.status_text.starts_with("Exported ")
}

#[test]
fn unedited_cloth_round_trips_byte_identical() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&cape);
    let blocks_before = app.nif_file.as_ref().unwrap().blocks.len();
    let (a, b) = (dir.path().join("a.nif"), dir.path().join("b.nif"));
    app.export_nif(&a);
    assert!(exported(&app), "{}", app.status_text);
    assert_eq!(app.nif_file.as_ref().unwrap().blocks.len(), blocks_before, "export changed the loaded NIF");
    assert_eq!(blob_of(&a), blob_of(Path::new(&cape)), "cloth blob changed without edits");
    app.import_nif(&a.to_string_lossy());
    app.export_nif(&b);
    assert!(exported(&app), "{}", app.status_text);
    assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap(), "export is not idempotent");
    assert!(!dir.path().join("a.nif.tmp").exists());
}

#[test]
fn edited_parameters_survive_export_and_reload() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&cape);
    assert!(app.ensure_params());
    app.params.mass = 0.25;
    app.params.damping = 0.995;
    app.apply_params();
    assert_eq!(app.status_text, "Parameters applied");
    assert!(app.is_dirty());
    let out = dir.path().join("edited.nif");
    app.export_nif(&out);
    assert!(exported(&app), "{}", app.status_text);
    assert!(!app.is_dirty());
    let blob = blob_of(&out);
    assert_eq!(Some(&blob), app.scene.blob.as_ref());
    assert_valid(&blob);

    let mut back = self::app(dir.path());
    back.import_nif(&out.to_string_lossy());
    let pd = back.scene.particle_data.as_ref().unwrap();
    let free: Vec<f32> = pd.masses.iter().zip(&pd.is_fixed).filter(|(_, f)| !**f).map(|(m, _)| *m).collect();
    assert!(!free.is_empty() && free.iter().all(|m| (m - 0.25).abs() < 1e-6), "masses {free:?}");
    assert_eq!(inspect(&blob), inspect(back.scene.blob.as_ref().unwrap()));
    let nif = NifFile::load(&out).unwrap();
    let cloth = nif.blocks.iter().position(|b| b.type_name == "BSClothExtraData").unwrap();
    let root = &nif.blocks[nif.header.footer_roots[0] as usize];
    let extra = nif_core::operations::access::array(root.get_field("Extra Data List"));
    assert!(extra.iter().any(|r| nif_core::operations::access::ref_id(r) == cloth as i32));
}

#[test]
fn generated_cloth_exports_and_reloads_and_layoutless_cloth_is_refused() {
    let Some(pistol) = fixture("10mmpistol.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&pistol);
    app.generate_cloth();
    assert_eq!(app.region.generate_error, "");
    let blob = app.scene.blob.clone().unwrap();
    assert_valid(&blob);

    // Without buffer layouts the same cloth is refused.
    let mut stripped = havok::hkx::read_packfile(&blob).unwrap();
    for o in stripped.objects_mut().iter_mut().filter(|o| o.class_name.ends_with("BufferDefinition")) {
        o.members.retain(|m| m.name != "bufferLayout");
    }
    app.scene.blob = Some(havok::hkx::write_hkx(&stripped, &mut havok::hkx::descriptors::DescriptorRegistry::new()));
    let refused = dir.path().join("refused.nif");
    app.export_nif(&refused);
    assert!(app.status_text.starts_with("Export refused, cloth data is invalid: INVALID_BUFFER_LAYOUT"), "{}", app.status_text);
    assert!(!refused.exists() && !dir.path().join("refused.nif.tmp").exists());
    assert!(app.is_dirty(), "a refused export is not a save");

    app.scene.blob = Some(blob.clone());
    let out = dir.path().join("gen.nif");
    app.export_nif(&out);
    assert!(exported(&app), "{}", app.status_text);
    let nif = NifFile::load(&out).unwrap();
    let shape = &nif.blocks[app.cloth_target_shape_id.unwrap()];
    assert_eq!(shape.type_name, "BSSubIndexTriShape");
    assert_eq!(blob_of(&out), blob);
    let mut back = self::app(dir.path());
    back.import_nif(&out.to_string_lossy());
    assert_eq!(back.scene.blob.as_ref(), Some(&blob));
    assert_eq!(inspect(back.scene.blob.as_ref().unwrap()), inspect(&blob));
}

#[test]
fn add_capsule_rejects_unknown_bone_without_an_undo_step() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&cape);
    let original = app.scene.blob.clone();
    let a = &mut app.authoring;
    (a.add_bone, a.add_radius, a.add_start, a.add_end) = ("NoSuchBone".into(), 4.0, [0.0; 3], [0.0, 10.0, 0.0]);
    app.add_capsule();
    assert!(app.status_text.starts_with("Add capsule error: ") && app.status_text.contains("NoSuchBone"), "{}", app.status_text);
    assert_eq!(app.scene.blob, original);
    assert!(!app.undo_stack.can_undo() && !app.is_dirty());
}

#[test]
fn undo_reverts_the_blob_that_export_writes() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&cape);
    let original = app.scene.blob.clone();
    assert!(app.ensure_params());
    app.params.mass = 0.3;
    app.apply_params();
    assert_ne!(app.scene.blob, original);
    let (applied_blob, applied) = (app.scene.blob.clone(), app.scene.particle_data.clone());
    app.undo();
    assert_eq!(app.scene.blob, original);
    assert_ne!(app.scene.particle_data, applied);
    app.redo();
    assert_eq!(app.scene.blob, applied_blob);
    assert_eq!(app.scene.particle_data, applied);

    let mut bare = self::app(dir.path());
    bare.import_nif(&fixture("10mmpistol.nif").unwrap());
    bare.generate_cloth();
    assert!(bare.scene.loaded());
    bare.undo();
    assert!(!bare.scene.loaded() && bare.scene.vertex_to_particle.is_none(), "undo of Generate leaves cloth");
    bare.redo();
    assert!(bare.scene.loaded() && bare.scene.vertex_to_particle.is_some());
}

#[test]
fn bad_input_is_refused_before_it_reaches_the_blob() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&cape);
    let original = app.scene.blob.clone();
    assert!(app.ensure_params());
    let bads: [fn(&mut app_cloth_maker::edit::ParamState); 4] =
        [|p| p.mass = 0.0, |p| p.damping = 1.5, |p| p.substeps = 0, |p| p.friction = f32::NAN];
    for bad in bads {
        let good = app.params.clone();
        bad(&mut app.params);
        app.apply_params();
        assert!(app.status_text.starts_with("Apply error: "), "{}", app.status_text);
        app.params = good;
    }
    app.authoring.add_start = [1.0, 2.0, 3.0];
    app.authoring.add_end = [1.0, 2.0, 3.0];
    app.add_capsule();
    assert_eq!(app.status_text, "Add capsule: start and end must differ");
    app.authoring.capsule_idx = 0;
    app.authoring.capsule_radius = -1.0;
    app.apply_capsule_changes();
    assert_eq!(app.status_text, "Capsule radius and length must be above 0");
    assert_eq!(app.scene.blob, original);
    assert!(!app.undo_stack.can_undo() && !app.is_dirty());
}

#[test]
fn deform_recomputes_normals_of_moved_vertices_and_reset_restores_them() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&cape);
    let sd = app.skin_data.clone().unwrap();
    // The recomputed normals use the authored winding: on the rest mesh they agree with the NIF's normals.
    let rest = smooth_normals(&sd.vertices, &sd.triangles, &sd.normals);
    let agree = rest.iter().zip(&sd.normals).filter(|(a, b)| Vec3::from(**a).dot(Vec3::from(**b)) > 0.7).count();
    assert!(agree * 10 > sd.normals.len() * 9, "{agree}/{} rest normals agree", sd.normals.len());

    // Rotate every particle 90 degrees about X: moved vertices must carry rotated normals, not bind-pose ones.
    app.deform_buffers_ready = true;
    // Particles at rest leave the mesh as authored (vertices follow particle offsets, not particle positions).
    let rest = app.scene.particle_data.as_ref().unwrap().positions.clone();
    app.deform_mesh(&rest);
    let drift = app.skin_data.as_ref().unwrap().vertices.iter().zip(&sd.vertices)
        .map(|(a, b)| Vec3::from(*a).distance(Vec3::from(*b)))
        .fold(0.0f32, f32::max);
    assert!(drift < 1e-3, "rest particles moved the mesh by {drift}");
    let rot = Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let positions: Vec<[f32; 3]> =
        app.scene.particle_data.as_ref().unwrap().positions.iter().map(|p| (rot * Vec3::from(*p)).to_array()).collect();
    app.deform_mesh(&positions);
    assert!(app.mesh_dirty);
    let moved = app.skin_data.as_ref().unwrap();
    let v2p = app.scene.vertex_to_particle.clone().unwrap();
    let fixed = app.scene.particle_data.as_ref().unwrap().is_fixed.clone();
    let mut checked = 0;
    let mut rotated = 0;
    let mut stale = 0;
    for (v, &p) in v2p.iter().enumerate() {
        if p < 0 || fixed[p as usize] {
            continue;
        }
        let n = Vec3::from(moved.normals[v]);
        assert!((n.length() - 1.0).abs() < 1e-3, "normal {v} is not unit: {n}");
        checked += 1;
        let expected = rot * Vec3::from(sd.normals[v]);
        if n.dot(expected) > 0.5 {
            rotated += 1;
        }
        if Vec3::from(sd.normals[v]).dot(expected) > 0.5 {
            stale += 1;
        }
    }
    assert!(checked > 0);
    // Vertices share particles, so the deformed surface is coarser than the mesh; most normals still follow it.
    assert!(rotated * 10 > checked * 7, "{rotated}/{checked} moved normals follow the deform");
    assert!(rotated > stale + checked / 3, "{rotated} vs {stale} stale of {checked}");
    app.reset_mesh_deformation();
    let restored = app.skin_data.as_ref().unwrap();
    assert_eq!(restored.normals, sd.normals);
    assert_eq!(restored.vertices, sd.vertices);
}

#[test]
fn exit_guard_follows_dirty_state() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut ws = ClothMakerWorkspace::new();
    ws.app.recent = RecentFiles { path: dir.path().join("recent.json") };
    ws.app.import_nif(&cape);
    assert_eq!(ws.exit_vote(None), ExitVote::Ready, "clean document quits");

    ws.app.push_undo("Brush stroke");
    assert_eq!(ws.exit_vote(None), ExitVote::Waiting);
    assert_eq!(ws.pending, Some(PendingAction::Exit));
    assert!(ws.resolve_pending(GuardChoice::Cancel, || None));
    assert_eq!(ws.exit_vote(None), ExitVote::Cancel);
    assert_eq!(ws.exit_vote(None), ExitVote::Waiting, "a new quit asks again");
    assert!(!ws.resolve_pending(GuardChoice::Save, || None), "Save without a destination keeps asking");
    assert!(ws.resolve_pending(GuardChoice::Discard, || None));
    assert_eq!(ws.exit_vote(None), ExitVote::Ready);

    // Undo back to the import still counts as an edit; exporting is what makes it clean.
    ws.app.undo();
    assert!(ws.app.is_dirty());
    ws.request_import(cape.clone());
    assert_eq!(ws.pending, Some(PendingAction::Import(cape.clone())));
    let dest = dir.path().join("saved.nif");
    assert!(ws.resolve_pending(GuardChoice::Save, || Some(dest.clone())));
    assert!(dest.exists() && !ws.app.is_dirty() && ws.pending.is_none());
    assert_eq!(ws.exit_vote(None), ExitVote::Ready);

    // Save reuses the last export path (an import starts without one).
    assert!(ws.app.last_export_path.is_none());
    ws.app.export_nif(&dest);
    ws.app.push_undo("Brush stroke");
    std::fs::remove_file(&dest).unwrap();
    assert_eq!(ws.exit_vote(None), ExitVote::Waiting);
    assert!(ws.resolve_pending(GuardChoice::Save, || panic!("asked for a path")));
    assert!(dest.exists() && !ws.app.is_dirty());
    assert_eq!(ws.exit_vote(None), ExitVote::Ready);
}

/// Equal member names, and equal types wherever both sides hold data (an empty array matches any array).
fn same_layout(a: &havok::hkx::types::HkxValue, b: &havok::hkx::types::HkxValue) -> bool {
    use havok::hkx::types::HkxValue as V;
    match (a, b) {
        (V::Array(x), V::Array(y)) => x.is_empty() || y.is_empty() || same_layout(&x[0], &y[0]),
        (V::Object(x), V::Object(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(m, n)| m.name == n.name && same_layout(&m.value, &n.value))
        }
        (V::F32List(x), V::F32List(y)) => x.len() == y.len(),
        _ => a.variant_name() == b.variant_name(),
    }
}

#[test]
fn generated_cloth_has_the_vanilla_structure_and_takes_real_bone_capsules() {
    let Some(cape) = fixture("vanilla_cape_outfitm.nif") else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.import_nif(&cape);
    let sd = app.skin_data.as_ref().unwrap();
    app.region.triangles = (0..sd.triangles.len()).collect();
    let top = sd.vertices.iter().map(|v| v[2]).fold(f32::MIN, f32::max);
    app.region.pins = (0..sd.vertices.len()).filter(|&v| sd.vertices[v][2] > top - 3.0).collect();
    assert!(!app.region.pins.is_empty());
    app.generate_cloth();
    assert_eq!(app.region.generate_error, "");
    assert!(!app.region.generate_success.contains("no cloth bones"), "{}", app.region.generate_success);
    let blob = app.scene.blob.clone().unwrap();
    assert_valid(&blob);

    let generated = havok::hkx::read_packfile(&blob).unwrap();
    let vanilla = havok::hkx::read_packfile(&blob_of(Path::new(&cape))).unwrap();
    let classes = |f: &havok::hkx::HkxFile| {
        let mut c: Vec<String> = f.objects().iter().map(|o| o.class_name.clone()).collect();
        c.dedup();
        c
    };
    // Vanilla holds two cloth datas (Robes, Dangly); the generated blob holds one in the same order.
    let vanilla_classes = classes(&vanilla);
    let second = vanilla_classes.iter().skip(2).position(|c| c == "hclClothData").unwrap() + 2;
    let mut expected = vanilla_classes[..second].to_vec();
    expected.push("hkaSkeleton".into());
    assert_eq!(classes(&generated), expected);
    for class in &expected {
        let first = |f: &havok::hkx::HkxFile| f.objects().iter().find(|o| &o.class_name == class).unwrap().members.clone();
        let (g, v) = (first(&generated), first(&vanilla));
        let names = |m: &[havok::hkx::HkxMember]| m.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&g), names(&v), "{class} members");
        for (gm, vm) in g.iter().zip(&v) {
            assert!(same_layout(&gm.value, &vm.value), "{class}.{} layout differs", gm.name);
        }
    }
    let member = |class: &str, name: &str| {
        let o = generated.objects().iter().find(|o| o.class_name == class).unwrap();
        o.members.iter().find(|m| m.name == name).unwrap().value.clone()
    };
    let (havok::hkx::types::HkxValue::Array(bones), havok::hkx::types::HkxValue::U32(num_transforms)) =
        (member("hkaSkeleton", "bones"), member("hclTransformSetDefinition", "numTransforms"))
    else {
        panic!("skeleton bones / numTransforms missing");
    };
    assert_eq!(bones.len(), num_transforms as usize, "the skeleton is the transform set");

    let out = dir.path().join("generated.nif");
    app.export_nif(&out);
    assert!(exported(&app), "{}", app.status_text);
    assert_eq!(blob_of(&out), blob);
    let mut back = self::app(dir.path());
    back.import_nif(&out.to_string_lossy());
    assert_eq!(back.scene.blob.as_ref(), Some(&blob));
    let again = dir.path().join("again.nif");
    back.export_nif(&again);
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&again).unwrap(), "export is not idempotent");

    let a = &mut app.authoring;
    (a.add_bone, a.add_radius, a.add_start, a.add_end) = ("LLeg_Calf_skin".into(), 4.0, [0.0; 3], [10.0, 0.0, 0.0]);
    app.add_capsule();
    assert!(app.status_text.starts_with("Added capsule"), "{}", app.status_text);
    assert_valid(app.scene.blob.as_ref().unwrap());
}
