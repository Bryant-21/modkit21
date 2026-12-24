use std::cell::RefCell;
use std::f64::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;

use mesh_workspace::lines::Lines;
use nif_core::vehicle_cut::Preview;
use renderer::frame::FrameInfo;
use renderer::overlay::{DrawStyle, OverlayPrograms, SolidVertex};
use renderer::{Gpu, Overlay};
use ui_kit::dear_app::wgpu;

use crate::points::{ModPoint, TURNTABLE_RADIUS};
use crate::project::{Project, Region};

pub type SolidHandle = Rc<RefCell<Vec<SolidVertex>>>;

pub struct SolidOverlay {
    triangles: SolidHandle,
    programs: Option<Arc<OverlayPrograms>>,
}

impl SolidOverlay {
    pub fn new() -> (Box<SolidOverlay>, SolidHandle) {
        let triangles = SolidHandle::default();
        (Box::new(SolidOverlay { triangles: triangles.clone(), programs: None }), triangles)
    }
}

impl Overlay for SolidOverlay {
    fn draw(&mut self, gpu: &Gpu, pass: &mut wgpu::RenderPass<'_>, frame: &FrameInfo) {
        let triangles = self.triangles.borrow();
        if triangles.is_empty() {
            return;
        }
        if self.programs.is_none() {
            match OverlayPrograms::new(gpu) {
                Ok(p) => self.programs = Some(Arc::new(p)),
                Err(err) => return log::warn!("vehicle maker overlay unavailable: {err}"),
            }
        }
        let programs = self.programs.as_ref().expect("set above");
        if let Some(buffer) = programs.upload_triangles(gpu, &triangles) {
            let style = DrawStyle { depth_test: true, blend: true };
            programs.draw_triangles(gpu, pass, &buffer, frame.proj * frame.view, (frame.width, frame.height), style);
        }
    }
}

const BODY: [f32; 3] = [0.62, 0.63, 0.66];
const PALETTE: [[f32; 3]; 8] = [
    [0.90, 0.45, 0.20],
    [0.25, 0.65, 0.95],
    [0.35, 0.80, 0.40],
    [0.95, 0.80, 0.25],
    [0.75, 0.40, 0.90],
    [0.95, 0.35, 0.55],
    [0.30, 0.85, 0.80],
    [0.70, 0.55, 0.35],
];

pub fn part_colour(index: usize) -> [f32; 3] {
    PALETTE[index % PALETTE.len()]
}

/// Over the textured model, parts are tinted this much, lifted by the caller's `lift` so the depth test keeps them.
const TINT_ALPHA: f32 = 0.55;

/// Each part in its colour, the selected one brighter, dropped pieces faint red. `part_of` maps the preview's
/// part index to the project's;
/// `tint` draws only parts and dropped pieces, see-through, over the renderer's model. Only triangles
/// `keep(shape, triangle)` are drawn.
pub fn model_triangles(
    preview: &Preview,
    part_of: &[Option<usize>],
    selected: Option<usize>,
    tint: bool,
    lift: f32,
    keep: impl Fn(usize, usize) -> bool,
) -> Vec<SolidVertex> {
    let light = glam::Vec3::new(0.4, -0.6, 0.7).normalize();
    let mut out = Vec::new();
    for (s, shape) in preview.shapes.iter().enumerate() {
        for (t, tri) in shape.triangles.iter().enumerate() {
            if !keep(s, t) {
                continue;
            }
            let p = tri.map(|i| glam::DVec3::from(shape.positions[i]).as_vec3());
            let normal = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
            let shade = 0.35 + 0.65 * normal.dot(light).abs();
            let part = shape.part[t].and_then(|k| part_of.get(k).copied().flatten());
            if tint && part.is_none() && !shape.dropped[t] {
                continue;
            }
            let (base, alpha): ([f32; 3], f32) = match part {
                _ if shape.dropped[t] => ([0.8, 0.15, 0.15], 0.35),
                Some(k) if Some(k) == selected => (part_colour(k).map(|c| (c * 1.25).min(1.0)), 1.0),
                Some(k) => (part_colour(k), 1.0),
                None => (BODY, 1.0),
            };
            let (shade, alpha, lift) = if tint { (1.0, alpha.min(TINT_ALPHA), normal * lift) } else { (shade, alpha, glam::Vec3::ZERO) };
            let color = [base[0] * shade, base[1] * shade, base[2] * shade, alpha];
            out.extend(p.map(|position| SolidVertex { position: (position + lift).into(), color }));
        }
    }
    out
}

