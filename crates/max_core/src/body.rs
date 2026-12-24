//! Collision bodies made in Max: a proxy fitted to selected geometry (box, sphere, capsule, convex
//! hull or mesh) and a convex decomposition into hull proxies. A proxy carries the shape props the
//! importer writes (`nif_collision.rs`); the panel adds layer, material, motion and mass.
//! Inputs and outputs are in the owning node's space, game units.

use std::ffi::{CStr, CString, c_char};

use havok_native::collision::hull::{HullTopology, compute_hull_topology_robust};
use nif_core_native::operations::collision::get_collision_layers;

use crate::xform::{self, Tm};

pub struct Fitted {
    pub local: Tm,
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub props: Vec<(String, String)>,
}

/// Havok polytopes index vertices with a byte; the exporter keeps 252 of them.
const MAX_HULL_VERTICES: usize = 252;

fn bounds(points: &[[f32; 3]]) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::MAX; 3];
    let mut hi = [f64::MIN; 3];
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(f64::from(p[k]));
            hi[k] = hi[k].max(f64::from(p[k]));
        }
    }
    (lo, hi)
}

fn size(v: f64) -> String {
    ((v * 1e4).round() / 1e4).to_string()
}

fn shape(kind: &str) -> Vec<(String, String)> {
    vec![(crate::nif_collision::SHAPE_PROP.to_string(), kind.to_string())]
}

fn translated(centre: [f64; 3]) -> Tm {
    let mut tm = xform::IDENTITY;
    tm[3] = centre;
    tm
}

fn relative(points: &[[f32; 3]], centre: [f64; 3]) -> Vec<[f32; 3]> {
    points.iter().map(|p| std::array::from_fn(|k| (f64::from(p[k]) - centre[k]) as f32)).collect()
}

/// A surface of revolution around Z from `profile` (radius, z), top pole first, bottom pole last.
fn lathe(profile: &[(f64, f64)]) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
    const SEGMENTS: u32 = 16;
    let rings = profile.len() as u32 - 2;
    let mut vertices = vec![[0.0, 0.0, profile[0].1 as f32]];
    for &(r, z) in &profile[1..profile.len() - 1] {
        for j in 0..SEGMENTS {
            let a = f64::from(j) * std::f64::consts::TAU / f64::from(SEGMENTS);
            vertices.push([(r * a.cos()) as f32, (r * a.sin()) as f32, z as f32]);
        }
    }
    vertices.push([0.0, 0.0, profile[profile.len() - 1].1 as f32]);
    let ring = |i: u32, j: u32| 1 + i * SEGMENTS + j % SEGMENTS;
    let bottom = vertices.len() as u32 - 1;
    let mut triangles = Vec::new();
    for j in 0..SEGMENTS {
        triangles.push([0, ring(0, j), ring(0, j + 1)]);
        for i in 0..rings - 1 {
            triangles.push([ring(i, j), ring(i + 1, j), ring(i + 1, j + 1)]);
            triangles.push([ring(i, j), ring(i + 1, j + 1), ring(i, j + 1)]);
        }
        triangles.push([bottom, ring(rings - 1, j + 1), ring(rings - 1, j)]);
    }
    (vertices, triangles)
}

/// Two hemispheres of radius `r` whose centres sit at ±`half` on Z (half = 0: a sphere).
fn capsule_profile(r: f64, half: f64) -> Vec<(f64, f64)> {
    const STEPS: u32 = 4;
    let mut profile = Vec::new();
    for i in 0..=STEPS {
        let a = f64::from(i) * std::f64::consts::FRAC_PI_2 / f64::from(STEPS);
        profile.push((r * a.sin(), half + r * a.cos()));
    }
    for i in (0..=STEPS).rev() {
        let a = f64::from(i) * std::f64::consts::FRAC_PI_2 / f64::from(STEPS);
        profile.push((r * a.sin(), -half - r * a.cos()));
    }
    if half <= 0.0 {
        profile.remove(STEPS as usize);
    }
    profile
}

