use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use nif_core::model::{NifFile, NifValue};
use nif_core::operations::access::{array, field, field_num, structure, triangle, triangle_value, vec3_value};
use nif_core::skinning::fbx_export::export_nif_to_fbx;
use nif_core::skinning::importers::load_obj_geometry;

pub use nif_core::fbx_import::{import_fbx_scene, import_fbx_to_shape};

/// Writes `nif` to `output_path`, or next to `nif_path` as `.fbx`, or `export.fbx`.
pub fn export_fbx(nif: &NifFile, output_path: Option<&Path>, nif_path: Option<&Path>, include_skeleton: bool, include_weights: bool) -> Result<PathBuf, String> {
    let out = output_path.map(Path::to_path_buf).or_else(|| nif_path.map(|p| p.with_extension("fbx"))).unwrap_or_else(|| PathBuf::from("export.fbx"));
    let options = fbx_native::FbxExportOptions { include_skeleton, include_weights, ..Default::default() };
    export_nif_to_fbx(nif, &out, &options).map_err(|e| e.to_string())?;
    Ok(out)
}

fn shape_name(nif: &NifFile, block_id: usize) -> String {
    match nif.blocks[block_id].get_field("Name") {
        Some(NifValue::String(s)) if !s.is_empty() => s.clone(),
        Some(NifValue::Array(chars)) if !chars.is_empty() => chars.iter().filter_map(|c| if let NifValue::Char(s) | NifValue::String(s) = c { Some(s.as_str()) } else { None }).collect(),
        _ => format!("Shape_{block_id}"),
    }
}

/// OBJ text and triangle count for one BSTriShape (V flipped, 1-based faces).
pub fn shape_to_obj(nif: &NifFile, block_id: usize) -> Result<(String, usize), String> {
    let block = nif.get_block(block_id).ok_or_else(|| format!("Block {block_id} not found"))?;
    let vertices = array(block.get_field("Vertex Data"));
    if vertices.is_empty() {
        return Err(format!("Block {block_id} has no vertex data"));
    }
    let triangles = array(block.get_field("Triangles"));
    let name = shape_name(nif, block_id);
    let comp = |v: Option<&NifValue>, k| v.and_then(|v| field_num(v, k)).unwrap_or(0.0);
    let present = |v: Option<&NifValue>| matches!(v, Some(NifValue::Struct(f)) if !f.is_empty());
    let mut out = format!("# Exported from NIF Editor\n# Shape: {name} (block {block_id})\no {name}\n\n");
    for vd in vertices {
        let v = field(vd, "Vertex");
        let _ = writeln!(out, "v {:.6} {:.6} {:.6}", comp(v, "x"), comp(v, "y"), comp(v, "z"));
    }
    out.push('\n');
    let mut has_normals = false;
    for vd in vertices {
        let n = field(vd, "Normal");
        if present(n) {
            has_normals = true;
            let _ = writeln!(out, "vn {:.6} {:.6} {:.6}", comp(n, "x"), comp(n, "y"), comp(n, "z"));
        } else {
            out.push_str("vn 0.000000 0.000000 1.000000\n");
        }
    }
    out.push('\n');
    let mut has_uvs = false;
    for vd in vertices {
        let uv = field(vd, "UV");
        if present(uv) {
            has_uvs = true;
            let _ = writeln!(out, "vt {:.6} {:.6}", comp(uv, "u"), 1.0 - comp(uv, "v"));
        } else {
            out.push_str("vt 0.000000 0.000000\n");
        }
    }
    out.push('\n');
    for t in triangles {
        let [a, b, c] = triangle(t).unwrap_or([0; 3]).map(|i| i + 1);
        let _ = match (has_uvs, has_normals) {
            (true, true) => writeln!(out, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}"),
            (_, true) => writeln!(out, "f {a}//{a} {b}//{b} {c}//{c}"),
            _ => writeln!(out, "f {a} {b} {c}"),
        };
    }
    Ok((out, triangles.len()))
}

/// Writes the shape as OBJ; returns the triangle count.
pub fn export_shape_to_obj(nif: &NifFile, block_id: usize, path: &Path) -> Result<usize, String> {
    let (text, count) = shape_to_obj(nif, block_id)?;
    std::fs::write(path, text).map_err(|e| e.to_string())?;
    Ok(count)
}

