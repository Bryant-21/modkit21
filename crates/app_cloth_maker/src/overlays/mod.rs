//! Each overlay is a pure geometry builder; the viewport feeds lines to a `LinesOverlay`, triangles to
//! [`SolidOverlay`] and draws particle sprites with ImGui.
pub mod capsule;
pub mod constraint;
pub mod controls;
pub mod particle;
pub mod region;
pub mod velocity;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use renderer::frame::FrameInfo;
use renderer::overlay::{DrawStyle, LineBatch, OverlayPrograms, SolidVertex};
use renderer::{Gpu, Overlay};
use ui_kit::dear_app::wgpu;

/// One interleaved overlay vertex as the vertex buffers hold it: x, y, z, r, g, b, a.
pub type ColorVertex = [f32; 7];

pub fn push_pairs(batch: &mut LineBatch, rows: &[ColorVertex]) {
    for pair in rows.chunks_exact(2) {
        let (a, b) = (pair[0], pair[1]);
        batch.push_gradient(
            [a[0], a[1], a[2]],
            [a[3], a[4], a[5], a[6]],
            [b[0], b[1], b[2]],
            [b[3], b[4], b[5], b[6]],
        );
    }
}

pub fn solid(points: &[[f32; 3]], color: [f32; 4]) -> Vec<SolidVertex> {
    points.iter().map(|&position| SolidVertex { position, color }).collect()
}

/// Triangle groups, each drawn with its own depth/blend state, in order.
pub type SolidGroups = Vec<(DrawStyle, Vec<SolidVertex>)>;
pub type SolidHandle = Rc<RefCell<SolidGroups>>;

/// The triangle counterpart of `mesh_workspace::lines::LinesOverlay` (region and capsule fills).
pub struct SolidOverlay {
    groups: SolidHandle,
    programs: Option<Arc<OverlayPrograms>>,
}

impl SolidOverlay {
    pub fn new() -> (Box<SolidOverlay>, SolidHandle) {
        let groups: SolidHandle = Rc::default();
        (
            Box::new(SolidOverlay {
                groups: groups.clone(),
                programs: None,
            }),
            groups,
        )
    }
}

impl Overlay for SolidOverlay {
    fn draw(&mut self, gpu: &Gpu, pass: &mut wgpu::RenderPass<'_>, frame: &FrameInfo) {
        let groups = self.groups.borrow();
        if groups.iter().all(|(_, v)| v.is_empty()) {
            return;
        }
        if self.programs.is_none() {
            match OverlayPrograms::new(gpu) {
                Ok(p) => self.programs = Some(Arc::new(p)),
                Err(err) => {
                    log::warn!("solid overlay unavailable: {err}");
                    return;
                }
            }
        }
        let programs = self.programs.as_ref().expect("set above");
        for (style, vertices) in groups.iter() {
            if let Some(buffer) = programs.upload_triangles(gpu, vertices) {
                programs.draw_triangles(
                    gpu,
                    pass,
                    &buffer,
                    frame.proj * frame.view,
                    (frame.width, frame.height),
                    *style,
                );
            }
        }
    }
}
