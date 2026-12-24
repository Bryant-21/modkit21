//! Pattern tube: a tube covered in holes, pockets, dimples or bumps, built from quads only so it subdivides cleanly
//! (the "Modkit Tube" primitive).
//!
//! The tube is a quad grid in (angle, height). Each feature owns a cell of that grid: the c x cv block in its middle
//! becomes the feature, its boundary is laid on the feature's outline (a rounded rectangle: circle, slot or
//! rectangle), and the loops between outline and cell edge blend from one shape to the other. Every grid vertex
//! keeps four edges; only the four block corners get five. Holes are drilled along the radius through the feature
//! centre (round seen straight on, parallel walls), and a cell is measured in real lengths so a round feature never
//! turns oval. With a support distance, every crease gets a loop that far away on each side to keep the edge crisp
//! under TurboSmooth; with none, the same object is the low poly.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

pub const MAT_OUTER: u8 = 1;
pub const MAT_INNER: u8 = 2;
pub const MAT_WALL: u8 = 3;
pub const MAT_FLOOR: u8 = 4;
pub const MAT_CAP: u8 = 5;

/// Fields are documented in `McTubeParams` in `include/max_core.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TubeParams {
    pub radius: f32,
    pub length: f32,
    pub thickness: f32,
    pub mode: i32,
    pub shape: i32,
    pub profile: i32,
    pub around: i32,
    pub rows: i32,
    pub width: f32,
    pub feature_length: f32,
    pub corner: f32,
    pub turn: i32,
    pub depth: f32,
    pub stagger: f32,
    pub twist: f32,
    pub start_angle: f32,
    pub margin_start: f32,
    pub margin_end: f32,
    pub support: f32,
    pub sides: i32,
    pub loops: i32,
    pub ridge: f32,
    pub stagger_along: i32,
    pub base: i32,
    pub arc: f32,
    pub plate_width: f32,
    pub margin_side: f32,
    pub caps: i32,
    pub cap_thickness: f32,
    pub cap_recess: f32,
    pub bore: f32,
    pub cap_holes: i32,
    pub cap_hole_size: f32,
    pub cap_hole_ring: f32,
    pub helix: f32,
    pub plain: i32,
    /// Loops round each feature out to its cell edge; 0 = as many as keep the quads square (at least `loops`).
    pub rings: i32,
    /// Segments round a full tube (rounded to a multiple of `around` when there are features); 0 = from the cells.
    pub tube_sides: i32,
}

impl Default for TubeParams {
    fn default() -> Self {
        Self {
            radius: 2.0,
            length: 12.0,
            thickness: 0.3,
            mode: 0,
            shape: 0,
            profile: 0,
            around: 12,
            rows: 8,
            width: 0.5,
            feature_length: 1.5,
            corner: 0.1,
            turn: 0,
            depth: 0.15,
            stagger: 0.5,
            twist: 0.0,
            start_angle: 0.0,
            margin_start: 1.0,
            margin_end: 1.0,
            support: 0.03,
            sides: 16,
            loops: 1,
            ridge: 0.1,
            stagger_along: 0,
            base: 0,
            arc: 360.0,
            plate_width: 4.0,
            margin_side: 0.3,
            caps: 0,
            cap_thickness: 0.3,
            cap_recess: 0.0,
            bore: 1.0,
            cap_holes: 8,
            cap_hole_size: 0.3,
            cap_hole_ring: 1.1,
            helix: 0.0,
            plain: 0,
            rings: 0,
            tube_sides: 0,
        }
    }
}

#[derive(Default)]
pub struct TubeMesh {
    pub points: Vec<[f32; 3]>,
    pub quads: Vec<[u32; 4]>,
    pub mats: Vec<u8>,
}

type P2 = [f64; 2];
type P3 = [f64; 3];