fn hull_mesh(hull: &HullTopology) -> Vec<[u32; 3]> {
    let mut triangles = Vec::new();
    for &(first, count, _) in &hull.faces {
        let face = &hull.indices[first as usize..first as usize + count as usize];
        for k in 1..face.len().saturating_sub(1) {
            triangles.push([face[0], face[k], face[k + 1]].map(u32::from));
        }
    }
    triangles
}

/// The convex hull of `points`; past `limit` vertices it is rebuilt from the extreme points along
/// at most 128 evenly spread directions (`limit` directions when smaller). None when the points
/// have no volume.
fn hull(points: &[[f32; 3]], limit: usize) -> Option<HullTopology> {
    let limit = limit.clamp(4, MAX_HULL_VERTICES);
    if let Some(h) = compute_hull_topology_robust(points).ok().filter(|h| h.vertices.len() <= limit) {
        return Some(h);
    }
    let directions = limit.min(128) as u32;
    let mut extremes: Vec<[f32; 3]> = (0..directions)
        .filter_map(|i| {
            let y = 1.0 - 2.0 * (f64::from(i) + 0.5) / f64::from(directions);
            let r = (1.0 - y * y).sqrt();
            let theta = f64::from(i) * 2.399_963_229_728_653;
            let d = [r * theta.cos(), y, r * theta.sin()];
            points.iter().copied().max_by(|a, b| {
                let dot = |p: &[f32; 3]| f64::from(p[0]) * d[0] + f64::from(p[1]) * d[1] + f64::from(p[2]) * d[2];
                dot(a).total_cmp(&dot(b))
            })
        })
        .collect();
    extremes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    extremes.dedup();
    compute_hull_topology_robust(&extremes).ok().filter(|h| h.vertices.len() <= limit && !h.faces.is_empty())
}

/// Principal axes of `points` (rows, right-handed); None when they fit their bounds no better than
/// the node's axes do, so an axis-aligned part keeps an unrotated proxy.
fn principal_frame(points: &[[f32; 3]]) -> Option<Tm> {
    let n = points.len() as f64;
    let mean: [f64; 3] = std::array::from_fn(|k| points.iter().map(|p| f64::from(p[k])).sum::<f64>() / n);
    let mut cov = [0.0f64; 9];
    for p in points {
        let d: [f64; 3] = std::array::from_fn(|k| f64::from(p[k]) - mean[k]);
        for r in 0..3 {
            for c in 0..3 {
                cov[r * 3 + c] += d[r] * d[c] / n;
            }
        }
    }
    let (_, q) = havok_native::collision::mass_properties::diagonalize_inertia(cov.map(|v| v as f32));
    let frame = xform::from_pose(&havok_native::animation::parsers::BonePose { t: [0.0; 3], q, s: [1.0; 3] });
    let volume = |pts: &[[f32; 3]]| {
        let (lo, hi) = bounds(pts);
        (0..3).map(|k| hi[k] - lo[k]).product::<f64>()
    };
    (volume(&in_frame(points, &frame)) < volume(points) * 0.999).then_some(frame)
}

fn in_frame(points: &[[f32; 3]], axes: &Tm) -> Vec<[f32; 3]> {
    points.iter().map(|p| std::array::from_fn(|r| (f64::from(p[0]) * axes[r][0] + f64::from(p[1]) * axes[r][1] + f64::from(p[2]) * axes[r][2]) as f32)).collect()
}

