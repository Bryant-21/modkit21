use std::sync::OnceLock;

use glam::Vec3;
use mesh_workspace::lines::{BRUSH_COLOR, LinesOverlay, push_brush_ring};
use renderer::overlay::{DrawStyle, LineBatch};
use renderer::{Gpu, LightingSetup, OrbitCamera, SceneRenderer, read_rgba};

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

#[test]
fn brush_ring_lies_on_the_surface_plane() {
    let mut batch = LineBatch::new(1.0);
    let (pos, normal) = (Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.0, 1.0, 1.0));
    push_brush_ring(&mut batch, pos, normal, 2.0, BRUSH_COLOR);
    assert_eq!(batch.len(), 64);
    for seg in batch.segments() {
        let p = Vec3::from(seg.p0) - pos;
        assert!((p.length() - 2.0).abs() < 1e-4);
        assert!(p.dot(normal.normalize()).abs() < 1e-4);
    }
    for n in [Vec3::Z, -Vec3::Z * 3.0] {
        let mut b = LineBatch::new(1.0);
        push_brush_ring(&mut b, Vec3::ZERO, n, 1.0, BRUSH_COLOR);
        assert!(b.segments().iter().all(|s| s.p0[2].abs() < 1e-6));
    }
    let mut empty = LineBatch::new(1.0);
    push_brush_ring(&mut empty, Vec3::ZERO, Vec3::ZERO, 1.0, BRUSH_COLOR);
    assert!(empty.is_empty());
}

#[test]
fn lines_overlay_draws_the_ring() {
    let Some(gpu) = headless_gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu);
    renderer.bg_color = [0.0; 3];
    let (overlay, handle) = LinesOverlay::new(
        2.0,
        DrawStyle {
            depth_test: false,
            blend: true,
        },
    );
    renderer.overlays.push(overlay);
    push_brush_ring(
        &mut handle.borrow_mut().batch,
        Vec3::ZERO,
        Vec3::Y,
        1.0,
        [1.0, 1.0, 1.0, 1.0],
    );
    renderer.ensure_fbo(&gpu, 64, 64);
    let mut camera = OrbitCamera::default();
    camera.frame_on_bounds(Vec3::ZERO, 1.0);
    renderer.render(&gpu, &camera, &LightingSetup::default());
    let rgba = read_rgba(&gpu, renderer.color_texture().unwrap()).unwrap();
    let lit = rgba.chunks(4).filter(|p| p[0] > 128).count();
    assert!(lit > 20, "{lit} ring pixels");

    handle.borrow_mut().batch.clear();
    renderer.render(&gpu, &camera, &LightingSetup::default());
    let rgba = read_rgba(&gpu, renderer.color_texture().unwrap()).unwrap();
    assert_eq!(rgba.chunks(4).filter(|p| p[0] > 128).count(), 0);
}
