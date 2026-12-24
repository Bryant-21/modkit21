//! Modkit Rail: an accessory rail (Picatinny, Weaver, dovetails) whose length is a whole number of slot modules
//! between two flat ends, built from quads only, with uvs laid out so every module, both ends and the two mirrored
//! halves use the same texels.
//!
//! The rail runs along +Y from the pivot with its top up +Z; the cross-section is a style's right half and its
//! mirror. A module is half a tooth, a slot and half a tooth, so both ends meet a tooth. Caps and slot walls are
//! ladders of quads between the left and right profile points at the same height, which is why a style's side must
//! climb at every point.
//!
//! The uvs are an exact unfold (uv distance = 3D distance x uv scale). Copies land on the same texels: the left half
//! one tile up (+1 v), which also keeps the halves' vertices apart on export so each gets its own tangent frame; with
//! bake copy every other copy +1 u.

use std::collections::HashMap;
use std::f64::consts::FRAC_PI_2;
use std::ffi::{CStr, c_char};

pub const MAT_TOP: u8 = 1;
pub const MAT_SIDE: u8 = 2;
pub const MAT_SLOT: u8 = 3;
pub const MAT_END: u8 = 4;

/// Max units are FO4 game units here (the NIF exporter writes them as they are): Havok's 69.99125 to the metre.
pub const MM_PER_UNIT: f64 = 14.2875;

const ROUND_SEGMENTS: usize = 4;

pub struct Style {
    pub name: &'static CStr,
    /// Right half of the cross-section in mm, from the bottom corner (z = 0) up to the top corner; z rises at every
    /// point. The bottom and top edges run from these corners to the centre line.
    pub side: &'static [[f64; 2]],
    /// Slot length along the rail and depth down from the top, mm; 0 length = no slots.
    pub slot: [f64; 2],
    /// mm between slot centres; 0 = the object's spacing setting.
    pub pitch: f64,
}

// MIL-STD-1913: 0.835" across, 0.617" across the foot of the 45 degree bearing faces, 0.367" tall.
const PICATINNY: &[[f64; 2]] = &[[7.835, 0.0], [7.835, 4.75], [10.605, 7.52], [10.605, 8.12], [9.405, 9.32]];
// 11 mm is measured across the top, flanks undercut at 60 degrees.
const DOVETAIL_11MM: &[[f64; 2]] = &[[4.345, 0.0], [5.5, 2.0]];
// 3/8" is measured across the bottom, flanks at 45 degrees.
const DOVETAIL_3_8IN: &[[f64; 2]] = &[[4.7625, 0.0], [6.3625, 1.6]];

pub const STYLES: &[Style] = &[
    // Slots 0.206" wide, 0.118" deep, every 0.394".
    Style { name: c"Picatinny (MIL-STD-1913)", side: PICATINNY, slot: [5.23, 3.0], pitch: 10.01 },
    // Weaver: 0.180" slots, spaced as the maker liked.
    Style { name: c"Weaver", side: PICATINNY, slot: [4.57, 3.0], pitch: 0.0 },
    Style { name: c"11 mm dovetail", side: DOVETAIL_11MM, slot: [0.0, 0.0], pitch: 0.0 },
    Style { name: c"11 mm dovetail, stop slots", side: DOVETAIL_11MM, slot: [3.0, 1.0], pitch: 0.0 },
    Style { name: c"3/8\" dovetail", side: DOVETAIL_3_8IN, slot: [0.0, 0.0], pitch: 0.0 },
    Style { name: c"3/8\" dovetail, stop slots", side: DOVETAIL_3_8IN, slot: [3.0, 0.8], pitch: 0.0 },
];

/// Fields are documented in `McRailParams` in `include/max_core.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RailParams {
    pub style: i32,
    pub slot_count: i32,
    pub spacing: f32,
    pub stub: f32,
    pub end_shape: i32,
    pub end_size: f32,
    pub scale: f32,
    pub width_scale: f32,
    pub height_scale: f32,
    pub support: f32,
    pub mirror_uvs: i32,
    pub bake_copy: i32,
    pub uv_offset_u: f32,
    pub uv_offset_v: f32,
    pub uv_scale: f32,
}

impl Default for RailParams {
    fn default() -> Self {
        Self {
            style: 0,
            slot_count: 8,
            spacing: 0.7,
            stub: 0.3,
            end_shape: 1,
            end_size: 0.07,
            scale: 1.0,
            width_scale: 1.0,
            height_scale: 1.0,
            support: 0.0,
            mirror_uvs: 1,
            bake_copy: 1,
            uv_offset_u: 0.0,
            uv_offset_v: 0.0,
            uv_scale: 0.4,
        }
    }
}

/// What a quad belongs to: end 0/1 cap or stub, or module m (its strips, floor and walls).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Cap(u8),
    Stub(u8),
    Module(u32),
}

#[derive(Default)]
pub struct RailMesh {
    pub points: Vec<[f32; 3]>,
    pub quads: Vec<[u32; 4]>,
    pub mats: Vec<u8>,
    pub smooth: Vec<u8>,
    pub uvs: Vec<[f32; 2]>,
    pub uv_quads: Vec<[u32; 4]>,
    pub parts: Vec<Part>,
}

type P2 = [f64; 2];
type P3 = [f64; 3];

