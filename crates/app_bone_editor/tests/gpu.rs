//! Body, weapon and render on a headless GPU (skipped without one).
mod common;
use std::path::PathBuf;

use app_bone_editor::app::BoneEditorApp;
use common::resource;
use mesh_workspace::skinned::SkinnedOverlay;

fn parity_missing() -> bool {
    let missing = std::env::var_os("MK_PARITY_DIR").is_none_or(|dir| !std::path::Path::new(&dir).exists());
    if missing {
        eprintln!("skipped {}: MK_PARITY_DIR is not set", module_path!());
    }
    missing
}

fn fixtures() -> PathBuf {
    PathBuf::from(
        std::env::var("MK_PARITY_DIR").unwrap_or_default(),
    )
    .join("a1/3d")
}

#[test]
fn composite_body_weapon_and_render() {
    if parity_missing() || common::resource_missing("skeleton.hkx") { return; }
    static GPU: std::sync::OnceLock<Option<renderer::Gpu>> = std::sync::OnceLock::new();
    let Some(gpu) = GPU.get_or_init(|| renderer::Gpu::headless().ok()).clone() else {
        return;
    };
    let mut app = BoneEditorApp {
        resource_dir: resource(""),
        ..Default::default()
    };
    let body = fixtures().join("bone_editor/fixtures");
    app.load_composite_body(
        &gpu,
        &resource("skeleton.hkx"),
        Some(&resource("skeleton.nif")),
        &[
            body.join("malebody.nif"),
            body.join("malehands.nif"),
            body.join("missing.nif"),
        ],
    )
    .unwrap();
    let shapes = app.mesh_count();
    assert!(shapes >= 2);
    assert_eq!(app.status_text, format!("Body: 2 NIFs, {shapes} shapes"));
    app.update_body_pose();
    for draw in &app.skinned.borrow().meshes {
        assert_eq!(draw.bone_matrices.len(), draw.mesh.bone_names.len());
    }

    app.load_weapon(&gpu, &fixtures().join("aligner/fixtures/10mmpistol.nif"))
        .unwrap();
    let weapon = app.pending_weapon.take().unwrap();
    let world = app.session.as_ref().unwrap().get_world_pose();
    let anchor = world
        .get("Weapon")
        .or_else(|| world.get("RArm_Hand"))
        .unwrap()
        .1;
    assert!((weapon.transform.w_axis.x - anchor[0] as f32).abs() < 1e-3);

    let mut scene = renderer::SceneRenderer::new(&gpu);
    let (overlay, handle) = SkinnedOverlay::new();
    handle.replace(app.skinned.take());
    scene.overlays.push(overlay);
    scene.scene_root = Some(weapon);
    scene.ensure_fbo(&gpu, 64, 64);
    scene
        .try_render(
            &gpu,
            &app.camera.render_camera(),
            &renderer::LightingSetup::default(),
        )
        .unwrap();
}

#[test]
fn failed_preset_drops_the_previous_body() {
    if parity_missing() || common::resource_missing("skeleton.hkx") { return; }
    static GPU: std::sync::OnceLock<Option<renderer::Gpu>> = std::sync::OnceLock::new();
    let Some(gpu) = GPU.get_or_init(|| renderer::Gpu::headless().ok()).clone() else {
        return;
    };
    let mut app = BoneEditorApp { resource_dir: resource(""), ..Default::default() };
    let body = fixtures().join("bone_editor/fixtures");
    let hkx = resource("skeleton.hkx");
    let nif = resource("skeleton.nif");
    app.load_composite_body(&gpu, &hkx, Some(&nif), &[body.join("malebody.nif")]).unwrap();
    assert!(app.mesh_count() > 0);
    app.load_composite_body(&gpu, &hkx, Some(&nif), &[body.join("missing.nif")]).unwrap();
    assert_eq!(app.mesh_count(), 0);
    assert_eq!(app.status_text, "No body parts could be loaded");
}
