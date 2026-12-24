//! Contact-sheet renderer: a small CPU rasterizer so a sheet can be drawn from any process with no
//! window and no GPU device. The ModBox renderer only has a perspective orbit camera and shared
//! material passes; these sheets need orthographic views and flat per-part colours instead.

use std::sync::Arc;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point as glyph_point};
use glam::Vec3;
use image::{Rgba, RgbaImage};

const FONT_BYTES: &[u8] = include_bytes!("../../../creation-lib-rs/crates/ui_kit/assets/fonts/Roboto-Bold.ttf");
const BACKGROUND: [u8; 3] = [238, 238, 234];
const SUPERSAMPLE: usize = 2;
pub const SHEET_WIDTH: u32 = 1520;

pub const PALETTE: [[u8; 3]; 12] = [
    [214, 39, 40],
    [31, 119, 180],
    [44, 160, 44],
    [255, 127, 14],
    [148, 103, 189],
    [23, 190, 207],
    [227, 119, 194],
    [140, 86, 75],
    [188, 189, 34],
    [0, 0, 128],
    [128, 0, 0],
    [0, 128, 128],
];
pub const BODY_COLOR: [u8; 3] = [196, 178, 160];
pub const WEAPON_COLOR: [u8; 3] = [92, 108, 128];

/// Edges of a highlighted mesh, drawn over the shaded cell where they are not hidden.
pub const HIGHLIGHT_COLOR: [u8; 3] = [0, 230, 60];

/// An RGB texture sampled nearest, wrapping.
pub struct Texture {
    pub width: usize,
    pub height: usize,
    pub texels: Vec<[u8; 3]>,
}

impl Texture {
    pub fn from_rgba(width: usize, height: usize, rgba: &[u8]) -> Texture {
        Texture { width, height, texels: rgba.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect() }
    }

    fn sample(&self, [u, v]: [f32; 2]) -> [u8; 3] {
        let x = (u.rem_euclid(1.0) * self.width as f32) as usize % self.width;
        let y = (v.rem_euclid(1.0) * self.height as f32) as usize % self.height;
        self.texels[y * self.width + x]
    }
}

#[derive(Clone)]
pub struct RenderMesh {
    pub color: [u8; 3],
    pub triangles: Vec<[Vec3; 3]>,
    /// Drawn with its texture instead of `color` (UVs per triangle corner).
    pub texture: Option<(Arc<Texture>, Vec<[[f32; 2]; 3]>)>,
    /// Its triangles' edges in this colour on top.
    pub highlight: Option<[u8; 3]>,
    /// Per triangle corner, how far that vertex sits inside another mesh (see [`heat_color`]).
    pub heat: Option<Vec<[f32; 3]>>,
}

/// Depth where the clipping ramp is yellow, and where it is full red.
pub const HEAT_YELLOW: f32 = 0.5;
pub const HEAT_RED: f32 = 3.0;
/// The x-ray overlay covers triangles with any vertex hotter than this.
const XRAY_FROM: f32 = 0.25;
const XRAY_ALPHA: f32 = 0.6;

fn lerp(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    [0, 1, 2].map(|k| (f32::from(a[k]) + (f32::from(b[k]) - f32::from(a[k])) * t) as u8)
}

/// `base` at depth 0, yellow at [`HEAT_YELLOW`], red from [`HEAT_RED`] on.
pub fn heat_color(base: [u8; 3], depth: f32) -> [u8; 3] {
    const YELLOW: [u8; 3] = [255, 220, 0];
    const RED: [u8; 3] = [255, 0, 0];
    if depth <= HEAT_YELLOW {
        lerp(base, YELLOW, (depth / HEAT_YELLOW).max(0.0))
    } else {
        lerp(YELLOW, RED, ((depth - HEAT_YELLOW) / (HEAT_RED - HEAT_YELLOW)).min(1.0))
    }
}

impl RenderMesh {
    pub fn new(color: [u8; 3], vertices: &[Vec3], triangles: &[[u32; 3]]) -> RenderMesh {
        RenderMesh { color, triangles: triangles.iter().map(|t| t.map(|i| vertices[i as usize])).collect(), texture: None, highlight: None, heat: None }
    }