struct Dims {
    side: Vec<P2>,
    h: f64,
    pitch: f64,
    slot: f64,
    floor: f64,
    support: f64,
    /// Support distance at the ends (kept inside the first stub tile).
    end_support: f64,
    end: f64,
    round: bool,
    stub: f64,
    slots: usize,
}

fn positive(v: f32, fallback: f64) -> f64 {
    if v.is_finite() && v > 0.0 { f64::from(v) } else { fallback }
}

fn non_negative(v: f32) -> f64 {
    if v.is_finite() { f64::from(v.max(0.0)) } else { 0.0 }
}

fn dims(p: &RailParams) -> Dims {
    let style = &STYLES[p.style.clamp(0, STYLES.len() as i32 - 1) as usize];
    let k = positive(p.scale, 1.0) / MM_PER_UNIT;
    let (kx, kz) = (k * positive(p.width_scale, 1.0), k * positive(p.height_scale, 1.0));
    let side: Vec<P2> = style.side.iter().map(|&[x, z]| [x * kx, z * kz]).collect();
    let h = side[side.len() - 1][1];
    let depth = (style.slot[1] * kz).min(0.9 * h);
    let slot = if style.slot[0] > 0.0 && depth > 0.0 { style.slot[0] * k } else { 0.0 };
    let pitch = if style.pitch > 0.0 { style.pitch * k } else { positive(p.spacing, 10.0 / MM_PER_UNIT) };
    let pitch = pitch.max(slot * 1.1).max(1e-4);
    let support = non_negative(p.support);
    let end_support = support.min(pitch / 3.0);
    let end = if p.end_shape == 0 { 0.0 } else { non_negative(p.end_size).min(0.95 * h).min((0.75 * pitch - end_support).max(0.0)) };
    let slots = p.slot_count.clamp(0, 4096) as usize;
    let mut stub = non_negative(p.stub);
    // The end's pulled-back faces need flat length to cut into, and a rail needs some length.
    if end_support + end > 0.0 {
        stub = stub.max(1.25 * (end_support + end));
    }
    if slots == 0 {
        stub = stub.max(0.5 * pitch);
    }
    Dims { side, h, pitch, slot, floor: if slot > 0.0 { h - depth } else { h }, support, end_support, end, round: p.end_shape == 2, stub, slots }
}

fn lerp2(a: P2, b: P2, t: f64) -> P2 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn dist2(a: P2, b: P2) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn insert_height(chain: &mut Vec<(P2, bool)>, z: f64, crease: bool, eps: f64) {
    if let Some(at) = chain.iter().position(|(q, _)| (q[1] - z).abs() <= eps) {
        chain[at].1 |= crease;
        return;
    }
    if let Some(i) = (0..chain.len() - 1).find(|&i| chain[i].0[1] < z && z < chain[i + 1].0[1]) {
        let (a, b) = (chain[i].0, chain[i + 1].0);
        chain.insert(i + 1, (lerp2(a, b, (z - a[1]) / (b[1] - a[1])), crease));
    }
}

struct Interval {
    y0: f64,
    y1: f64,
    part: Part,
    /// Inside a slot: only the profile below the floor, plus the floor.
    slot: bool,
    /// Island u = dir * (y - origin).
    origin: f64,
    dir: f64,
    dup: bool,
}

/// Vertex ids of one section: profile points (right half, left half; the centre points are shared) and the floor
/// columns, x increasing. `u32::MAX` where the section has none.
struct Ring {
    right: Vec<u32>,
    left: Vec<u32>,
    floor: Vec<u32>,
}

struct Builder {
    points: Vec<P3>,
    quads: Vec<[u32; 4]>,
    mats: Vec<u8>,
    smooth: Vec<u8>,
    parts: Vec<Part>,
    uvs: Vec<[f64; 2]>,
    offset: P2,
    scale: f64,
}

impl Builder {
    fn point(&mut self, p: P3) -> u32 {
        self.points.push(p);
        (self.points.len() - 1) as u32
    }

    /// `uv` = layout positions (scene units); `shift` = whole tiles added after scaling.
    fn quad(&mut self, q: [u32; 4], uv: [P2; 4], mat: u8, smooth: u8, part: Part, shift: P2) {
        self.quads.push(q);
        self.mats.push(mat);
        self.smooth.push(smooth);
        self.parts.push(part);
        for c in uv {
            self.uvs.push([self.offset[0] + c[0] * self.scale + shift[0], self.offset[1] + c[1] * self.scale + shift[1]]);
        }
    }
}

