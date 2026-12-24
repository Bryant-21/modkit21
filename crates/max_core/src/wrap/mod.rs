//! Modkit Wrap modifier core: tape, cloth, cord, rope, wire and chain wrapped around a cage. The cage's own unwrap
//! (u around, v along) is the wrap's map: a pattern lays centre lines over the unrolled cage (`path`), they are
//! carried onto the cage surface through its UVs (`cage`), and a profile is swept along them, with later turns
//! lifted over the turns already under them (`sweep`).

mod bvh;
mod cage;
mod path;
mod sweep;
mod tube;
pub(crate) mod v3;

use bvh::Bvh;
use cage::{Cage, Polys};
use v3::V3;

/// Fields are documented in `McWrapParams` in `include/max_core.h`. Lengths are scene units.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WrapParams {
    pub pattern: i32,
    pub profile: i32,
    pub length: f32,
    pub turns: f32,
    pub width: f32,
    pub thickness: f32,
    pub solid: i32,
    pub segments: i32,
    pub divisions: f32,
    pub layers_push: f32,
    pub overlap_push: f32,
    pub overlap_smooth: i32,
    pub tuck_end: f32,
    pub tuck_bottom: i32,
    pub ease_borders: i32,
    pub trim_start: f32,
    pub noise_strength: f32,
    pub noise_frequency: f32,
    pub noise_distortion: f32,
    pub noise_roughness: f32,
    pub cage_smoothing: i32,
    pub snap_offset: f32,
    pub pinch_influence: f32,
    pub width_add: f32,
    pub width_influence: f32,
    pub tear: i32,
    pub tear_sparsity: i32,
    pub seed: i32,
    pub rings: i32,
    pub ring_overlap: f32,
    pub strands: i32,
    pub sides: i32,
    pub rope_strands: i32,
    pub twist: f32,
    pub barb_spacing: f32,
    pub barb_size: f32,
    pub link_length: f32,
    pub knot_size: f32,
    pub material_id: i32,
}

impl Default for WrapParams {
    fn default() -> Self {
        Self {
            pattern: 0,
            profile: 0,
            length: 1.0,
            turns: 2.25,
            width: 1.0,
            thickness: 0.08,
            solid: 1,
            segments: 2,
            divisions: 2.0,
            layers_push: 0.0,
            overlap_push: 1.0,
            overlap_smooth: 8,
            tuck_end: 0.0,
            tuck_bottom: 0,
            ease_borders: 1,
            trim_start: 0.0,
            noise_strength: 0.0,
            noise_frequency: 0.35,
            noise_distortion: 1.0,
            noise_roughness: 0.5,
            cage_smoothing: 2,
            snap_offset: 0.0,
            pinch_influence: 1.0,
            width_add: 1.0,
            width_influence: 1.0,
            tear: 0,
            tear_sparsity: 5,
            seed: 0,
            rings: 3,
            ring_overlap: 0.15,
            strands: 6,
            sides: 6,
            rope_strands: 3,
            twist: 0.5,
            barb_spacing: 3.0,
            barb_size: 0.6,
            link_length: 1.5,
            knot_size: 1.6,
            material_id: 0,
        }
    }
}

/// A polygon mesh: `faces[i]` corner indices into `points`.
#[derive(Default)]
pub struct WrapMesh {
    pub points: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub faces: Vec<Vec<u32>>,
    pub smoothing: Vec<u32>,
}

impl WrapMesh {
    pub(crate) fn push_point(&mut self, p: V3, uv: [f64; 2]) -> u32 {
        self.points.push([p[0] as f32, p[1] as f32, p[2] as f32]);
        self.uvs.push([uv[0] as f32, uv[1] as f32]);
        (self.points.len() - 1) as u32
    }
}

pub struct Inputs {
    pub cage: Polys,
    pub snap: Option<Bvh>,
    pub pinch: Option<Bvh>,
    pub width: Option<Bvh>,
}

pub fn build(params: &WrapParams, inputs: Inputs) -> Result<WrapMesh, String> {
    let mut cage = Cage::new(inputs.cage, params.cage_smoothing.max(0) as u32)?;
    if let Some(surface) = &inputs.snap {
        cage = cage.snapped(surface, params.snap_offset as f64);
    }
    let strands = path::strands(params, &cage);
    Ok(sweep::sweep(params, &cage, strands, inputs.pinch.as_ref(), inputs.width.as_ref()))
}

pub(crate) fn triangle_bvh(points: Vec<V3>, faces: &[Vec<u32>]) -> Option<Bvh> {
    let tris: Vec<[u32; 3]> = faces.iter().flat_map(|f| (1..f.len().saturating_sub(1)).map(move |i| [f[0], f[i], f[i + 1]])).collect();
    (!tris.is_empty()).then(|| Bvh::new(points, tris))
}