    /// `depths` per vertex, as `triangles` index them.
    pub fn with_heat(mut self, depths: &[f32], triangles: &[[u32; 3]]) -> RenderMesh {
        self.heat = Some(triangles.iter().map(|t| t.map(|i| depths[i as usize])).collect());
        self
    }

    /// `uvs` per vertex, as `triangles` index them.
    pub fn with_texture(mut self, texture: Arc<Texture>, uvs: &[[f32; 2]], triangles: &[[u32; 3]]) -> RenderMesh {
        if uvs.len() > triangles.iter().flatten().copied().max().unwrap_or(0) as usize {
            self.texture = Some((texture, triangles.iter().map(|t| t.map(|i| uvs[i as usize])).collect()));
        }
        self
    }
}

#[derive(Clone, Copy)]
enum Fill<'a> {
    Flat([u8; 3]),
    Textured { texture: &'a Texture, uvs: [[f32; 2]; 3], light: f32 },
    Vertex([[u8; 3]; 3]),
}

#[derive(Clone)]
pub struct Marker {
    pub label: String,
    pub position: Vec3,
    pub color: [u8; 3],
    pub small: bool,
}

/// Orthonormal frame of the weapon in a frame's world; used by the close-up.
#[derive(Clone, Copy)]
pub struct WeaponFrame {
    pub center: Vec3,
    /// Weapon +Y (muzzle), +Z (top).
    pub forward: Vec3,
    pub up: Vec3,
    pub radius: f32,
}

#[derive(Clone, Copy)]
pub struct Eye {
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

/// Bounding sphere of a hand and what it holds, in a frame's world; used by the hand close-ups.
#[derive(Clone, Copy)]
pub struct HandFrame {
    pub center: Vec3,
    pub radius: f32,
}

#[derive(Clone)]
pub struct Frame {
    pub label: String,
    pub meshes: Vec<RenderMesh>,
    pub markers: Vec<Marker>,
    pub weapon: Option<WeaponFrame>,
    pub eye: Option<Eye>,
    /// Right, left.
    pub hands: [Option<HandFrame>; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Side,
    Front,
    Back,
    Top,
    Bottom,
    ThreeQuarter,
    FirstPerson,
    CloseUp,
    Hand,
    HandLeft,
}

impl View {
    pub fn parse(name: &str) -> Result<View, String> {
        match name {
            "side" => Ok(View::Side),
            "front" => Ok(View::Front),
            "back" | "rear" => Ok(View::Back),
            "top" => Ok(View::Top),
            "bottom" | "under" => Ok(View::Bottom),
            "three-quarter" | "34" | "3q" => Ok(View::ThreeQuarter),
            "first-person" | "1p" => Ok(View::FirstPerson),
            "close-up" | "closeup" => Ok(View::CloseUp),
            "hand" | "hand-right" => Ok(View::Hand),
            "hand-left" => Ok(View::HandLeft),
            other => Err(format!("unknown view {other:?} (side, front, back, top, bottom, three-quarter, first-person, close-up, hand, hand-left)")),
        }
    }

    fn title(self) -> &'static str {
        match self {
            View::Side => "side (from +X, +Y right, +Z up)",
            View::Front => "front (from +Y, -X right, +Z up)",
            View::Back => "back (from -Y, +X right, +Z up)",
            View::Top => "top (from +Z, +Y right, -X up)",
            View::Bottom => "bottom (from -Z, +Y right, +X up)",
            View::ThreeQuarter => "three-quarter",
            View::FirstPerson => "first-person camera",
            View::CloseUp => "weapon close-up (muzzle right)",
            View::Hand => "right hand close-up",
            View::HandLeft => "left hand close-up",
        }
    }