/// Each triangle's edges, lifted along its normal so the depth-tested lines sit on the surface they outline.
pub fn wire(lines: &mut Lines, preview: &Preview, lift: f32, keep: impl Fn(usize, usize) -> bool) {
    lines.batch.clear();
    for (s, shape) in preview.shapes.iter().enumerate() {
        for (_, tri) in shape.triangles.iter().enumerate().filter(|(t, _)| keep(s, *t)) {
            let p = tri.map(|i| glam::DVec3::from(shape.positions[i]).as_vec3());
            let lift = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero() * lift;
            for k in 0..3 {
                lines.batch.push((p[k] + lift).into(), (p[(k + 1) % 3] + lift).into(), WIRE);
            }
        }
    }
}

const WIRE: [f32; 4] = [0.05, 0.05, 0.05, 0.55];
const HOVER: [f32; 4] = [1.0, 1.0, 0.35, 0.45];

pub fn highlight(preview: &Preview, shape: usize, triangles: &[usize], lift: f32) -> Vec<SolidVertex> {
    let s = &preview.shapes[shape];
    let mut out = Vec::with_capacity(triangles.len() * 3);
    for &t in triangles {
        let p = s.triangles[t].map(|i| glam::DVec3::from(s.positions[i]).as_vec3());
        let lift = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero() * lift;
        out.extend(p.map(|position| SolidVertex { position: (position + lift).into(), color: HOVER }));
    }
    out
}

const LINE: [f32; 4] = [1.0, 1.0, 1.0, 0.9];
const SELECTED: [f32; 4] = [1.0, 0.85, 0.2, 1.0];

fn f(p: [f64; 3]) -> [f32; 3] {
    p.map(|c| c as f32)
}

fn circle(lines: &mut Lines, centre: [f64; 3], u: [f64; 3], v: [f64; 3], r: f64, color: [f32; 4]) {
    let at = |k: usize| {
        let a = TAU * k as f64 / 48.0;
        [0, 1, 2].map(|i| centre[i] + r * (a.cos() * u[i] + a.sin() * v[i]))
    };
    for k in 0..48 {
        lines.batch.push(f(at(k)), f(at(k + 1)), color);
    }
}

fn cuboid(lines: &mut Lines, b: [f64; 6], color: [f32; 4]) {
    let corner = |k: usize| [b[k & 1], b[2 + (k >> 1 & 1)], b[4 + (k >> 2 & 1)]];
    for (a, c) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
        lines.batch.push(f(corner(a)), f(corner(c)), color);
    }
}

fn cross(lines: &mut Lines, at: [f64; 3], size: f64, color: [f32; 4]) {
    for k in 0..3 {
        let (mut a, mut b) = (at, at);
        a[k] -= size;
        b[k] += size;
        lines.batch.push(f(a), f(b), color);
    }
}

/// A plane's square of `size` about the point of it nearest `near`.
fn plane(lines: &mut Lines, n: [f64; 4], near: [f64; 3], size: f64, color: [f32; 4]) {
    let normal = glam::DVec3::new(n[0], n[1], n[2]).normalize_or_zero();
    let p = glam::DVec3::from(near);
    let on = p - normal * (normal.dot(p) - n[3]);
    let u = normal.any_orthonormal_vector();
    let v = normal.cross(u);
    let c = |a: f64, b: f64| (on + (u * a + v * b) * size).to_array();
    let corners = [c(-1.0, -1.0), c(1.0, -1.0), c(1.0, 1.0), c(-1.0, 1.0)];
    for k in 0..4 {
        lines.batch.push(f(corners[k]), f(corners[(k + 1) % 4]), color);
    }
    lines.batch.push(f(on.to_array()), f((on + normal * size * 0.5).to_array()), color);
}

