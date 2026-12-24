//! Skeleton > Show Bones: a line from each skin bone's parent node to the bone, drawn over the scene.

use std::sync::Arc;

use dear_app::wgpu;
use glam::{DVec3, Mat4};
use nif_core::model::NifFile;
use renderer::overlay::{DrawStyle, LineBatch, LineBuffer, OverlayPrograms};
use renderer::{FrameInfo, Gpu, Overlay};

use crate::panels::skeleton_ops::scan_bones;

const BONE_COLOR: [f32; 4] = [1.0, 0.85, 0.2, 1.0];
const LINE_WIDTH: f32 = 2.0;

pub fn bone_lines(nif: &NifFile, base: Mat4, batch: &mut LineBatch) {
    let parents = nif.parent_map();
    let world = |block_id: usize| {
        let t = nif.world_transform(block_id).translation;
        base.transform_point3(DVec3::from(t).as_vec3())
    };
    for bone in scan_bones(nif) {
        if let Some(&parent) = parents.get(&bone) {
            batch.push(world(parent).into(), world(bone).into(), BONE_COLOR);
        }
    }
}

#[derive(Default)]
pub struct BoneDisplay {
    pub visible: bool,
    lines: Option<LineBuffer>,
    programs: Option<Arc<OverlayPrograms>>,
}

impl BoneDisplay {
    pub fn rebuild(&mut self, gpu: &Gpu, batch: &LineBatch) {
        self.lines = None;
        if batch.is_empty() {
            return;
        }
        if self.programs.is_none() {
            match OverlayPrograms::new(gpu) {
                Ok(programs) => self.programs = Some(Arc::new(programs)),
                Err(err) => log::warn!("bone overlay unavailable: {err}"),
            }
        }
        if let Some(programs) = &self.programs {
            self.lines = programs.upload_lines(gpu, batch);
        }
    }

    pub fn new_batch() -> LineBatch {
        LineBatch::new(LINE_WIDTH)
    }
}

impl Overlay for BoneDisplay {
    fn draw(&mut self, gpu: &Gpu, pass: &mut wgpu::RenderPass<'_>, frame: &FrameInfo) {
        if !self.visible {
            return;
        }
        let (Some(programs), Some(lines)) = (&self.programs, &self.lines) else { return };
        let style = DrawStyle { depth_test: false, blend: true };
        programs.draw_lines(gpu, pass, lines, frame.proj * frame.view, (frame.width, frame.height), style);
    }
}