    fn basis(self) -> Option<(Vec3, Vec3, Vec3)> {
        let (forward, up) = match self {
            View::Side => (Vec3::NEG_X, Vec3::Z),
            View::Front => (Vec3::NEG_Y, Vec3::Z),
            View::Back => (Vec3::Y, Vec3::Z),
            View::Top => (Vec3::NEG_Z, Vec3::NEG_X),
            // +Y stays right, as in the top view, so the two compare side by side (mirrored top to bottom)
            View::Bottom => (Vec3::Z, Vec3::X),
            View::ThreeQuarter => (-Vec3::new(0.62, 0.62, 0.48).normalize(), Vec3::Z),
            View::FirstPerson | View::CloseUp | View::Hand | View::HandLeft => return None,
        };
        let right = forward.cross(up).normalize();
        Some((right, right.cross(forward), forward))
    }
}

pub struct Sheet<'a> {
    pub title: &'a str,
    pub frames: &'a [Frame],
    pub views: &'a [View],
    pub legend: &'a [(String, [u8; 3])],
    /// Cell size; `None` fits [`SHEET_WIDTH`].
    pub cell: Option<(u32, u32)>,
}

#[derive(Clone, Copy)]
enum Projection {
    Ortho { right: Vec3, up: Vec3, forward: Vec3, center: (f32, f32), scale: f32 },
    Perspective { eye: Vec3, right: Vec3, up: Vec3, forward: Vec3, focal: f32 },
}

const NEAR: f32 = 1.0;

impl Projection {
    fn project(&self, p: Vec3, w: f32, h: f32) -> Option<(f32, f32, f32)> {
        match *self {
            Projection::Ortho { right, up, forward, center, scale } => {
                Some((w * 0.5 + (p.dot(right) - center.0) * scale, h * 0.5 - (p.dot(up) - center.1) * scale, -p.dot(forward)))
            }
            Projection::Perspective { eye, right, up, forward, focal } => {
                let v = p - eye;
                let depth = v.dot(forward);
                (depth >= NEAR).then(|| (w * 0.5 + v.dot(right) / depth * focal, h * 0.5 - v.dot(up) / depth * focal, 1.0 / depth))
            }
        }
    }

    fn light(&self) -> Vec3 {
        let (right, up, forward) = match *self {
            Projection::Ortho { right, up, forward, .. } | Projection::Perspective { right, up, forward, .. } => (right, up, forward),
        };
        (right * 0.3 + up * 0.6 - forward * 0.75).normalize()
    }

    /// World distance along the view ray for a stored depth, so outlines use one threshold.
    fn distance(&self, depth: f32) -> f32 {
        match self {
            Projection::Ortho { .. } => -depth,
            Projection::Perspective { .. } => 1.0 / depth,
        }
    }
}

fn projected_range<'a>(frames: impl Iterator<Item = &'a Frame>, right: Vec3, up: Vec3) -> ((f32, f32), (f32, f32)) {
    let (mut x, mut y) = ((f32::MAX, f32::MIN), (f32::MAX, f32::MIN));
    for p in frames.flat_map(|f| f.meshes.iter()).flat_map(|m| m.triangles.iter()).flatten() {
        let (px, py) = (p.dot(right), p.dot(up));
        x = (x.0.min(px), x.1.max(px));
        y = (y.0.min(py), y.1.max(py));
    }
    (x, y)
}

