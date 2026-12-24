//! Skinned bodies drawn into the scene (aligner, bone_editor, weight_painter): an `Overlay` over a shared
//! handle the app refills with meshes and bone palettes.
use std::cell::RefCell;
use std::rc::Rc;

use glam::Mat4;
use renderer::frame::FrameInfo;
use renderer::skinned::{DrawParams, SkinnedMesh, SkinnedRenderer};
use renderer::{Gpu, Overlay};
use ui_kit::dear_app::wgpu;

pub struct SkinnedDraw {
    pub mesh: SkinnedMesh,
    /// Empty draws the bind pose.
    pub bone_matrices: Vec<Mat4>,
}

pub struct SkinnedScene {
    pub visible: bool,
    pub meshes: Vec<SkinnedDraw>,
    /// Everything but `mvp` and `bone_matrices` (weight/segment modes, alpha, mask, lights).
    pub style: DrawParams<'static>,
}

impl Default for SkinnedScene {
    fn default() -> Self {
        Self {
            visible: true,
            meshes: Vec::new(),
            style: DrawParams::default(),
        }
    }
}

pub type SkinnedHandle = Rc<RefCell<SkinnedScene>>;

pub struct SkinnedOverlay {
    scene: SkinnedHandle,
    renderer: Option<SkinnedRenderer>,
    failed: bool,
}

impl SkinnedOverlay {
    /// The overlay to push onto `SceneRenderer::overlays`, and the handle the app keeps.
    pub fn new() -> (Box<SkinnedOverlay>, SkinnedHandle) {
        let scene = SkinnedHandle::default();
        (
            Box::new(SkinnedOverlay {
                scene: scene.clone(),
                renderer: None,
                failed: false,
            }),
            scene,
        )
    }
}

impl Overlay for SkinnedOverlay {
    fn draw(&mut self, gpu: &Gpu, pass: &mut wgpu::RenderPass<'_>, frame: &FrameInfo) {
        let scene = self.scene.borrow();
        if !scene.visible || scene.meshes.is_empty() || self.failed {
            return;
        }
        if self.renderer.is_none() {
            match SkinnedRenderer::for_scene_pass(gpu) {
                Ok(r) => self.renderer = Some(r),
                Err(err) => {
                    log::warn!("skinned overlay unavailable: {err}");
                    self.failed = true;
                    return;
                }
            }
        }
        let renderer = self.renderer.as_ref().expect("set above");
        for draw in &scene.meshes {
            let params = DrawParams {
                mvp: frame.proj * frame.view,
                bone_matrices: &draw.bone_matrices,
                ..scene.style.clone()
            };
            renderer.render(gpu, pass, &draw.mesh, &params);
        }
    }
}
