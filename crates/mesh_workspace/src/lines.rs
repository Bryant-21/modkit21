//! A line overlay the app refills each frame (brush ring, skeleton, crosshair), and the brush ring
//! of `ui/mesh_workspace/brush_cursor.py`.
use std::cell::RefCell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;

use glam::{Mat3, Vec3};
use renderer::frame::FrameInfo;
use renderer::overlay::{DrawStyle, LineBatch, OverlayPrograms};
use renderer::{Gpu, Overlay};
use ui_kit::dear_app::wgpu;

const RING_SEGMENTS: usize = 64;
pub const BRUSH_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 0.9];

pub struct Lines {
    pub batch: LineBatch,
    pub style: DrawStyle,
}

/// Shared with the `LinesOverlay` in `SceneRenderer::overlays`; the app clears and refills `batch`.
pub type LinesHandle = Rc<RefCell<Lines>>;

pub struct LinesOverlay {
    lines: LinesHandle,
    programs: Option<Arc<OverlayPrograms>>,
}

impl LinesOverlay {
    /// The overlay to push onto `SceneRenderer::overlays`, and the handle the app keeps.
    pub fn new(width: f32, style: DrawStyle) -> (Box<LinesOverlay>, LinesHandle) {
        let lines = Rc::new(RefCell::new(Lines {
            batch: LineBatch::new(width),
            style,
        }));
        (
            Box::new(LinesOverlay {
                lines: lines.clone(),
                programs: None,
            }),
            lines,
        )
    }
}

impl Overlay for LinesOverlay {
    fn draw(&mut self, gpu: &Gpu, pass: &mut wgpu::RenderPass<'_>, frame: &FrameInfo) {
        let lines = self.lines.borrow();
        if lines.batch.is_empty() {
            return;
        }
        if self.programs.is_none() {
            match OverlayPrograms::new(gpu) {
                Ok(p) => self.programs = Some(Arc::new(p)),
                Err(err) => {
                    log::warn!("line overlay unavailable: {err}");
                    return;
                }
            }
        }
        let programs = self.programs.as_ref().expect("set above");
        if let Some(buffer) = programs.upload_lines(gpu, &lines.batch) {
            let viewport = (frame.width, frame.height);
            programs.draw_lines(
                gpu,
                pass,
                &buffer,
                frame.proj * frame.view,
                viewport,
                lines.style,
            );
        }
    }
}

/// Rotation taking +Z onto `n` (unit), as the Rodrigues form with its two degenerate cases.
fn z_to(n: Vec3) -> Mat3 {
    let dot = Vec3::Z.dot(n);
    if dot > 0.9999 {
        Mat3::IDENTITY
    } else if dot < -0.9999 {
        Mat3::from_diagonal(Vec3::new(1.0, -1.0, -1.0))
    } else {
        Mat3::from_axis_angle(Vec3::Z.cross(n).normalize(), dot.clamp(-1.0, 1.0).acos())
    }
}

/// The brush ring: a 64-segment circle of `radius` at `position`, facing `normal`. Nothing for a zero normal.
pub fn push_brush_ring(
    batch: &mut LineBatch,
    position: Vec3,
    normal: Vec3,
    radius: f32,
    color: [f32; 4],
) {
    if normal.length() < 1e-6 {
        return;
    }
    let rot = z_to(normal.normalize()) * radius;
    let point = |i: usize| {
        let a = TAU * i as f32 / RING_SEGMENTS as f32;
        (position + rot * Vec3::new(a.cos(), a.sin(), 0.0)).to_array()
    };
    for i in 0..RING_SEGMENTS {
        batch.push(point(i), point((i + 1) % RING_SEGMENTS), color);
    }
}