/// One projection per frame of a column; axis views share a single scale and centre so frames compare directly.
fn column_projections(view: View, frames: &[Frame], w: f32, h: f32) -> Vec<Projection> {
    const MARGIN: f32 = 0.9;
    match view {
        View::FirstPerson => frames
            .iter()
            .map(|f| {
                let eye = f.eye.unwrap_or(Eye { position: Vec3::new(0.0, -5.0, 120.0), forward: Vec3::Y, up: Vec3::Z });
                let right = eye.forward.cross(eye.up).normalize();
                Projection::Perspective { eye: eye.position, right, up: right.cross(eye.forward), forward: eye.forward, focal: w * 0.5 / 40f32.to_radians().tan() }
            })
            .collect(),
        View::CloseUp => {
            let radius = frames.iter().filter_map(|f| f.weapon).map(|v| v.radius).fold(1.0f32, f32::max);
            frames
                .iter()
                .map(|f| {
                    let v = f.weapon.unwrap_or(WeaponFrame { center: Vec3::ZERO, forward: Vec3::Y, up: Vec3::Z, radius });
                    let right = v.forward;
                    let forward = -right.cross(v.up).normalize();
                    Projection::Ortho {
                        right,
                        up: v.up,
                        forward,
                        center: (v.center.dot(right), v.center.dot(v.up)),
                        scale: MARGIN * (w / (2.0 * radius)).min(h / (2.0 * radius)),
                    }
                })
                .collect()
        }
        View::Hand | View::HandLeft => frames
            .iter()
            .map(|f| match (f.hands[usize::from(view == View::HandLeft)], f.eye) {
                (Some(hand), Some(eye)) => {
                    let forward = (hand.center - eye.position).normalize();
                    let up = (eye.up - forward * eye.up.dot(forward)).normalize();
                    let right = forward.cross(up);
                    // A sphere of radius r at distance d spans tan = r / sqrt(d^2 - r^2) from the eye.
                    let reach = (hand.center - eye.position).length().max(hand.radius * 1.01);
                    let focal = MARGIN * w.min(h) * 0.5 * (reach * reach - hand.radius * hand.radius).sqrt() / hand.radius;
                    Projection::Perspective { eye: eye.position, right, up: right.cross(forward), forward, focal }
                }
                (Some(hand), None) => {
                    let (right, up, forward) = View::ThreeQuarter.basis().expect("axis view");
                    Projection::Ortho { right, up, forward, center: (hand.center.dot(right), hand.center.dot(up)), scale: MARGIN * w.min(h) / (2.0 * hand.radius) }
                }
                (None, Some(_)) => column_projections(View::FirstPerson, std::slice::from_ref(f), w, h)[0],
                (None, None) => column_projections(View::ThreeQuarter, std::slice::from_ref(f), w, h)[0],
            })
            .collect(),
        _ => {
            let (right, up, forward) = view.basis().expect("axis view");
            let ((x0, x1), (y0, y1)) = projected_range(frames.iter(), right, up);
            let scale = MARGIN * (w / (x1 - x0).max(1e-3)).min(h / (y1 - y0).max(1e-3));
            let projection = Projection::Ortho { right, up, forward, center: ((x0 + x1) * 0.5, (y0 + y1) * 0.5), scale };
            vec![projection; frames.len()]
        }
    }
}

/// Calls `visit(pixel index, barycentric weights, interpolated depth)` for every pixel centre inside the triangle.
fn cover([a, b, c]: [(f32, f32, f32); 3], w: usize, h: usize, mut visit: impl FnMut(usize, [f32; 3], f32)) {
    let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    if area.abs() < 1e-6 {
        return;
    }
    let bound = |v0: f32, v1: f32, v2: f32, max: usize| (v0.min(v1).min(v2).floor().max(0.0) as usize, (v0.max(v1).max(v2).ceil().min(max as f32 - 1.0)).max(0.0) as usize);
    let (x0, x1) = bound(a.0, b.0, c.0, w);
    let (y0, y1) = bound(a.1, b.1, c.1, h);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = ((b.0 - px) * (c.1 - py) - (b.1 - py) * (c.0 - px)) / area;
            let w1 = ((c.0 - px) * (a.1 - py) - (c.1 - py) * (a.0 - px)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            visit(y * w + x, [w0, w1, w2], w0 * a.2 + w1 * b.2 + w2 * c.2);
        }
    }
}

struct Target {
    w: usize,
    h: usize,
    color: Vec<[u8; 3]>,
    depth: Vec<f32>,
    id: Vec<u32>,
}

impl Target {
    fn new(w: usize, h: usize) -> Target {
        Target { w, h, color: vec![BACKGROUND; w * h], depth: vec![f32::MIN; w * h], id: vec![0; w * h] }
    }

