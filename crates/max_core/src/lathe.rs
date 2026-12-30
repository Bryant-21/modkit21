//! Turned parts for the "Modkit Lathe" primitive (scope turrets, knobs, nuts, bezels).
//!
//! A profile of (along, radius) points is turned around local Z into quads only. A profile end on the axis closes
//! with a quad disc (a square ring, then a Coons grid: no fan); a bore turns the ends into flat rings; a closed
//! profile is a ring section (a wall). `support` adds a ring that far each side of every crease (0 = low poly).
//!
//! Bands of the profile (from one profile point to another) carry round cuts, flats, slots, knurl or serrations,
//! tick marks and a pointer. They only move ring points, so every ring keeps its point count and the mesh stays a
//! grid of quads.
//!
//! UVs follow `turned_uvs`: nearly straight steps (radius changing at most 15%) share one unroll, tapered steps roll
//! out as a cone, flat steps and end discs lie on their plane. The seam is the column facing +Y. Charts share one
//! scale and are shelf-packed into 0..1.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};
use std::ffi::{CString, c_char};
use std::sync::OnceLock;

pub const MAT_BODY: u8 = 1;
pub const MAT_GRIP: u8 = 2;
pub const MAT_MARKINGS: u8 = 3;
pub const MAT_CAP: u8 = 4;
pub const MAT_BORE: u8 = 5;

pub const CORNER_SHARP: i32 = 0;
pub const CORNER_CHAMFER: i32 = 1;
pub const CORNER_ROUND: i32 = 2;
/// A sample on a curve (a spline's interpolated point): never a crease, and not counted as a profile point for bands.
pub const CORNER_SMOOTH: i32 = 3;
/// A smooth vertex (a spline's smooth or Bezier knot): never a crease, but a profile point for bands.
pub const CORNER_KNOT: i32 = 4;

pub const CUT_NONE: i32 = 0;
pub const CUT_ROUND: i32 = 1;
pub const CUT_FLATS: i32 = 2;
pub const CUT_SLOTS: i32 = 3;

pub const GRIP_NONE: i32 = 0;
pub const GRIP_KNURL: i32 = 1;
pub const GRIP_SERRATIONS: i32 = 2;

pub const POINTER_NONE: i32 = 0;
pub const POINTER_LINE: i32 = 1;
pub const POINTER_DOT: i32 = 2;

/// A step whose radius changes by at most this share stays in a straight UV run (texels within ~8%).
const STRAIGHT: f64 = 0.15;
/// Column 0, the UV seam, faces +Y: the back of an upright part.
const BACK: f64 = PI / 2.0;
/// Feature angles count from -Y, the front.
const FRONT: f64 = -PI / 2.0;
const MAX_SIDES: usize = 2048;
const UV_PAD: f64 = 0.008;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LathePoint {
    pub along: f32,
    pub radius: f32,
    pub corner: i32,
    /// Chamfer distance or round radius.
    pub size: f32,
    pub segments: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LatheCut {
    pub kind: i32,
    pub count: i32,
    pub depth: f32,
    /// Share of each pitch the cut takes (round cuts and slots).
    pub width: f32,
    /// Degrees from the front (-Y) to the first cut's centre.
    pub angle: f32,
    pub from: i32,
    pub to: i32,
}

/// Band ends (`*_from`, `*_to`) are profile point indices; a corner counts once and curve samples not at all.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LatheParams {
    pub preset: i32,
    /// The preset profile scaled to this largest radius and length; <= 0 keeps the preset's own.
    pub radius: f32,
    pub height: f32,
    pub sides: i32,
    pub support: f32,
    /// Centre hole diameter for profiles with ends on the axis; 0 = solid with quad discs.
    pub bore: f32,
    pub cuts: [LatheCut; 2],
    /// `GRIP_*`; knurl cells and serrations around = sides / 2.
    pub grip: i32,
    pub grip_depth: f32,
    pub grip_margin: f32,
    pub grip_from: i32,
    pub grip_to: i32,
    pub ticks: i32,
    pub tick_length: f32,
    pub tick_long: f32,
    /// Every Nth tick is long; 0 = none.
    pub tick_every: i32,
    pub tick_depth: f32,
    pub tick_width: f32,
    pub tick_from: i32,
    pub tick_to: i32,
    /// Ticks start from the band's `to` end.
    pub tick_from_end: i32,
    pub pointer: i32,
    /// Line length from the band's `from` end; 0 = the whole band. A dot sits mid band.
    pub pointer_length: f32,
    pub pointer_width: f32,
    pub pointer_depth: f32,
    /// Degrees from the front (-Y).
    pub pointer_angle: f32,
    pub pointer_from: i32,
    pub pointer_to: i32,
}

#[derive(Default)]
pub struct Lathe {
    pub points: Vec<[f32; 3]>,
    /// Counter-clockwise from outside; the first corner sits on the diagonal a triangulation should use.
    pub quads: Vec<[u32; 4]>,
    pub mats: Vec<u8>,
    pub smooth: Vec<u32>,
    pub uvs: Vec<[f32; 2]>,
    pub uv_quads: Vec<[u32; 4]>,
}

type P2 = [f64; 2];


pub struct Preset {
    pub name: &'static str,
    pub profile: Vec<LathePoint>,
    pub closed: bool,
    /// Defaults the type sets; `radius` and `height` are the profile's own.
    pub params: LatheParams,
}

fn pt(along: f32, radius: f32) -> LathePoint {
    LathePoint { along, radius, ..LathePoint::default() }
}

fn ch(along: f32, radius: f32, size: f32) -> LathePoint {
    LathePoint { along, radius, corner: CORNER_CHAMFER, size, segments: 1 }
}

fn rd(along: f32, radius: f32, size: f32, segments: i32) -> LathePoint {
    LathePoint { along, radius, corner: CORNER_ROUND, size, segments }
}

/// Smooth samples of a circle centred on the axis at `centre`, angles from +along, both ends left out.
fn arc(centre: f32, radius: f32, a0: f32, a1: f32, steps: usize) -> Vec<LathePoint> {
    (1..steps)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / steps as f32;
            LathePoint { along: centre + radius * a.cos(), radius: radius * a.sin(), corner: CORNER_SMOOTH, ..LathePoint::default() }
        })
        .collect()
}

fn smooth(points: &[(f32, f32)]) -> Vec<LathePoint> {
    points.iter().map(|&(along, radius)| LathePoint { along, radius, corner: CORNER_SMOOTH, ..LathePoint::default() }).collect()
}

fn cut(kind: i32, count: i32, depth: f32, width: f32, from: i32, to: i32) -> LatheCut {
    LatheCut { kind, count, depth, width, angle: 0.0, from, to }
}

fn ticks(p: LatheParams, count: i32, length: f32, long: f32, every: i32, depth: f32, width: f32, from: i32, to: i32) -> LatheParams {
    LatheParams { ticks: count, tick_length: length, tick_long: long, tick_every: every, tick_depth: depth, tick_width: width, tick_from: from, tick_to: to, ..p }
}

fn grip(p: LatheParams, kind: i32, depth: f32, margin: f32, from: i32, to: i32) -> LatheParams {
    LatheParams { grip: kind, grip_depth: depth, grip_margin: margin, grip_from: from, grip_to: to, ..p }
}

fn pointer(p: LatheParams, kind: i32, length: f32, width: f32, depth: f32, from: i32, to: i32) -> LatheParams {
    LatheParams { pointer: kind, pointer_length: length, pointer_width: width, pointer_depth: depth, pointer_from: from, pointer_to: to, ..p }
}

fn sides(n: i32) -> LatheParams {
    LatheParams { sides: n, ..LatheParams::default() }
}