pub fn build(p: &RailParams) -> RailMesh {
    let d = dims(p);
    let mirror = p.mirror_uvs != 0;
    let bake = p.bake_copy != 0;
    let h = d.h;
    let eps = 1e-7 * h;
    let has_slots = d.slot > 0.0;

    // The right side climbing from the bottom corner to the top corner, with points at the slot floor and where the
    // ends bend; creases get support points beside them.
    let mut chain: Vec<(P2, bool)> = d.side.iter().map(|&q| (q, true)).collect();
    if has_slots {
        insert_height(&mut chain, d.floor, true, eps);
    }
    if d.end > 0.0 {
        insert_height(&mut chain, h - d.end, !d.round, eps);
        if d.round {
            for k in 1..ROUND_SEGMENTS {
                let a = FRAC_PI_2 * k as f64 / ROUND_SEGMENTS as f64;
                insert_height(&mut chain, h - d.end + d.end * a.sin(), false, eps);
            }
        }
    }
    let mut side = Vec::new();
    for i in 0..chain.len() {
        let (a, crease_a) = chain[i];
        side.push(a);
        if let Some(&(b, crease_b)) = chain.get(i + 1)
            && d.support > 0.0
        {
            let len = dist2(a, b);
            let e = d.support.min(len / 3.0) / len;
            if crease_a {
                side.push(lerp2(a, b, e));
            }
            if crease_b {
                side.push(lerp2(a, b, 1.0 - e));
            }
        }
    }

    let edge_support = |w: f64| d.support.min(w / 3.0);
    let (w0, wt) = (side[0][0], side[side.len() - 1][0]);
    let mut q: Vec<P2> = vec![[0.0, 0.0]];
    if d.support > 0.0 {
        q.push([w0 - edge_support(w0), 0.0]);
    }
    let b = q.len();
    q.extend(&side);
    let t = q.len() - 1;
    if d.support > 0.0 {
        q.push([wt - edge_support(wt), h]);
    }
    q.push([0.0, h]);
    let m = q.len() - 1;
    let c = b;
    let split = if has_slots { (b..=t).find(|&i| (q[i][1] - d.floor).abs() <= eps).unwrap_or(t) } else { m };
    let mut arc = vec![0.0; m + 1];
    for i in 1..=m {
        arc[i] = arc[i - 1] + dist2(q[i - 1], q[i]);
    }
    let vh = arc[m];
    let wf = q[split][0];
    let bottom_fracs: Vec<f64> = (0..=c).map(|j| q[j][0] / w0).collect();
    let top_fracs: Vec<f64> = (0..=c).map(|j| q[m - j][0] / wt).collect();
    let floor_fracs: Vec<f64> = if d.support > 0.0 { vec![0.0, 1.0 - edge_support(wf) / wf, 1.0] } else { vec![0.0, 1.0] };

    let pull = |z: f64| -> f64 {
        if d.end <= 0.0 || z <= h - d.end {
            return 0.0;
        }
        let s = ((z - (h - d.end)) / d.end).clamp(0.0, 1.0);
        if d.round { d.end * (1.0 - (1.0 - s * s).sqrt()) } else { d.end * s }
    };

    let tile = d.pitch;
    let length = 2.0 * d.stub + d.slots as f64 * d.pitch;
    let mut runs: Vec<Interval> = Vec::new();
    let stub_cuts = || {
        let mut cuts = vec![0.0];
        if d.end_support > 0.0 {
            cuts.push(d.end_support);
        }
        let mut k = 1.0;
        while k * tile < d.stub - 1e-6 * tile {
            cuts.push(k * tile);
            k += 1.0;
        }
        cuts.push(d.stub);
        cuts.dedup_by(|a, b| (*a - *b).abs() <= eps);
        cuts
    };
    let tile_of = |e: f64| (e / tile + 1e-6).floor();
    if d.stub > eps {
        let cuts = stub_cuts();
        for w in cuts.windows(2) {
            let n = tile_of(w[0]);
            runs.push(Interval { y0: w[0], y1: w[1], part: Part::Stub(0), slot: false, origin: n * tile, dir: 1.0, dup: n > 0.0 });
        }
    }
    for mi in 0..d.slots {
        let y0 = d.stub + mi as f64 * d.pitch;
        let part = Part::Module(mi as u32);
        let dup = mi > 0;
        if !has_slots {
            runs.push(Interval { y0, y1: y0 + d.pitch, part, slot: false, origin: y0, dir: 1.0, dup });
            continue;
        }
        let (a, s) = ((d.pitch - d.slot) / 2.0, d.slot);
        let e = d.support.min(a / 3.0).min(s / 3.0);
        let mut cuts = vec![0.0, a - e, a, a + e, a + s - e, a + s, a + s + e, d.pitch];
        cuts.dedup_by(|x, y| (*x - *y).abs() <= eps);
        for w in cuts.windows(2) {
            let slot = w[0] >= a - eps && w[1] <= a + s + eps;
            runs.push(Interval { y0: y0 + w[0], y1: y0 + w[1], part, slot, origin: y0, dir: 1.0, dup });
        }
    }
    if d.stub > eps {
        let cuts = stub_cuts();
        for w in cuts.windows(2).rev() {
            let n = tile_of(w[0]);
            runs.push(Interval { y0: length - w[1], y1: length - w[0], part: Part::Stub(1), slot: false, origin: length - n * tile, dir: -1.0, dup: true });
        }
    }
    if runs.is_empty() {
        return RailMesh::default();
    }

    let mut bld = Builder {
        points: Vec::new(),
        quads: Vec::new(),
        mats: Vec::new(),
        smooth: Vec::new(),
        parts: Vec::new(),
        uvs: Vec::new(),
        offset: [f64::from(p.uv_offset_u), f64::from(p.uv_offset_v)],
        scale: f64::from(p.uv_scale),
    };

    let sections: Vec<f64> = std::iter::once(runs[0].y0).chain(runs.iter().map(|r| r.y1)).collect();
    let mut rings = Vec::with_capacity(sections.len());
    for (k, &y) in sections.iter().enumerate() {
        let dir = if y <= d.end_support + eps {
            1.0
        } else if y >= length - d.end_support - eps {
            -1.0
        } else {
            0.0
        };
        let before = k.checked_sub(1).map(|i| &runs[i]);
        let after = runs.get(k);
        let hi = !has_slots || before.is_some_and(|r| !r.slot) || after.is_some_and(|r| !r.slot);
        let floor = has_slots && (before.is_some_and(|r| r.slot) || after.is_some_and(|r| r.slot));
        let mut ring = Ring { right: vec![u32::MAX; m + 1], left: vec![u32::MAX; m + 1], floor: Vec::new() };
        let last = if hi { m } else { split };
        for i in 0..=last {
            let [x, z] = q[i];
            let at = |x: f64| [x, y + dir * pull(z), z];
            ring.right[i] = bld.point(at(x));
            ring.left[i] = if i == 0 || i == m { ring.right[i] } else { bld.point(at(-x)) };
        }
        if floor {
            for j in 0..=2 * c {
                ring.floor.push(match j {
                    0 => ring.left[split],
                    _ if j == 2 * c => ring.right[split],
                    _ => {
                        let x = if j < c { -floor_fracs[c - j] } else { floor_fracs[j - c] } * wf;
                        bld.point([x, y, d.floor])
                    }
                });
            }
        }
        rings.push(ring);
    }

    let w_hi = (split..=t).map(|i| q[i][0]).fold(0.0, f64::max);
    let w_cap = q.iter().map(|v| v[0]).fold(0.0, f64::max);
    let gap = 0.04 * d.pitch.max(if mirror { vh } else { 2.0 * vh });
    let u_stub = d.pitch + gap;
    let u_column = u_stub + tile + gap;
    let v_wall = if mirror { w_cap } else { 2.0 * w_cap } + gap;
    let strip_v = |i: usize, left: bool| if left && !mirror { 2.0 * vh - arc[i] } else { arc[i] };
    let floor_v = |x: f64, left: bool| {
        let v = arc[split] + (wf - x.abs());
        if left && !mirror { 2.0 * vh - v } else { v }
    };
    let flat_v = |x: f64, half: f64| if mirror { x.abs() } else { x + half };
    let left_shift = if mirror { 1.0 } else { 0.0 };

    // Ladder rows of a cap or wall at section k: `bottom` = the row's ids (x increasing), interior rows from the
    // right side points in `inner`, then the top edge. New interior points for every row but the first and last.
    let ladder = |bld: &mut Builder, ring: &Ring, k: usize, bottom: Vec<u32>, z_bottom: f64, fracs: &[f64], inner: std::ops::Range<usize>| {
        let dir = if sections[k] <= d.end_support + eps {
            1.0
        } else if sections[k] >= length - d.end_support - eps {
            -1.0
        } else {
            0.0
        };
        let mut rows = vec![bottom];
        for i in inner {
            let [xi, zi] = q[i];
            let s = (zi - z_bottom) / (h - z_bottom);
            let row = (0..=2 * c)
                .map(|j| match j {
                    0 => ring.left[i],
                    _ if j == 2 * c => ring.right[i],
                    _ if j == c => bld.point([0.0, sections[k] + dir * pull(zi), zi]),
                    _ => {
                        let a = j.abs_diff(c);
                        let x = xi * (fracs[a] + (top_fracs[a] - fracs[a]) * s) * if j < c { -1.0 } else { 1.0 };
                        bld.point([x, sections[k] + dir * pull(zi), zi])
                    }
                })
                .collect();
            rows.push(row);
        }
        rows.push((0..=2 * c).map(|j| if j < c { ring.left[t + j] } else { ring.right[m - (j - c)] }).collect());
        rows
    };

    // A cap or wall: `rows` of ids, quads facing +y when `front`; uv u from the row's distance along the face.
    let flat = |bld: &mut Builder, rows: &[Vec<u32>], front: bool, origin: P2, along: &dyn Fn(usize) -> f64, half: f64, mat: u8, part: Part, dup: bool, smooth: &dyn Fn(f64, f64) -> u8| {
        for r in 0..rows.len() - 1 {
            for j in 0..2 * c {
                let ids = if front { [rows[r][j], rows[r + 1][j], rows[r + 1][j + 1], rows[r][j + 1]] } else { [rows[r][j], rows[r][j + 1], rows[r + 1][j + 1], rows[r + 1][j]] };
                let rs = if front { [r, r + 1, r + 1, r] } else { [r, r, r + 1, r + 1] };
                let uv = std::array::from_fn(|n| [origin[0] + along(rs[n]), origin[1] + flat_v(bld.points[ids[n] as usize][0], half)]);
                let (za, zb) = (bld.points[rows[r][0] as usize][2], bld.points[rows[r + 1][0] as usize][2]);
                let shift = [if bake && dup { 1.0 } else { 0.0 }, if j < c { left_shift } else { 0.0 }];
                bld.quad(ids, uv, mat, smooth(za, zb), part, shift);
            }
        }
    };

    let cap_rows_z: Vec<f64> = std::iter::once(0.0).chain((b + 1..t).map(|i| q[i][1])).chain(std::iter::once(h)).collect();
    let mut cap_s = vec![0.0; cap_rows_z.len()];
    for r in 1..cap_rows_z.len() {
        let (za, zb) = (cap_rows_z[r - 1], cap_rows_z[r]);
        cap_s[r] = cap_s[r - 1] + (pull(zb) - pull(za)).hypot(zb - za);
    }
    let round_smooth = |za: f64, zb: f64| u8::from(d.round && d.end > 0.0 && za >= h - d.end - eps && zb >= h - d.end - eps);
    let no_smooth = |_: f64, _: f64| 0u8;
    let cap = |bld: &mut Builder, k: usize, end: u8| {
        let ring = &rings[k];
        let bottom = (0..=2 * c).map(|j| if j < c { ring.left[c - j] } else { ring.right[j - c] }).collect();
        let rows = ladder(bld, ring, k, bottom, 0.0, &bottom_fracs, b + 1..t);
        flat(bld, &rows, end == 1, [u_column, 0.0], &|r| cap_s[r], w_cap, MAT_END, Part::Cap(end), end == 1, &round_smooth);
    };
    let wall_z: Vec<f64> = std::iter::once(d.floor).chain((split + 1..t).map(|i| q[i][1])).chain(std::iter::once(h)).collect();
    let wall = |bld: &mut Builder, k: usize, front: bool, part: Part, dup: bool| {
        let ring = &rings[k];
        let rows = ladder(bld, ring, k, ring.floor.clone(), d.floor, &floor_fracs, split + 1..t);
        flat(bld, &rows, front, [u_column, v_wall], &|r| wall_z[r] - d.floor, w_hi, MAT_SLOT, part, dup || !front, &no_smooth);
    };

    cap(&mut bld, 0, 0);
    for (n, run) in runs.iter().enumerate() {
        let (k0, k1) = (n, n + 1);
        let island = if matches!(run.part, Part::Module(_)) { 0.0 } else { u_stub };
        let shift_u = if bake && run.dup { 1.0 } else { 0.0 };
        if run.slot && !runs[n - 1].slot {
            wall(&mut bld, k0, true, run.part, run.dup);
        }
        let u_of = |bld: &Builder, id: u32| island + run.dir * (bld.points[id as usize][1] - run.origin);
        for i in 0..m {
            if run.slot && i + 1 > split {
                continue;
            }
            let mat = if q[i][1] >= h - eps && q[i + 1][1] >= h - eps { MAT_TOP } else { MAT_SIDE };
            let (r0, r1) = (&rings[k0], &rings[k1]);
            let ids = [r0.right[i], r1.right[i], r1.right[i + 1], r0.right[i + 1]];
            let at = [i, i, i + 1, i + 1];
            let uv = std::array::from_fn(|n| [u_of(&bld, ids[n]), strip_v(at[n], false)]);
            bld.quad(ids, uv, mat, 0, run.part, [shift_u, 0.0]);
            let ids = [r0.left[i], r0.left[i + 1], r1.left[i + 1], r1.left[i]];
            let at = [i, i + 1, i + 1, i];
            let uv = std::array::from_fn(|n| [u_of(&bld, ids[n]), strip_v(at[n], true)]);
            bld.quad(ids, uv, mat, 0, run.part, [shift_u, left_shift]);
        }
        if run.slot {
            let (f0, f1) = (&rings[k0].floor, &rings[k1].floor);
            for j in 0..2 * c {
                let ids = [f0[j], f0[j + 1], f1[j + 1], f1[j]];
                let uv = std::array::from_fn(|n| [u_of(&bld, ids[n]), floor_v(bld.points[ids[n] as usize][0], j < c)]);
                bld.quad(ids, uv, MAT_SLOT, 0, run.part, [shift_u, if j < c { left_shift } else { 0.0 }]);
            }
            if !runs[n + 1].slot {
                wall(&mut bld, k1, false, run.part, run.dup);
            }
        }
    }
    cap(&mut bld, sections.len() - 1, 1);

    let mut uv_index: HashMap<[u32; 2], u32> = HashMap::new();
    let mut uvs = Vec::new();
    let uv_quads = bld
        .uvs
        .chunks(4)
        .map(|corners| {
            std::array::from_fn(|n| {
                let uv = corners[n].map(|v| v as f32);
                *uv_index.entry(uv.map(f32::to_bits)).or_insert_with(|| {
                    uvs.push(uv);
                    (uvs.len() - 1) as u32
                })
            })
        })
        .collect();
    RailMesh {
        points: bld.points.iter().map(|p| p.map(|v| v as f32)).collect(),
        quads: bld.quads,
        mats: bld.mats,
        smooth: bld.smooth,
        uvs,
        uv_quads,
        parts: bld.parts,
    }
}