    // shortcut: UVs are interpolated in screen space, exact for the orthographic views but bent on large
    // triangles in first person; interpolate UV / depth if textured first-person sheets need it.
    fn triangle(&mut self, [a, b, c]: [(f32, f32, f32); 3], fill: Fill<'_>, id: u32) {
        let (width, height) = (self.w, self.h);
        cover([a, b, c], width, height, |index, [w0, w1, w2], depth| {
            if depth > self.depth[index] {
                self.depth[index] = depth;
                self.color[index] = match fill {
                    Fill::Flat(color) => color,
                    Fill::Textured { texture, uvs, light } => {
                        let uv = [0, 1].map(|k| w0 * uvs[0][k] + w1 * uvs[1][k] + w2 * uvs[2][k]);
                        texture.sample(uv).map(|c| (f32::from(c) * light).min(255.0) as u8)
                    }
                    Fill::Vertex(colors) => [0, 1, 2].map(|k| (w0 * f32::from(colors[0][k]) + w1 * f32::from(colors[1][k]) + w2 * f32::from(colors[2][k])) as u8),
                };
                self.id[index] = id;
            }
        });
    }

    /// Alpha-blends a triangle over the colours with no depth test; `heat` is each corner's clipping depth.
    fn xray(&mut self, corners: [(f32, f32, f32); 3], heat: [f32; 3]) {
        let (width, height) = (self.w, self.h);
        cover(corners, width, height, |index, [w0, w1, w2], _| {
            let depth = w0 * heat[0] + w1 * heat[1] + w2 * heat[2];
            let alpha = XRAY_ALPHA * (depth / HEAT_RED).clamp(0.0, 1.0);
            self.color[index] = lerp(self.color[index], heat_color([0; 3], depth.max(HEAT_YELLOW)), alpha);
        });
    }

    /// A `width`-pixel line wherever it is not behind what is drawn there (within the outline's 1.5 units).
    fn line(&mut self, a: (f32, f32, f32), b: (f32, f32, f32), color: [u8; 3], width: usize, projection: &Projection) {
        let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().max(1.0) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            let distance = projection.distance(a.2 + (b.2 - a.2) * t);
            for dy in 0..width {
                for dx in 0..width {
                    let (px, py) = (x as isize + dx as isize, y as isize + dy as isize);
                    if px < 0 || py < 0 || px as usize >= self.w || py as usize >= self.h {
                        continue;
                    }
                    let index = py as usize * self.w + px as usize;
                    if self.id[index] == 0 || distance <= projection.distance(self.depth[index]) + 1.5 {
                        self.color[index] = color;
                    }
                }
            }
        }
    }

    fn outline(&mut self, projection: &Projection) {
        let copy = self.color.clone();
        for y in 0..self.h.saturating_sub(1) {
            for x in 0..self.w.saturating_sub(1) {
                let (i, right, down) = (y * self.w + x, y * self.w + x + 1, (y + 1) * self.w + x);
                let edge = [right, down].iter().any(|&n| {
                    self.id[i] != self.id[n] || (self.id[i] != 0 && (projection.distance(self.depth[i]) - projection.distance(self.depth[n])).abs() > 1.5)
                });
                if edge {
                    self.color[i] = copy[i].map(|c| c / 3);
                }
            }
        }
    }
}

fn brightness(tri: &[Vec3; 3], light: Vec3) -> f32 {
    let normal = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
    let lambert = if normal.length_squared() > 0.0 { normal.normalize().dot(light).abs() } else { 0.5 };
    0.5 + 0.5 * lambert
}

