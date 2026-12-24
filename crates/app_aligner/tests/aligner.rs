use std::path::PathBuf;

use app_aligner::app::{
    aggregate_bounds, connect_point_names, cp_world_transform, euler_xyz_degrees,
    find_child_connect_point, key_bone_markers, weapon_transform, yaml_text,
};
use glam::Vec3;
use mesh_workspace::skeleton::nif_bones::bones_from_pose;
use mesh_workspace::skeleton::pose::parse_skeleton_xml;
use mesh_workspace::skeleton::{ScopeCamera, SkeletonDisplay, load_sighted_pose};
use nif_core::model::NifFile;
use renderer::SceneNode;
use renderer::overlay::LineBatch;
use serde_json::Value;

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
    .join("a1/3d")
}

fn golden() -> Value {
    serde_json::from_str(&std::fs::read_to_string(parity().join("aligner/aligner.json")).unwrap())
        .unwrap()
}

fn resource_missing(name: &str) -> bool {
    let missing = !resource(name).exists();
    if missing {
        eprintln!("skipped {}: resource/{name} is not present", module_path!());
    }
    missing
}

fn resource(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../resource")
        .join(name)
}

fn f(v: &Value) -> f32 {
    v.as_f64().unwrap() as f32
}

#[test]
fn connect_points_and_transforms_match_baseline() {
    if parity_missing() { return; }
    let g = golden();
    let weapon = NifFile::load(parity().join("aligner/fixtures/10mmpistol.nif")).unwrap();
    let names = connect_point_names(&weapon);
    let expected: Vec<String> =
        serde_json::from_value(g["weapons"]["10mmpistol.nif"]["connect_points"].clone()).unwrap();
    assert_eq!(names, expected);
    for name in &names {
        let m = cp_world_transform(&weapon, name);
        let t = &g["weapons"]["10mmpistol.nif"]["transforms"][name];
        let pos = Vec3::new(f(&t["pos"][0]), f(&t["pos"][1]), f(&t["pos"][2]));
        assert!(
            (m.w_axis.truncate() - pos).length() < 1e-4,
            "{name} position"
        );
        // glm mat[i][j] = rot[j][i]: rows of the recorded rotation are rows of the matrix.
        for r in 0..3 {
            let row = Vec3::new(f(&t["rot"][r][0]), f(&t["rot"][r][1]), f(&t["rot"][r][2]));
            assert!(
                (m.row(r).truncate() - row).length() < 1e-5,
                "{name} row {r}"
            );
        }
    }
    for (scope, hits) in g["children"].as_object().unwrap() {
        let nif = NifFile::load(parity().join("aligner/fixtures").join(scope)).unwrap();
        for (cp, hit) in hits.as_object().unwrap() {
            let child = cp.replace("P-", "C-").replace("p-", "c-");
            assert_eq!(
                find_child_connect_point(&nif, &child).is_some(),
                hit.as_bool().unwrap(),
                "{scope} {cp}"
            );
        }
    }
}