pub const FRONT: [f32; 4] = [0.45, 0.9, 0.45, 1.0];

/// The arrow on the ground from the model's front edge, pointing the way it drives (+Y): from its tail to its tip.
pub fn front_arrow(extent: ([f64; 3], [f64; 3])) -> ([f64; 3], [f64; 3]) {
    let (lo, hi) = extent;
    let length = ((hi[1] - lo[1]) * 0.15).max(20.0);
    let x = (lo[0] + hi[0]) / 2.0;
    ([x, hi[1], 0.0], [x, hi[1] + length, 0.0])
}

pub fn guides(
    lines: &mut Lines,
    project: &Project,
    selected: Option<usize>,
    middles: &crate::project::Middles,
    extent: Option<([f64; 3], [f64; 3])>,
) {
    lines.batch.clear();
    if let Some(extent) = extent {
        let (tail, tip) = front_arrow(extent);
        let head = (tip[1] - tail[1]) * 0.3;
        lines.batch.push(f(tail), f(tip), FRONT);
        for side in [-1.0, 1.0] {
            lines.batch.push(f(tip), f([tip[0] + side * head * 0.6, tip[1] - head, 0.0]), FRONT);
        }
    }
    for (k, part) in project.parts.iter().enumerate() {
        let color = if Some(k) == selected { SELECTED } else { LINE };
        let near = part.pivot.or_else(|| middles.get(&part.name).copied()).unwrap_or_default();
        match &part.region {
            Region::Wheel { centre, radius, width } => {
                for side in [-0.5, 0.5] {
                    let c = [centre[0] + side * width, centre[1], centre[2]];
                    circle(lines, c, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], *radius, color);
                }
            }
            Region::Box { boxes } => boxes.iter().for_each(|b| cuboid(lines, *b, color)),
            Region::Ball { centre, radius } => {
                for (u, v) in [([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]), ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0])] {
                    circle(lines, *centre, u, v, *radius, color);
                }
            }
            Region::Slice { planes, within } => {
                for n in planes {
                    plane(lines, *n, near, 60.0, color);
                }
                within.iter().for_each(|b| cuboid(lines, *b, [color[0], color[1], color[2], 0.4]));
            }
            Region::Paint { .. } => {}
        }
        if Some(k) == selected {
            cross(lines, near, 6.0, SELECTED);
        }
    }
    for b in &project.drop {
        cuboid(lines, *b, [0.9, 0.2, 0.2, 0.9]);
    }
    if let Some(seat) = project.seat {
        cross(lines, seat, 10.0, [0.3, 1.0, 0.4, 1.0]);
        let marker = project.marker();
        lines.batch.push(f(seat), f(marker), [0.3, 1.0, 0.4, 0.6]);
        cross(lines, marker, 4.0, [0.3, 1.0, 0.4, 0.6]);
    }
    for lamp in &project.lamps {
        circle(lines, *lamp, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], project.lamp_radius, [1.0, 0.95, 0.5, 1.0]);
    }
}

const POINT: [f32; 4] = [0.35, 0.9, 1.0, 1.0];

pub fn point_guides(lines: &mut Lines, placed: &[(&ModPoint, [f64; 3])], picked: Option<&str>) {
    for (p, at) in placed {
        let color = if picked == Some(p.name.as_str()) { SELECTED } else { POINT };
        cross(lines, *at, 5.0, color);
        if p.name == "RoofGun" {
            circle(lines, *at, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], TURNTABLE_RADIUS * p.scale, color);
        }
    }
}