/// One row per type. Profile point indices in the row comments are what the band ends count.
pub fn presets() -> &'static [Preset] {
    static TABLE: OnceLock<Vec<Preset>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let row = |name: &'static str, profile: Vec<LathePoint>, closed: bool, params: LatheParams| Preset { name, profile, closed, params };
        let star = |name: &'static str, lobes: i32| {
            // 0 axis, 1-2 hub, 3 underside rim, 4 top rim, 5 axis; lobes from the hub corner to the axis.
            let profile = vec![pt(0.0, 0.0), pt(0.0, 0.45), pt(0.25, 0.45), rd(0.25, 1.3, 0.08, 2), rd(0.8, 1.3, 0.15, 3), pt(0.8, 0.0)];
            row(name, profile, false, LatheParams { cuts: [cut(CUT_ROUND, lobes, 0.42, 0.62, 2, 5), LatheCut::default()], ..sides(48) })
        };
        let ball_start = (0.28f32 / 0.7).asin();
        let mut table = vec![
            // 0 axis, 1 bottom rim, 2 top rim (chamfer), 3 axis: serrated side.
            row("Scope turret (capped)", vec![pt(0.0, 0.0), pt(0.0, 0.85), ch(0.6, 0.85, 0.05), pt(0.6, 0.0)], false, grip(sides(64), GRIP_SERRATIONS, 0.02, 0.06, 1, 2)),
            // 0 axis, 1-2 skirt (ticks from its top edge), 3-4 zero ring, 5-6 knurled cap, 7 axis.
            row(
                "Scope turret (exposed target)",
                vec![pt(0.0, 0.0), ch(0.0, 1.0, 0.03), pt(0.4, 1.0), pt(0.4, 0.9), pt(0.47, 0.9), pt(0.47, 0.96), ch(1.1, 0.96, 0.04), pt(1.1, 0.0)],
                false,
                LatheParams { tick_from_end: 1, ..ticks(grip(sides(120), GRIP_KNURL, 0.02, 0.05, 5, 6), 40, 0.12, 0.22, 5, 0.015, 0.025, 1, 2) },
            ),
            // 0 axis, 1-2 serrated rim, 2-3 face with ticks, 4 hub, 5 axis.
            row(
                "Scope parallax wheel",
                vec![pt(0.0, 0.0), ch(0.0, 1.8, 0.04), ch(0.4, 1.8, 0.04), pt(0.4, 0.6), rd(0.55, 0.6, 0.05, 2), pt(0.55, 0.0)],
                false,
                ticks(grip(sides(96), GRIP_SERRATIONS, 0.025, 0.03, 1, 2), 12, 0.25, 0.4, 3, 0.02, 0.04, 2, 3),
            ),
            // 0 axis, 1-2 fluted side, 2-3 top with a pointer line, 3 axis.
            row(
                "Scope illumination knob",
                vec![pt(0.0, 0.0), ch(0.0, 0.75, 0.03), rd(0.5, 0.75, 0.08, 3), pt(0.5, 0.0)],
                false,
                pointer(LatheParams { cuts: [cut(CUT_ROUND, 12, 0.06, 0.5, 1, 2), LatheCut::default()], ..sides(48) }, POINTER_LINE, 0.35, 0.06, 0.025, 2, 3),
            ),
            // Bored ring: 1-2 band with ticks, 3-4 raised serrated band, 6 top rim.
            row(
                "Scope magnification ring",
                vec![pt(0.0, 0.0), ch(0.0, 1.5, 0.03), pt(0.25, 1.5), ch(0.25, 1.58, 0.02), ch(0.75, 1.58, 0.02), pt(0.75, 1.5), ch(0.9, 1.5, 0.03), pt(0.9, 0.0)],
                false,
                LatheParams { bore: 2.6, ..ticks(grip(sides(96), GRIP_SERRATIONS, 0.02, 0.02, 3, 4), 8, 0.12, 0.0, 0, 0.012, 0.03, 1, 2) },
            ),
            // A wall: two ribs, the flare and its lip, back down the inside.
            row(
                "Scope eyecup",
                vec![
                    pt(0.0, 1.3),
                    pt(0.6, 1.3),
                    rd(0.65, 1.36, 0.025, 2),
                    rd(0.75, 1.36, 0.025, 2),
                    pt(0.8, 1.3),
                    rd(0.85, 1.36, 0.025, 2),
                    rd(0.95, 1.36, 0.025, 2),
                    pt(1.0, 1.3),
                    rd(1.5, 1.75, 0.15, 3),
                    rd(1.6, 1.75, 0.04, 2),
                    rd(1.6, 1.66, 0.04, 2),
                    rd(1.05, 1.2, 0.15, 3),
                    pt(0.0, 1.2),
                ],
                true,
                sides(48),
            ),
            row(
                "Scope objective bell",
                vec![pt(0.0, 1.07), rd(0.6, 1.07, 0.3, 4), rd(2.0, 1.95, 0.3, 4), ch(3.0, 1.95, 0.03), pt(3.0, 1.85), rd(2.05, 1.85, 0.25, 4), rd(0.65, 0.97, 0.25, 4), pt(0.0, 0.97)],
                true,
                sides(64),
            ),
            row(
                "Scope ocular bell",
                vec![pt(0.0, 1.07), rd(0.4, 1.07, 0.2, 3), rd(1.3, 1.45, 0.2, 3), ch(2.2, 1.45, 0.03), pt(2.2, 1.35), rd(1.35, 1.35, 0.18, 3), rd(0.45, 0.97, 0.18, 3), pt(0.0, 0.97)],
                true,
                sides(64),
            ),
            // Bored: 1-2 knurled side between chamfers.
            row(
                "Knurled thumb nut",
                vec![pt(0.0, 0.0), ch(0.0, 0.9, 0.06), ch(0.45, 0.9, 0.06), pt(0.45, 0.0)],
                false,
                LatheParams { bore: 0.6, ..grip(sides(64), GRIP_KNURL, 0.03, 0.03, 1, 2) },
            ),
            // Bored: hex body 0-2 (six flats leaving turned corners), crown 3-5 with six slots from 4 (the slot
            // floor stays above the shoulder: a notch in the flat shoulder would fold over the hex columns).
            row(
                "Castle nut",
                vec![pt(0.0, 0.0), ch(0.0, 1.0, 0.06), pt(0.55, 1.0), pt(0.55, 0.85), pt(0.62, 0.85), ch(0.95, 0.85, 0.04), pt(0.95, 0.0)],
                false,
                LatheParams { bore: 1.0, cuts: [cut(CUT_FLATS, 6, 0.11, 0.0, 0, 2), cut(CUT_SLOTS, 6, 0.2, 0.35, 4, 5)], ..sides(48) },
            ),
            // 0 axis, 1-2 hub, 3 underside rim, 4 top rim, 5 axis: flutes from the hub corner over the top.
            row(
                "Fluted clamping knob",
                vec![pt(0.0, 0.0), pt(0.0, 0.45), pt(0.2, 0.45), rd(0.2, 1.25, 0.06, 2), rd(0.85, 1.25, 0.2, 4), pt(0.85, 0.0)],
                false,
                LatheParams { cuts: [cut(CUT_ROUND, 7, 0.28, 0.6, 2, 5), LatheCut::default()], ..sides(56) },
            ),
            star("Star knob (3 lobes)", 3),
            star("Star knob (4 lobes)", 4),
            star("Star knob (5 lobes)", 5),
            star("Star knob (6 lobes)", 6),
            // Stem, then a ball (0 axis, 1 stem base, 2 stem top, 3 axis).
            row(
                "Bolt knob (ball)",
                [vec![pt(0.0, 0.0), pt(0.0, 0.28), pt(1.0 - 0.7 * ball_start.cos(), 0.28)], arc(1.0, 0.7, PI as f32 - ball_start, 0.4, 10), vec![pt(1.7, 0.0)]].concat(),
                false,
                sides(32),
            ),
            row(
                "Bolt knob (teardrop)",
                [
                    vec![pt(0.0, 0.0), pt(0.0, 0.28), pt(0.3, 0.28)],
                    smooth(&[(0.5, 0.38), (0.75, 0.5), (1.0, 0.58), (1.2, 0.6), (1.38, 0.55), (1.5, 0.42), (1.58, 0.25)]),
                    vec![pt(1.62, 0.0)],
                ]
                .concat(),
                false,
                sides(32),
            ),
            // 0 axis, 1-2 stem, 3-4 fluted barrel, 5 axis.
            row(
                "Bolt knob (fluted)",
                vec![pt(0.0, 0.0), pt(0.0, 0.28), pt(0.3, 0.28), rd(0.3, 0.55, 0.06, 2), rd(1.3, 0.55, 0.25, 4), pt(1.3, 0.0)],
                false,
                LatheParams { cuts: [cut(CUT_ROUND, 8, 0.1, 0.55, 3, 4), LatheCut::default()], ..sides(32) },
            ),
            // 0 axis, 1 skirt rim, 2-3 skirt bevel with ticks, 3-4 fluted body, 4-5 top with a pointer line.
            row(
                "Retro radio knob",
                vec![pt(0.0, 0.0), ch(0.0, 1.6, 0.03), rd(0.18, 1.55, 0.04, 2), rd(0.28, 1.05, 0.05, 2), rd(0.95, 0.95, 0.3, 4), pt(1.05, 0.0)],
                false,
                pointer(
                    ticks(LatheParams { cuts: [cut(CUT_ROUND, 24, 0.035, 0.6, 3, 4), LatheCut::default()], ..sides(96) }, 12, 0.18, 0.28, 3, 0.015, 0.035, 2, 3),
                    POINTER_LINE,
                    0.6,
                    0.07,
                    0.03,
                    4,
                    5,
                ),
            ),
            // A bezel ring around a sunk button: bezel 1-4, recess 5-6, button 7, axis 8.
            row(
                "Retro push button",
                vec![
                    pt(0.0, 0.0),
                    pt(0.0, 1.0),
                    rd(0.25, 1.0, 0.04, 2),
                    rd(0.3, 0.9, 0.02, 2),
                    rd(0.3, 0.75, 0.02, 2),
                    pt(0.15, 0.75),
                    pt(0.15, 0.62),
                    rd(0.45, 0.62, 0.12, 3),
                    pt(0.5, 0.0),
                ],
                false,
                sides(48),
            ),
            row(
                "Retro gauge bezel",
                vec![pt(0.0, 0.0), rd(0.0, 1.75, 0.05, 2), rd(0.25, 1.75, 0.08, 3), rd(0.32, 1.55, 0.03, 2), pt(0.32, 0.0)],
                false,
                LatheParams { bore: 2.9, ..sides(64) },
            ),
            // 0 axis, 1 bottom rim, 2-3 face with ticks from the rim, 3 axis.
            row(
                "Retro gauge face",
                vec![pt(0.0, 0.0), ch(0.0, 1.5, 0.02), ch(0.08, 1.5, 0.02), pt(0.08, 0.0)],
                false,
                ticks(sides(64), 40, 0.12, 0.22, 5, 0.01, 0.025, 2, 3),
            ),
            // A lens: flat back, a thin rim, a spherical dome.
            row(
                "Retro gauge glass (domed)",
                [vec![pt(0.0, 0.0), pt(0.0, 1.5), pt(0.06, 1.5)], arc(-4.507, 4.807, 1.5f32.atan2(4.567), 0.06, 7), vec![pt(0.3, 0.0)]].concat(),
                false,
                sides(48),
            ),
        ];
        for preset in &mut table {
            let (lo, hi) = preset.profile.iter().fold((f32::MAX, f32::MIN), |(lo, hi), q| (lo.min(q.along), hi.max(q.along)));
            preset.params.radius = preset.profile.iter().map(|q| q.radius).fold(0.0, f32::max);
            preset.params.height = hi - lo;
        }
        table
    })
}


#[derive(Clone, Copy, Debug)]
struct Sp {
    h: f64,
    r: f64,
    /// Sharp or chamfered: a crease where it turns.
    corner: bool,
    crease: bool,
    square: bool,
    /// The step from this point to the next runs along the bore.
    bore: bool,
}

impl Sp {
    fn at(h: f64, r: f64, corner: bool) -> Self {
        Self { h, r, corner, crease: false, square: false, bore: false }
    }
}

