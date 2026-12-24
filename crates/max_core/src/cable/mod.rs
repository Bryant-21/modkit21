//! Cables along splines (the "Modkit Cable" modifier): each spline hangs under gravity between its knots, or
//! follows its own curve, and is swept into a low poly and a high poly that share the same centreline.
//!
//! Droop (droop.rs): every knot is a support; each span is `slack` times its chord long and hangs with a bending
//! length set by `stiffness`, so soft cables sag like a chain and stiff ones keep the direction they leave each
//! knot in (the knot's Bezier handle). Shapes (sweep.rs): round, flat ribbon, strands (bundle or rope), coiled cord,
//! chain and rectangular duct. The high poly of a round, flat or duct profile can carry any knurl pattern (knurl.rs),
//! crinkled foil, flex duct corrugation or a spiral seam, all sized from the width, and joints (flanges, couplings,
//! bands) at a fixed spacing. The low poly is a plain tube (ribbon, box) with fewer sides, its rings only where the
//! cable turns; sharp corners are mitred.
//!
//! Lengths are in scene units; uvs run u around and v along, v scaled to the girth so texels stay square.

mod droop;
mod sweep;

use crate::wrap::v3::*;

pub const PROFILE_ROUND: i32 = 0;
pub const PROFILE_FLAT: i32 = 1;
pub const PROFILE_STRANDS: i32 = 2;
pub const PROFILE_COILED: i32 = 3;
pub const PROFILE_CHAIN: i32 = 4;
pub const PROFILE_DUCT: i32 = 5;

/// Patterns past the knurl shapes (`pattern` = knurl shape + 1 for 1..=12).
pub const PATTERN_FOIL: i32 = 13;
pub const PATTERN_FLEX: i32 = 14;
pub const PATTERN_SEAM: i32 = 15;

/// Fields are documented in `McCableParams` in `include/max_core.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CableParams {
    pub profile: i32,
    pub width: f32,
    pub thickness: f32,
    pub strands: i32,
    pub twist: f32,
    pub coil_spacing: f32,
    pub wire: f32,
    pub link_length: f32,
    pub droop: i32,
    pub slack: f32,
    pub stiffness: f32,
    pub slack_variation: f32,
    pub lp_sides: i32,
    pub lp_angle: f32,
    pub hp_sides: i32,
    pub hp_step: f32,
    pub pattern: i32,
    pub pattern_pitch: f32,
    pub pattern_height: f32,
    pub pattern_size: f32,
    pub pattern_direction: i32,
    pub pattern_invert: i32,
    pub caps: i32,
    pub seed: i32,
    pub joint_spacing: f32,
    pub joint_length: f32,
    pub joint_height: f32,
}