fn draw_cell(frame: &Frame, projection: &Projection, w: u32, h: u32, sheet: &mut RgbaImage, at: (u32, u32), font: &FontRef<'_>) {
    let (ssw, ssh) = (w as usize * SUPERSAMPLE, h as usize * SUPERSAMPLE);
    let mut target = Target::new(ssw, ssh);
    let raster = rescale(projection, SUPERSAMPLE as f32);
    let light = projection.light();
    for (index, mesh) in frame.meshes.iter().enumerate() {
        let id = index as u32 + 1;
        for (t, tri) in mesh.triangles.iter().enumerate() {
            let projected = tri.map(|p| raster.project(p, ssw as f32, ssh as f32));
            if let [Some(a), Some(b), Some(c)] = projected {
                let light = brightness(tri, light);
                let lit = mesh.color.map(|c| (f32::from(c) * light).min(255.0) as u8);
                let fill = match (&mesh.texture, &mesh.heat) {
                    (_, Some(heat)) => Fill::Vertex(heat[t].map(|d| heat_color(lit, d))),
                    (Some((texture, uvs)), None) => Fill::Textured { texture, uvs: uvs[t], light },
                    (None, None) => Fill::Flat(lit),
                };
                target.triangle([a, b, c], fill, id);
            }
        }
    }
    target.outline(&raster);
    for (mesh, heat) in frame.meshes.iter().filter_map(|m| m.heat.as_ref().map(|h| (m, h))) {
        for (tri, depths) in mesh.triangles.iter().zip(heat).filter(|(_, d)| d.iter().any(|d| *d > XRAY_FROM)) {
            if let [Some(a), Some(b), Some(c)] = tri.map(|p| raster.project(p, ssw as f32, ssh as f32)) {
                target.xray([a, b, c], *depths);            }
        }
    }
    for mesh in frame.meshes.iter().filter(|m| m.highlight.is_some()) {
        let color = mesh.highlight.unwrap_or(HIGHLIGHT_COLOR);
        for tri in &mesh.triangles {
            if let [Some(a), Some(b), Some(c)] = tri.map(|p| raster.project(p, ssw as f32, ssh as f32)) {
                for (from, to) in [(a, b), (b, c), (c, a)] {
                    target.line(from, to, color, SUPERSAMPLE, &raster);
                }
            }
        }
    }
    for y in 0..h as usize {
        for x in 0..w as usize {
            let mut sum = [0u32; 3];
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let c = target.color[(y * SUPERSAMPLE + sy) * ssw + x * SUPERSAMPLE + sx];
                    for k in 0..3 {
                        sum[k] += u32::from(c[k]);
                    }
                }
            }
            let n = (SUPERSAMPLE * SUPERSAMPLE) as u32;
            sheet.put_pixel(at.0 + x as u32, at.1 + y as u32, Rgba([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]));
        }
    }
    let mut placed: Vec<(i32, i32, i32, i32)> = vec![(at.0 as i32, at.1 as i32, at.0 as i32 + w as i32, at.1 as i32 + 30)];
    for marker in &frame.markers {
        let Some((x, y, _)) = projection.project(marker.position, w as f32, h as f32) else { continue };
        if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
            continue;
        }
        let (px, py) = (at.0 as i32 + x as i32, at.1 as i32 + y as i32);
        let radius = if marker.small { 3 } else { 6 };
        disc(sheet, px, py, radius + 1, [255, 255, 255]);
        disc(sheet, px, py, radius, marker.color);
        if marker.label.is_empty() {
            continue;
        }
        let size = if marker.small { 13.0 } else { 16.0 };
        let (tw, th) = (text_width(font, &marker.label, size) as i32 + 6, size as i32 + 4);
        let offsets = [(10, -th - 2), (10, 4), (-tw - 10, -th - 2), (-tw - 10, 4), (10, -2 * th - 4), (10, th + 6), (-tw - 10, -2 * th - 4), (-tw - 10, th + 6)];
        let (cell_x0, cell_y0, cell_x1, cell_y1) = (at.0 as i32, at.1 as i32, (at.0 + w) as i32, (at.1 + h) as i32);
        let fits = |&(dx, dy): &(i32, i32)| {
            let r = (px + dx, py + dy, px + dx + tw, py + dy + th);
            r.0 >= cell_x0 && r.1 >= cell_y0 && r.2 <= cell_x1 && r.3 <= cell_y1 && !placed.iter().any(|o| r.0 < o.2 && o.0 < r.2 && r.1 < o.3 && o.1 < r.3)
        };
        let (dx, dy) = offsets.iter().find(|o| fits(o)).copied().unwrap_or(offsets[0]);
        let rect = (px + dx, py + dy, px + dx + tw, py + dy + th);
        placed.push(rect);
        fill(sheet, rect, [255, 255, 255]);
        text(sheet, font, &marker.label, size, rect.0 + 3, rect.1 + 1, [20, 20, 20]);
    }
}