struct Section {
    pts: Vec<Sp>,
    s: Vec<f64>,
    total: f64,
    closed: bool,
    cap_start: bool,
    cap_end: bool,
    /// Per profile point (corners once): the first and last section point it became.
    orig: Vec<(usize, usize)>,
    eps: f64,
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn len(a: P2) -> f64 {
    a[0].hypot(a[1])
}

fn unit(a: P2) -> P2 {
    let l = len(a).max(1e-300);
    [a[0] / l, a[1] / l]
}

/// The profile as given, or the preset's scaled to `radius` x `height`.
fn profile_of(p: &LatheParams, custom: Option<(&[LathePoint], bool)>) -> (Vec<LathePoint>, bool) {
    if let Some((points, closed)) = custom {
        if points.len() >= 2 {
            return (points.to_vec(), closed);
        }
    }
    let table = presets();
    let preset = &table[(p.preset.max(0) as usize).min(table.len() - 1)];
    let sr = if p.radius > 0.0 { p.radius / preset.params.radius } else { 1.0 };
    let sh = if p.height > 0.0 { p.height / preset.params.height } else { 1.0 };
    let k = sr.min(sh);
    let points = preset.profile.iter().map(|q| LathePoint { along: q.along * sh, radius: q.radius * sr, size: q.size * k, ..*q }).collect();
    (points, preset.closed)
}

impl Section {
    fn new(profile: &[LathePoint], closed: bool, bore: f64) -> Self {
        // (h, r, corner kind, size, segments, profile index)
        let mut pts: Vec<(f64, f64, i32, f64, usize, Option<usize>)> = Vec::new();
        let mut index = 0;
        for q in profile {
            let orig = (q.corner != CORNER_SMOOTH).then(|| {
                index += 1;
                index - 1
            });
            pts.push((f64::from(q.along), f64::from(q.radius).abs(), q.corner, f64::from(q.size).max(0.0), q.segments.max(1) as usize, orig));
        }
        let scale = pts.iter().fold(0.0f64, |m, q| m.max(q.0.abs()).max(q.1)).max(1e-6);
        let eps = scale * 1e-6;
        // Counter-clockwise in (radius, along), closed over the axis, so the quads face out.
        let mut ring: Vec<P2> = pts.iter().map(|q| [q.1, q.0]).collect();
        if !closed {
            ring.push([0.0, pts[pts.len() - 1].0]);
            ring.push([0.0, pts[0].0]);
        }
        let area: f64 = (0..ring.len()).map(|i| ring[i][0] * ring[(i + 1) % ring.len()][1] - ring[(i + 1) % ring.len()][0] * ring[i][1]).sum();
        if area < 0.0 {
            pts.reverse();
        }
        let mut closed = closed;
        let mut cap_start = !closed && pts[0].1 <= eps;
        let mut cap_end = !closed && pts[pts.len() - 1].1 <= eps;
        let inner = pts
            .iter()
            .enumerate()
            .filter(|&(i, _)| !((i == 0 && cap_start) || (i == pts.len() - 1 && cap_end)))
            .map(|(_, q)| q.1)
            .fold(f64::MAX, f64::min);
        let floor = scale * 1e-4;
        let last = pts.len() - 1;
        for (i, q) in pts.iter_mut().enumerate() {
            if !((i == 0 && cap_start) || (i == last && cap_end)) {
                q.1 = q.1.max(floor);
            }
        }
        let rb = (bore / 2.0).min(0.95 * inner);
        let mut bore_step = false;
        if !closed && rb > floor {
            let (first, end) = (pts[0], pts[last]);
            if cap_start {
                pts[0] = (first.0, rb, CORNER_SHARP, 0.0, 1, first.5);
            } else {
                pts.insert(0, (first.0, rb, CORNER_SHARP, 0.0, 1, None));
            }
            let last = pts.len() - 1;
            if cap_end {
                pts[last] = (end.0, rb, CORNER_SHARP, 0.0, 1, end.5);
            } else {
                pts.push((end.0, rb, CORNER_SHARP, 0.0, 1, None));
            }
            closed = true;
            bore_step = true;
            cap_start = false;
            cap_end = false;
        }

        // Corners: chamfers become two points, rounds an arc of tangent points.
        let n = pts.len();
        let mut out: Vec<Sp> = Vec::new();
        let mut orig = vec![(0usize, 0usize); index];
        let push = |out: &mut Vec<Sp>, p: Sp| {
            if out.last().is_none_or(|q| (q.h - p.h).hypot(q.r - p.r) > eps) {
                out.push(p);
            } else if p.corner {
                out.last_mut().unwrap().corner = true;
            }
        };
        for i in 0..n {
            let (h, r, kind, size, segments, o) = pts[i];
            let first = out.len().saturating_sub(usize::from(out.last().is_some_and(|q| (q.h - h).hypot(q.r - r) <= eps)));
            let neighbours = if closed {
                Some((pts[(i + n - 1) % n], pts[(i + 1) % n]))
            } else if i > 0 && i < n - 1 {
                Some((pts[i - 1], pts[i + 1]))
            } else {
                None
            };
            let p = [r, h];
            match (kind, neighbours) {
                (CORNER_CHAMFER | CORNER_ROUND, Some((a, b))) if size > eps => {
                    let (da, db) = (sub([a.1, a.0], p), sub([b.1, b.0], p));
                    let (la, lb) = (len(da), len(db));
                    let (ua, ub) = (unit(da), unit(db));
                    let cos = (ua[0] * ub[0] + ua[1] * ub[1]).clamp(-1.0, 1.0);
                    let alpha = cos.acos();
                    if alpha > PI - 1e-3 || alpha < 1e-3 || la <= eps || lb <= eps {
                        push(&mut out, Sp::at(h, r, true));
                    } else if kind == CORNER_CHAMFER {
                        let c = size.min(0.45 * la).min(0.45 * lb);
                        push(&mut out, Sp::at(h + ua[1] * c, r + ua[0] * c, true));
                        push(&mut out, Sp::at(h + ub[1] * c, r + ub[0] * c, true));
                    } else {
                        let t = (size / (alpha / 2.0).tan()).min(0.45 * la).min(0.45 * lb);
                        let rho = t * (alpha / 2.0).tan();
                        let bis = unit([ua[0] + ub[0], ua[1] + ub[1]]);
                        let c = [p[0] + bis[0] * rho / (alpha / 2.0).sin(), p[1] + bis[1] * rho / (alpha / 2.0).sin()];
                        let v1 = sub([p[0] + ua[0] * t, p[1] + ua[1] * t], c);
                        let v2 = sub([p[0] + ub[0] * t, p[1] + ub[1] * t], c);
                        let sweep = (v1[0] * v2[1] - v1[1] * v2[0]).atan2(v1[0] * v2[0] + v1[1] * v2[1]);
                        for j in 0..=segments {
                            let (sn, cs) = (sweep * j as f64 / segments as f64).sin_cos();
                            push(&mut out, Sp::at(c[1] + v1[0] * sn + v1[1] * cs, c[0] + v1[0] * cs - v1[1] * sn, false));
                        }
                    }
                }
                _ => push(&mut out, Sp::at(h, r, matches!(kind, CORNER_SHARP | CORNER_CHAMFER | CORNER_ROUND) && neighbours.is_some())),
            }
            if let Some(o) = o {
                orig[o] = (first.min(out.len() - 1), out.len() - 1);
            }
        }
        if closed && out.len() > 2 && (out[0].h - out[out.len() - 1].h).hypot(out[0].r - out[out.len() - 1].r) <= eps {
            out.pop();
            for o in &mut orig {
                o.0 = o.0.min(out.len() - 1);
                o.1 = o.1.min(out.len() - 1);
            }
        }
        if bore_step {
            out.last_mut().unwrap().bore = true;
        }
        let mut section = Section { pts: out, s: Vec::new(), total: 0.0, closed, cap_start, cap_end, orig, eps };
        section.measure();
        // Creases: sharp or chamfer points that turn by more than 8 degrees.
        let m = section.pts.len();
        for i in 0..m {
            let inside = closed || (i > 0 && i + 1 < m);
            if !section.pts[i].corner || !inside || section.is_axis(i) {
                continue;
            }
            let (a, b, c) = (section.pts[(i + m - 1) % m], section.pts[i], section.pts[(i + 1) % m]);
            let (u, v) = (unit([b.r - a.r, b.h - a.h]), unit([c.r - b.r, c.h - b.h]));
            section.pts[i].crease = u[0] * v[0] + u[1] * v[1] < 8f64.to_radians().cos();
        }
        section
    }

    fn is_axis(&self, i: usize) -> bool {
        (i == 0 && self.cap_start) || (i + 1 == self.pts.len() && self.cap_end)
    }

    fn measure(&mut self) {
        self.s.clear();
        let mut acc = 0.0;
        for i in 0..self.pts.len() {
            if i > 0 {
                acc += (self.pts[i].h - self.pts[i - 1].h).hypot(self.pts[i].r - self.pts[i - 1].r);
            }
            self.s.push(acc);
        }
        let (a, b) = (self.pts[self.pts.len() - 1], self.pts[0]);
        self.total = acc + if self.closed { (a.h - b.h).hypot(a.r - b.r) } else { 0.0 };
    }

    /// Arc positions between profile points `from` and `to`, low end first, and whether `from` is at the low end.
    fn band(&self, from: i32, to: i32) -> Option<(f64, f64, bool)> {
        let n = self.orig.len() as i32;
        if from < 0 || to < 0 || from >= n || to >= n || from == to {
            return None;
        }
        let (a, b) = (self.orig[from as usize], self.orig[to as usize]);
        let (a0, a1, b0, b1) = (self.s[a.0], self.s[a.1], self.s[b.0], self.s[b.1]);
        if a1 + self.eps < b0 {
            Some((a1, b0, true))
        } else if b1 + self.eps < a0 {
            Some((b1, a0, false))
        } else {
            None
        }
    }