/// A proxy of `kind` (box, sphere, capsule, hull, mesh) fitted to the geometry's bounds: a capsule
/// lies along the longest axis, a hull wraps the vertices, a mesh copies the triangles.
pub fn fit(kind: &str, vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Result<Fitted, String> {
    fit_limited(kind, vertices, triangles, MAX_HULL_VERTICES)
}

/// [`fit`] with a hull vertex limit. `oriented_box/capsule/cylinder` fit along the principal axes of
/// the vertices (the axis-aligned fit when that is no tighter). A cylinder is a 16-sided polytope
/// prism, as a box is an 8-vertex one: no vanilla FO4 NIF holds an hknpCylinderShape.
pub fn fit_limited(kind: &str, vertices: &[[f32; 3]], triangles: &[[u32; 3]], hull_vertices: usize) -> Result<Fitted, String> {
    if vertices.is_empty() {
        return Err("the selection has no vertices".into());
    }
    if let Some(base) = kind.strip_prefix("oriented_") {
        let Some(frame) = principal_frame(vertices) else { return fit_limited(base, vertices, triangles, hull_vertices) };
        let mut fitted = fit_limited(base, &in_frame(vertices, &frame), triangles, hull_vertices)?;
        fitted.local = xform::mul(&fitted.local, &frame);
        return Ok(fitted);
    }
    let (lo, hi) = bounds(vertices);
    let centre: [f64; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) * 0.5);
    let half: [f64; 3] = std::array::from_fn(|k| (hi[k] - lo[k]) * 0.5);
    match kind {
        // FO4 has no box primitive: vanilla boxes are 8-vertex hknpConvexPolytopeShapes.
        "box" => {
            let vertices = (0..8).map(|i| std::array::from_fn(|k| (if i >> k & 1 == 1 { half[k] } else { -half[k] }) as f32)).collect();
            let triangles = vec![[0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6], [0, 1, 5], [0, 5, 4], [2, 6, 7], [2, 7, 3], [0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5]];
            Ok(Fitted { local: translated(centre), vertices, triangles, props: shape("polytope") })
        }
        "sphere" => {
            let r = half.iter().copied().fold(0.0, f64::max).max(1e-3);
            let (vertices, triangles) = lathe(&capsule_profile(r, 0.0));
            let mut props = shape("sphere");
            props.push(("collision_radius".into(), size(r)));
            Ok(Fitted { local: translated(centre), vertices, triangles, props })
        }
        "capsule" | "cylinder" => {
            let axis = (0..3).max_by(|&a, &b| half[a].total_cmp(&half[b])).unwrap_or(2);
            let (x, y) = ((axis + 1) % 3, (axis + 2) % 3);
            let r = half[x].max(half[y]).max(1e-3);
            let unit = |k: usize| std::array::from_fn(|c| if c == k { 1.0 } else { 0.0 });
            let local = [unit(x), unit(y), unit(axis), centre];
            if kind == "cylinder" {
                let h = half[axis].max(1e-3);
                let (vertices, triangles) = lathe(&[(0.0, h), (r, h), (r, -h), (0.0, -h)]);
                return Ok(Fitted { local, vertices, triangles, props: shape("polytope") });
            }
            // A capsule needs some length (import reads a zero-length one as no capsule).
            let h = (half[axis] - r).max(half[axis] * 0.05).max(1e-3);
            let (vertices, triangles) = lathe(&capsule_profile(r, h));
            let mut props = shape("capsule");
            props.push(("collision_radius".into(), size(r)));
            props.push(("collision_half_length".into(), size(h)));
            Ok(Fitted { local, vertices, triangles, props })
        }
        "hull" => {
            let points = relative(vertices, centre);
            let h = hull(&points, hull_vertices).ok_or("the selection is flat: no convex hull")?;
            let triangles = hull_mesh(&h);
            Ok(Fitted { local: translated(centre), vertices: h.vertices, triangles, props: shape("polytope") })
        }
        "mesh" => {
            if triangles.is_empty() {
                return Err("the selection has no faces".into());
            }
            Ok(Fitted { local: xform::IDENTITY, vertices: vertices.to_vec(), triangles: triangles.to_vec(), props: shape("compressed_mesh") })
        }
        other => Err(format!("unknown body kind '{other}'")),
    }
}

struct Piece {
    triangles: Vec<usize>,
    points: Vec<[f32; 3]>,
    hull: Option<HullTopology>,
    concavity: f64,
    clips: Vec<Clip>,
}

/// Decomposition settings the panel exposes. BGS's other options need no switch here: hulls come from
/// the piece's own points, so an open mesh decomposes as is and every hull already wraps its piece.
#[derive(Clone, Copy)]
pub struct DecomposeOptions {
    pub hull_vertices: usize,
    /// Clamp each piece to its side of every cut, so neighbouring hulls meet at the plane.
    pub reduce_overlaps: bool,
}

impl Default for DecomposeOptions {
    fn default() -> Self {
        Self { hull_vertices: MAX_HULL_VERTICES, reduce_overlaps: false }
    }
}