fn lerp2(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// A rounded rectangle centred on the feature, x around the tube (arc length at the outer radius), y along it.
#[derive(Clone, Copy)]
struct Outline {
    a: f64,
    b: f64,
    corner: f64,
}

impl Outline {
    fn offset(self, by: f64) -> Self {
        Self { a: self.a + by, b: self.b + by, corner: (self.corner + by).max(0.0) }
    }

    fn radius(self) -> f64 {
        self.corner.min(self.a).min(self.b).max(0.0)
    }

    /// Length of side 0 (bottom) and side 1 (right). A side runs between the midpoints of two corner arcs, so a
    /// circle's sides are its four quarters around the diagonals.
    fn side_lengths(self) -> (f64, f64) {
        let r = self.radius();
        let arc = r * PI / 2.0;
        (2.0 * (self.a - r) + arc, 2.0 * (self.b - r) + arc)
    }

    /// The point a fraction `f` along side 0 bottom, 1 right, 2 top, 3 left; counter-clockwise seen from outside.
    fn point(self, side: usize, f: f64) -> P2 {
        let r = self.radius();
        let (hx, hy) = (self.a - r, self.b - r);
        let centres = [[-hx, -hy], [hx, -hy], [hx, hy], [-hx, hy]];
        let (c0, c1) = (centres[side], centres[(side + 1) % 4]);
        let start = (225.0 + 90.0 * side as f64).to_radians();
        let arc = r * PI / 4.0;
        let straight = ((c1[0] - c0[0]).powi(2) + (c1[1] - c0[1]).powi(2)).sqrt();
        let u = f.clamp(0.0, 1.0) * (2.0 * arc + straight);
        let on = |c: P2, angle: f64| [c[0] + r * angle.cos(), c[1] + r * angle.sin()];
        if arc > 0.0 && u < arc {
            on(c0, start + u / r)
        } else if u <= arc + straight {
            let t = if straight > 0.0 { (u - arc) / straight } else { 0.0 };
            on(lerp2(c0, c1, t), start + PI / 4.0)
        } else {
            on(c1, start + PI / 4.0 + (u - arc - straight) / r.max(1e-12))
        }
    }
}

/// A ring of `2 * (c + cv)` points, counter-clockwise from the bottom-left corner: side 0 has c segments,
/// side 1 cv, side 2 c, side 3 cv.
fn ring_side(q: usize, c: usize, cv: usize) -> (usize, f64) {
    if q < c {
        (0, q as f64 / c as f64)
    } else if q < c + cv {
        (1, (q - c) as f64 / cv as f64)
    } else if q < 2 * c + cv {
        (2, (q - c - cv) as f64 / c as f64)
    } else {
        (3, (q - 2 * c - cv) as f64 / cv as f64)
    }
}

/// Position in the ring of the block boundary vertex (i, j), i across (0..=c), j along (0..=cv).
fn ring_index(i: usize, j: usize, c: usize, cv: usize) -> usize {
    if j == 0 && i < c {
        i
    } else if i == c && j < cv {
        c + j
    } else if j == cv && i > 0 {
        c + cv + (c - i)
    } else {
        2 * c + cv + (cv - j)
    }
}

#[derive(Default)]
struct Builder {
    points: Vec<P3>,
    quads: Vec<[u32; 4]>,
    mats: Vec<u8>,
}

impl Builder {
    fn point(&mut self, p: P3) -> u32 {
        self.points.push(p);
        (self.points.len() - 1) as u32
    }

    fn quad(&mut self, q: [u32; 4], mat: u8) {
        self.quads.push(q);
        self.mats.push(mat);
    }

    /// Quads between two closed rings of equal length; `outer` is the one further from the feature centre (or
    /// nearer the rim). Faces the outside of the tube unless `flip`.
    fn band(&mut self, outer: &[u32], inner: &[u32], mat: u8, flip: bool) {
        let n = outer.len();
        for k in 0..n {
            let (a, b, c, d) = (outer[k], outer[(k + 1) % n], inner[(k + 1) % n], inner[k]);
            self.quad(if flip { [d, c, b, a] } else { [a, b, c, d] }, mat);
        }
    }

    /// Drops points no quad uses and renumbers.
    fn finish(self) -> TubeMesh {
        let mut map = vec![u32::MAX; self.points.len()];
        let mut points = Vec::new();
        let mut quads = Vec::with_capacity(self.quads.len());
        for q in &self.quads {
            quads.push(q.map(|v| {
                let slot = &mut map[v as usize];
                if *slot == u32::MAX {
                    *slot = points.len() as u32;
                    let p = self.points[v as usize];
                    points.push([p[0] as f32, p[1] as f32, p[2] as f32]);
                }
                *slot
            }));
        }
        TubeMesh { points, quads, mats: self.mats }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Profile {
    Through,
    Pocket,
    Dimple,
}

fn surface_point(theta: f64, rho: f64, z: f64) -> P3 {
    [rho * theta.cos(), rho * theta.sin(), z]
}

/// A point on a tube feature wall: `depth` is its distance from the tube axis along the drill axis at `centre`.
fn wall_point(centre: f64, zc: f64, depth: f64, p: P2) -> P3 {
    let (s, c) = centre.sin_cos();
    [c * depth - s * p[0], s * depth + c * p[0], zc + p[1]]
}

fn chord(rho: f64, x: f64) -> f64 {
    (rho * rho - x * x).max(0.0).sqrt()
}

fn lerp3(a: P3, b: P3, t: f64) -> P3 {
    [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t)
}

/// Where the unrolled grid lands: u runs across (arc length at the reference radius), v along, and d is the
/// depth below the patterned face.
#[derive(Clone, Copy)]
enum Base {
    /// Cylinder around Z, v = height; each height turns by (v - mid) * helix radians.
    Tube { radius: f64, start: f64, helix: f64, mid: f64 },
    /// Standing panel like the tube: u along X (centred), v up Z, patterned face toward -Y at depth `top`.
    Plate { top: f64, width: f64 },
    /// Disc around Z with its patterned face at height `front` facing `facing` (+1 up, -1 down); v is the
    /// distance from the axis and u the arc length at radius `reference`.
    Disc { front: f64, facing: f64, reference: f64, start: f64 },
}

impl Base {
    fn grid(self, u: f64, v: f64, d: f64) -> P3 {
        match self {
            Base::Tube { radius, start, .. } => self.helix(surface_point(start + u / radius, radius - d, v)),
            Base::Plate { top, width } => [u - width / 2.0, d - top, v],
            Base::Disc { front, facing, reference, start } => {
                let theta = start - facing * u / reference;
                [v * theta.cos(), v * theta.sin(), front - facing * d]
            }
        }
    }

    /// The feature-frame point `p` (x across, y along) at depth `d`, drilled straight in through the centre.
    fn drilled(self, uc: f64, vc: f64, d: f64, p: P2) -> P3 {
        match self {
            Base::Tube { radius, start, .. } => {
                let rho = radius - d;
                self.helix(surface_point(start + uc / radius + (p[0] / rho).clamp(-1.0, 1.0).asin(), rho, vc + p[1]))
            }
            Base::Plate { top, width } => [uc + p[0] - width / 2.0, d - top, vc + p[1]],
            Base::Disc { front, facing, reference, start } => {
                let (s, c) = (start - facing * uc / reference).sin_cos();
                let r = vc + p[1];
                [c * r + facing * s * p[0], s * r - facing * c * p[0], front - facing * d]
            }
        }
    }

    /// A wall point: `p` at depth `from` (measured along its own drill line, so walls stay parallel), moved
    /// `offset` deeper.
    fn wall(self, uc: f64, vc: f64, from: f64, offset: f64, p: P2) -> P3 {
        match self {
            Base::Tube { radius, start, .. } => {
                self.helix(wall_point(start + uc / radius, vc, chord(radius - from, p[0]) - offset, p))
            }
            _ => self.drilled(uc, vc, from + offset, p),
        }
    }

    /// From the drilled point (t = 0) to the plain grid point (t = 1).
    fn blend(self, uc: f64, vc: f64, d: f64, p: P2, t: f64) -> P3 {
        match self {
            Base::Tube { radius, start, .. } => {
                let rho = radius - d;
                let theta = start + uc / radius + (1.0 - t) * (p[0] / rho).clamp(-1.0, 1.0).asin() + t * p[0] / radius;
                self.helix(surface_point(theta, rho, vc + p[1]))
            }
            _ => lerp3(self.drilled(uc, vc, d, p), self.grid(uc + p[0], vc + p[1], d), t),
        }
    }

    /// A helix bends every straight line along the tube, so faces need their rows all the way along.
    fn twisted(self) -> bool {
        matches!(self, Base::Tube { helix, .. } if helix != 0.0)
    }

    fn helix(self, p: P3) -> P3 {
        match self {
            Base::Tube { helix, mid, .. } if helix != 0.0 => {
                let (s, c) = ((p[2] - mid) * helix).sin_cos();
                [c * p[0] - s * p[1], s * p[0] + c * p[1], p[2]]
            }
            _ => p,
        }
    }
}

/// One patterned surface as asked for: a tube, an arc or plate panel, or an end cap.
struct Spec {
    base: Base,
    /// Closed around (a full tube or a disc): the last column joins the first.
    wrap: bool,
    across: f64,
    /// Degrees the field across spans, for the per-row twist (a plate counts its width as 360).
    turn: f64,
    v0: f64,
    along: f64,
    thickness: f64,
    profile: Profile,
    outline: Outline,
    depth: f64,
    support: f64,
    sides: i32,
    loops: i32,
    /// Exact loops between a feature's block and its cell edge each way; 0 = from `loops` and the cell size.
    rings: usize,
    columns: usize,
    around: usize,
    rows: usize,
    /// `rows` is worked out from the field length instead.
    auto_rows: bool,
    /// Plain border at the start and end of v, and along open sides.
    margins: [f64; 3],
    stagger: f64,
    stagger_along: bool,
    twist: f64,
    /// A disc with no centre hole: the first row closes with a fan instead of a wall.
    closed_start: bool,
}

struct Layout {
    base: Base,
    wrap: bool,
    thick: bool,
    thickness: f64,
    profile: Profile,
    outline: Outline,
    support: f64,
    depth: f64,
    c: usize,
    cv: usize,
    /// Loops between block and cell edge: left, right, below, above.
    m_lo: usize,
    m_hi: usize,
    mv_lo: usize,
    mv_hi: usize,
    around: usize,
    cell_w: f64,
    cell_h: f64,
    stagger: f64,
    stagger_along: bool,
    twist: f64,
    /// Grid columns per 360 degrees of twist.
    turn_cols: f64,
    /// Column positions across; a wrapped grid's are evenly spaced with no closing duplicate.
    us: Vec<f64>,
    zs: Vec<f64>,
    col_start: usize,
    row_start: Vec<usize>,
    edge_support: bool,
    closed_start: bool,
}

impl Layout {
    fn k(&self) -> usize {
        self.c + self.m_lo + self.m_hi
    }

    fn kv(&self) -> usize {
        self.cv + self.mv_lo + self.mv_hi
    }

    fn quads_across(&self) -> usize {
        if self.wrap { self.us.len() } else { self.us.len() - 1 }
    }

    /// Every feature's cell as (first column, first grid row). Stagger shifts odd rows across, or with
    /// `stagger_along` odd columns along; a shifted cell that would leave the field is dropped (a wrapped grid
    /// only drops along).
    fn cells(&self) -> Vec<(usize, usize)> {
        let cols = self.us.len() as i64;
        let (k, kv) = (self.k() as i64, self.kv() as i64);
        let field = self.around as i64 * k;
        let (Some(&first), Some(&last)) = (self.row_start.first(), self.row_start.last()) else {
            return Vec::new();
        };
        let (first, last) = (first as i64, (last + self.kv()) as i64);
        let mut out = Vec::new();
        for (r, &i0) in self.row_start.iter().enumerate() {
            for n in 0..self.around as i64 {
                let mut shift = (r as f64 * self.twist * self.turn_cols / 360.0).round() as i64;
                let mut row = i0 as i64;
                if self.stagger_along {
                    if n % 2 == 1 {
                        row += (self.stagger * kv as f64).round() as i64;
                    }
                } else if r % 2 == 1 {
                    shift += (self.stagger * k as f64).round() as i64;
                }
                if row < first || row + kv > last {
                    continue;
                }
                let j = n * k + shift;
                if self.wrap {
                    out.push((j.rem_euclid(cols) as usize, row as usize));
                } else if j >= 0 && j + k <= field {
                    out.push(((self.col_start as i64 + j) as usize, row as usize));
                }
            }
        }
        out
    }

    fn cell_centre(&self, (j0, i0): (usize, usize)) -> (f64, f64) {
        let u = if self.wrap { (j0 as f64 + self.k() as f64 / 2.0) * self.cell_w / self.k() as f64 } else { self.us[j0] + self.cell_w / 2.0 };
        (u, (self.zs[i0] + self.zs[i0 + self.kv()]) / 2.0)
    }

    /// Where the cell-local grid vertex (x across, y along) sits between the block boundary (t = 0) and the
    /// cell edge (t = 1), and which side and fraction of its loop it is on.
    fn ring_coords(&self, x: f64, y: f64) -> (f64, usize, f64) {
        let (c, cv) = (self.c as f64, self.cv as f64);
        let (ml, mh, vl, vh) = (self.m_lo as f64, self.m_hi as f64, self.mv_lo as f64, self.mv_hi as f64);
        let tx = if x < ml { (ml - x) / ml } else if x > ml + c { (x - ml - c) / mh } else { 0.0 };
        let ty = if y < vl { (vl - y) / vl } else if y > vl + cv { (y - vl - cv) / vh } else { 0.0 };
        let t = tx.max(ty);
        let (left, right) = (ml * (1.0 - t), ml + c + mh * t);
        let (bottom, top) = (vl * (1.0 - t), vl + cv + vh * t);
        let sx = 2.0 * (x - left) / (right - left) - 1.0;
        let sy = 2.0 * (y - bottom) / (top - bottom) - 1.0;
        let on_x_side = if t > 0.0 { tx >= ty } else { sx.abs() >= 1.0 - 1e-9 && sy.abs() < 1.0 - 1e-9 };
        let (side, f) = if on_x_side {
            if sx > 0.0 { (1, (sy + 1.0) / 2.0) } else { (3, (1.0 - sy) / 2.0) }
        } else if sy < 0.0 {
            (0, (sx + 1.0) / 2.0)
        } else {
            (2, (1.0 - sx) / 2.0)
        };
        (t, side, f.clamp(0.0, 1.0))
    }

    fn cell_edge(&self, side: usize, f: f64) -> P2 {
        let (w, h) = (self.cell_w, self.cell_h);
        match side {
            0 => [-w / 2.0 + f * w, -h / 2.0],
            1 => [w / 2.0, -h / 2.0 + f * h],
            2 => [w / 2.0 - f * w, h / 2.0],
            _ => [-w / 2.0, h / 2.0 - f * h],
        }
    }

    fn plain(&self, zs: Vec<f64>) -> Layout {
        Layout { us: self.us.clone(), zs, row_start: Vec::new(), ..*self }
    }
}

pub fn build(p: &TubeParams) -> TubeMesh {
    let spec = surface_spec(p);
    // Only a plate is unwrapped; honeycomb needs the full tube (plates and arcs get the feature lattice).
    let mut b = if p.mode == 1 && spec.wrap && p.plain == 0 {
        build_honeycomb(p, spec.base)
    } else {
        let mut b = Builder::default();
        build_features(&mut b, &features_layout(&spec));
        b
    };
    if spec.wrap {
        for (bit, at_end) in [(1, false), (2, true)] {
            if p.caps & bit != 0 {
                build_features(&mut b, &features_layout(&cap_spec(p, at_end)));
            }
        }
    }
    b.finish()
}

fn feature_outline(p: &TubeParams) -> Outline {
    let width = f64::from(p.width).max(1e-4);
    let flen = f64::from(p.feature_length).max(width);
    let (mut a, mut b, corner) = match p.shape {
        1 => (width / 2.0, flen / 2.0, width / 2.0),
        2 => (width / 2.0, flen / 2.0, f64::from(p.corner).clamp(0.0, width / 2.0)),
        _ => (width / 2.0, width / 2.0, width / 2.0),
    };
    if p.turn != 0 && p.shape != 0 {
        std::mem::swap(&mut a, &mut b);
    }
    Outline { a, b, corner }
}

fn profile_of(p: &TubeParams) -> Profile {
    match p.profile {
        1 => Profile::Pocket,
        2 => Profile::Dimple,
        _ => Profile::Through,
    }
}

fn surface_spec(p: &TubeParams) -> Spec {
    let radius = f64::from(p.radius).max(0.01);
    let length = f64::from(p.length).max(0.01);
    let plate = p.base == 1;
    let arc = f64::from(p.arc).clamp(1.0, 360.0);
    let wrap = !plate && arc > 359.999;
    let thickness = f64::from(p.thickness).max(0.0);
    let start = f64::from(p.start_angle).to_radians();
    let (base, across, thickness, turn) = if plate {
        let width = f64::from(p.plate_width).max(0.01);
        (Base::Plate { top: thickness, width }, width, thickness, 360.0)
    } else {
        let arc_rad = arc.to_radians();
        let start = if wrap { start } else { start - arc_rad / 2.0 };
        let helix = f64::from(p.helix).to_radians() / length;
        (Base::Tube { radius, start, helix, mid: length / 2.0 }, radius * arc_rad, thickness.min(0.9 * radius), arc)
    };
    Spec {
        base,
        wrap,
        across,
        turn,
        v0: 0.0,
        along: length,
        thickness,
        profile: profile_of(p),
        outline: feature_outline(p),
        depth: f64::from(p.depth),
        support: f64::from(p.support),
        sides: p.sides,
        loops: p.loops,
        rings: p.rings.clamp(0, 64) as usize,
        columns: if wrap { p.tube_sides.clamp(0, 4096) as usize } else { 0 },
        around: p.around.clamp(1, 4096) as usize,
        rows: if p.plain != 0 { 0 } else { p.rows.clamp(0, 4096) as usize },
        auto_rows: p.plain == 0 && p.rows <= 0,
        margins: [f64::from(p.margin_start), f64::from(p.margin_end), f64::from(p.margin_side)],
        stagger: f64::from(p.stagger),
        stagger_along: p.stagger_along != 0,
        twist: f64::from(p.twist),
        closed_start: false,
    }
}

/// An end cap: a disc filling the bore at one end (pulled in by the recess), with a centre hole and a ring of
/// holes. It is its own closed piece, seated against the tube's inner wall.
fn cap_spec(p: &TubeParams, at_end: bool) -> Spec {
    let radius = f64::from(p.radius).max(0.01);
    let length = f64::from(p.length).max(0.01);
    let thickness = f64::from(p.thickness).clamp(0.0, 0.9 * radius);
    let rim = if thickness > 1e-6 { radius - thickness } else { 0.995 * radius };
    let depth = f64::from(p.cap_thickness).clamp(0.01 * rim, length / 2.0);
    let recess = f64::from(p.cap_recess).clamp(0.0, length - depth);
    let bore = (f64::from(p.bore) / 2.0).clamp(0.0, 0.9 * rim);
    let holes = p.cap_holes.clamp(0, 256) as usize;
    let hole = (f64::from(p.cap_hole_size) / 2.0).max(1e-4);
    let ring = f64::from(p.cap_hole_ring).clamp(bore + 0.05 * (rim - bore), rim - 0.05 * (rim - bore));
    let closed = bore < 1e-4;
    let v0 = if !closed {
        bore
    } else if holes > 0 {
        (0.4 * (ring - hole)).max(0.05 * rim)
    } else {
        0.3 * rim
    };
    let s = f64::from(p.support).max(0.0);
    let half = (ring - v0).min(rim - ring);
    let cell = 2.0 * (half - 2.0 * s).max(0.2 * half);
    Spec {
        base: Base::Disc {
            front: if at_end { length - recess } else { recess },
            facing: if at_end { 1.0 } else { -1.0 },
            reference: ring,
            start: f64::from(p.start_angle).to_radians(),
        },
        wrap: true,
        across: TAU * ring,
        turn: 360.0,
        v0,
        along: rim - v0,
        thickness: depth,
        profile: Profile::Through,
        outline: Outline { a: hole, b: hole, corner: hole },
        depth: 0.0,
        support: s,
        sides: p.sides,
        loops: p.loops,
        rings: 0,
        columns: 0,
        around: if holes > 0 { holes } else { 8 },
        rows: usize::from(holes > 0),
        auto_rows: false,
        margins: [ring - cell / 2.0 - v0, rim - ring - cell / 2.0, 0.0],
        stagger: 0.0,
        stagger_along: false,
        twist: 0.0,
        closed_start: closed,
    }
}

fn features_layout(sp: &Spec) -> Layout {
    let thickness = sp.thickness.max(0.0);
    let thick = thickness > 1e-6;
    let profile = sp.profile;
    let mut support = sp.support.max(0.0);
    if thick {
        support = support.min(thickness / 3.0);
    }
    let edge_support = thick && support > 0.0;
    let mut margins = sp.margins.map(|m| m.max(0.0));
    if edge_support {
        if !sp.closed_start {
            margins[0] = margins[0].max(2.0 * support);
        }
        margins[1] = margins[1].max(2.0 * support);
        margins[2] = margins[2].max(2.0 * support);
    }
    let field_v = sp.along - margins[0] - margins[1];
    let field_u = if sp.wrap { sp.across } else { sp.across - 2.0 * margins[2] };
    let around = sp.around.max(1);
    let cell_w = field_u.max(1e-6) / around as f64;
    let Outline { mut a, mut b, mut corner } = sp.outline;
    let rows = if field_v <= 1e-6 || field_u <= 1e-6 {
        0
    } else if sp.auto_rows {
        // Cells as tall as the feature's proportions ask, so any shrink to fit is the same both ways.
        ((field_v / (cell_w * (b + support) / (a + support))).round() as usize).max(1)
    } else {
        sp.rows
    };
    let cell_h = if rows > 0 { field_v / rows as f64 } else { 0.0 };

    let mut depth = sp.depth;
    if rows > 0 {
        // Shrink the feature (shape kept) until it and its support fit its cell on every face it reaches.
        let mut fit = (0.9 * cell_w / (2.0 * (a + support))).min(0.9 * cell_h / (2.0 * (b + support)));
        match sp.base {
            Base::Tube { radius, .. } if profile == Profile::Through && thick => {
                fit = fit.min((radius - thickness) * (0.45 * cell_w / radius).min(PI / 2.0).sin() / (a + support));
            }
            Base::Disc { reference, .. } => {
                fit = fit.min(0.9 * cell_w * (1.0 - (b + support) / reference).max(0.05) / (2.0 * (a + support)));
            }
            _ => {}
        }
        if fit < 1.0 {
            a *= fit;
            b *= fit;
            corner *= fit;
            support *= fit;
        }
        if profile != Profile::Through {
            let least = 0.02 * a.min(b);
            let most = if profile == Profile::Dimple { a.min(b) } else { f64::INFINITY };
            let most = if thick && depth > 0.0 { most.min(0.9 * thickness) } else { most };
            depth = depth.signum() * depth.abs().clamp(least, most.max(least));
            if depth == 0.0 {
                depth = least;
            }
            support = support.min(depth.abs() / 3.0).min(0.45 * a.min(b));
        }
    }
    let outline = Outline { a, b, corner };

    let base = ((sp.sides.max(4) as f64 / 4.0).round() as usize).max(1);
    let (sb, sr) = outline.offset(support).side_lengths();
    let (c, cv) = if sb <= sr {
        (base, ((base as f64 * sr / sb).round() as usize).max(base))
    } else {
        (((base as f64 * sb / sr).round() as usize).max(base), base)
    };
    let (mut tot_x, mut tot_y) = if sp.rings > 0 {
        (2 * sp.rings, 2 * sp.rings)
    } else {
        let loops = sp.loops.clamp(1, 16) as usize;
        let (mut x, mut y) = (2 * loops, 2 * loops);
        if rows > 0 {
            x = x.max(((cell_w - 2.0 * (a + support)) / (sb / c as f64)).round() as usize);
            y = y.max(((cell_h - 2.0 * (b + support)) / (sr / cv as f64)).round() as usize);
        }
        (x, y)
    };
    if sp.columns > 0 && rows > 0 {
        // Each cell takes its share of the tube's sides, keeping at least one ring either side of the block.
        tot_x = ((sp.columns as f64 / around as f64).round() as usize).max(c + 2) - c;
    }
    // Even cells, so a half-cell stagger lands on a grid line; counts set by hand stay as they are.
    if sp.rings == 0 && sp.columns == 0 && (c + tot_x) % 2 == 1 {
        tot_x += 1;
    }
    if sp.rings == 0 && sp.stagger_along && (cv + tot_y) % 2 == 1 {
        tot_y += 1;
    }
    let k = c + tot_x;
    let plain_columns = sp.wrap && rows == 0 && sp.columns > 0;
    let field_cols = if plain_columns { sp.columns.max(3) } else { around * k };
    let du = if plain_columns { field_u.max(1e-6) / field_cols as f64 } else { cell_w / k as f64 };
    let span = |xs: &mut Vec<f64>, to: f64| {
        let from = *xs.last().unwrap();
        if to > from + 1e-9 {
            let n = (((to - from) / du).round() as usize).max(1);
            xs.extend((1..=n).map(|t| from + (to - from) * t as f64 / n as f64));
        }
    };
    let (us, col_start) = if sp.wrap {
        ((0..field_cols).map(|j| j as f64 * du).collect(), 0)
    } else {
        let mut us = vec![0.0];
        if edge_support {
            us.push(support);
        }
        span(&mut us, margins[2]);
        let col_start = us.len() - 1;
        us.extend((1..=around * k).map(|j| margins[2] + j as f64 * du));
        span(&mut us, sp.across - if edge_support { support } else { 0.0 });
        if edge_support {
            us.push(sp.across);
        }
        (us, col_start)
    };
    let mut layout = Layout {
        base: sp.base,
        wrap: sp.wrap,
        thick,
        thickness,
        profile,
        outline,
        support,
        depth,
        c,
        cv,
        m_lo: tot_x / 2,
        m_hi: tot_x - tot_x / 2,
        mv_lo: tot_y / 2,
        mv_hi: tot_y - tot_y / 2,
        around,
        cell_w,
        cell_h,
        stagger: sp.stagger,
        stagger_along: sp.stagger_along,
        twist: sp.twist,
        turn_cols: sp.across * 360.0 / sp.turn / du,
        us,
        zs: Vec::new(),
        col_start,
        row_start: Vec::new(),
        edge_support,
        closed_start: sp.closed_start,
    };

    let mut zs = vec![sp.v0];
    if edge_support && !sp.closed_start {
        zs.push(sp.v0 + support);
    }
    if rows > 0 {
        span(&mut zs, sp.v0 + margins[0]);
        let kv = layout.kv();
        for r in 0..rows {
            layout.row_start.push(zs.len() - 1);
            let z0 = sp.v0 + margins[0] + r as f64 * cell_h;
            zs.extend((1..=kv).map(|i| z0 + cell_h * i as f64 / kv as f64));
        }
    }
    let end = sp.v0 + sp.along;
    span(&mut zs, end - if edge_support { support } else { 0.0 });
    if edge_support {
        zs.push(end);
    }
    layout.zs = zs;
    layout
}

/// Returns, per feature, its ring of block boundary points and its centre.
fn feature_surface(b: &mut Builder, l: &Layout, d: f64, holes: bool, mat: u8, flip: bool) -> (Vec<Vec<u32>>, Vec<(f64, f64)>) {
    let cols = l.us.len();
    let nz = l.zs.len();
    let first = b.points.len() as u32;
    for &v in &l.zs {
        for &u in &l.us {
            b.point(l.base.grid(u, v, d));
        }
    }
    let at = |i: usize, j: usize| first + (i * cols + j % cols) as u32;
    let mut skip = vec![false; nz * cols];
    let mut rings = Vec::new();
    let mut centres = Vec::new();
    let (k, kv, c, cv) = (l.k(), l.kv(), l.c, l.cv);
    let outline = l.outline.offset(l.support);
    for cell in l.cells() {
        let (j0, i0) = cell;
        let (uc, vc) = l.cell_centre(cell);
        centres.push((uc, vc));
        if !holes {
            continue;
        }
        for ii in 1..kv {
            for jj in 1..k {
                let inside = jj > l.m_lo && jj < l.m_lo + c && ii > l.mv_lo && ii < l.mv_lo + cv;
                if inside {
                    continue;
                }
                let (t, side, f) = l.ring_coords(jj as f64, ii as f64);
                let p = lerp2(outline.point(side, f), l.cell_edge(side, f), t);
                b.points[at(i0 + ii, j0 + jj) as usize] = l.base.blend(uc, vc, d, p, t);
            }
        }
        for ii in l.mv_lo..l.mv_lo + cv {
            for jj in l.m_lo..l.m_lo + c {
                skip[(i0 + ii) * cols + (j0 + jj) % cols] = true;
            }
        }
        let mut ring = vec![0; 2 * (c + cv)];
        for j in 0..=cv {
            for i in 0..=c {
                if i == 0 || i == c || j == 0 || j == cv {
                    ring[ring_index(i, j, c, cv)] = at(i0 + l.mv_lo + j, j0 + l.m_lo + i);
                }
            }
        }
        rings.push(ring);
    }
    for i in 0..nz - 1 {
        for j in 0..l.quads_across() {
            if !skip[i * cols + j] {
                let q = [at(i, j), at(i, j + 1), at(i + 1, j + 1), at(i + 1, j)];
                b.quad(if flip { [q[3], q[2], q[1], q[0]] } else { q }, mat);
            }
        }
    }
    (rings, centres)
}

fn build_features(b: &mut Builder, l: &Layout) {
    let cols = l.us.len();
    let outer_first = b.points.len() as u32;
    let (outer_rings, centres) = feature_surface(b, l, 0.0, !l.row_start.is_empty(), MAT_OUTER, false);
    let through = l.profile == Profile::Through;
    let (t, s, base) = (l.thickness, l.support, l.base);

    let mut inner_rings = Vec::new();
    let inner_first = b.points.len() as u32;
    let mut inner_rows = l.zs.len();
    if l.thick {
        if through && !l.row_start.is_empty() {
            inner_rings = feature_surface(b, l, t, true, MAT_INNER, true).0;
        } else if l.wrap && !base.twisted() {
            // Nothing cuts the back face: rows only where its edges need them.
            let (v0, end) = (l.zs[0], *l.zs.last().unwrap());
            let mut zs = vec![v0];
            if l.edge_support {
                if !l.closed_start {
                    zs.push(v0 + s);
                }
                zs.push(end - s);
            }
            zs.push(end);
            inner_rows = zs.len();
            feature_surface(b, &l.plain(zs), t, false, MAT_INNER, true);
        } else {
            feature_surface(b, &l.plain(l.zs.clone()), t, false, MAT_INNER, true);
        }
    }

    let (c, cv) = (l.c, l.cv);
    let n = 2 * (c + cv);
    let ring_of = |b: &mut Builder, outline: Outline, map: &dyn Fn(P2) -> P3| -> Vec<u32> {
        (0..n)
            .map(|q| {
                let (side, f) = ring_side(q, c, cv);
                b.point(map(outline.point(side, f)))
            })
            .collect()
    };
    for (index, ring_a) in outer_rings.iter().enumerate() {
        let (uc, vc) = centres[index];
        let at = move |d: f64| move |p: P2| base.drilled(uc, vc, d, p);
        let rim = if s > 0.0 {
            let rim = ring_of(b, l.outline, &at(0.0));
            b.band(ring_a, &rim, MAT_OUTER, false);
            rim
        } else {
            ring_a.clone()
        };
        match l.profile {
            Profile::Through => {
                if !l.thick {
                    continue;
                }
                let ring_in = &inner_rings[index];
                let rim_in = if s > 0.0 {
                    let rim_in = ring_of(b, l.outline, &at(t));
                    b.band(ring_in, &rim_in, MAT_INNER, true);
                    rim_in
                } else {
                    ring_in.clone()
                };
                let mut chain = vec![rim];
                if s > 0.0 {
                    chain.push(ring_of(b, l.outline, &|p| base.wall(uc, vc, 0.0, s, p)));
                    chain.push(ring_of(b, l.outline, &|p| base.wall(uc, vc, t, -s, p)));
                }
                chain.push(rim_in);
                for pair in chain.windows(2) {
                    b.band(&pair[0], &pair[1], MAT_WALL, false);
                }
            }
            Profile::Pocket => {
                let (depth, sign) = (l.depth, l.depth.signum());
                let mut chain = vec![rim];
                if s > 0.0 {
                    chain.push(ring_of(b, l.outline, &|p| base.wall(uc, vc, 0.0, sign * s, p)));
                    chain.push(ring_of(b, l.outline, &|p| base.wall(uc, vc, depth, -sign * s, p)));
                }
                chain.push(ring_of(b, l.outline, &at(depth)));
                for pair in chain.windows(2) {
                    b.band(&pair[0], &pair[1], MAT_WALL, false);
                }
                let mut edge = chain.pop().unwrap();
                let mut fill_outline = l.outline;
                if s > 0.0 {
                    fill_outline = l.outline.offset(-s);
                    let inset = ring_of(b, fill_outline, &at(depth));
                    b.band(&edge, &inset, MAT_FLOOR, false);
                    edge = inset;
                }
                fill(b, &edge, fill_outline, c, cv, &at(depth));
            }
            Profile::Dimple => {
                let outline = l.outline;
                let cap = |p: P2| base.drilled(uc, vc, dimple_depth(outline, l.depth, p), p);
                let mut edge = rim;
                let mut fill_outline = outline;
                if s > 0.0 {
                    fill_outline = outline.offset(-s);
                    let inset = ring_of(b, fill_outline, &cap);
                    b.band(&edge, &inset, MAT_FLOOR, false);
                    edge = inset;
                }
                fill(b, &edge, fill_outline, c, cv, &cap);
            }
        }
    }

    if !l.thick {
        return;
    }
    let outer_at = |i: usize, j: usize| outer_first + (i * cols + j) as u32;
    let inner_at = |i: usize, j: usize| inner_first + (i * cols + j) as u32;
    if l.wrap {
        let row = |at: &dyn Fn(usize, usize) -> u32, i: usize| -> Vec<u32> { (0..cols).map(|j| at(i, j)).collect() };
        let coords = |v: f64| -> Vec<P2> { l.us.iter().map(|&u| [u, v]).collect() };
        if l.closed_start {
            fan(b, &row(&outer_at, 0), base.grid(0.0, 0.0, 0.0), MAT_OUTER, false);
            fan(b, &row(&inner_at, 0), base.grid(0.0, 0.0, t), MAT_INNER, true);
        } else {
            edge_wall(b, base, row(&outer_at, 0), row(&inner_at, 0), &coords(l.zs[0]), t, s, true);
        }
        let last = *l.zs.last().unwrap();
        edge_wall(b, base, row(&outer_at, l.zs.len() - 1), row(&inner_at, inner_rows - 1), &coords(last), t, s, false);
    } else {
        let (nu, nv) = (cols, l.zs.len());
        let mut path: Vec<(usize, usize)> = (0..nu - 1).map(|j| (0, j)).collect();
        path.extend((0..nv - 1).map(|i| (i, nu - 1)));
        path.extend((1..nu).rev().map(|j| (nv - 1, j)));
        path.extend((1..nv).rev().map(|i| (i, 0)));
        let outer = path.iter().map(|&(i, j)| outer_at(i, j)).collect();
        let inner = path.iter().map(|&(i, j)| inner_at(i, j)).collect();
        let coords: Vec<P2> = path.iter().map(|&(i, j)| [l.us[j], l.zs[i]]).collect();
        edge_wall(b, base, outer, inner, &coords, t, s, true);
    }
}

/// The wall closing a thick face along an edge: from the outer face's edge loop to the back face's, with a
/// support loop `s` in from each. `coords` are the loop's (u, v); `flip` turns it for a start edge.
#[allow(clippy::too_many_arguments)]
fn edge_wall(b: &mut Builder, base: Base, outer: Vec<u32>, inner: Vec<u32>, coords: &[P2], thickness: f64, s: f64, flip: bool) {
    let mut chain = vec![outer];
    if s > 0.0 {
        for d in [s, thickness - s] {
            chain.push(coords.iter().map(|q| b.point(base.grid(q[0], q[1], d))).collect());
        }
    }
    chain.push(inner);
    for pair in chain.windows(2) {
        b.band(&pair[0], &pair[1], MAT_CAP, flip);
    }
}

/// Closes a ring of an even number of points with quads fanned from `centre` (a flat disc, so the pole stays
/// flat under smoothing).
fn fan(b: &mut Builder, ring: &[u32], centre: P3, mat: u8, flip: bool) {
    let c = b.point(centre);
    let n = ring.len();
    for j in (0..n).step_by(2) {
        let q = [c, ring[(j + 2) % n], ring[(j + 1) % n], ring[j]];
        b.quad(if flip { [q[3], q[2], q[1], q[0]] } else { q }, mat);
    }
}


/// Round floor: a ball of the outline's half-width pressed in `depth` (a half sphere when depth equals it),
/// swept along the outline's long axis for a slot.
fn dimple_depth(o: Outline, depth: f64, p: P2) -> f64 {
    let half = o.a.min(o.b);
    let (ex, ey) = ((o.a - half).max(0.0), (o.b - half).max(0.0));
    let dx = (p[0].abs() - ex).max(0.0);
    let dy = (p[1].abs() - ey).max(0.0);
    let dist = (dx * dx + dy * dy).sqrt();
    let d = depth.abs().max(1e-9);
    let ball = (half * half + d * d) / (2.0 * d);
    let sag = ((ball * ball - dist * dist).max(0.0).sqrt() - (ball - d)).max(0.0);
    depth.signum() * sag
}

fn fill(b: &mut Builder, ring: &[u32], outline: Outline, c: usize, cv: usize, map: &dyn Fn(P2) -> P3) {
    let side = |s: usize, f: f64| outline.point(s, f);
    let mut grid = vec![0u32; (c + 1) * (cv + 1)];
    for j in 0..=cv {
        for i in 0..=c {
            grid[j * (c + 1) + i] = if i == 0 || i == c || j == 0 || j == cv {
                ring[ring_index(i, j, c, cv)]
            } else {
                let (u, v) = (i as f64 / c as f64, j as f64 / cv as f64);
                let (bot, top) = (side(0, u), side(2, 1.0 - u));
                let (left, right) = (side(3, 1.0 - v), side(1, v));
                let (b0, b1, t0, t1) = (side(0, 0.0), side(0, 1.0), side(2, 1.0), side(2, 0.0));
                let p = [0, 1].map(|k| {
                    (1.0 - v) * bot[k] + v * top[k] + (1.0 - u) * left[k] + u * right[k]
                        - ((1.0 - u) * (1.0 - v) * b0[k] + u * (1.0 - v) * b1[k] + (1.0 - u) * v * t0[k] + u * v * t1[k])
                });
                b.point(map(p))
            };
        }
    }
    for j in 0..cv {
        for i in 0..c {
            let at = |i: usize, j: usize| grid[j * (c + 1) + i];
            b.quad([at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)], MAT_FLOOR);
        }
    }
}

/// Honeycomb: regular hexagons pointing along the tube, `around` of them per row and as many rows as fit between
/// the margins. Each hexagon is inset by half the ridge into a pocket, a raised cell or a hole, with walls along the
/// radius. A band of quads joins the zig-zag edge of the tiling to a straight row at each end of the field. A tiling
/// corner is shared by three cells, so it has six edges; it sits on the flat top of the ridge, where that does not
/// show. With support, every side is split a short way in from both corners to keep the corners sharp under
/// TurboSmooth.
struct Comb {
    base: Base,
    radius: f64,
    n: usize,
    /// Flat-to-flat width and corner radius of a tiling hexagon.
    w: f64,
    rho: f64,
    rows: usize,
    z0: f64,
    below: Vec<f64>,
    above: Vec<f64>,
    /// Where each side is split, 0 to 1 (`[0, 1]` without support).
    fracs: Vec<f64>,
}

/// One wall's tiling: its first and last straight rows, corners per level pair, and the split points of each
/// tiling edge (shared by the two cells beside it).
struct Tiling {
    first: Vec<u32>,
    last: Vec<u32>,
    levels: Vec<(Vec<u32>, Vec<u32>)>,
    rho: f64,
    uv: HashMap<u32, P2>,
    sides: HashMap<(u32, u32), Vec<u32>>,
}

const HEX: [P2; 6] = [[0.0, -1.0], [1.0, -0.5], [1.0, 0.5], [0.0, 1.0], [-1.0, 0.5], [-1.0, -0.5]];

impl Comb {
    fn at(&self, rho: f64, s: f64, z: f64) -> P3 {
        self.base.grid(s, z, self.radius - rho)
    }

    fn steps(&self) -> usize {
        self.fracs.len() - 1
    }

    fn columns(&self) -> Vec<f64> {
        let half = self.w / 2.0;
        (0..2 * self.n).flat_map(|j| self.fracs[..self.steps()].iter().map(move |f| (j as f64 + f) * half)).collect()
    }

    fn row(&self, b: &mut Builder, rho: f64, z: f64) -> Vec<u32> {
        self.columns().into_iter().map(|s| b.point(self.at(rho, s, z))).collect()
    }

    fn centre(&self, r: usize, i: usize) -> P2 {
        [(i as f64 + 0.5 * (r % 2) as f64) * self.w, self.z0 + self.rho * (1.0 + 1.5 * r as f64)]
    }

    /// Corner of a hexagon around `centre` scaled by `k`, as (s, z); `t` runs along the side to the next corner.
    fn hex_point(&self, centre: P2, k: f64, side: usize, t: f64) -> P2 {
        let scale = |p: P2| [p[0] * self.w / 2.0, p[1] * self.rho];
        let p = lerp2(scale(HEX[side]), scale(HEX[(side + 1) % 6]), t);
        [centre[0] + k * p[0], centre[1] + k * p[1]]
    }

    /// The split points from tiling corner `a` to `c`, made once and shared with the cell on the other side.
    fn side(&self, b: &mut Builder, t: &mut Tiling, a: u32, c: u32) -> Vec<u32> {
        if let Some(points) = t.sides.get(&(a, c)) {
            return points.clone();
        }
        if let Some(points) = t.sides.get(&(c, a)) {
            return points.iter().rev().copied().collect();
        }
        let (pa, mut pc) = (t.uv[&a], t.uv[&c]);
        let period = TAU * self.radius;
        pc[0] -= period * ((pc[0] - pa[0]) / period).round();
        let points: Vec<u32> = self.fracs[1..self.steps()]
            .iter()
            .map(|&f| {
                let q = lerp2(pa, pc, f);
                b.point(self.at(t.rho, q[0], q[1]))
            })
            .collect();
        t.sides.insert((a, c), points.clone());
        points
    }

    fn split(&self, b: &mut Builder, t: &mut Tiling, corners: &[u32]) -> Vec<u32> {
        let mut out = Vec::new();
        for (k, &a) in corners.iter().enumerate() {
            out.push(a);
            out.extend(self.side(b, t, a, corners[(k + 1) % corners.len()]));
        }
        out
    }

    fn surface(&self, b: &mut Builder, rho: f64, mat: u8, flip: bool) -> Tiling {
        let low: Vec<Vec<u32>> = self.below.iter().map(|&z| self.row(b, rho, z)).collect();
        for pair in low.windows(2) {
            b.band(&pair[0], &pair[1], mat, flip);
        }
        let mut t = Tiling { first: low[0].clone(), last: low.last().unwrap().clone(), levels: Vec::new(), rho, uv: HashMap::new(), sides: HashMap::new() };
        if self.rows == 0 {
            return t;
        }
        let n = self.n;
        for p in 0..=self.rows {
            let z = self.z0 + 1.5 * self.rho * p as f64;
            let mut level = |offset: f64, z: f64| -> Vec<u32> {
                (0..n)
                    .map(|i| {
                        let q = [(i as f64 + offset) * self.w, z];
                        let v = b.point(self.at(rho, q[0], q[1]));
                        t.uv.insert(v, q);
                        v
                    })
                    .collect()
            };
            let a = level(0.5 * (p % 2) as f64, z);
            let c = level(0.5 * ((p + 1) % 2) as f64, z + 0.5 * self.rho);
            t.levels.push((a, c));
        }
        let zig = |t: &Tiling, p: usize| -> Vec<u32> {
            let (a, c) = &t.levels[p];
            (0..n).flat_map(|i| if p % 2 == 0 { [a[i], c[i]] } else { [c[i], a[i]] }).collect()
        };
        let bottom = zig(&t, 0);
        let bottom = self.split(b, &mut t, &bottom);
        b.band(&t.last, &bottom, mat, flip);
        let top = zig(&t, self.rows);
        let top = self.split(b, &mut t, &top);
        let high: Vec<Vec<u32>> = self.above.iter().map(|&z| self.row(b, rho, z)).collect();
        b.band(&top, &high[0], mat, flip);
        for pair in high.windows(2) {
            b.band(&pair[0], &pair[1], mat, flip);
        }
        t.last = high.last().unwrap().clone();
        t
    }

    /// Cell (r, i)'s tiling hexagon, counter-clockwise from the bottom corner, sides split.
    fn tile(&self, b: &mut Builder, t: &mut Tiling, r: usize, i: usize) -> Vec<u32> {
        let (n, o) = (self.n, r % 2);
        let ((a0, c0), (a1, c1)) = (&t.levels[r], &t.levels[r + 1]);
        let (right, left) = ((i + o) % n, (i + n - 1 + o) % n);
        let corners = [a0[i], c0[right], a1[right], c1[i], a1[left], c0[left]];
        self.split(b, t, &corners)
    }

    /// Cell (r, i) shrunk by `inset` from its tiling hexagon, at distance `rho` from the axis, sides split.
    fn ring(&self, b: &mut Builder, r: usize, i: usize, inset: f64, rho: f64) -> Vec<u32> {
        let centre = self.centre(r, i);
        let k = 1.0 - inset / (self.w / 2.0);
        let mut out = Vec::new();
        for side in 0..6 {
            for &f in &self.fracs[..self.steps()] {
                let q = self.hex_point(centre, k, side, f);
                out.push(b.point(self.at(rho, q[0], q[1])));
            }
        }
        out
    }

    fn floor(&self, b: &mut Builder, r: usize, i: usize, inset: f64, rho: f64, ring: &[u32]) {
        let (steps, centre) = (self.steps(), self.centre(r, i));
        let k = 1.0 - inset / (self.w / 2.0);
        let corner = |c: usize| self.hex_point(centre, k, c % 6, 0.0);
        let mid = b.point(self.at(rho, centre[0], centre[1]));
        let spokes: Vec<Vec<u32>> = [0, 2, 4]
            .iter()
            .map(|&c| {
                self.fracs[1..steps]
                    .iter()
                    .map(|&f| {
                        let q = lerp2(corner(c), centre, f);
                        b.point(self.at(rho, q[0], q[1]))
                    })
                    .collect()
            })
            .collect();
        let len = ring.len();
        for rh in 0..3 {
            let (p0, p1) = (corner(2 * rh), corner(2 * rh + 1));
            let mut grid = vec![0u32; (steps + 1) * (steps + 1)];
            for v in 0..=steps {
                for u in 0..=steps {
                    grid[v * (steps + 1) + u] = if v == 0 {
                        ring[(2 * rh * steps + u) % len]
                    } else if u == steps {
                        ring[((2 * rh + 1) * steps + v) % len]
                    } else if v == steps {
                        if u == 0 { mid } else { spokes[(rh + 1) % 3][steps - u - 1] }
                    } else if u == 0 {
                        spokes[rh][v - 1]
                    } else {
                        let (fu, fv) = (self.fracs[u], self.fracs[v]);
                        let q = [0, 1].map(|d| p0[d] + fu * (p1[d] - p0[d]) + fv * (centre[d] - p0[d]));
                        b.point(self.at(rho, q[0], q[1]))
                    };
                }
            }
            for v in 0..steps {
                for u in 0..steps {
                    let at = |u: usize, v: usize| grid[v * (steps + 1) + u];
                    b.quad([at(u, v), at(u + 1, v), at(u + 1, v + 1), at(u, v + 1)], MAT_FLOOR);
                }
            }
        }
    }
}

fn build_honeycomb(p: &TubeParams, base: Base) -> Builder {
    let radius = f64::from(p.radius).max(0.01);
    let length = f64::from(p.length).max(0.01);
    let thickness = f64::from(p.thickness).clamp(0.0, radius * 0.9);
    let thick = thickness > 1e-6;
    let inner = radius - thickness;
    let through = p.profile == 0;
    let n = p.around.clamp(3, 4096) as usize;
    let w = TAU * radius / n as f64;
    let rho = w / 3f64.sqrt();
    let ridge = f64::from(p.ridge).clamp(1e-3 * w, 0.8 * w);
    let half = ridge / 2.0;
    let mut depth = f64::from(p.depth);
    if !through {
        let least = 0.01 * w;
        depth = depth.signum() * depth.abs().max(least);
        if depth == 0.0 {
            depth = least;
        }
        if thick && depth > 0.0 {
            depth = depth.min(0.9 * thickness);
        }
    }
    let mut s = f64::from(p.support).max(0.0).min(ridge / 4.0).min(0.2 * (w / 2.0 - half));
    if thick {
        s = s.min(thickness / 3.0);
    }
    if !through {
        s = s.min(depth.abs() / 3.0);
    }
    let end_support = thick && s > 0.0;
    let mut margin_start = f64::from(p.margin_start).max(0.0);
    let mut margin_end = f64::from(p.margin_end).max(0.0);
    if end_support {
        margin_start = margin_start.max(2.0 * s);
        margin_end = margin_end.max(2.0 * s);
    }
    let gap = rho / 2.0;
    let field = length - margin_start - margin_end - 2.0 * gap;
    let rows = if field > 2.0 * rho { ((field - 0.5 * rho) / (1.5 * rho)).floor() as usize } else { 0 };
    let used = (1.5 * rows as f64 + 0.5) * rho;
    let z0 = margin_start + gap + (field - used).max(0.0) / 2.0;

    let spacing = w / 2.0;
    let span = |zs: &mut Vec<f64>, to: f64| {
        let from = *zs.last().unwrap();
        if to > from + 1e-9 {
            let k = (((to - from) / spacing).round() as usize).max(1);
            zs.extend((1..=k).map(|t| from + (to - from) * t as f64 / k as f64));
        }
    };
    let top = if end_support { length - s } else { length };
    let mut below = vec![0.0];
    let mut above = Vec::new();
    if end_support {
        below.push(s);
    }
    let tail = if rows > 0 {
        span(&mut below, z0 - gap);
        above.push(z0 + used + gap);
        &mut above
    } else {
        &mut below
    };
    span(tail, top);
    if end_support {
        tail.push(length);
    }
    // Split every side a support's length in from each corner of the rim.
    let rim_side = (1.0 - half / (w / 2.0)) * rho;
    let fracs = if s > 0.0 {
        let f = (s / rim_side).min(0.3);
        vec![0.0, f, 1.0 - f, 1.0]
    } else {
        vec![0.0, 1.0]
    };
    let comb = Comb { base, radius, n, w, rho, rows, z0, below, above, fracs };

    let mut b = Builder::default();
    let mut outer_tiling = comb.surface(&mut b, radius, MAT_OUTER, false);
    let mut inner_tiling = if thick && through {
        Some(comb.surface(&mut b, inner, MAT_INNER, true))
    } else {
        None
    };
    let (inner_first, inner_last) = if let Some(t) = &inner_tiling {
        (t.first.clone(), t.last.clone())
    } else if thick {
        let mut zs = vec![0.0];
        if end_support {
            zs.push(s);
        }
        if base.twisted() {
            span(&mut zs, top);
        } else {
            zs.push(top);
        }
        if end_support {
            zs.push(length);
        }
        let rows: Vec<Vec<u32>> = zs.iter().map(|&z| comb.row(&mut b, inner, z)).collect();
        for pair in rows.windows(2) {
            b.band(&pair[0], &pair[1], MAT_INNER, true);
        }
        (rows[0].clone(), rows.last().unwrap().clone())
    } else {
        Default::default()
    };

    for r in 0..rows {
        for i in 0..n {
            let mut chain = vec![comb.tile(&mut b, &mut outer_tiling, r, i)];
            if s > 0.0 {
                chain.push(comb.ring(&mut b, r, i, half - s, radius));
            }
            chain.push(comb.ring(&mut b, r, i, half, radius));
            for pair in chain.windows(2) {
                b.band(&pair[0], &pair[1], MAT_OUTER, false);
            }
            let rim = chain.pop().unwrap();
            if through {
                if !thick {
                    continue;
                }
                let mut walls = vec![rim];
                if s > 0.0 {
                    walls.push(comb.ring(&mut b, r, i, half, radius - s));
                    walls.push(comb.ring(&mut b, r, i, half, inner + s));
                }
                walls.push(comb.ring(&mut b, r, i, half, inner));
                for pair in walls.windows(2) {
                    b.band(&pair[0], &pair[1], MAT_WALL, false);
                }
                let Some(t) = inner_tiling.as_mut() else { continue };
                let mut back = vec![comb.tile(&mut b, t, r, i)];
                if s > 0.0 {
                    back.push(comb.ring(&mut b, r, i, half - s, inner));
                }
                back.push(walls.pop().unwrap());
                for pair in back.windows(2) {
                    b.band(&pair[0], &pair[1], MAT_INNER, true);
                }
            } else {
                let floor = radius - depth;
                let sign = depth.signum();
                let mut walls = vec![rim];
                if s > 0.0 {
                    walls.push(comb.ring(&mut b, r, i, half, radius - sign * s));
                    walls.push(comb.ring(&mut b, r, i, half, floor + sign * s));
                }
                walls.push(comb.ring(&mut b, r, i, half, floor));
                for pair in walls.windows(2) {
                    b.band(&pair[0], &pair[1], MAT_WALL, false);
                }
                let mut edge = walls.pop().unwrap();
                let mut inset = half;
                if s > 0.0 {
                    inset = half + s;
                    let ring = comb.ring(&mut b, r, i, inset, floor);
                    b.band(&edge, &ring, MAT_FLOOR, false);
                    edge = ring;
                }
                comb.floor(&mut b, r, i, inset, floor, &edge);
            }
        }
    }

    if thick {
        let coords = |z: f64| -> Vec<P2> { comb.columns().into_iter().map(|u| [u, z]).collect() };
        edge_wall(&mut b, base, outer_tiling.first, inner_first, &coords(0.0), thickness, s, true);
        edge_wall(&mut b, base, outer_tiling.last, inner_last, &coords(length), thickness, s, false);
    }
    b
}


/// # Safety
/// `params` points at a valid `McTubeParams`. Free the result with `mc_tube_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_tube_build(params: *const TubeParams) -> *mut TubeMesh {
    if params.is_null() {
        crate::set_error("mc_tube_build: null params");
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(build(unsafe { &*params })))
}

/// # Safety
/// `mesh` comes from `mc_tube_build`; the pointers stay valid until `mc_tube_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_tube_result(
    mesh: *const TubeMesh,
    point_count: *mut i32,
    points: *mut *const f32,
    quad_count: *mut i32,
    quads: *mut *const u32,
    mats: *mut *const u8,
) {
    let mesh = unsafe { &*mesh };
    unsafe {
        *point_count = mesh.points.len() as i32;
        *points = mesh.points.as_ptr().cast();
        *quad_count = mesh.quads.len() as i32;
        *quads = mesh.quads.as_ptr().cast();
        *mats = mesh.mats.as_ptr();
    }
}