    /// Adds a point at each arc position (positions on an existing point are skipped).
    fn insert(&mut self, mut at: Vec<f64>, square: bool) {
        at.retain(|x| x.is_finite());
        at.sort_by(f64::total_cmp);
        let n = self.pts.len();
        let mut pts = Vec::with_capacity(n + at.len());
        let mut s = Vec::with_capacity(n + at.len());
        let mut map = vec![0; n];
        let mut q = 0;
        for j in 0..n {
            map[j] = pts.len();
            pts.push(self.pts[j]);
            s.push(self.s[j]);
            if j + 1 == n && !self.closed {
                break;
            }
            let (s0, s1) = (self.s[j], if j + 1 < n { self.s[j + 1] } else { self.total });
            let (a, b) = (self.pts[j], self.pts[(j + 1) % n]);
            while q < at.len() && at[q] <= s0 + self.eps {
                q += 1;
            }
            while q < at.len() && at[q] < s1 - self.eps {
                let t = (at[q] - s0) / (s1 - s0);
                pts.push(Sp { h: a.h + (b.h - a.h) * t, r: a.r + (b.r - a.r) * t, corner: false, crease: false, square, bore: a.bore });
                s.push(at[q]);
                q += 1;
            }
        }
        for o in &mut self.orig {
            *o = (map[o.0], map[o.1]);
        }
        self.pts = pts;
        self.s = s;
    }

    /// Arc length of the segment before and after point `i` (0 where there is none).
    fn neighbours(&self, i: usize) -> (f64, f64) {
        let n = self.pts.len();
        let before = if i > 0 { self.s[i] - self.s[i - 1] } else if self.closed { self.total - self.s[n - 1] } else { 0.0 };
        let after = if i + 1 < n { self.s[i + 1] - self.s[i] } else if self.closed { self.total - self.s[n - 1] } else { 0.0 };
        (before, after)
    }

    fn r_at(&self, s: f64) -> f64 {
        let n = self.pts.len();
        let j = self.s.partition_point(|&x| x <= s).saturating_sub(1);
        let (s0, s1) = (self.s[j], if j + 1 < n { self.s[j + 1] } else { self.total });
        let (a, b) = (self.pts[j].r, self.pts[(j + 1) % n].r);
        if s1 - s0 > self.eps { a + (b - a) * ((s - s0) / (s1 - s0)).clamp(0.0, 1.0) } else { a }
    }

    fn wrap(&self, s: f64) -> f64 {
        if self.closed { s.rem_euclid(self.total) } else { s }
    }
}


#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Radial,
    Normal,
}

/// One ring's points before turning: angle, depth in, and what made the depth.
#[derive(Clone)]
struct RingLayout {
    angle: Vec<f64>,
    depth: Vec<f64>,
    cut: Vec<bool>,
    mark: Vec<bool>,
    mode: Mode,
}

impl RingLayout {
    fn uniform(n: usize) -> Self {
        Self { angle: (0..n).map(|k| BACK + TAU * k as f64 / n as f64).collect(), depth: vec![0.0; n], cut: vec![false; n], mark: vec![false; n], mode: Mode::Radial }
    }
}

/// Column angles on the uniform grid (column k at +Y + k turns / n): each fixed angle takes its nearest free column
/// and the columns between two fixed ones spread evenly, so rings with different bands still meet cleanly.
fn snapped(n: usize, fixed: &[f64]) -> Vec<f64> {
    let step = TAU / n as f64;
    let mut out: Vec<f64> = (0..n).map(|k| BACK + step * k as f64).collect();
    if fixed.is_empty() || fixed.len() > n {
        return out;
    }
    let mut pos: Vec<f64> = fixed
        .iter()
        .map(|&a| {
            let x = ((a - BACK) / step).rem_euclid(n as f64);
            if x >= n as f64 - 0.5 { x - n as f64 } else { x }
        })
        .collect();
    pos.sort_by(f64::total_cmp);
    let mut idx: Vec<i64> = Vec::with_capacity(pos.len());
    for &x in &pos {
        let want = (x + 0.5).floor() as i64;
        idx.push(idx.last().map_or(want, |&p| want.max(p + 1)));
    }
    let m = idx.len();
    let last = idx[0] + n as i64 - 1;
    if idx[m - 1] > last {
        idx[m - 1] = last;
        for j in (0..m - 1).rev() {
            idx[j] = idx[j].min(idx[j + 1] - 1);
        }
    }
    for j in 0..m {
        let (i0, a0) = (idx[j], BACK + step * pos[j]);
        let (i1, a1) = if j + 1 < m { (idx[j + 1], BACK + step * pos[j + 1]) } else { (idx[0] + n as i64, BACK + step * pos[0] + TAU) };
        for i in i0..i1 {
            out[i.rem_euclid(n as i64) as usize] = a0 + (a1 - a0) * (i - i0) as f64 / (i1 - i0) as f64;
        }
    }
    for k in 1..n {
        while out[k] <= out[k - 1] {
            out[k] += TAU;
        }
        while out[k] > out[k - 1] + TAU {
            out[k] -= TAU;
        }
    }
    out
}

/// The pitch an angle lies in (of `f` centred on `centre + p * TAU / f`) and its angle from that pitch's centre.
fn pitch_of(angle: f64, centre: f64, f: usize) -> (usize, f64) {
    let pitch = TAU / f as f64;
    let d = (angle - centre).rem_euclid(TAU);
    let p = (d / pitch).round();
    ((p as usize) % f, d - p * pitch)
}

fn every_pitch(centre: f64, f: usize, rel: &[f64]) -> Vec<f64> {
    (0..f).flat_map(|p| rel.iter().map(move |&u| centre + TAU * p as f64 / f as f64 + u)).collect()
}

enum Feature {
    Cut { kind: i32, f: usize, depth: f64, width: f64, angle: f64, r_ref: f64 },
    Grip { kind: i32, depth: f64 },
    Ticks { count: usize, short: f64, long: f64, every: usize, depth: f64, width: f64 },
    Pointer { kind: i32, length: f64, width: f64, depth: f64, angle: f64, centre: f64 },
}

struct Band {
    lo: f64,
    hi: f64,
    from_lo: bool,
    feature: Feature,
}

impl Band {
    fn holds(&self, s: f64, eps: f64) -> bool {
        s >= self.lo - eps && s <= self.hi + eps
    }
    fn dist(&self, s: f64) -> f64 {
        if self.from_lo { s - self.lo } else { self.hi - s }
    }
}

/// Fixed angles around a cut's centre for a cut of half width `a` (`sigma` = support angle, 0 = none).
fn cut_columns(kind: i32, a: f64, sigma: f64, pitch: f64) -> Vec<f64> {
    match kind {
        CUT_SLOTS => vec![-a, -0.8 * a, 0.8 * a, a],
        _ if sigma > 0.0 && a - sigma > 0.25 * a && pitch / 2.0 - a > 1.5 * sigma => vec![-a - sigma, -a, -a + sigma, a - sigma, a, a + sigma],
        _ => vec![-a, a],
    }
}

