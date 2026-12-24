//! NiPointLight / NiCamera nodes as real Max lights and cameras: the object parameters that come
//! from their `light_*` / `camera_*` props, and the prop updates when those parameters were edited
//! in Max. Parameters that still match keep the props exact.

use std::ffi::{CStr, CString, c_char};

use crate::scene_fields::{get, props_of};

fn floats(props: &[(String, String)], key: &str) -> Option<Vec<f32>> {
    get(props, key).map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
}

const LIGHT: i32 = 1;
const CAMERA: i32 = 2;

/// Gamebryo stores the frustum at unit distance: width = right - left = 2 tan(fov / 2).
fn fov_of(frustum: &[f32]) -> f32 {
    2.0 * ((frustum[1] - frustum[0]) / 2.0).atan()
}

/// 1 = light, out `[r, g, b, dimmer]`; 2 = camera, out `[fov radians, near, far, orthographic]`; 0 = neither.
pub fn object_params(buffer: &str) -> (i32, [f32; 4]) {
    let props = props_of(buffer);
    match get(&props, "nif_type") {
        Some("NiPointLight") => {
            let color = floats(&props, "light_diffuse").filter(|c| c.len() >= 3).unwrap_or(vec![1.0; 3]);
            let dimmer = floats(&props, "light_dimmer").and_then(|d| d.first().copied()).unwrap_or(1.0);
            (LIGHT, [color[0], color[1], color[2], dimmer])
        }
        Some("NiCamera") => {
            let frustum = floats(&props, "camera_frustum").filter(|f| f.len() >= 6).unwrap_or_else(|| default_frustum(1.0, 5000.0));
            let ortho = floats(&props, "camera_orthographic").and_then(|o| o.first().copied()).unwrap_or(0.0);
            (CAMERA, [fov_of(&frustum), frustum[4], frustum[5], ortho])
        }
        _ => (0, [0.0; 4]),
    }
}

fn default_frustum(near: f32, far: f32) -> Vec<f32> {
    let half = 45.0f32.to_radians().tan();
    vec![-half, half, 0.75 * half, -0.75 * half, near, far]
}

fn join(values: &[f32]) -> String {
    values.iter().map(f32::to_string).collect::<Vec<_>>().join(",")
}

fn differs(a: f32, b: f32) -> bool {
    (a - b).abs() > 1e-4 * (1.0 + b.abs())
}

/// `key\tvalue` lines for the props the object's parameters change. `mask` bit 0: colour / FOV,
/// bit 1: dimmer / clip planes (cleared when the parameter is keyed in Max, so a key value never
/// overwrites the static prop).
pub fn updates(buffer: &str, values: [f32; 4], mask: i32) -> String {
    let props = props_of(buffer);
    let (kind, current) = object_params(buffer);
    let mut out = String::new();
    let mut add = |key: &str, value: String| out.push_str(&format!("{key}\t{value}\n"));
    if kind == LIGHT {
        if mask & 1 != 0 && (get(&props, "light_diffuse").is_none() || (0..3).any(|i| differs(values[i], current[i]))) {
            add("light_diffuse", join(&values[..3]));
        }
        if mask & 2 != 0 && (get(&props, "light_dimmer").is_none() || differs(values[3], current[3])) {
            add("light_dimmer", values[3].to_string());
        }
    } else if kind == CAMERA {
        let stored = floats(&props, "camera_frustum").filter(|f| f.len() >= 6);
        let fov_changed = mask & 1 != 0 && (stored.is_none() || differs(values[0], current[0]));
        let clip_changed = mask & 2 != 0 && (stored.is_none() || differs(values[1], current[1]) || differs(values[2], current[2]));
        if fov_changed || clip_changed {
            let mut frustum = stored.unwrap_or_else(|| default_frustum(values[1], values[2]));
            if fov_changed {
                let scale = (values[0] / 2.0).tan() / (current[0] / 2.0).tan();
                frustum[..4].iter_mut().for_each(|f| *f *= scale);
            }
            if clip_changed {
                frustum[4] = values[1];
                frustum[5] = values[2];
            }
            add("camera_frustum", join(&frustum));
        }
    }
    out
}

fn c_text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

/// See `object_params`.
///
/// # Safety
/// `props` NULL or NUL-terminated UTF-8; `out` 4 floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_object_params(props: *const c_char, out: *mut f32) -> i32 {
    let (kind, values) = object_params(&c_text(props));
    unsafe { std::slice::from_raw_parts_mut(out, 4) }.copy_from_slice(&values);
    kind
}

/// See `updates`; free with `mc_string_free`.
///
/// # Safety
/// `props` NULL or NUL-terminated UTF-8; `values` 4 floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_object_updates(props: *const c_char, values: *const f32, mask: i32) -> *mut c_char {
    let v = unsafe { std::slice::from_raw_parts(values, 4) };
    CString::new(updates(&c_text(props), [v[0], v[1], v[2], v[3]], mask)).unwrap_or_default().into_raw()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unedited_objects_change_nothing_and_edits_reach_the_props() {
        let camera = "nif_type=NiCamera\r\ncamera_frustum=-0.700207531452179,0.700207531452179,0.5251556634902954,-0.5251556634902954,1,5000";
        let (kind, params) = object_params(camera);
        assert_eq!(kind, CAMERA);
        assert!((params[0].to_degrees() - 70.0).abs() < 0.01, "{params:?}");
        assert_eq!(updates(camera, params, 3), "");
        let narrower = updates(camera, [35f32.to_radians(), 1.0, 8000.0, 0.0], 3);
        let frustum: Vec<f32> = narrower.trim().split('\t').nth(1).unwrap().split(',').map(|n| n.parse().unwrap()).collect();
        assert!((fov_of(&frustum).to_degrees() - 35.0).abs() < 0.01 && frustum[5] == 8000.0, "{frustum:?}");
        assert!((frustum[2] / frustum[1] - 0.75).abs() < 1e-3, "the aspect stays");

        let light = "nif_type=NiPointLight\r\nlight_diffuse=0.25,0.5,1\r\nlight_dimmer=2";
        let (kind, params) = object_params(light);
        assert_eq!((kind, params), (LIGHT, [0.25, 0.5, 1.0, 2.0]));
        assert_eq!(updates(light, params, 3), "");
        assert_eq!(updates(light, [1.0, 0.5, 1.0, 3.0], 3), "light_diffuse\t1,0.5,1\nlight_dimmer\t3\n");
        assert_eq!(updates(light, [1.0, 0.5, 1.0, 3.0], 0), "", "keyed parameters are not read back");

        let (_, defaults) = object_params("nif_type=NiPointLight");
        assert_eq!(defaults, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(updates("nif_type=NiPointLight", defaults, 3), "light_diffuse\t1,1,1\nlight_dimmer\t1\n");
        assert!(updates("nif_type=NiCamera", [1.0, 2.0, 50.0, 0.0], 3).starts_with("camera_frustum\t"));
    }
}