fn fill(image: &mut RgbaImage, (x0, y0, x1, y1): (i32, i32, i32, i32), color: [u8; 3]) {
    for y in y0.max(0)..y1.min(image.height() as i32) {
        for x in x0.max(0)..x1.min(image.width() as i32) {
            image.put_pixel(x as u32, y as u32, Rgba([color[0], color[1], color[2], 255]));
        }
    }
}

fn disc(image: &mut RgbaImage, cx: i32, cy: i32, r: i32, color: [u8; 3]) {
    for y in -r..=r {
        for x in -r..=r {
            if x * x + y * y <= r * r && cx + x >= 0 && cy + y >= 0 && (cx + x) < image.width() as i32 && (cy + y) < image.height() as i32 {
                image.put_pixel((cx + x) as u32, (cy + y) as u32, Rgba([color[0], color[1], color[2], 255]));
            }
        }
    }
}

fn text_width(font: &FontRef<'_>, value: &str, size: f32) -> f32 {
    let scaled = font.as_scaled(PxScale::from(size));
    value.chars().map(|c| scaled.h_advance(font.glyph_id(c))).sum()
}

fn text(image: &mut RgbaImage, font: &FontRef<'_>, value: &str, size: f32, x: i32, y: i32, color: [u8; 3]) {
    let scale = PxScale::from(size);
    let scaled = font.as_scaled(scale);
    let (mut pen, baseline) = (x as f32, y as f32 + scaled.ascent());
    for c in value.chars() {
        let id = font.glyph_id(c);
        if let Some(outline) = font.outline_glyph(id.with_scale_and_position(scale, glyph_point(pen, baseline))) {
            let bounds = outline.px_bounds();
            outline.draw(|gx, gy, coverage| {
                let (px, py) = (bounds.min.x as i32 + gx as i32, bounds.min.y as i32 + gy as i32);
                if px >= 0 && py >= 0 && px < image.width() as i32 && py < image.height() as i32 {
                    let under = *image.get_pixel(px as u32, py as u32);
                    let blend = |i: usize| (f32::from(under[i]) * (1.0 - coverage) + f32::from(color[i]) * coverage) as u8;
                    image.put_pixel(px as u32, py as u32, Rgba([blend(0), blend(1), blend(2), 255]));
                }
            });
        }
        pen += scaled.h_advance(id);
    }
}

const TITLE_HEIGHT: u32 = 36;
const LEGEND_ROW: u32 = 26;