fn band_needs(feature: &Feature, support: bool) -> (usize, usize) {
    match *feature {
        Feature::Cut { kind: CUT_SLOTS, f, .. } => (f, 6),
        Feature::Cut { f, .. } => (f, if support { 8 } else { 4 }),
        Feature::Grip { .. } => (1, 4),
        Feature::Ticks { count, .. } => (count, 3),
        Feature::Pointer { kind, .. } => (1, if kind == POINTER_DOT { 5 } else { 3 }),
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// One ring's layout under a band; `row` = the ring's index in the band, `r` its radius, `s` its arc position.
fn band_layout(band: &Band, n: usize, r: f64, s: f64, row: usize, support: f64) -> RingLayout {
    let ring = band_ring(band, n, r, s, row, support);
    // shortcut: a count that `sides` could not fit (over 2048 columns) leaves the band plain.
    if ring.angle.len() == n { ring } else { RingLayout::uniform(n) }
}

fn band_ring(band: &Band, n: usize, r: f64, s: f64, row: usize, support: f64) -> RingLayout {
    let mut ring = RingLayout::uniform(n);
    let pitches = band_needs(&band.feature, false).0;
    if n % pitches != 0 {
        return ring;
    }
    match band.feature {
        Feature::Grip { kind, depth } => {
            ring.mode = Mode::Normal;
            for k in 0..n {
                let low = if kind == GRIP_KNURL { (row + k) % 2 == 1 } else { kind == GRIP_SERRATIONS && k % 2 == 1 };
                ring.depth[k] = if low { depth } else { 0.0 };
            }
            return ring;
        }
        Feature::Cut { kind, f, depth, width, angle, r_ref } => {
            let pitch = TAU / f as f64;
            let centre = FRONT + angle;
            let (a, d): (f64, Box<dyn Fn(f64) -> f64>) = match kind {
                CUT_FLATS => {
                    // The plane at the band's largest radius, scaled with each ring like the other cuts, so rings
                    // on a flat face stay apart (true planes would lay every ring past them on the same line).
                    let flat = (r_ref - depth).max(r_ref * (0.95 * PI / f as f64).cos());
                    let k = r / r_ref;
                    ((flat / r_ref).acos().max(1e-3), Box::new(move |u: f64| (r_ref - flat / u.cos()).max(0.0) * k))
                }
                CUT_SLOTS => {
                    let a = width.clamp(0.05, 0.9) * PI / f as f64;
                    let d = depth.min(0.9 * r_ref) * r / r_ref;
                    (a, Box::new(move |u: f64| d * ((a - u.abs()) / (0.2 * a)).clamp(0.0, 1.0)))
                }
                _ => {
                    let a = width.clamp(0.05, 0.95) * PI / f as f64;
                    let d = depth.min(0.9 * r_ref);
                    let big = r_ref;
                    let den = 2.0 * ((big - d) - big * a.cos());
                    let k = r / r_ref;
                    if den.abs() < 1e-9 * big {
                        (a, Box::new(move |u: f64| (big - big * a.cos() / u.cos()).max(0.0) * k))
                    } else {
                        let cx = ((big - d).powi(2) - big * big) / den;
                        let rc = (big - d - cx).abs();
                        (
                            a,
                            Box::new(move |u: f64| {
                                let b = cx * u.cos();
                                let disc = b * b - cx * cx + rc * rc;
                                if disc < 0.0 {
                                    return 0.0;
                                }
                                let roots = [b + disc.sqrt(), b - disc.sqrt()];
                                let t = roots.iter().copied().filter(|&t| t > 0.0 && t <= big * (1.0 + 1e-9)).fold(f64::MIN, f64::max);
                                if t == f64::MIN { 0.0 } else { (big - t).clamp(0.0, d) * k }
                            }),
                        )
                    }
                }
            };
            let angles = snapped(n, &every_pitch(centre, f, &cut_columns(kind, a, support / r, pitch)));
            let made: Vec<_> = angles
                .iter()
                .map(|&t| {
                    let u = pitch_of(t, centre, f).1;
                    let inside = u.abs() <= a * (1.0 + 1e-9);
                    (t, if inside { d(u) } else { 0.0 }, inside, false)
                })
                .collect();
            ring = to_ring(made, Mode::Radial);
        }
        Feature::Ticks { count, short, long, every, depth, width } => {
            let pitch = TAU / count as f64;
            let a = (width / 2.0 / r).min(0.4 * pitch);
            let dist = band.dist(s);
            let angles = snapped(n, &every_pitch(FRONT, count, &[-a, 0.0, a]));
            let made: Vec<_> = angles
                .iter()
                .map(|&t| {
                    let (p, u) = pitch_of(t, FRONT, count);
                    let reach = if every > 0 && p % every == 0 { long.max(short) } else { short };
                    let d = if dist <= reach + 1e-9 { depth * (1.0 - u.abs() / a).max(0.0) } else { 0.0 };
                    (t, d, false, d > 0.0)
                })
                .collect();
            ring = to_ring(made, Mode::Normal);
        }
        Feature::Pointer { kind, length, width, depth, angle, centre } => {
            let a = (width / 2.0 / r).min(0.4 * PI);
            let dist = band.dist(s);
            let fixed: &[f64] = if kind == POINTER_DOT { &[-a, -0.5 * a, 0.0, 0.5 * a, a] } else { &[-a, 0.0, a] };
            let angles = snapped(n, &every_pitch(FRONT + angle, 1, fixed));
            let made: Vec<_> = angles
                .iter()
                .map(|&t| {
                    let u = pitch_of(t, FRONT + angle, 1).1;
                    let d = if kind == POINTER_DOT {
                        let (x, y) = (u * r, s - centre);
                        depth * (1.0 - (x * x + y * y) / (width * width / 4.0)).max(0.0).sqrt()
                    } else if u.abs() < a && (length <= 0.0 || dist <= length + 1e-9) {
                        depth * (1.0 - u.abs() / a).max(0.0)
                    } else {
                        0.0
                    };
                    (t, d, false, d > 0.0)
                })
                .collect();
            ring = to_ring(made, Mode::Normal);
        }
    }
    ring
}

fn to_ring(cols: Vec<(f64, f64, bool, bool)>, mode: Mode) -> RingLayout {
    RingLayout {
        angle: cols.iter().map(|c| c.0).collect(),
        depth: cols.iter().map(|c| c.1).collect(),
        cut: cols.iter().map(|c| c.2).collect(),
        mark: cols.iter().map(|c| c.3).collect(),
        mode,
    }
}


#[derive(Clone, Copy, PartialEq)]
enum StepKind {
    Flat,
    Straight,
    Cone,
}

pub fn build(params: &LatheParams, custom: Option<(&[LathePoint], bool)>) -> Lathe {
    let (profile, closed) = profile_of(params, custom);
    let support = f64::from(params.support).max(0.0);
    let mut sec = Section::new(&profile, closed, f64::from(params.bore).max(0.0));
    let eps = sec.eps;

    let mut bands: Vec<Band> = Vec::new();
    let r_max = |sec: &Section, lo: f64, hi: f64| {
        let inside = (0..sec.pts.len()).filter(|&i| sec.s[i] >= lo - eps && sec.s[i] <= hi + eps).map(|i| sec.pts[i].r);
        inside.fold(sec.r_at(lo).max(sec.r_at(hi)), f64::max).max(eps)
    };
    for c in &params.cuts {
        if c.kind == CUT_NONE || c.count < 1 || c.depth <= 0.0 {
            continue;
        }
        if let Some((lo, hi, from_lo)) = sec.band(c.from, c.to) {
            let f = c.count.clamp(1, if c.kind == CUT_FLATS { 8 } else { 360 }) as usize;
            let r_ref = r_max(&sec, lo, hi);
            let feature = Feature::Cut { kind: c.kind, f, depth: f64::from(c.depth), width: f64::from(c.width), angle: f64::from(c.angle).to_radians(), r_ref };
            bands.push(Band { lo, hi, from_lo, feature });
        }
    }
    if params.grip != GRIP_NONE || params.grip_from != params.grip_to {
        if let Some((lo, hi, from_lo)) = sec.band(params.grip_from, params.grip_to) {
            let m = f64::from(params.grip_margin).max(0.0).min((hi - lo) * 0.4);
            bands.push(Band { lo: lo + m, hi: hi - m, from_lo, feature: Feature::Grip { kind: params.grip, depth: f64::from(params.grip_depth).max(0.0) } });
        }
    }
    if params.ticks > 0 && params.tick_depth > 0.0 {
        if let Some((lo, hi, from_lo)) = sec.band(params.tick_from, params.tick_to) {
            let feature = Feature::Ticks {
                count: params.ticks.clamp(1, 720) as usize,
                short: f64::from(params.tick_length).max(0.0),
                long: f64::from(params.tick_long).max(0.0),
                every: params.tick_every.max(0) as usize,
                depth: f64::from(params.tick_depth),
                width: f64::from(params.tick_width).max(eps * 10.0),
            };
            bands.push(Band { lo, hi, from_lo: from_lo != (params.tick_from_end != 0), feature });
        }
    }
    if params.pointer != POINTER_NONE && params.pointer_depth > 0.0 {
        if let Some((lo, hi, from_lo)) = sec.band(params.pointer_from, params.pointer_to) {
            let feature = Feature::Pointer {
                kind: params.pointer,
                length: f64::from(params.pointer_length),
                width: f64::from(params.pointer_width).max(eps * 10.0),
                depth: f64::from(params.pointer_depth),
                angle: f64::from(params.pointer_angle).to_radians(),
                centre: (lo + hi) / 2.0,
            };
            bands.push(Band { lo, hi, from_lo, feature });
        }
    }

    // Columns: a multiple of 4 and of every pitch count, with room in each pitch.
    let mut step = 4usize;
    let mut need = (params.sides.max(4) as usize).min(MAX_SIDES);
    for b in &bands {
        let (f, c) = band_needs(&b.feature, support > 0.0);
        let l = step / gcd(step, f) * f;
        if l <= MAX_SIDES {
            step = l;
        }
        need = need.max(f * c);
    }
    let n = (need.div_ceil(step) * step).min(MAX_SIDES / step * step).max(4);

    let mut at = Vec::new();
    for b in &bands {
        at.extend([b.lo, b.hi]);
        let near = |d: f64| if b.from_lo { b.lo + d } else { b.hi - d };
        match b.feature {
            Feature::Grip { .. } => {
                let mid = r_max(&sec, b.lo, b.hi);
                let rows = ((b.hi - b.lo) / (TAU * mid / n as f64)).round().max(2.0) as usize;
                at.extend((1..rows).map(|j| b.lo + (b.hi - b.lo) * j as f64 / rows as f64));
            }
            Feature::Ticks { short, long, width, .. } => {
                for reach in [short, long] {
                    let gap = support.max(0.25 * width).min(0.3 * reach.max(eps));
                    if reach > 0.0 && reach + gap < b.hi - b.lo {
                        at.extend([near(reach), near(reach + gap)]);
                    }
                }
            }
            Feature::Pointer { kind, length, width, centre, .. } => {
                if kind == POINTER_DOT {
                    at.extend([-0.5, -0.25, 0.0, 0.25, 0.5].map(|k| centre + k * width));
                } else if length > 0.0 {
                    let gap = support.max(0.25 * width).min(0.3 * length);
                    if length + gap < b.hi - b.lo {
                        at.extend([near(length), near(length + gap)]);
                    }
                }
            }
            Feature::Cut { .. } => {}
        }
    }
    sec.insert(at, false);
    if support > 0.0 {
        let mut at = Vec::new();
        for i in 0..sec.pts.len() {
            let s = sec.s[i];
            let edge = bands.iter().any(|b| matches!(b.feature, Feature::Cut { .. }) && ((s - b.lo).abs() < eps || (s - b.hi).abs() < eps));
            if sec.pts[i].crease || edge {
                let (before, after) = sec.neighbours(i);
                if before > 0.0 {
                    at.push(sec.wrap(s - support.min(0.4 * before)));
                }
                if after > 0.0 {
                    at.push(sec.wrap(s + support.min(0.4 * after)));
                }
            }
        }
        sec.insert(at, false);
    }
    // The square ring of each end disc, two faces in from the rim: the grid inside it then has faces like the rim's.
    let square_at = (1.0 - 2.0 * TAU / n as f64).max(0.5);
    let mut at = Vec::new();
    if sec.cap_start && sec.pts.len() > 1 {
        at.push(sec.s[1] * square_at);
    }
    if sec.cap_end && sec.pts.len() > 1 {
        let m = sec.pts.len();
        at.push(sec.s[m - 1] + (sec.s[m - 2] - sec.s[m - 1]) * square_at);
    }
    sec.insert(at, true);

    let m = sec.pts.len();
    let rings: Vec<usize> = (0..m).filter(|&i| !sec.is_axis(i)).collect();
    let nr = rings.len();
    if nr == 0 || (nr < 2 && !sec.cap_start && !sec.cap_end) {
        return Lathe::default();
    }

    // Layout per ring: the band it lies in (later bands win), plain rings copy the nearest band ring's angles.
    let mut lay: Vec<Option<RingLayout>> = vec![None; nr];
    let mut grip_row: Vec<Option<(usize, i32)>> = vec![None; nr];
    let mut in_grip = vec![false; nr];
    // Bore rims stay round: a band reaching them would push the bore in.
    let on_bore = |i: usize| sec.pts[i].bore || sec.pts[(i + m - 1) % m].bore;
    // A cut ending on a crease also takes the support ring past it: left round, a ring on a hex nut's shoulder
    // would stand out past the flats.
    let past_crease_end = |i: usize, b: &Band| {
        support > 0.0
            && matches!(b.feature, Feature::Cut { .. })
            && [i.wrapping_sub(1), i + 1].into_iter().any(|j| {
                j < m && sec.pts[j].crease && (sec.s[j] - sec.s[i]).abs() <= support + eps && ((sec.s[j] - b.lo).abs() < eps || (sec.s[j] - b.hi).abs() < eps)
            })
    };
    for b in &bands {
        let mut row = 0;
        for (ri, &i) in rings.iter().enumerate() {
            if sec.pts[i].square || on_bore(i) || !(b.holds(sec.s[i], eps) || past_crease_end(i, b)) {
                continue;
            }
            lay[ri] = Some(band_layout(b, n, sec.pts[i].r, sec.s[i], row, support));
            if let Feature::Grip { kind, .. } = b.feature {
                in_grip[ri] = true;
                grip_row[ri] = (kind != GRIP_NONE).then_some((row, kind));
            } else {
                in_grip[ri] = false;
                grip_row[ri] = None;
            }
            row += 1;
        }
    }
    // A cut ring on a flat face stays round when it would dip inside the round ring beside it (a bore rim's support
    // ring); dropping one can expose the next.
    loop {
        let mut dropped = false;
        for ri in 0..nr {
            let Some(l) = lay[ri].as_ref().filter(|l| l.mode == Mode::Radial) else { continue };
            let p = &sec.pts[rings[ri]];
            let low = p.r - l.depth.iter().fold(0.0, |a: f64, &d| a.max(d));
            let crosses = [ri.wrapping_sub(1), ri + 1].into_iter().any(|rj| {
                rj < nr && lay[rj].is_none() && {
                    let q = &sec.pts[rings[rj]];
                    (q.h - p.h).abs() < eps && q.r < p.r && low <= q.r + eps
                }
            });
            if crosses {
                lay[ri] = None;
                dropped = true;
            }
        }
        if !dropped {
            break;
        }
    }
    let banded: Vec<usize> = (0..nr).filter(|&ri| lay[ri].is_some()).collect();
    let lay: Vec<RingLayout> = (0..nr)
        .map(|ri| {
            lay[ri].clone().unwrap_or_else(|| match banded.iter().min_by_key(|&&b| b.abs_diff(ri)) {
                Some(&b) => RingLayout { depth: vec![0.0; n], cut: vec![false; n], mark: vec![false; n], ..lay[b].clone().unwrap() },
                None => RingLayout::uniform(n),
            })
        })
        .collect();

    let normal = |i: usize| -> P2 {
        let a = if i > 0 { sec.pts[i - 1] } else if sec.closed { sec.pts[m - 1] } else { sec.pts[i] };
        let b = if i + 1 < m { sec.pts[i + 1] } else if sec.closed { sec.pts[0] } else { sec.pts[i] };
        let t = unit([b.r - a.r, b.h - a.h]);
        [t[1], -t[0]]
    };
    let mut points: Vec<[f64; 3]> = vec![[0.0; 3]; nr * n];
    for (ri, &i) in rings.iter().enumerate() {
        let p = sec.pts[i];
        let l = &lay[ri];
        let nn = normal(i);
        for k in 0..n {
            let d = l.depth[k];
            let (r, h) = if l.mode == Mode::Radial { (p.r - d, p.h) } else { (p.r - d * nn[0], p.h - d * nn[1]) };
            let r = r.max(eps);
            points[ri * n + k] = [r * l.angle[k].cos(), r * l.angle[k].sin(), h];
        }
    }
    // Square rings: corners on columns 0, n/4, n/2, 3n/4 of the ring beside them, well inside it. A large one bulges
    // half way out to round, so its sides keep their distance to the ring beside it.
    for ri in [0, nr - 1] {
        let p = sec.pts[rings[ri]];
        if !p.square || nr < 2 {
            continue;
        }
        let beside = if ri == 0 { 1 } else { ri - 1 };
        let inner = points[beside * n..(beside + 1) * n].iter().map(|v| v[0].hypot(v[1])).fold(f64::MAX, f64::min);
        let rs = p.r.min(square_at * inner);
        let bulge = (square_at - 0.5).min(0.1) * 5.0;
        let q = n / 4;
        let ang = &lay[beside].angle;
        for k in 0..n {
            let (c, t) = (k / q, (k % q) as f64 / q as f64);
            let (a0, a1) = (ang[(c % 4) * q], ang[((c + 1) % 4) * q]);
            let (x, y) = (a0.cos() + (a1.cos() - a0.cos()) * t, a0.sin() + (a1.sin() - a0.sin()) * t);
            let out = 1.0 + (1.0 / x.hypot(y) - 1.0) * bulge;
            points[ri * n + k] = [rs * x * out, rs * y * out, p.h];
        }
    }

    let steps: Vec<(usize, usize)> = (0..if sec.closed { nr } else { nr - 1 }).map(|a| (a, (a + 1) % nr)).collect();
    let hr = |ri: usize| (sec.pts[rings[ri]].h, sec.pts[rings[ri]].r);
    let kind_of = |&(a, b): &(usize, usize)| {
        let ((ha, ra), (hb, rb)) = (hr(a), hr(b));
        let (dh, dr) = (hb - ha, rb - ra);
        let l = dh.hypot(dr);
        if dh.abs() <= 1e-6 * l.max(eps) {
            StepKind::Flat
        } else if dr.abs() <= dh.abs() && dr.abs() <= STRAIGHT * ra.max(rb) {
            StepKind::Straight
        } else {
            StepKind::Cone
        }
    };
    let kinds: Vec<StepKind> = steps.iter().map(kind_of).collect();

    let mut run = vec![0usize; steps.len()];
    for si in 1..steps.len() {
        run[si] = run[si - 1] + usize::from(sec.pts[rings[steps[si].0]].crease);
    }
    let mut bit: Vec<u32> = run.iter().map(|&r| 1 << (r % 3)).collect();
    if sec.closed && steps.len() > 1 {
        let last = steps.len() - 1;
        if !sec.pts[rings[0]].crease {
            bit.iter_mut().zip(&run).filter(|(_, r)| **r == run[last]).for_each(|(b, _)| *b = 1);
            if run[last] > 0 && run[last] - 1 > 0 && (run[last] - 1) % 3 == 0 {
                bit.iter_mut().zip(&run).filter(|(_, r)| **r == run[last] - 1).for_each(|(b, _)| *b = 8);
            }
        } else if run[last] % 3 == 0 {
            bit.iter_mut().zip(&run).filter(|(_, r)| **r == run[last]).for_each(|(b, _)| *b = 8);
        }
    }

    let mut cap = vec![false; steps.len()];
    let mut walk = |range: Box<dyn Iterator<Item = usize>>| {
        for si in range {
            if kinds[si] != StepKind::Flat || sec.pts[rings[steps[si].0]].bore {
                break;
            }
            cap[si] = true;
        }
    };
    if sec.cap_start {
        walk(Box::new(0..steps.len()));
    }
    if sec.cap_end {
        walk(Box::new((0..steps.len()).rev()));
    }
    let bore_steps: Vec<usize> = (0..steps.len()).filter(|&si| sec.pts[rings[steps[si].0]].bore).collect();
    if let (Some(&first), Some(&last)) = (bore_steps.first(), bore_steps.last()) {
        let k = steps.len();
        walk(Box::new((1..k).map(move |j| (last + j) % k)));
        walk(Box::new((1..k).map(move |j| (first + k - j) % k)));
    }

    let mut out = Lathe::default();
    let mut rot = Vec::new();
    let id = |ri: usize, k: usize| (ri * n + k % n) as u32;
    for (si, &(a, b)) in steps.iter().enumerate() {
        let bore = sec.pts[rings[a]].bore;
        let grip_both = in_grip[a] && in_grip[b];
        let knurl = grip_row[a].zip(grip_row[b]).filter(|_| grip_both);
        for k in 0..n {
            let mut q = [id(a, k), id(a, k + 1), id(b, k + 1), id(b, k)];
            // Knurl quads split along their valley; others along a diagonal that keeps both halves facing out
            // (a quad reaching into a slot's notch is not convex).
            let turn = match knurl {
                Some(((row, GRIP_KNURL), _)) => usize::from((row + k) % 2 == 0),
                _ => usize::from(!splits_cleanly(q.map(|v| points[v as usize]))),
            };
            q.rotate_left(turn);
            let corners = [(a, k % n), (a, (k + 1) % n), (b, (k + 1) % n), (b, k % n)];
            let marked = corners.iter().any(|&(r, c)| lay[r].mark[c]);
            let cut = corners.iter().all(|&(r, c)| lay[r].cut[c]);
            let mat = if marked {
                MAT_MARKINGS
            } else if grip_both {
                MAT_GRIP
            } else if bore {
                MAT_BORE
            } else if cap[si] {
                MAT_CAP
            } else {
                MAT_BODY
            };
            let sm = if marked || knurl.is_some() { 0 } else if cut { 16 } else { bit[si] };
            out.quads.push(q);
            out.mats.push(mat);
            out.smooth.push(sm);
            rot.push(turn);
        }
    }

    // End discs: a Coons grid over the square ring, rising to the axis point like the profile's last step.
    let mut discs = Vec::new();
    for (ri, axis, near_step) in [(0usize, 0usize, 0usize), (nr - 1, m - 1, steps.len().saturating_sub(1))] {
        if !(if ri == 0 { sec.cap_start } else { sec.cap_end }) {
            continue;
        }
        let q = n / 4;
        let idx: Vec<u32> = (0..n).map(|k| id(ri, k)).collect();
        let ring: Vec<[f64; 3]> = idx.iter().map(|&v| points[v as usize]).collect();
        let pos = |k: usize| ring[k];
        let (h_ring, h_axis) = (sec.pts[rings[ri]].h, sec.pts[axis].h);
        let mut grid = vec![0u32; (q + 1) * (q + 1)];
        let at = |s: usize, t: usize| s * (q + 1) + t;
        let first_quad = out.quads.len();
        for s in 0..=q {
            for t in 0..=q {
                let boundary = if t == 0 {
                    Some(idx[s])
                } else if s == q {
                    Some(idx[q + t])
                } else if t == q {
                    Some(idx[3 * q - s])
                } else if s == 0 {
                    Some(idx[(4 * q - t) % n])
                } else {
                    None
                };
                grid[at(s, t)] = boundary.unwrap_or_else(|| {
                    let (u, v) = (s as f64 / q as f64, t as f64 / q as f64);
                    let (c0, c1, c2, c3) = (pos(s), pos(q + t), pos(3 * q - s), pos((4 * q - t) % n));
                    let (p0, pq, p2q, p3q) = (pos(0), pos(q), pos(2 * q), pos(3 * q));
                    let mut p = [0.0; 3];
                    for j in 0..2 {
                        p[j] = (1.0 - v) * c0[j] + v * c2[j] + (1.0 - u) * c3[j] + u * c1[j]
                            - ((1.0 - u) * (1.0 - v) * p0[j] + u * (1.0 - v) * pq[j] + (1.0 - u) * v * p3q[j] + u * v * p2q[j]);
                    }
                    let inside = 1.0 - (2.0 * u - 1.0).abs().max((2.0 * v - 1.0).abs());
                    p[2] = h_ring + (h_axis - h_ring) * inside;
                    points.push(p);
                    (points.len() - 1) as u32
                });
            }
        }
        for s in 0..q {
            for t in 0..q {
                let mut quad = [grid[at(s, t)], grid[at(s + 1, t)], grid[at(s + 1, t + 1)], grid[at(s, t + 1)]];
                if ri == 0 {
                    quad.reverse();
                }
                out.quads.push(quad);
                out.mats.push(MAT_CAP);
                out.smooth.push(if steps.is_empty() { 1 } else { bit[near_step] });
                rot.push(0);
            }
        }
        discs.push((first_quad, out.quads.len(), near_step));
    }

    out.points = points.iter().map(|p| p.map(|x| x as f32)).collect();
    uv_layout(&mut out, &points, &sec, &rings, &lay, &steps, &kinds, &rot, &discs, n);
    out
}

/// Whether both triangles of the split along corners 0-2 face the same way as the quad.
fn splits_cleanly(p: [[f64; 3]; 4]) -> bool {
    let cross = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| {
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut n = [0.0; 3];
    for i in 0..4 {
        let (a, b) = (p[i], p[(i + 1) % 4]);
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    dot(cross(p[0], p[1], p[2]), n) > 0.0 && dot(cross(p[0], p[2], p[3]), n) > 0.0
}


#[allow(clippy::too_many_arguments)]
fn uv_layout(
    out: &mut Lathe,
    points: &[[f64; 3]],
    sec: &Section,
    rings: &[usize],
    lay: &[RingLayout],
    steps: &[(usize, usize)],
    kinds: &[StepKind],
    rot: &[usize],
    discs: &[(usize, usize, usize)],
    n: usize,
) {
    let hr = |ri: usize| (sec.pts[rings[ri]].h, sec.pts[rings[ri]].r);
    let dir = |si: usize| {
        let ((ha, ra), (hb, rb)) = (hr(steps[si].0), hr(steps[si].1));
        unit([rb - ra, hb - ha])
    };
    let mut chart_of = vec![0usize; steps.len()];
    let mut charts: Vec<Vec<usize>> = Vec::new();
    for si in 0..steps.len() {
        let joins = si > 0
            && kinds[si] == kinds[si - 1]
            && (kinds[si] != StepKind::Cone || {
                let (a, b) = (dir(si - 1), dir(si));
                (a[0] * b[1] - a[1] * b[0]).abs() < 1e-6
            });
        if !joins {
            charts.push(Vec::new());
        }
        chart_of[si] = charts.len() - 1;
        charts.last_mut().unwrap().push(si);
    }
    let disc_chart: Vec<usize> = discs
        .iter()
        .map(|&(_, _, near)| {
            if !steps.is_empty() && kinds[near] == StepKind::Flat {
                chart_of[near]
            } else {
                charts.push(Vec::new());
                charts.len() - 1
            }
        })
        .collect();

    let mut uv: Vec<P2> = Vec::new();
    let mut uv_chart: Vec<usize> = Vec::new();
    let mut keys: HashMap<(usize, u32, bool), u32> = HashMap::new();
    let mut quad_chart = vec![0usize; out.quads.len()];
    let mut add = |chart: usize, point: u32, wrap: bool, value: P2, uv: &mut Vec<P2>, uv_chart: &mut Vec<usize>| -> u32 {
        *keys.entry((chart, point, wrap)).or_insert_with(|| {
            uv.push(value);
            uv_chart.push(chart);
            (uv.len() - 1) as u32
        })
    };
    out.uv_quads = vec![[0; 4]; out.quads.len()];
    for (c, chart) in charts.iter().enumerate() {
        let Some(&first) = chart.first() else { continue };
        let kind = kinds[first];
        // v per ring along the chart, the run's mean radius, the cone's slope.
        let mut v = HashMap::new();
        v.insert(steps[first].0, 0.0);
        let (mut total, mut weighted) = (0.0, 0.0);
        for &si in chart {
            let ((ha, ra), (hb, rb)) = (hr(steps[si].0), hr(steps[si].1));
            let l = (hb - ha).hypot(rb - ra);
            v.insert(steps[si].1, v[&steps[si].0] + l);
            total += l;
            weighted += l * (ra + rb) / 2.0;
        }
        let r_mean = if total > 0.0 { weighted / total } else { hr(steps[first].0).1 };
        let (r0, r1) = (hr(steps[first].0).1, hr(steps[*chart.last().unwrap()].1).1);
        let kappa = if total > 0.0 { ((r1 - r0).abs() / total).clamp(1e-9, 1.0) } else { 1.0 };
        for &si in chart {
            let (a, b) = steps[si];
            for k in 0..n {
                let qi = si * n + k;
                quad_chart[qi] = c;
                let corners = [(a, k, false), (a, (k + 1) % n, k + 1 == n), (b, (k + 1) % n, k + 1 == n), (b, k, false)];
                let mut ids = [0u32; 4];
                for (j, &(ri, col, wrap)) in corners.iter().enumerate() {
                    let point = (ri * n + col) as u32;
                    let t = if wrap { TAU } else { lay[ri].angle[col] - lay[ri].angle[0] };
                    let value = match kind {
                        // Marks and grip push points in along the surface, which can fold the plane's projection.
                        StepKind::Flat if lay[ri].mode == Mode::Normal && !sec.pts[rings[ri]].square => {
                            let (r, a) = (hr(ri).1, lay[ri].angle[col]);
                            [r * a.cos(), r * a.sin()]
                        }
                        StepKind::Flat => {
                            let p = points[point as usize];
                            [p[0], p[1]]
                        }
                        StepKind::Straight => [t * r_mean, v[&ri]],
                        StepKind::Cone => {
                            let rho = hr(ri).1 / kappa;
                            [rho * (t * kappa).cos(), rho * (t * kappa).sin()]
                        }
                    };
                    ids[j] = add(c, point, wrap && kind != StepKind::Flat, value, &mut uv, &mut uv_chart);
                }
                ids.rotate_left(rot[qi]);
                out.uv_quads[qi] = ids;
            }
        }
    }
    for (d, &(q0, q1, _)) in discs.iter().enumerate() {
        let c = disc_chart[d];
        for qi in q0..q1 {
            quad_chart[qi] = c;
            let q = out.quads[qi];
            out.uv_quads[qi] = q.map(|p| add(c, p, false, [points[p as usize][0], points[p as usize][1]], &mut uv, &mut uv_chart));
        }
    }

    // Each chart faces up (counter-clockwise), then all share one scale and are shelf-packed.
    let nc = charts.len();
    let mut area = vec![0.0; nc];
    for (qi, q) in out.uv_quads.iter().enumerate() {
        let p = q.map(|i| uv[i as usize]);
        area[quad_chart[qi]] += (0..4).map(|j| p[j][0] * p[(j + 1) % 4][1] - p[(j + 1) % 4][0] * p[j][1]).sum::<f64>();
    }
    for (i, p) in uv.iter_mut().enumerate() {
        if area[uv_chart[i]] < 0.0 {
            p[0] = -p[0];
        }
    }
    let mut lo = vec![[f64::MAX; 2]; nc];
    let mut hi = vec![[f64::MIN; 2]; nc];
    for (i, p) in uv.iter().enumerate() {
        let c = uv_chart[i];
        for j in 0..2 {
            lo[c][j] = lo[c][j].min(p[j]);
            hi[c][j] = hi[c][j].max(p[j]);
        }
    }
    let size: Vec<P2> = (0..nc).map(|c| if lo[c][0] <= hi[c][0] { [hi[c][0] - lo[c][0], hi[c][1] - lo[c][1]] } else { [0.0, 0.0] }).collect();
    let r_max = rings.iter().map(|&i| sec.pts[i].r).fold(0.0, f64::max).max(sec.eps);
    let mut scale = 0.5 / (TAU * r_max);
    let place = loop {
        if let Some(place) = pack(&size, scale) {
            break place;
        }
        scale *= 0.97;
    };
    out.uvs = uv
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let c = uv_chart[i];
            [(place[c][0] + (p[0] - lo[c][0]) * scale) as f32, (place[c][1] + (p[1] - lo[c][1]) * scale) as f32]
        })
        .collect();
}

/// Shelf packing of chart boxes at `scale` into 0..1 (tallest first), or None when they do not fit.
fn pack(size: &[P2], scale: f64) -> Option<Vec<P2>> {
    let mut order: Vec<usize> = (0..size.len()).collect();
    order.sort_by(|&a, &b| size[b][1].total_cmp(&size[a][1]));
    let mut place = vec![[0.0; 2]; size.len()];
    let (mut x, mut y, mut shelf) = (UV_PAD, UV_PAD, 0.0f64);
    for c in order {
        let (w, h) = (size[c][0] * scale, size[c][1] * scale);
        if w + 2.0 * UV_PAD > 1.0 {
            return None;
        }
        if x + w + UV_PAD > 1.0 {
            y += shelf + UV_PAD;
            x = UV_PAD;
            shelf = 0.0;
        }
        place[c] = [x, y];
        x += w + UV_PAD;
        shelf = shelf.max(h);
    }
    (y + shelf + UV_PAD <= 1.0).then_some(place)
}


/// # Safety
/// `params` points at a valid `McLatheParams`; `profile` is null or holds `count` points. Free with `mc_lathe_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_lathe_build(params: *const LatheParams, profile: *const LathePoint, count: i32, closed: i32) -> *mut Lathe {
    if params.is_null() {
        crate::set_error("mc_lathe_build: null params");
        return std::ptr::null_mut();
    }
    let custom = (!profile.is_null() && count >= 2).then(|| (unsafe { std::slice::from_raw_parts(profile, count as usize) }, closed != 0));
    Box::into_raw(Box::new(build(unsafe { &*params }, custom)))
}

/// # Safety
/// `lathe` comes from `mc_lathe_build`; the pointers stay valid until `mc_lathe_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_lathe_result(
    lathe: *const Lathe,
    point_count: *mut i32,
    points: *mut *const f32,
    quad_count: *mut i32,
    quads: *mut *const u32,
    mats: *mut *const u8,
    smooth: *mut *const u32,
) {
    let lathe = unsafe { &*lathe };
    unsafe {
        *point_count = lathe.points.len() as i32;
        *points = lathe.points.as_ptr().cast();
        *quad_count = lathe.quads.len() as i32;
        *quads = lathe.quads.as_ptr().cast();
        *mats = lathe.mats.as_ptr();
        *smooth = lathe.smooth.as_ptr();
    }
}