/// # Safety
/// `mesh` comes from `mc_tube_build` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_tube_free(mesh: *mut TubeMesh) {
    if !mesh.is_null() {
        drop(unsafe { Box::from_raw(mesh) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every directed edge once; closed meshes also have every edge's reverse exactly once (watertight and
    /// consistently wound).
    fn check(mesh: &TubeMesh, closed: bool) {
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for (index, q) in mesh.quads.iter().enumerate() {
            for k in 0..4 {
                assert_ne!(q[k], q[(k + 1) % 4], "quad {index} repeats a corner: {q:?}");
                *edges.entry((q[k], q[(k + 1) % 4])).or_default() += 1;
            }
            let p = q.map(|v| mesh.points[v as usize].map(f64::from));
            let e1 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let e2 = [p[3][0] - p[1][0], p[3][1] - p[1][1], p[3][2] - p[1][2]];
            let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
            assert!((n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() > 1e-10, "quad {index} has no area: {p:?}");
        }
        for (&(a, b), &count) in &edges {
            assert_eq!(count, 1, "edge {a}-{b} used {count} times the same way");
            if closed {
                assert_eq!(edges.get(&(b, a)), Some(&1), "edge {a}-{b} has no twin");
            }
        }
    }

    fn volume(mesh: &TubeMesh) -> f64 {
        let mut v = 0.0;
        for q in &mesh.quads {
            let p = q.map(|i| mesh.points[i as usize].map(f64::from));
            for (a, b, c) in [(p[0], p[1], p[2]), (p[0], p[2], p[3])] {
                v += (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0;
            }
        }
        v
    }

    fn variants() -> Vec<TubeParams> {
        let mut out = Vec::new();
        for shape in 0..3 {
            for profile in 0..3 {
                for support in [0.0, 0.03] {
                    for depth in [0.15, -0.1] {
                        for (stagger, twist) in [(0.5, 0.0), (0.0, 7.0)] {
                            out.push(TubeParams { shape, profile, support, depth, stagger, twist, ..TubeParams::default() });
                        }
                    }
                }
            }
        }
        for profile in 0..2 {
            for support in [0.0, 0.03] {
                for depth in [0.15, -0.1] {
                    out.push(TubeParams { mode: 1, around: 20, profile, support, depth, ..TubeParams::default() });
                }
            }
        }
        for profile in 0..2 {
            out.push(TubeParams { mode: 1, around: 20, profile, helix: 90.0, ..TubeParams::default() });
        }
        for profile in 0..3 {
            for support in [0.0, 0.03] {
                let p = TubeParams { profile, support, ..TubeParams::default() };
                out.push(TubeParams { base: 1, ..p });
                out.push(TubeParams { base: 1, shape: 1, twist: 20.0, ..p });
                out.push(TubeParams { arc: 120.0, around: 4, ..p });
                out.push(TubeParams { shape: 1, around: 10, rows: 5, stagger_along: 1, ..p });
                out.push(TubeParams { helix: 120.0, shape: 1, ..p });
                out.push(TubeParams { caps: 3, ..p });
                out.push(TubeParams { caps: 1, bore: 0.0, cap_holes: 6, cap_recess: 0.5, ..p });
                out.push(TubeParams { caps: 2, bore: 0.0, cap_holes: 0, ..p });
                out.push(TubeParams { caps: 2, bore: 0.8, cap_holes: 0, ..p });
            }
        }
        out
    }

    /// The plain body's volume: tube (or the arc of it) plus solid caps, or the plate.
    fn solid(p: &TubeParams) -> f64 {
        let (r, t, l) = (f64::from(p.radius), f64::from(p.thickness), f64::from(p.length));
        if p.base == 1 {
            return f64::from(p.plate_width) * l * t;
        }
        let caps = f64::from((p.caps & 1) + (p.caps >> 1 & 1));
        PI * (r * r - (r - t).powi(2)) * l * f64::from(p.arc).min(360.0) / 360.0 + caps * PI * (r - t).powi(2) * f64::from(p.cap_thickness)
    }

    #[test]
    fn thick_tubes_are_watertight_and_face_out() {
        for p in variants() {
            let mesh = build(&p);
            check(&mesh, true);
            let (v, solid) = (volume(&mesh), solid(&p));
            // Through slots and honeycomb take out much of the wall and bumps add some; inside out goes negative.
            assert!(v > 0.2 * solid && v < 1.3 * solid, "{p:?}: volume {v} vs solid body {solid}");
        }
    }

    #[test]
    fn helix_turns_by_its_angle_end_to_end() {
        let flat = build(&TubeParams { shape: 1, ..TubeParams::default() });
        let p = TubeParams { shape: 1, helix: 90.0, ..TubeParams::default() };
        let turned = build(&p);
        assert_eq!(flat.points.len(), turned.points.len());
        let mid = f64::from(p.length) / 2.0;
        for (a, b) in flat.points.iter().zip(&turned.points) {
            let (a, b) = (a.map(f64::from), b.map(f64::from));
            let angle = (b[1].atan2(b[0]) - a[1].atan2(a[0])).to_degrees().rem_euclid(360.0);
            let want = ((a[2] - mid) / f64::from(p.length) * 90.0).rem_euclid(360.0);
            let off = (angle - want).abs().min(360.0 - (angle - want).abs());
            assert!(a[0].hypot(a[1]) < 1e-6 || off < 1e-3, "point {a:?} turned {angle}, want {want}");
        }
    }

    #[test]
    fn round_rims_are_round_and_drilled() {
        let p = TubeParams { profile: 0, support: 0.03, ..TubeParams::default() };
        let mesh = build(&p);
        let r = f64::from(p.width) / 2.0;
        let walls: Vec<_> = mesh.quads.iter().zip(&mesh.mats).filter(|&(_, &m)| m == MAT_WALL).collect();
        assert!(!walls.is_empty());
        let l = features_layout(&surface_spec(&p));
        let Base::Tube { radius, start, .. } = l.base else { unreachable!() };
        let axes: Vec<(f64, f64)> = l.cells().into_iter().map(|cell| l.cell_centre(cell)).map(|(u, v)| (start + u / radius, v)).collect();
        let mut worst: f64 = 0.0;
        for (q, _) in walls {
            for &v in q {
                let pt = mesh.points[v as usize].map(f64::from);
                // Which hole a wall point belongs to is not known here: measure against every drill axis.
                let mut best = f64::INFINITY;
                for &(theta, zc) in &axes {
                    let (s, c) = theta.sin_cos();
                    let across = -s * pt[0] + c * pt[1];
                    best = best.min((across * across + (pt[2] - zc).powi(2)).sqrt());
                }
                worst = worst.max((best - r).abs());
            }
        }
        assert!(worst < 1e-4, "rim off the drill radius by {worst}");
    }

    #[test]
    fn auto_rows_fill_any_length_and_plain_has_none() {
        let rows = |p: &TubeParams| features_layout(&surface_spec(p)).row_start.len();
        let walls = |p: &TubeParams| build(p).mats.iter().filter(|&&m| m == MAT_WALL).count();
        let auto = TubeParams { rows: 0, ..TubeParams::default() };
        let (short, long) = (rows(&TubeParams { length: 2.2, ..auto }), rows(&TubeParams { length: 22.0, ..auto }));
        assert!(short >= 1 && walls(&TubeParams { length: 2.2, ..auto }) > 0, "short tube rows {short}");
        assert!(long > 6 * short.max(2), "long tube rows {long} vs short {short}");
        let slot = TubeParams { shape: 1, ..auto };
        assert!(rows(&slot) < rows(&auto), "slots along the tube get taller cells");
        for mode in [0, 1] {
            let plain = TubeParams { mode, plain: 1, ..auto };
            assert_eq!(walls(&plain), 0, "mode {mode}");
            check(&build(&plain), true);
        }
        assert!(walls(&TubeParams { plain: 1, caps: 3, ..auto }) > 0, "cap holes stay");
    }

    #[test]
    fn rings_and_tube_sides_set_exact_counts() {
        let sides = |p: &TubeParams| features_layout(&surface_spec(p)).us.len();
        let base = TubeParams::default(); // 12 around, 16-sided holes: 4 block columns each
        assert_eq!(sides(&TubeParams { tube_sides: 120, ..base }), 120);
        assert_eq!(sides(&TubeParams { tube_sides: 130, ..base }), 132);
        assert_eq!(sides(&TubeParams { tube_sides: 12, ..base }), 72);
        assert_eq!(sides(&TubeParams { plain: 1, tube_sides: 37, ..base }), 37);
        let l = features_layout(&surface_spec(&TubeParams { rings: 3, ..base }));
        assert_eq!((l.m_lo, l.m_hi, l.mv_lo, l.mv_hi), (3, 3, 3, 3));
        for p in [
            TubeParams { tube_sides: 130, ..base },
            TubeParams { rings: 1, ..base },
            TubeParams { rings: 5, tube_sides: 200, ..base },
            TubeParams { rings: 2, sides: 20, stagger_along: 1, ..base },
            TubeParams { plain: 1, tube_sides: 37, caps: 3, ..base },
        ] {
            check(&build(&p), true);
            check(&build(&TubeParams { thickness: 0.0, caps: 0, ..p }), false);
        }
    }
}