#[test]
fn skeleton_overlay_and_weapon_bone_match_baseline() {
    if parity_missing() || resource_missing("skeleton.xml") { return; }
    let g = golden();
    let pose = load_sighted_pose(
        &parity().join("skeleton/fixtures/44pistol_wpnidlesighted.hkx"),
        &resource("skeleton.xml"),
    )
    .unwrap();
    let skeleton =
        parse_skeleton_xml(&std::fs::read_to_string(resource("skeleton.xml")).unwrap()).unwrap();
    let markers = key_bone_markers(&skeleton, &pose);
    let mut display = SkeletonDisplay::default();
    let mut batch = LineBatch::new(1.0);
    display.rebuild(&mut batch, &markers);
    SkeletonDisplay::push_aim_line(&mut batch, pose.position("Camera").unwrap().as_vec3());
    assert_eq!(
        batch.len() * 2,
        g["skeleton_display"]["num_vertices"].as_u64().unwrap() as usize
    );
    let labels = g["skeleton_display"]["labels"].as_array().unwrap();
    assert_eq!(display.labels.len(), labels.len());
    for (label, expected) in display.labels.iter().zip(labels) {
        assert_eq!(label.name, expected[0]);
        let pos = Vec3::new(f(&expected[1][0]), f(&expected[1][1]), f(&expected[1][2]));
        assert!((label.position - pos).length() < 1e-3, "{}", label.name);
        assert_eq!(
            label.color.map(f64::from),
            [0, 1, 2, 3].map(|i| expected[2][i].as_f64().unwrap() as f32 as f64)
        );
    }

    let bones = bones_from_pose(&pose);
    let euler = euler_xyz_degrees(&bones.weapon_rot.unwrap());
    for (a, e) in euler.iter().zip(g["weapon_euler"].as_array().unwrap()) {
        assert!((a - e.as_f64().unwrap()).abs() < 1e-3);
    }
    let m = weapon_transform(Some(&bones));
    for c in 0..4 {
        for r in 0..4 {
            assert!(
                (m.col(c)[r] - f(&g["weapon_transform"][c][r])).abs() < 1e-3,
                "col {c} row {r}"
            );
        }
    }
    assert_eq!(weapon_transform(None), glam::Mat4::IDENTITY);
}

#[test]
fn yaml_and_bounds() {
    if parity_missing() { return; }
    let camera = ScopeCamera {
        offset: Vec3::new(1.25, -0.5, 3.0),
        fov_mult: 2.5,
        ..Default::default()
    };
    assert_eq!(yaml_text(&camera), golden()["yaml"].as_str().unwrap());

    let mut root = SceneNode::new("root", None, "");
    let mut a = SceneNode::new("a", None, "");
    (a.bound_center, a.bound_radius) = (Vec3::new(2.0, 0.0, 0.0), 1.0);
    let mut b = SceneNode::new("b", None, "");
    (b.bound_center, b.bound_radius) = (Vec3::new(-2.0, 0.0, 0.0), 3.0);
    root.children = vec![a, b];
    assert_eq!(aggregate_bounds(&root), (Vec3::ZERO, 5.0));
    assert_eq!(
        aggregate_bounds(&SceneNode::new("empty", None, "")),
        (Vec3::ZERO, 0.0)
    );
}

#[test]
fn weapon_load_and_scope_attach_on_gpu() {
    if parity_missing() { return; }
    static GPU: std::sync::OnceLock<Option<renderer::Gpu>> = std::sync::OnceLock::new();
    let Some(gpu) = GPU.get_or_init(|| renderer::Gpu::headless().ok()).clone() else {
        return;
    };
    let mut app = app_aligner::app::AlignerApp {
        resource_dir: resource(""),
        ..Default::default()
    };
    app.load_skeleton();
    let fixtures = parity().join("aligner/fixtures");
    app.load_weapon(&gpu, &fixtures.join("10mmpistol.nif"));
    assert_eq!(app.status_text, "Loaded: 10mmpistol.nif");
    let id = app
        .load_scope(&gpu, &fixtures.join("10mmreflexsight.nif"), "P-Scope")
        .unwrap();
    assert_eq!(id, "child_0");
    let scene = app.scene.as_ref().unwrap();
    let attach = scene
        .children
        .iter()
        .find(|c| c.name == "attach_P-Scope")
        .expect("attachment node");
    assert_eq!(attach.children.len(), 1);
    assert_eq!(app.registry.len(), 2);

    app.detach_scope(&id);
    assert!(
        app.scene
            .as_ref()
            .unwrap()
            .children
            .iter()
            .all(|c| c.name != "attach_P-Scope")
    );
    assert_eq!(app.registry.len(), 1);

    let mut scene = renderer::SceneRenderer::new(&gpu);
    scene.scene_root = app.scene.clone();
    scene.ensure_fbo(&gpu, 64, 64);
    scene
        .try_render(
            &gpu,
            &app.camera.render_camera(),
            &renderer::LightingSetup::default(),
        )
        .unwrap();
}