/// # Safety
/// `lathe` comes from `mc_lathe_build`; the pointers stay valid until `mc_lathe_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_lathe_uvs(lathe: *const Lathe, uv_count: *mut i32, uvs: *mut *const f32, uv_quads: *mut *const u32) {
    let lathe = unsafe { &*lathe };
    unsafe {
        *uv_count = lathe.uvs.len() as i32;
        *uvs = lathe.uvs.as_ptr().cast();
        *uv_quads = lathe.uv_quads.as_ptr().cast();
    }
}

/// # Safety
/// `lathe` comes from `mc_lathe_build` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_lathe_free(lathe: *mut Lathe) {
    if !lathe.is_null() {
        drop(unsafe { Box::from_raw(lathe) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn mc_lathe_preset_count() -> i32 {
    presets().len() as i32
}

/// The type's name (static UTF-8), or null past the end.
#[unsafe(no_mangle)]
pub extern "C" fn mc_lathe_preset_name(index: i32) -> *const c_char {
    static NAMES: OnceLock<Vec<CString>> = OnceLock::new();
    let names = NAMES.get_or_init(|| presets().iter().map(|p| CString::new(p.name).unwrap()).collect());
    usize::try_from(index).ok().and_then(|i| names.get(i)).map_or(std::ptr::null(), |s| s.as_ptr())
}

/// # Safety
/// `params` points at a writable `McLatheParams`. Fills it with the type's defaults (`preset` = index); 0 when the
/// index is out of range.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_lathe_preset_params(index: i32, params: *mut LatheParams) -> i32 {
    let Some(preset) = usize::try_from(index).ok().and_then(|i| presets().get(i)) else { return 0 };
    if params.is_null() {
        return 0;
    }
    unsafe { *params = LatheParams { preset: index, ..preset.params } };
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset_params(i: usize) -> LatheParams {
        LatheParams { preset: i as i32, ..presets()[i].params }
    }

    /// Every directed edge once, each with its twin when closed; every quad has area. Returns open edges.
    fn check(mesh: &Lathe, name: &str) -> usize {
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for (qi, q) in mesh.quads.iter().enumerate() {
            for k in 0..4 {
                assert_ne!(q[k], q[(k + 1) % 4], "{name}: quad {qi} repeats a corner: {q:?}");
                *edges.entry((q[k], q[(k + 1) % 4])).or_default() += 1;
            }
            let p = q.map(|v| mesh.points[v as usize].map(f64::from));
            let e1 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let e2 = [p[3][0] - p[1][0], p[3][1] - p[1][1], p[3][2] - p[1][2]];
            let c = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
            assert!((c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() > 1e-12, "{name}: quad {qi} has no area: {p:?}");
        }
        for (&(a, b), &count) in &edges {
            assert_eq!(count, 1, "{name}: edge {a}-{b} used {count} times the same way");
        }
        edges.keys().filter(|&&(a, b)| !edges.contains_key(&(b, a))).count()
    }

    fn volume(mesh: &Lathe) -> f64 {
        let mut v = 0.0;
        for q in &mesh.quads {
            let p = q.map(|i| mesh.points[i as usize].map(f64::from));
            for (a, b, c) in [(p[0], p[1], p[2]), (p[0], p[2], p[3])] {
                v += (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0;
            }
        }
        v
    }

    fn tri_area2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
        (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
    }

    /// Pixel centres covered by two uv triangles (strictly inside both) on a res x res grid.
    fn uv_overlaps(mesh: &Lathe, res: usize) -> usize {
        let mut hit = vec![0u8; res * res];
        let mut twice = 0;
        for q in &mesh.uv_quads {
            let p = q.map(|i| mesh.uvs[i as usize].map(f64::from));
            for t in [[p[0], p[1], p[2]], [p[0], p[2], p[3]]] {
                let area = tri_area2(t[0], t[1], t[2]);
                if area.abs() < 1e-14 {
                    continue;
                }
                let (x0, x1) = (t.iter().map(|v| v[0]).fold(1.0, f64::min), t.iter().map(|v| v[0]).fold(0.0, f64::max));
                let (y0, y1) = (t.iter().map(|v| v[1]).fold(1.0, f64::min), t.iter().map(|v| v[1]).fold(0.0, f64::max));
                for y in ((y0 * res as f64) as usize)..=((y1 * res as f64) as usize).min(res - 1) {
                    for x in ((x0 * res as f64) as usize)..=((x1 * res as f64) as usize).min(res - 1) {
                        let c = [(x as f64 + 0.5) / res as f64, (y as f64 + 0.5) / res as f64];
                        let w = [tri_area2(t[1], t[2], c), tri_area2(t[2], t[0], c), tri_area2(t[0], t[1], c)].map(|w| w / area);
                        if w.iter().all(|&w| w > 1e-9) {
                            hit[y * res + x] += 1;
                            if hit[y * res + x] == 2 {
                                twice += 1;
                            }
                        }
                    }
                }
            }
        }
        twice
    }

    fn assert_good(mesh: &Lathe, name: &str, open_ok: bool) {
        assert!(!mesh.quads.is_empty(), "{name}: empty");
        assert_eq!(mesh.mats.len(), mesh.quads.len());
        assert_eq!(mesh.smooth.len(), mesh.quads.len());
        assert_eq!(mesh.uv_quads.len(), mesh.quads.len());
        let open = check(mesh, name);
        if !open_ok {
            assert_eq!(open, 0, "{name}: {open} open edges");
            assert!(volume(mesh) > 0.0, "{name}: inside out ({})", volume(mesh));
        }
        for uv in &mesh.uvs {
            assert!(uv.iter().all(|&x| (0.0..=1.0).contains(&x)), "{name}: uv {uv:?} outside 0..1");
        }
        assert_eq!(uv_overlaps(mesh, 512), 0, "{name}: uv charts overlap");
        for (qi, u) in mesh.uv_quads.iter().enumerate() {
            let t = u.map(|i| mesh.uvs[i as usize].map(f64::from));
            let a = tri_area2(t[0], t[1], t[2]) + tri_area2(t[0], t[2], t[3]);
            assert!(a > -1e-12, "{name}: uv quad {qi} is mirrored ({a})");
        }
    }

    #[test]
    fn every_preset_is_closed_quads_with_packed_uvs() {
        for (i, preset) in presets().iter().enumerate() {
            let p = preset_params(i);
            let mesh = build(&p, None);
            assert_good(&mesh, preset.name, false);
            assert!(mesh.mats.iter().all(|&m| (MAT_BODY..=MAT_BORE).contains(&m)));
            let high = build(&LatheParams { support: 0.01, ..p }, None);
            assert_good(&high, &format!("{} high poly", preset.name), false);
            assert!(high.quads.len() > mesh.quads.len(), "{}: support adds loops", preset.name);
        }
    }

    #[test]
    fn custom_profiles_turn_either_way_round() {
        let knob = vec![pt(0.0, 0.0), ch(0.0, 1.0, 0.1), rd(1.0, 1.0, 0.2, 3), pt(1.0, 0.0)];
        let p = LatheParams { sides: 16, ..LatheParams::default() };
        let a = build(&p, Some((&knob, false)));
        let reversed: Vec<_> = knob.iter().rev().copied().collect();
        let b = build(&p, Some((&reversed, false)));
        assert_good(&a, "custom", false);
        assert_good(&b, "custom reversed", false);
        assert!((volume(&a) - volume(&b)).abs() < 1e-6);
        let wall = vec![pt(0.0, 1.0), pt(1.0, 1.0), pt(1.0, 0.8), pt(0.0, 0.8)];
        assert_good(&build(&p, Some((&wall, true))), "wall", false);
        let sleeve = vec![pt(0.0, 1.0), pt(1.0, 1.2)];
        let open = build(&p, Some((&sleeve, false)));
        assert_eq!(check(&open, "sleeve"), 32);
        assert_good(&build(&LatheParams { bore: 0.5, ..p }, Some((&sleeve, false))), "bored sleeve", false);
    }

    #[test]
    fn support_rings_sit_beside_creases() {
        let p = LatheParams { sides: 8, support: 0.05, ..LatheParams::default() };
        let block = vec![pt(0.0, 0.0), pt(0.0, 1.0), pt(2.0, 1.0), pt(2.0, 0.0)];
        let mesh = build(&p, Some((&block, false)));
        let zs: Vec<f64> = {
            let mut z: Vec<f64> = mesh.points.iter().filter(|v| (f64::from(v[0]).hypot(f64::from(v[1])) - 1.0).abs() < 1e-5).map(|v| f64::from(v[2])).collect();
            z.sort_by(f64::total_cmp);
            z.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            z
        };
        assert_eq!(zs.len(), 4, "side rings {zs:?}");
        assert!((zs[1] - 0.05).abs() < 1e-5 && (zs[2] - 1.95).abs() < 1e-5);
        assert!(mesh.points.iter().any(|v| (v[2] - 2.0).abs() < 1e-6 && (f64::from(v[0]).hypot(f64::from(v[1])) - 0.95).abs() < 1e-5));
    }
}