/// Slots that fill `length` (scene units) between the two stubs: what a creation drag sets.
pub fn slots_for_length(p: &RailParams, length: f32) -> i32 {
    let d = dims(&RailParams { slot_count: 1, ..*p });
    ((f64::from(length) - 2.0 * d.stub) / d.pitch).round().clamp(0.0, 4096.0) as i32
}


/// # Safety
/// `params` points at a valid `McRailParams`. Free the result with `mc_rail_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_rail_build(params: *const RailParams) -> *mut RailMesh {
    if params.is_null() {
        crate::set_error("mc_rail_build: null params");
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(build(unsafe { &*params })))
}

/// # Safety
/// `mesh` comes from `mc_rail_build`; the pointers stay valid until `mc_rail_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_rail_result(
    mesh: *const RailMesh,
    point_count: *mut i32,
    points: *mut *const f32,
    quad_count: *mut i32,
    quads: *mut *const u32,
    mats: *mut *const u8,
    smooth: *mut *const u8,
    uv_count: *mut i32,
    uvs: *mut *const f32,
    uv_quads: *mut *const u32,
) {
    let mesh = unsafe { &*mesh };
    unsafe {
        *point_count = mesh.points.len() as i32;
        *points = mesh.points.as_ptr().cast();
        *quad_count = mesh.quads.len() as i32;
        *quads = mesh.quads.as_ptr().cast();
        *mats = mesh.mats.as_ptr();
        *smooth = mesh.smooth.as_ptr();
        *uv_count = mesh.uvs.len() as i32;
        *uvs = mesh.uvs.as_ptr().cast();
        *uv_quads = mesh.uv_quads.as_ptr().cast();
    }
}