/// Replaces a shape's vertices, normals, UVs and triangles from an OBJ; returns the vertex count.
pub fn import_obj_to_shape(nif: &mut NifFile, block_id: usize, path: &Path) -> Result<usize, String> {
    nif.get_block(block_id).ok_or_else(|| format!("Block {block_id} not found"))?;
    let geo = load_obj_geometry(path, true).map_err(|e| format!("Failed to import OBJ {}: {e}", path.display()))?;
    let vertex_data: Vec<NifValue> = geo
        .vertices
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let mut vd = vec![("Vertex", vec3_value(*v))];
            if let Some(n) = geo.normals.get(i) {
                vd.push(("Normal", vec3_value(*n)));
            }
            if let Some([u, v]) = geo.uvs.get(i) {
                vd.push(("UV", structure([("u", NifValue::Float(*u)), ("v", NifValue::Float(*v))])));
            }
            NifValue::Struct(vd.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
        })
        .collect();
    let count = vertex_data.len();
    let block = &mut nif.blocks[block_id];
    block.set_field("Vertex Data", NifValue::Array(vertex_data));
    block.set_field("Num Vertices", NifValue::UInt(count as u64));
    block.set_field("Num Triangles", NifValue::UInt(geo.triangles.len() as u64));
    block.set_field("Triangles", NifValue::Array(geo.triangles.iter().map(|t| triangle_value(t.map(i64::from))).collect()));
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obj_text_matches_baseline_golden() {
        let (Some(extracted), Some(parity)) = (std::env::var_os("FO4_EXTRACTED_DIR"), std::env::var_os("MK_PARITY_DIR")) else {
            eprintln!("skipped obj_text_matches_baseline_golden: FO4_EXTRACTED_DIR or MK_PARITY_DIR is not set");
            return;
        };
        let fixture = std::path::Path::new(&extracted).join("Meshes/Effects/ambient/beamsmoky01.nif");
        let golden_path = std::path::Path::new(&parity).join("a1/editor/obj_export/beamsmoky01_15.obj");
        let (Ok(nif), Ok(golden)) = (NifFile::load(&fixture), std::fs::read_to_string(&golden_path)) else {
            eprintln!("skipping: fixture or golden missing");
            return;
        };
        let (text, count) = shape_to_obj(&nif, 15).unwrap();
        assert_eq!(count, 32);
        assert_eq!(text, golden.replace("\r\n", "\n"));
    }

    #[test]
    fn obj_round_trip_and_errors() {
        let mut nif = NifFile::new("fo4");
        let shape = nif.add_block("BSTriShape", None);
        let vd = |p: [f64; 3], uv: [f64; 2]| structure([("Vertex", vec3_value(p)), ("Normal", vec3_value([0.0, 0.0, 1.0])), ("UV", structure([("u", NifValue::Float(uv[0])), ("v", NifValue::Float(uv[1]))]))]);
        nif.blocks[shape].set_field("Vertex Data", NifValue::Array(vec![vd([0.0; 3], [0.0, 0.0]), vd([1.0, 0.0, 0.0], [1.0, 0.25]), vd([0.0, 1.0, 0.0], [0.0, 1.0])]));
        nif.blocks[shape].set_field("Triangles", NifValue::Array(vec![triangle_value([0, 1, 2])]));
        let (text, _) = shape_to_obj(&nif, shape).unwrap();
        assert!(text.contains("o Shape_1\n") && text.contains("vt 1.000000 0.750000\n") && text.ends_with("f 1/1/1 2/2/2 3/3/3\n"));

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("s.obj");
        assert_eq!(export_shape_to_obj(&nif, shape, &path), Ok(1));
        let other = nif.add_block("BSTriShape", None);
        assert_eq!(import_obj_to_shape(&mut nif, other, &path), Ok(3));
        assert_eq!(shape_to_obj(&nif, other).unwrap().0.replace("Shape_2 (block 2)", "Shape_1 (block 1)").replace("o Shape_2", "o Shape_1"), text);
        assert_eq!(shape_to_obj(&nif, 0).unwrap_err(), "Block 0 has no vertex data");
        assert!(import_obj_to_shape(&mut nif, 9, &path).is_err());
    }
}