impl Default for CableParams {
    fn default() -> Self {
        Self {
            profile: PROFILE_ROUND,
            width: 1.0,
            thickness: 0.3,
            strands: 3,
            twist: 0.25,
            coil_spacing: 1.2,
            wire: 0.25,
            link_length: 1.6,
            droop: 1,
            slack: 1.1,
            stiffness: 0.35,
            slack_variation: 0.0,
            lp_sides: 6,
            lp_angle: 12.0,
            hp_sides: 16,
            hp_step: 0.5,
            pattern: 0,
            pattern_pitch: 0.4,
            pattern_height: 0.06,
            pattern_size: 0.5,
            pattern_direction: 0,
            pattern_invert: 0,
            caps: 1,
            seed: 0,
            joint_spacing: 0.0,
            joint_length: 0.1,
            joint_height: 0.06,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Knot {
    /// Incoming and outgoing Bezier handles, absolute (equal to `p` when the knot has none).
    pub inv: V3,
    pub p: V3,
    pub outv: V3,
}

pub struct Spline {
    pub knots: Vec<Knot>,
    pub closed: bool,
}

/// Polygons with their own uv indexing (u wraps around a tube without splitting its geometry).
#[derive(Default)]
pub struct CableMesh {
    pub points: Vec<[f32; 3]>,
    pub faces: Vec<Vec<u32>>,
    pub uvs: Vec<[f32; 2]>,
    pub uv_faces: Vec<Vec<u32>>,
    pub smoothing: Vec<u32>,
}

impl CableMesh {
    pub(crate) fn point(&mut self, p: V3) -> u32 {
        self.points.push([p[0] as f32, p[1] as f32, p[2] as f32]);
        (self.points.len() - 1) as u32
    }
    pub(crate) fn uv(&mut self, u: f64, v: f64) -> u32 {
        self.uvs.push([u as f32, v as f32]);
        (self.uvs.len() - 1) as u32
    }
    pub(crate) fn face(&mut self, verts: Vec<u32>, uvs: Vec<u32>, smoothing: u32) {
        self.faces.push(verts);
        self.uv_faces.push(uvs);
        self.smoothing.push(smoothing);
    }
}

/// The centreline every shape is swept along: dense enough to resample.
pub(crate) struct Path {
    pub pts: Vec<V3>,
    pub closed: bool,
}

fn hash01(mut x: u64) -> f64 {
    // splitmix64
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

fn direction(from: V3, to: V3) -> Option<V3> {
    let d = sub(to, from);
    (length(d) > 1e-6).then(|| normalize(d))
}

fn bezier(p0: V3, p1: V3, p2: V3, p3: V3, t: f64) -> V3 {
    let s = 1.0 - t;
    add(add(scale(p0, s * s * s), scale(p1, 3.0 * s * s * t)), add(scale(p2, 3.0 * s * t * t), scale(p3, t * t * t)))
}

/// The spline's centreline: hung span by span, or its own Bezier curve.
pub(crate) fn centreline(p: &CableParams, spline: &Spline, gravity: V3) -> Path {
    let k = &spline.knots;
    let spans = if spline.closed { k.len() } else { k.len().saturating_sub(1) };
    let mut pts: Vec<V3> = Vec::new();
    // The same cable gets the same random slack in its low and high poly: seed from where it is.
    let place = k.first().map_or(0, |f| f.p.iter().fold(p.seed as u64, |h, c| h.rotate_left(17) ^ (*c as f32).to_bits() as u64));
    let bend_length = 50.0 * p.width.max(0.0) as f64 * (p.stiffness.clamp(0.0, 1.0) as f64).powi(2);
    for s in 0..spans {
        let (a, b) = (k[s], k[(s + 1) % k.len()]);
        let span: Vec<V3> = if p.droop != 0 {
            let r = hash01(place ^ (s as u64).wrapping_mul(0x51_7cc1_b727_220a)) * 2.0 - 1.0;
            let extra = (p.slack as f64 - 1.0).max(0.0) * (1.0 + p.slack_variation.clamp(0.0, 1.0) as f64 * r);
            let total = length(sub(b.p, a.p)) * (1.0 + extra.max(0.0));
            let hung = droop::Span { a: a.p, b: b.p, da: direction(a.p, a.outv), db: direction(b.p, b.inv) };
            droop::hang(&hung, total, gravity, bend_length)
        } else {
            (0..=32).map(|i| bezier(a.p, a.outv, b.inv, b.p, i as f64 / 32.0)).collect()
        };
        let skip = usize::from(!pts.is_empty());
        pts.extend(span.into_iter().skip(skip));
    }
    if spline.closed && pts.len() > 1 {
        pts.pop();
    }
    pts.dedup_by(|a, b| length(sub(*a, *b)) < 1e-9);
    Path { pts, closed: spline.closed }
}

pub fn build(p: &CableParams, splines: &[Spline], gravity: V3, high: bool) -> CableMesh {
    let mut mesh = CableMesh::default();
    let gravity = normalize(gravity);
    for spline in splines {
        let path = centreline(p, spline, gravity);
        if path.pts.len() < 2 {
            continue;
        }
        if high {
            sweep::high(p, &path, gravity, &mut mesh);
        } else {
            sweep::low(p, &path, gravity, &mut mesh);
        }
    }
    mesh
}


#[repr(C)]
pub struct McCableSpline {
    pub knots: *const f32,
    pub knot_count: i32,
    pub closed: i32,
}

pub struct McCable {
    mesh: CableMesh,
    sizes: Vec<i32>,
    verts: Vec<u32>,
    uv_verts: Vec<u32>,
}

/// # Safety
/// `params` valid, `splines` valid for `spline_count` entries, `gravity` three floats. Free with `mc_cable_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cable_build(
    params: *const CableParams,
    splines: *const McCableSpline,
    spline_count: i32,
    gravity: *const f32,
    high: i32,
) -> *mut McCable {
    let Some(params) = (unsafe { params.as_ref() }) else {
        crate::set_error("no cable parameters");
        return std::ptr::null_mut();
    };
    if gravity.is_null() || (splines.is_null() && spline_count > 0) {
        crate::set_error("no splines or gravity");
        return std::ptr::null_mut();
    }
    let g = unsafe { std::slice::from_raw_parts(gravity, 3) };
    let input = if spline_count > 0 { unsafe { std::slice::from_raw_parts(splines, spline_count as usize) } } else { &[] };
    let splines: Vec<Spline> = input
        .iter()
        .filter(|s| s.knot_count > 0 && !s.knots.is_null())
        .map(|s| {
            let f = unsafe { std::slice::from_raw_parts(s.knots, s.knot_count as usize * 9) };
            let v = |i: usize| [f[i] as f64, f[i + 1] as f64, f[i + 2] as f64];
            let knots = (0..s.knot_count as usize).map(|k| Knot { inv: v(k * 9), p: v(k * 9 + 3), outv: v(k * 9 + 6) }).collect();
            Spline { knots, closed: s.closed != 0 }
        })
        .collect();
    let mesh = build(params, &splines, [g[0] as f64, g[1] as f64, g[2] as f64], high != 0);
    if mesh.faces.is_empty() {
        crate::set_error("no spline with two or more knots");
        return std::ptr::null_mut();
    }
    let sizes = mesh.faces.iter().map(|f| f.len() as i32).collect();
    let verts = mesh.faces.iter().flatten().copied().collect();
    let uv_verts = mesh.uv_faces.iter().flatten().copied().collect();
    Box::into_raw(Box::new(McCable { mesh, sizes, verts, uv_verts }))
}

/// # Safety
/// `cable` from `mc_cable_build`; the pointers stay valid until `mc_cable_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cable_result(
    cable: *const McCable,
    point_count: *mut i32,
    points: *mut *const f32,
    face_count: *mut i32,
    face_sizes: *mut *const i32,
    face_verts: *mut *const u32,
    uv_count: *mut i32,
    uvs: *mut *const f32,
    face_uvs: *mut *const u32,
    face_smoothing: *mut *const u32,
) {
    let c = unsafe { &*cable };
    unsafe {
        *point_count = c.mesh.points.len() as i32;
        *points = c.mesh.points.as_ptr().cast();
        *face_count = c.mesh.faces.len() as i32;
        *face_sizes = c.sizes.as_ptr();
        *face_verts = c.verts.as_ptr();
        *uv_count = c.mesh.uvs.len() as i32;
        *uvs = c.mesh.uvs.as_ptr().cast();
        *face_uvs = c.uv_verts.as_ptr();
        *face_smoothing = c.mesh.smoothing.as_ptr();
    }
}

/// # Safety
/// `cable` from `mc_cable_build` (or null), not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_cable_free(cable: *mut McCable) {
    if !cable.is_null() {
        drop(unsafe { Box::from_raw(cable) });
    }
}

#[cfg(test)]
mod tests;