#[repr(C)]
pub struct McWrapMesh {
    pub points: *const f32,
    pub point_count: i32,
    pub face_sizes: *const i32,
    pub face_count: i32,
    pub face_verts: *const u32,
    pub face_uvs: *const f32,
}

pub struct McWrap {
    mesh: WrapMesh,
    sizes: Vec<i32>,
    corners: Vec<u32>,
    material: Vec<i32>,
}

/// # Safety
/// `mesh` null or valid as documented in max_core.h.
unsafe fn read_mesh(mesh: *const McWrapMesh) -> Option<(Vec<V3>, Vec<Vec<u32>>, Vec<Vec<[f64; 2]>>)> {
    let mesh = unsafe { mesh.as_ref()? };
    if mesh.point_count <= 0 || mesh.face_count <= 0 {
        return None;
    }
    let pts = unsafe { std::slice::from_raw_parts(mesh.points, mesh.point_count as usize * 3) };
    let points: Vec<V3> = pts.chunks_exact(3).map(|c| [c[0] as f64, c[1] as f64, c[2] as f64]).collect();
    let sizes = unsafe { std::slice::from_raw_parts(mesh.face_sizes, mesh.face_count as usize) };
    let total: usize = sizes.iter().map(|&s| s.max(0) as usize).sum();
    let verts = unsafe { std::slice::from_raw_parts(mesh.face_verts, total) };
    let uvs = (!mesh.face_uvs.is_null()).then(|| unsafe { std::slice::from_raw_parts(mesh.face_uvs, total * 2) });
    let (mut faces, mut face_uvs, mut at) = (Vec::new(), Vec::new(), 0usize);
    for &s in sizes {
        let s = s.max(0) as usize;
        let face: Vec<u32> = verts[at..at + s].to_vec();
        if face.iter().all(|&c| (c as usize) < points.len()) {
            faces.push(face);
            face_uvs.push(uvs.map_or_else(Vec::new, |uv| (at..at + s).map(|k| [uv[2 * k] as f64, uv[2 * k + 1] as f64]).collect()));
        }
        at += s;
    }
    Some((points, faces, face_uvs))
}

/// # Safety
/// `params` and `cage` valid; `snap`, `pinch` and `width` null or valid. Free the result with `mc_wrap_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_wrap_build(
    params: *const WrapParams,
    cage: *const McWrapMesh,
    snap: *const McWrapMesh,
    pinch: *const McWrapMesh,
    width: *const McWrapMesh,
) -> *mut McWrap {
    let Some(params) = (unsafe { params.as_ref() }) else {
        crate::set_error("no wrap parameters");
        return std::ptr::null_mut();
    };
    let Some((points, faces, uvs)) = (unsafe { read_mesh(cage) }) else {
        crate::set_error("the cage has no faces");
        return std::ptr::null_mut();
    };
    let collider = |m: *const McWrapMesh| unsafe { read_mesh(m) }.and_then(|(p, f, _)| triangle_bvh(p, &f));
    let inputs = Inputs { cage: Polys { points, faces, uvs }, snap: collider(snap), pinch: collider(pinch), width: collider(width) };
    match build(params, inputs) {
        Ok(mesh) => {
            let sizes = mesh.faces.iter().map(|f| f.len() as i32).collect();
            let corners = mesh.faces.iter().flatten().copied().collect();
            let material = vec![params.material_id.max(0); mesh.faces.len()];
            Box::into_raw(Box::new(McWrap { mesh, sizes, corners, material }))
        }
        Err(e) => {
            crate::set_error(e);
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `wrap` from `mc_wrap_build`; the pointers stay valid until `mc_wrap_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_wrap_result(
    wrap: *const McWrap,
    point_count: *mut i32,
    points: *mut *const f32,
    uvs: *mut *const f32,
    face_count: *mut i32,
    face_sizes: *mut *const i32,
    face_verts: *mut *const u32,
    face_material: *mut *const i32,
    face_smoothing: *mut *const u32,
) {
    let wrap = unsafe { &*wrap };
    unsafe {
        *point_count = wrap.mesh.points.len() as i32;
        *points = wrap.mesh.points.as_ptr().cast();
        *uvs = wrap.mesh.uvs.as_ptr().cast();
        *face_count = wrap.mesh.faces.len() as i32;
        *face_sizes = wrap.sizes.as_ptr();
        *face_verts = wrap.corners.as_ptr();
        *face_material = wrap.material.as_ptr();
        *face_smoothing = wrap.mesh.smoothing.as_ptr();
    }
}

/// # Safety
/// `wrap` from `mc_wrap_build` (or null), not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_wrap_free(wrap: *mut McWrap) {
    if !wrap.is_null() {
        drop(unsafe { Box::from_raw(wrap) });
    }
}

#[cfg(test)]
mod tests;