/// A cut on the way to a piece: axis, position, and whether the piece lies below it.
type Clip = (usize, f64, bool);

fn piece(vertices: &[[f32; 3]], triangles: &[[u32; 3]], selected: Vec<usize>, clips: Vec<Clip>, options: DecomposeOptions) -> Piece {
    let mut points = Vec::with_capacity(selected.len() * 4);
    for &t in &selected {
        let corners = triangles[t].map(|i| vertices[i as usize]);
        points.extend(corners);
        points.push(std::array::from_fn(|k| (corners[0][k] + corners[1][k] + corners[2][k]) / 3.0));
    }
    for &(axis, at, below) in &clips {
        for p in &mut points {
            p[axis] = if below { p[axis].min(at as f32) } else { p[axis].max(at as f32) };
        }
    }
    points.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    points.dedup();
    let hull = hull(&points, options.hull_vertices);
    let concavity = hull.as_ref().map_or(0.0, |h| {
        points
            .iter()
            .map(|p| h.planes.iter().map(|n| -f64::from(n[0] * p[0] + n[1] * p[1] + n[2] * p[2] + n[3])).fold(f64::MAX, f64::min).max(0.0))
            .fold(0.0, f64::max)
    });
    Piece { triangles: selected, points, hull, concavity, clips }
}

fn split(vertices: &[[f32; 3]], triangles: &[[u32; 3]], p: &Piece, axis: usize, at: f64, options: DecomposeOptions) -> Option<(Piece, Piece)> {
    let (below, above): (Vec<usize>, Vec<usize>) =
        p.triangles.iter().partition(|&&t| triangles[t].iter().map(|&i| f64::from(vertices[i as usize][axis])).sum::<f64>() / 3.0 < at);
    let clips = |side: bool| {
        let mut c = p.clips.clone();
        if options.reduce_overlaps {
            c.push((axis, at, side));
        }
        c
    };
    (!below.is_empty() && !above.is_empty()).then(|| rayon::join(|| piece(vertices, triangles, below, clips(true), options), || piece(vertices, triangles, above, clips(false), options)))
}

/// Approximate convex decomposition by recursive plane splitting: the most concave piece is cut
/// by the axis plane (quarter, half or three-quarter of its bounds) that leaves the least concave
/// halves, until every piece is within `tolerance` (a fraction of the mesh's diagonal) of its hull
/// or there are `max_hulls` pieces. Pieces overlap slightly where a triangle straddles a cut.
pub fn decompose(vertices: &[[f32; 3]], triangles: &[[u32; 3]], tolerance: f64, max_hulls: usize, options: DecomposeOptions) -> Result<Vec<Fitted>, String> {
    if triangles.is_empty() {
        return Err("the selection has no faces".into());
    }
    let (lo, hi) = bounds(vertices);
    let diagonal = (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt();
    let limit = tolerance.max(0.0) * diagonal;
    // Bounded on purpose: never take every CPU thread of the artist's machine.
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().map_err(|e| e.to_string())?;
    let pieces = pool.install(|| {
        let mut pieces = vec![piece(vertices, triangles, (0..triangles.len()).collect(), Vec::new(), options)];
        let mut done = vec![false];
        while pieces.len() < max_hulls.max(1) {
            let Some(worst) = (0..pieces.len()).filter(|&i| !done[i] && pieces[i].concavity > limit).max_by(|&a, &b| pieces[a].concavity.total_cmp(&pieces[b].concavity)) else { break };
            let (plo, phi) = bounds(&pieces[worst].points);
            let candidates: Vec<(usize, f64)> = (0..3).flat_map(|axis| [0.25, 0.5, 0.75].map(|f| (axis, plo[axis] + (phi[axis] - plo[axis]) * f))).collect();
            use rayon::prelude::*;
            let best = candidates
                .par_iter()
                .filter_map(|&(axis, at)| split(vertices, triangles, &pieces[worst], axis, at, options))
                .min_by(|a, b| a.0.concavity.max(a.1.concavity).total_cmp(&b.0.concavity.max(b.1.concavity)));
            match best {
                Some((a, b)) => {
                    pieces[worst] = a;
                    done[worst] = false;
                    pieces.push(b);
                    done.push(false);
                }
                None => done[worst] = true,
            }
        }
        pieces
    });
    Ok(pieces
        .into_iter()
        .map(|p| {
            let (lo, hi) = bounds(&p.points);
            let centre: [f64; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) * 0.5);
            // A flat piece keeps its own triangles; export stores it as a plain point set.
            let (points, tris) = match &p.hull {
                Some(h) => (h.vertices.clone(), hull_mesh(h)),
                None => {
                    let mut used: Vec<u32> = p.triangles.iter().flat_map(|&t| triangles[t]).collect();
                    used.sort_unstable();
                    used.dedup();
                    let index = |i: u32| used.binary_search(&i).unwrap_or(0) as u32;
                    (used.iter().map(|&i| vertices[i as usize]).collect(), p.triangles.iter().map(|&t| triangles[t].map(index)).collect())
                }
            };
            Fitted { local: translated(centre), vertices: relative(&points, centre), triangles: tris, props: shape("polytope") }
        })
        .collect())
}