/// # Safety
/// `mesh` comes from `mc_rail_build` (or is null) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_rail_free(mesh: *mut RailMesh) {
    if !mesh.is_null() {
        drop(unsafe { Box::from_raw(mesh) });
    }
}

/// # Safety
/// `fixed_pitch` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_rail_style(index: i32, fixed_pitch: *mut i32) -> *const c_char {
    let Some(style) = usize::try_from(index).ok().and_then(|i| STYLES.get(i)) else { return std::ptr::null() };
    if !fixed_pitch.is_null() {
        unsafe { *fixed_pitch = i32::from(style.pitch > 0.0) };
    }
    style.name.as_ptr()
}

/// # Safety
/// `params` points at a valid `McRailParams`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_rail_slots_for_length(params: *const RailParams, length: f32) -> i32 {
    if params.is_null() { 0 } else { slots_for_length(unsafe { &*params }, length) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corners(mesh: &RailMesh, q: usize) -> [[f64; 3]; 4] {
        mesh.quads[q].map(|v| mesh.points[v as usize].map(f64::from))
    }

    fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }

    fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    }

    fn norm(a: [f64; 3]) -> f64 {
        (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
    }

    /// Watertight and consistently wound: every directed edge once and its reverse once; no quad without area.
    fn check(mesh: &RailMesh) {
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for (index, q) in mesh.quads.iter().enumerate() {
            for k in 0..4 {
                assert_ne!(q[k], q[(k + 1) % 4], "quad {index} repeats a corner: {q:?}");
                *edges.entry((q[k], q[(k + 1) % 4])).or_default() += 1;
            }
            let p = corners(mesh, index);
            assert!(norm(cross(sub(p[2], p[0]), sub(p[3], p[1]))) > 1e-12, "quad {index} has no area: {p:?}");
        }
        for (&(a, b), &count) in &edges {
            assert_eq!(count, 1, "edge {a}-{b} used {count} times the same way");
            assert_eq!(edges.get(&(b, a)), Some(&1), "edge {a}-{b} has no twin");
        }
    }

    fn volume(mesh: &RailMesh) -> f64 {
        let mut v = 0.0;
        for q in 0..mesh.quads.len() {
            let p = corners(mesh, q);
            for (a, b, c) in [(p[0], p[1], p[2]), (p[0], p[2], p[3])] {
                v += (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0;
            }
        }
        v
    }

    fn variants() -> Vec<RailParams> {
        let mut out = Vec::new();
        for style in 0..STYLES.len() as i32 {
            for end_shape in 0..3 {
                for support in [0.0, 0.01] {
                    for (mirror_uvs, bake_copy) in [(1, 1), (0, 0), (1, 0)] {
                        for (slots, stub) in [(0, 0.0), (1, 0.0), (3, 0.3), (2, 1.7)] {
                            out.push(RailParams { style, end_shape, support, mirror_uvs, bake_copy, slot_count: slots, stub, ..RailParams::default() });
                        }
                    }
                }
            }
        }
        out.push(RailParams { width_scale: 1.6, height_scale: 0.7, scale: 2.0, ..RailParams::default() });
        out.push(RailParams { style: 1, spacing: 0.2, ..RailParams::default() });
        out
    }

    fn areas(p: &RailParams) -> (f64, f64) {
        let d = dims(p);
        let poly = |pts: &[P2]| pts.iter().zip(pts.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>() / 2.0;
        let mut half = vec![[0.0, 0.0]];
        half.extend(&d.side);
        half.push([0.0, d.h]);
        let full = 2.0 * poly(&half);
        let mut chain: Vec<(P2, bool)> = d.side.iter().map(|&q| (q, true)).collect();
        insert_height(&mut chain, d.floor, true, 1e-9);
        let mut upper: Vec<P2> = vec![[0.0, d.floor]];
        upper.extend(chain.iter().map(|c| c.0).filter(|q| q[1] >= d.floor - 1e-12));
        upper.push([0.0, d.h]);
        (full, 2.0 * poly(&upper))
    }

    #[test]
    fn rails_are_watertight_quads_facing_out() {
        for p in variants() {
            let mesh = build(&p);
            check(&mesh);
            let d = dims(&p);
            let length = 2.0 * d.stub + d.slots as f64 * d.pitch;
            let (full, upper) = areas(&p);
            let square = full * length - d.slots as f64 * d.slot * upper;
            let v = volume(&mesh);
            if p.end_shape == 0 {
                assert!((v - square).abs() < 1e-4 * square, "{p:?}: volume {v} vs {square}");
            } else {
                assert!(v > 0.5 * square && v < square, "{p:?}: volume {v} vs square {square}");
            }
            for mat in [MAT_TOP, MAT_SIDE, MAT_END] {
                assert!(mesh.mats.contains(&mat), "{p:?} has no material {mat}");
            }
            assert_eq!(mesh.mats.contains(&MAT_SLOT), d.slot > 0.0 && d.slots > 0, "{p:?}");
            assert_eq!(mesh.uv_quads.len(), mesh.quads.len());
        }
    }

    /// Module k is module 0 moved one pitch per module: same points shifted, same uvs (+1 u with bake copy).
    #[test]
    fn every_module_repeats_module_zero() {
        for style in 0..STYLES.len() as i32 {
            for bake_copy in [0, 1] {
                for support in [0.0, 0.01] {
                    let p = RailParams { style, bake_copy, support, slot_count: 5, ..RailParams::default() };
                    let mesh = build(&p);
                    let pitch = dims(&p).pitch;
                    let of = |m: u32| (0..mesh.quads.len()).filter(|&q| mesh.parts[q] == Part::Module(m)).collect::<Vec<_>>();
                    let first = of(0);
                    assert!(!first.is_empty());
                    for m in 1..5 {
                        let quads = of(m);
                        assert_eq!(quads.len(), first.len(), "style {style} module {m}");
                        for (&a, &b) in first.iter().zip(&quads) {
                            for n in 0..4 {
                                let (pa, pb) = (corners(&mesh, a)[n], corners(&mesh, b)[n]);
                                let moved = [pa[0], pa[1] + m as f64 * pitch, pa[2]];
                                assert!(norm(sub(moved, pb)) < 1e-4, "style {style} module {m}: {pa:?} vs {pb:?}");
                                let (ua, ub) = (mesh.uvs[mesh.uv_quads[a][n] as usize], mesh.uvs[mesh.uv_quads[b][n] as usize]);
                                let du = ub[0] - ua[0];
                                assert!((ub[1] - ua[1]).abs() < 1e-5, "style {style} module {m}: v {ua:?} vs {ub:?}");
                                if bake_copy == 1 {
                                    assert!(ub[0] >= 1.0 && ((du).abs() < 1e-5 || (du - 1.0).abs() < 1e-5), "style {style} module {m}: {ua:?} vs {ub:?}");
                                } else {
                                    assert!(du.abs() < 1e-5, "style {style} module {m}: {ua:?} vs {ub:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// No stretching anywhere: every quad edge is as long in uv as in 3D (times the uv scale).
    #[test]
    fn uvs_are_an_exact_unfold() {
        for p in variants() {
            let mesh = build(&p);
            for q in 0..mesh.quads.len() {
                let pts = corners(&mesh, q);
                for n in 0..4 {
                    let (a, b) = (n, (n + 1) % 4);
                    let (ua, ub) = (mesh.uvs[mesh.uv_quads[q][a] as usize], mesh.uvs[mesh.uv_quads[q][b] as usize]);
                    let uv_len = f64::from(ub[0] - ua[0]).hypot(f64::from(ub[1] - ua[1]));
                    let len = norm(sub(pts[b], pts[a])) * f64::from(p.uv_scale);
                    assert!((uv_len - len).abs() < 2e-5, "{p:?} quad {q} ({:?}): uv {uv_len} vs {len}", mesh.parts[q]);
                }
            }
        }
    }

    /// The bake tile (u and v in 0..1) holds one copy of everything with nothing overlapping; every uv is in 0..2.
    #[test]
    fn the_bake_tile_holds_one_copy_without_overlaps() {
        for style in 0..STYLES.len() as i32 {
            for (end_shape, support, slots, stub) in [(0, 0.0, 6, 0.3), (2, 0.01, 3, 1.7), (1, 0.0, 1, 0.3)] {
                let p = RailParams { style, end_shape, support, slot_count: slots, stub, ..RailParams::default() };
                let mesh = build(&p);
                assert!(mesh.uvs.iter().all(|uv| uv.iter().all(|&c| (0.0..2.0).contains(&c))), "{p:?}");
                let tile: Vec<[[f64; 2]; 4]> = (0..mesh.quads.len())
                    .map(|q| mesh.uv_quads[q].map(|i| mesh.uvs[i as usize].map(f64::from)))
                    .filter(|uv| uv.iter().all(|c| c[0] < 1.0 && c[1] < 1.0))
                    .collect();
                let one = build(&RailParams { slot_count: 1, ..p });
                let half = |m: &RailMesh| (0..m.quads.len()).filter(|&q| m.uv_quads[q].iter().all(|&i| m.uvs[i as usize][0] < 1.0 && m.uvs[i as usize][1] < 1.0)).count();
                assert_eq!(tile.len(), half(&one), "{p:?}: the bake tile grew with the slot count");
                let inside = |uv: &[[f64; 2]; 4], x: f64, y: f64| {
                    [(0, 1, 2), (0, 2, 3)].iter().any(|&(a, b, c)| {
                        let s = |p: [f64; 2], q: [f64; 2]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
                        let (e0, e1, e2) = (s(uv[a], uv[b]), s(uv[b], uv[c]), s(uv[c], uv[a]));
                        (e0 > 0.0 && e1 > 0.0 && e2 > 0.0) || (e0 < 0.0 && e1 < 0.0 && e2 < 0.0)
                    })
                };
                let boxes: Vec<[f64; 4]> = tile
                    .iter()
                    .map(|uv| uv.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, c| [b[0].min(c[0]), b[1].min(c[1]), b[2].max(c[0]), b[3].max(c[1])]))
                    .collect();
                for i in 0..250 {
                    for j in 0..250 {
                        let (x, y) = ((i as f64 + 0.37) / 250.0, (j as f64 + 0.61) / 250.0);
                        let hits = (0..tile.len()).filter(|&f| boxes[f][0] <= x && x <= boxes[f][2] && boxes[f][1] <= y && y <= boxes[f][3] && inside(&tile[f], x, y)).count();
                        assert!(hits <= 1, "{p:?}: {hits} faces overlap at uv {x},{y}");
                    }
                }
            }
        }
    }

    /// Through the real exporter: the mirrored half keeps its own vertices on the centre line (it sits a tile up)
    /// and its tangent frame has the other handedness.
    #[test]
    fn mirrored_halves_export_with_their_own_tangent_frames() {
        use crate::nif_import::{MeshData, Scene, SceneNode, array, member, number, point};
        let p = RailParams { slot_count: 2, bake_copy: 0, ..RailParams::default() };
        let mesh = build(&p);
        let h = dims(&p).h as f32;
        // Corners welded by value, as NifExport.cpp does; every face is flat shaded.
        let mut index: HashMap<(u32, [u32; 2], [u32; 3]), u32> = HashMap::new();
        let mut data = MeshData::default();
        for q in 0..mesh.quads.len() {
            let pts = corners(&mesh, q);
            let n = cross(sub(pts[2], pts[0]), sub(pts[3], pts[1]));
            let n = n.map(|c| (c / norm(n)) as f32);
            let ids: Vec<u32> = (0..4)
                .map(|k| {
                    let (v, uv) = (mesh.quads[q][k], mesh.uvs[mesh.uv_quads[q][k] as usize]);
                    *index.entry((v, uv.map(f32::to_bits), n.map(f32::to_bits))).or_insert_with(|| {
                        data.vertices.push(mesh.points[v as usize]);
                        data.normals.push(n);
                        data.uvs.push(uv);
                        (data.vertices.len() - 1) as u32
                    })
                })
                .collect();
            data.triangles.push([ids[0], ids[1], ids[2]]);
            data.triangles.push([ids[0], ids[2], ids[3]]);
        }
        let props = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let scene = Scene {
            nodes: vec![
                SceneNode { name: "Rail".into(), parent: None, local: crate::xform::IDENTITY, hidden: false, mesh: None, material: None, props: props(&[("nif_type", "NiNode")]) },
                SceneNode { name: "Rail:0".into(), parent: Some(0), local: crate::xform::IDENTITY, hidden: false, mesh: Some(data), material: None, props: props(&[("nif_type", "BSTriShape")]) },
            ],
            materials: Vec::new(),
            warnings: Vec::new(),
            sequences: Vec::new(),
            lone: Vec::new(),
        };
        let (bytes, _) = crate::nif_export::write_scene(&scene).unwrap();
        let nif = nif_core_native::model::NifFile::from_bytes(&bytes, None).unwrap();
        let shape = nif.blocks.iter().find(|b| b.type_name == "BSTriShape").expect("no BSTriShape written");
        let verts = array(shape.get_field("Vertex Data"));
        let f = |v: [f64; 3]| v.map(|c| c as f32);
        let pos: Vec<[f32; 3]> = verts.iter().map(|v| f(point(member(v, "Vertex")))).collect();
        let handed: Vec<f64> = verts
            .iter()
            .map(|v| {
                let n = point(member(v, "Normal"));
                let tangent = point(member(v, "Tangent"));
                let bitangent = ["Bitangent X", "Bitangent Y", "Bitangent Z"].map(|k| number(member(v, k), 0.0));
                let c = cross(n, tangent);
                c[0] * bitangent[0] + c[1] * bitangent[1] + c[2] * bitangent[2]
            })
            .collect();
        let max_v: Vec<f64> = verts.iter().map(|v| 1.0 - number(member(v, "UV").and_then(|uv| member(uv, "v")), 0.0)).collect();
        let tris: Vec<[usize; 3]> = array(shape.get_field("Triangles")).iter().map(|t| ["v1", "v2", "v3"].map(|k| number(member(t, k), 0.0) as usize)).collect();
        // Every vertex of the modules' top face belongs to one half only, and the halves have opposite handedness.
        // (The end stub, cap and second slot wall are the start's mirror images along the rail: flipped again.)
        let d = dims(&p);
        let modules = d.stub as f32..(d.stub + 2.0 * d.pitch) as f32;
        let mut side_of: HashMap<usize, f32> = HashMap::new();
        let mut seam = 0;
        for tri in &tris {
            if !tri.iter().all(|&v| (pos[v][2] - h).abs() < 1e-3) || !modules.contains(&(tri.iter().map(|&v| pos[v][1]).sum::<f32>() / 3.0)) {
                continue;
            }
            let side = tri.iter().map(|&v| pos[v][0]).sum::<f32>().signum();
            for &v in tri {
                assert_eq!(*side_of.entry(v).or_insert(side), side, "vertex {v} at {:?} is shared by both halves", pos[v]);
                seam += usize::from(pos[v][0].abs() < 1e-4);
            }
        }
        assert!(seam > 0, "no top vertex on the centre line");
        let signs = |side: f32| side_of.iter().filter(|&(_, &s)| s == side).map(|(&v, _)| handed[v].signum()).collect::<Vec<_>>();
        let (right, left) = (signs(1.0), signs(-1.0));
        assert!(!right.is_empty() && !left.is_empty());
        assert!(right.iter().all(|&s| s == right[0]) && left.iter().all(|&s| s == -right[0]), "right {right:?} left {left:?}");
        assert!(side_of.iter().all(|(&v, &s)| (max_v[v] >= 1.0 - 1e-3) == (s < 0.0)), "the mirrored half lost its tile in export");
    }
}