/// Draws one row per frame and one column per view; every cell carries its own view and frame label.
pub fn contact_sheet(sheet: &Sheet<'_>) -> Result<RgbaImage, String> {
    if sheet.frames.is_empty() || sheet.views.is_empty() {
        return Err("a sheet needs at least one frame and one view".into());
    }
    let font = FontRef::try_from_slice(FONT_BYTES).map_err(|e| e.to_string())?;
    // A still has one frame, so its views wrap into a grid to stay large.
    let single_frame_grid = sheet.frames.len() == 1 && sheet.views.len() > 2;
    let columns = if single_frame_grid { 2 } else { sheet.views.len() as u32 };
    let rows = if single_frame_grid { (sheet.views.len() as u32).div_ceil(2) } else { sheet.frames.len() as u32 };
    let (cell_w, cell_h) = sheet.cell.unwrap_or_else(|| {
        let w = (SHEET_WIDTH / columns).max(320);
        (w, w * 3 / 4)
    });
    let width = cell_w * columns;

    let mut legend_layout: Vec<(i32, i32, &str, [u8; 3])> = Vec::new();
    let (mut lx, mut ly) = (10i32, 0i32);
    for (label, color) in sheet.legend {
        let entry = 26 + text_width(&font, label, 18.0) as i32 + 18;
        if lx + entry > width as i32 {
            lx = 10;
            ly += LEGEND_ROW as i32;
        }
        legend_layout.push((lx, ly, label, *color));
        lx += entry;
    }
    let legend_height = if sheet.legend.is_empty() { 0 } else { ly as u32 + LEGEND_ROW + 8 };
    let height = TITLE_HEIGHT + cell_h * rows + legend_height;
    let mut image = RgbaImage::from_pixel(width, height, Rgba([255, 255, 255, 255]));
    text(&mut image, &font, sheet.title, 22.0, 10, 6, [10, 10, 10]);

    for (column, view) in sheet.views.iter().enumerate() {
        let projections = column_projections(*view, sheet.frames, cell_w as f32, cell_h as f32);
        for (row, frame) in sheet.frames.iter().enumerate() {
            let (grid_column, grid_row) = if single_frame_grid { (column as u32 % 2, column as u32 / 2) } else { (column as u32, row as u32) };
            let at = (grid_column * cell_w, TITLE_HEIGHT + grid_row * cell_h);
            draw_cell(frame, &projections[row], cell_w, cell_h, &mut image, at, &font);
            let label = format!("{}  |  {}", view.title(), frame.label);
            let box_w = text_width(&font, &label, 18.0) as i32 + 10;
            fill(&mut image, (at.0 as i32 + 2, at.1 as i32 + 2, at.0 as i32 + 2 + box_w, at.1 as i32 + 26), [255, 255, 255]);
            text(&mut image, &font, &label, 18.0, at.0 as i32 + 7, at.1 as i32 + 3, [10, 10, 10]);
            let (x0, y0, x1, y1) = (at.0 as i32, at.1 as i32, (at.0 + cell_w) as i32, (at.1 + cell_h) as i32);
            fill(&mut image, (x0, y1 - 1, x1, y1), [120, 120, 120]);
            fill(&mut image, (x1 - 1, y0, x1, y1), [120, 120, 120]);
        }
    }
    let legend_top = (TITLE_HEIGHT + cell_h * rows + 6) as i32;
    for (x, y, label, color) in legend_layout {
        fill(&mut image, (x, legend_top + y + 3, x + 18, legend_top + y + 21), color);
        text(&mut image, &font, label, 18.0, x + 24, legend_top + y, [10, 10, 10]);
    }
    Ok(image)
}

fn rescale(projection: &Projection, factor: f32) -> Projection {
    match *projection {
        Projection::Ortho { right, up, forward, center, scale } => Projection::Ortho { right, up, forward, center, scale: scale * factor },
        Projection::Perspective { eye, right, up, forward, focal } => Projection::Perspective { eye, right, up, forward, focal: focal * factor },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_back_view_draws_a_square_with_its_texture_and_a_highlight_draws_its_edges() {
        // Facing -Y, U along +X: from the back (+X right) the red texel is on the left, the blue on the right.
        let texture = Arc::new(Texture { width: 2, height: 1, texels: vec![[255, 0, 0], [0, 0, 255]] });
        let v = [Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 1.0), Vec3::new(-1.0, 0.0, 1.0)];
        let t = [[0, 1, 2], [0, 2, 3]];
        let square = RenderMesh::new([0, 0, 0], &v, &t).with_texture(texture, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], &t);
        let draw = |mesh: RenderMesh| {
            let frame = Frame { label: "f0".into(), meshes: vec![mesh], markers: vec![], weapon: None, eye: None, hands: [None, None] };
            contact_sheet(&Sheet { title: "t", frames: &[frame], views: &[View::Back], legend: &[], cell: Some((200, 150)) }).unwrap()
        };
        let image = draw(square.clone());
        let (left, right) = (image.get_pixel(60, TITLE_HEIGHT + 100), image.get_pixel(140, TITLE_HEIGHT + 100));
        assert!(left[0] > 150 && left[2] < 60, "{left:?}");
        assert!(right[2] > 150 && right[0] < 60, "{right:?}");
        // The diagonal shared by its two triangles crosses the middle.
        let lit = draw(RenderMesh { highlight: Some(HIGHLIGHT_COLOR), ..square });
        let green = (90..110).flat_map(|x| (65..85).map(move |y| (x, y))).any(|(x, y)| {
            let p = lit.get_pixel(x, TITLE_HEIGHT + y);
            p[1] > 150 && p[0] < 100 && p[2] < 100
        });
        assert!(green);
    }
}