pub struct McBodies {
    bodies: Vec<Fitted>,
    props: Vec<CString>,
}

/// Fits proxies to a mesh (node-space game units): `kind` = box, sphere, capsule, hull, mesh (one
/// proxy) or decompose (hulls; `tolerance` = fraction of the diagonal, at most `max_hulls`).
/// `hull_vertices` caps each hull (0 = the 252 Havok allows); `reduce_overlaps` != 0 makes
/// decomposition hulls meet at their cuts. Null on failure (`mc_last_error`).
///
/// # Safety
/// `kind` NUL-terminated; `vertices` holds `vertex_count * 3` floats, `triangles` `triangle_count * 3`
/// indices below `vertex_count`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_body_fit(kind: *const c_char, vertices: *const f32, vertex_count: i32, triangles: *const u32, triangle_count: i32, tolerance: f32, max_hulls: i32, hull_vertices: i32, reduce_overlaps: i32) -> *mut McBodies {
    let kind = unsafe { CStr::from_ptr(kind) }.to_string_lossy();
    let vertices: Vec<[f32; 3]> = if vertex_count > 0 { unsafe { std::slice::from_raw_parts(vertices, vertex_count as usize * 3) }.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect() } else { Vec::new() };
    let triangles: Vec<[u32; 3]> = if triangle_count > 0 { unsafe { std::slice::from_raw_parts(triangles, triangle_count as usize * 3) }.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect() } else { Vec::new() };
    if triangles.iter().flatten().any(|&i| i as usize >= vertices.len()) {
        crate::set_error("triangle index out of range");
        return std::ptr::null_mut();
    }
    let limit = if hull_vertices > 0 { hull_vertices as usize } else { MAX_HULL_VERTICES };
    let result = if kind == "decompose" {
        decompose(&vertices, &triangles, f64::from(tolerance), max_hulls.max(1) as usize, DecomposeOptions { hull_vertices: limit, reduce_overlaps: reduce_overlaps != 0 })
    } else {
        fit_limited(&kind, &vertices, &triangles, limit).map(|f| vec![f])
    };
    match result {
        Ok(bodies) => {
            let props = bodies.iter().map(|b| CString::new(b.props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\r\n")).unwrap_or_default()).collect();
            Box::into_raw(Box::new(McBodies { bodies, props }))
        }
        Err(e) => {
            crate::set_error(e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `bodies` from `mc_body_fit` (or null), not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_bodies_free(bodies: *mut McBodies) {
    if !bodies.is_null() {
        drop(unsafe { Box::from_raw(bodies) });
    }
}

/// # Safety
/// `bodies` live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_bodies_count(bodies: *const McBodies) -> i32 {
    unsafe { &*bodies }.bodies.len() as i32
}

/// Proxy `index`: its transform in the node (12 floats into `local`), mesh sizes, and its props
/// (`key=value` lines); the arrays stay valid until `mc_bodies_free`.
///
/// # Safety
/// `bodies` live, `index` in range; `local` holds 12 floats; the out pointers are writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_bodies_proxy(bodies: *const McBodies, index: i32, local: *mut f32, vertices: *mut *const f32, vertex_count: *mut i32, triangles: *mut *const u32, triangle_count: *mut i32) -> *const c_char {
    let all = unsafe { &*bodies };
    let body = &all.bodies[index as usize];
    let values: Vec<f32> = body.local.iter().flatten().map(|v| *v as f32).collect();
    unsafe {
        std::ptr::copy_nonoverlapping(values.as_ptr(), local, 12);
        *vertices = body.vertices.as_ptr().cast();
        *vertex_count = body.vertices.len() as i32;
        *triangles = body.triangles.as_ptr().cast();
        *triangle_count = body.triangles.len() as i32;
    }
    all.props[index as usize].as_ptr()
}

/// FO4 collision layer `index`'s name (STATIC, ANIMSTATIC, CLUTTER...), the form `collision_layer`
/// props hold; null out of range. Static.
#[unsafe(no_mangle)]
pub extern "C" fn mc_collision_layer_name(index: i32) -> *const c_char {
    static NAMES: std::sync::OnceLock<Vec<CString>> = std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let mut layers = get_collision_layers(None).to_vec();
        layers.sort_by_key(|(_, v)| *v);
        layers.into_iter().map(|(n, _)| CString::new(n).unwrap_or_default()).collect()
    });
    usize::try_from(index).ok().and_then(|i| names.get(i)).map_or(std::ptr::null(), |n| n.as_ptr())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(c: [f32; 3], h: f32) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let f = fit("box", &[[c[0] - h, c[1] - h, c[2] - h], [c[0] + h, c[1] + h, c[2] + h]], &[]).unwrap();
        (f.vertices.iter().map(|v| std::array::from_fn(|k| v[k] + c[k])).collect(), f.triangles)
    }

    /// A capsule follows the longest axis and keeps the other two inside its radius; a hull of a
    /// box is the box.
    #[test]
    fn fits_follow_the_bounds() {
        let points = [[-10.0, -2.0, -3.0], [10.0, 2.0, 3.0], [0.0, 0.0, 0.0]];
        let capsule = fit("capsule", &points, &[]).unwrap();
        assert_eq!(capsule.local[2], [1.0, 0.0, 0.0], "axis = X");
        let get = |f: &Fitted, k: &str| f.props.iter().find(|(key, _)| key == k).unwrap().1.parse::<f64>().unwrap();
        assert_eq!((get(&capsule, "collision_radius"), get(&capsule, "collision_half_length")), (3.0, 7.0));
        let sphere = fit("sphere", &points, &[]).unwrap();
        assert_eq!(get(&sphere, "collision_radius"), 10.0);
        let (v, t) = cube([5.0, 0.0, 0.0], 1.0);
        let hull = fit("hull", &v, &t).unwrap();
        assert_eq!((hull.vertices.len(), hull.triangles.len()), (8, 12));
        assert_eq!(hull.local[3], [5.0, 0.0, 0.0]);
        assert!(fit("hull", &[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]], &[]).is_err(), "flat");
    }

    /// Two boxes joined into one L: one hull is far from the mesh, so it splits in two that each
    /// hug their box. A single box stays one hull.
    #[test]
    fn decomposition_splits_concave_shapes() {
        let (mut v, mut t) = cube([0.0, 0.0, 0.0], 10.0);
        let (v2, t2) = cube([0.0, 0.0, 40.0], 10.0);
        let base = v.len() as u32;
        v.extend(v2);
        t.extend(t2.iter().map(|tri| tri.map(|i| i + base)));
        assert_eq!(decompose(&v[..8], &t[..12], 0.02, 16, Default::default()).unwrap().len(), 1);
        let pieces = decompose(&v, &t, 0.02, 16, Default::default()).unwrap();
        assert_eq!(pieces.len(), 2);
        let mut centres: Vec<f64> = pieces.iter().map(|p| p.local[3][2]).collect();
        centres.sort_by(f64::total_cmp);
        assert_eq!(centres, [0.0, 40.0]);
        assert!(pieces.iter().all(|p| p.vertices.len() == 8));
        assert_eq!(decompose(&v, &t, 0.02, 1, Default::default()).unwrap().len(), 1, "max_hulls caps the count");
    }

    /// The first hknpConvexPolytopeShape of a NIF: vertices (xyz), planes, convex radius.
    fn first_polytope(bytes: &[u8]) -> (Vec<[f32; 3]>, Vec<[f32; 4]>, f32) {
        use havok_native::hkx::types::HkxValue;
        let nif = nif_core_native::model::NifFile::from_bytes(bytes, None).unwrap();
        for b in 0..nif.blocks.len() {
            let Some(blob) = crate::nif_collision::tests_blob(&nif, b) else { continue };
            let hkx = havok_native::hkx::model::HkxFile::read(&blob).unwrap();
            let Some(o) = hkx.objects().iter().find(|o| o.class_name == "hknpConvexPolytopeShape") else { continue };
            let m = |n: &str| o.members.iter().find(|x| x.name == n).map(|x| x.value.clone()).unwrap();
            let rows = |v: HkxValue| match v {
                HkxValue::Array(items) => items.into_iter().map(|i| match i { HkxValue::F32List(f) => [f[0], f[1], f[2], f[3]], _ => panic!("row") }).collect::<Vec<_>>(),
                _ => panic!("array"),
            };
            let HkxValue::F32(radius) = m("convexRadius") else { panic!("radius") };
            return (rows(m("vertices")).into_iter().map(|r| [r[0], r[1], r[2]]).collect(), rows(m("planes")), radius);
        }
        panic!("no polytope");
    }

    /// FO4 has no box shape: vanilla boxes (this barrel's debris) are 8-vertex polytopes with the
    /// vertices on the corners, 6 planes plus 2 zero padding rows. A Box body fitted to the same
    /// corners exports that layout.
    #[test]
    fn box_bodies_export_like_vanilla_boxes() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let vanilla = first_polytope(&std::fs::read(format!("{root}/Meshes/SetDressing/Crates/woodenbarrel01dest.nif")).unwrap());
        let s = nif_core_native::operations::collision::HAVOK_SCALE as f32;
        let corners: Vec<[f32; 3]> = vanilla.0.iter().map(|v| v.map(|c| c * s)).collect();
        let f = fit("box", &corners, &[]).unwrap();
        let mut props = f.props.clone();
        props.extend([("collision_layer".to_string(), "CLUTTER".to_string()), ("collision_motion".to_string(), "static".to_string())]);
        let node = |name: &str, parent, local, mesh, props| crate::nif_import::SceneNode { name: name.into(), parent, local, hidden: false, mesh, material: None, props };
        let mesh = crate::nif_import::MeshData { normals: vec![[0.0, 0.0, 1.0]; 8], uvs: vec![[0.0; 2]; 8], vertices: f.vertices.clone(), triangles: f.triangles.clone(), ..Default::default() };
        let scene = crate::nif_import::Scene { nodes: vec![node("Root", None, xform::IDENTITY, None, Vec::new()), node("Root:Collision", Some(0), f.local, Some(mesh), props)], materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
        let (out, _) = crate::nif_export::write_scene(&scene).unwrap();
        let ours = first_polytope(&out);
        let sorted = |mut v: Vec<[f32; 3]>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v
        };
        assert_eq!(ours.0.len(), 8);
        for (a, b) in sorted(vanilla.0.clone()).iter().zip(sorted(ours.0.clone())) {
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-5), "vertices {:?} vs {:?}", vanilla.0, ours.0);
        }
        assert_eq!(ours.1.len(), vanilla.1.len(), "planes {:?} vs {:?}", vanilla.1, ours.1);
        assert!((ours.2 - vanilla.2).abs() < 1e-4, "convex radius {} vs {}", ours.2, vanilla.2);
    }

    /// A long box turned 30 degrees about Z: the oriented fit is the box itself; an unturned box
    /// stays axis-aligned.
    #[test]
    fn oriented_fits_follow_the_part() {
        let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        let corners: Vec<[f32; 3]> = (0..8).map(|i| {
            let (x, y, z) = (if i & 1 == 0 { -40.0 } else { 40.0 }, if i & 2 == 0 { -5.0 } else { 5.0 }, if i & 4 == 0 { -2.0 } else { 2.0 });
            [(x * c - y * s) as f32, (x * s + y * c) as f32, z as f32]
        }).collect();
        let f = fit("oriented_box", &corners, &[]).unwrap();
        let (lo, hi) = bounds(&f.vertices);
        let mut sizes: Vec<f64> = (0..3).map(|k| hi[k] - lo[k]).collect();
        sizes.sort_by(f64::total_cmp);
        assert!((sizes[0] - 4.0).abs() < 1e-3 && (sizes[1] - 10.0).abs() < 1e-3 && (sizes[2] - 80.0).abs() < 1e-3, "{sizes:?}");
        for v in &f.vertices {
            let w: [f64; 3] = std::array::from_fn(|k| (0..3).map(|r| f64::from(v[r]) * f.local[r][k]).sum::<f64>() + f.local[3][k]);
            assert!(corners.iter().any(|p| (0..3).all(|k| (f64::from(p[k]) - w[k]).abs() < 1e-3)), "{w:?}");
        }
        let capsule = fit("oriented_capsule", &corners, &[]).unwrap();
        assert!((capsule.local[2][0].abs() - c).abs() < 1e-3, "capsule axis {:?}", capsule.local[2]);
        let straight: Vec<[f32; 3]> = (0..8).map(|i| [if i & 1 == 0 { -40.0 } else { 40.0 }, if i & 2 == 0 { -5.0 } else { 5.0 }, if i & 4 == 0 { -2.0 } else { 2.0 }]).collect();
        assert_eq!(fit("oriented_box", &straight, &[]).unwrap().local, translated([0.0; 3]));
    }

    #[test]
    fn hull_vertex_limit_caps_the_hull() {
        let points: Vec<[f32; 3]> = (0..600).map(|i| {
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / 600.0;
            let r = (1.0 - y * y).sqrt();
            let a = i as f32 * 2.399_963;
            [r * a.cos() * 50.0, y * 50.0, r * a.sin() * 50.0]
        }).collect();
        for limit in [16, 32, 64] {
            let h = fit_limited("hull", &points, &[], limit).unwrap();
            assert!(h.vertices.len() <= limit && h.vertices.len() >= limit / 2, "{limit}: {}", h.vertices.len());
        }
    }

    /// An L made of two overlapping bars: without the option a piece keeps points past the cut (big
    /// triangles go by centroid), with it the two hulls meet at the cut.
    #[test]
    fn reduce_overlaps_makes_hulls_meet_at_the_cut() {
        let bar = |lo: [f32; 3], hi: [f32; 3], base: u32| {
            let v: Vec<[f32; 3]> = (0..8).map(|i| [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }]).collect();
            let t: Vec<[u32; 3]> = [[0u32, 1, 3], [0, 3, 2], [4, 6, 7], [4, 7, 5], [0, 4, 5], [0, 5, 1], [2, 3, 7], [2, 7, 6], [0, 2, 6], [0, 6, 4], [1, 5, 7], [1, 7, 3]].iter().map(|t| t.map(|i| i + base)).collect();
            (v, t)
        };
        let (mut v, mut t) = bar([0.0, 0.0, 0.0], [40.0, 10.0, 10.0], 0);
        let (v2, t2) = bar([0.0, 0.0, 0.0], [10.0, 10.0, 40.0], 8);
        v.extend(v2);
        t.extend(t2);
        let overlap = |options: DecomposeOptions| {
            let pieces = decompose(&v, &t, 0.02, 2, options).unwrap();
            assert_eq!(pieces.len(), 2);
            let range = |p: &Fitted| {
                let (lo, hi) = bounds(&p.vertices);
                (std::array::from_fn::<f64, 3, _>(|k| lo[k] + p.local[3][k]), std::array::from_fn::<f64, 3, _>(|k| hi[k] + p.local[3][k]))
            };
            let (a, b) = (range(&pieces[0]), range(&pieces[1]));
            (0..3).map(|k| a.1[k].min(b.1[k]) - a.0[k].max(b.0[k])).fold(f64::MAX, f64::min)
        };
        assert!(overlap(DecomposeOptions::default()) > 1.0);
        assert!(overlap(DecomposeOptions { reduce_overlaps: true, ..Default::default() }).abs() < 1e-3);
    }
}
