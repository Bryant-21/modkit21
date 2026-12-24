//! The native reader stores `Bone Weights` (floats) and `Bone Indices` side by side and the library's
//! `SkinData` names the per-triangle ids `segment_ids`; these helpers read and write that native vertex
//! layout.

use nif_core_native::model::{NifFile, NifValue};
use nif_core_native::skinning::partitions::{assign_partitions_from_bones, assign_partitions_from_reference};
use nif_core_native::skinning::reference_body::{extract_skin_data_from_nif_path, load_reference_body};
pub use nif_core_native::skinning::shape_skin::validate_weights;
use nif_core_native::skinning::shape_skin::{extract, find_shape};
use nif_core_native::skinning::{SkinData, np_sum_f32, normalize_weights, transfer_weights};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;


fn write_back(nif: &mut NifFile, block_id: usize, sd: &SkinData) {
    let Some(NifValue::Array(vertex_data)) = nif.blocks[block_id].get_field_mut("Vertex Data") else { return };
    for (i, vertex) in vertex_data.iter_mut().enumerate().take(sd.num_vertices()) {
        let NifValue::Struct(fields) = vertex else { continue };
        let slot = |row: usize| -> (NifValue, NifValue) {
            let weights = (0..4).map(|j| NifValue::Float(f64::from(sd.weights[row].get(j).copied().unwrap_or(0.0)))).collect();
            let indices = (0..4).map(|j| NifValue::UInt(sd.bone_indices[row].get(j).copied().unwrap_or(0).max(0) as u64)).collect();
            (NifValue::Array(weights), NifValue::Array(indices))
        };
        let (weights, indices) = slot(i);
        fields.insert("Bone Weights".to_string(), weights);
        fields.insert("Bone Indices".to_string(), indices);
    }
}

fn histogram(ids: &[i32]) -> Value {
    let mut counts: BTreeMap<i32, u64> = BTreeMap::new();
    for id in ids {
        *counts.entry(*id).or_default() += 1;
    }
    Value::Object(counts.into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<Map<_, _>>())
}

fn stats_json(stats: &nif_core_native::skinning::TransferStats) -> Value {
    let mut map = Map::new();
    map.insert("method".into(), json!(stats.method));
    map.insert("transferred".into(), json!(stats.transferred));
    map.insert("fallback_count".into(), json!(stats.fallback_count));
    if let Some(threshold) = stats.fallback_threshold {
        map.insert("fallback_threshold".into(), json!(threshold));
    }
    Value::Object(map)
}

fn reference_skin(reference_path: &str, game: &str, gender: &str) -> Result<SkinData, String> {
    if !reference_path.is_empty() {
        return extract_skin_data_from_nif_path(Path::new(reference_path)).map_err(|e| e.to_string());
    }
    let env_key = format!("{}_EXTRACTED_DIR", game.to_uppercase());
    let extracted = std::env::var(&env_key).unwrap_or_default();
    if extracted.is_empty() {
        return Err(format!("No reference_path provided and {env_key} not set in environment or .env"));
    }
    load_reference_body(Path::new(&extracted), game, "human", gender, None).map_err(|e| e.to_string())
}

pub fn auto_skin(
    nif: &mut NifFile,
    shape_id: i64,
    reference_path: &str,
    method: &str,
    game: &str,
    gender: &str,
) -> Result<Value, String> {
    let block_id = find_shape(nif, shape_id)?;
    let target = extract(nif, &nif.blocks[block_id])?;
    let reference = reference_skin(reference_path, game, gender)?;
    let (weights, bone_indices, stats) = transfer_weights(&reference, &target.vertices, method, 10.0, 0.0);
    let (weights, bone_indices, normalized) = normalize_weights(&weights, &bone_indices, 4, &HashSet::new());
    let mut skinned = SkinData {
        vertices: target.vertices.clone(),
        triangles: target.triangles.clone(),
        normals: target.normals.clone(),
        uvs: target.uvs.clone(),
        bone_names: reference.bone_names.clone(),
        weights,
        bone_indices,
        segment_ids: vec![-1; target.num_triangles()],
        max_bones_per_vertex: 4,
        ..SkinData::default()
    };
    skinned.segment_ids = assign_partitions_from_bones(&skinned);
    write_back(nif, block_id, &skinned);
    let zero_weight = skinned.weights.iter().filter(|row| np_sum_f32(row) < 1e-6).count();
    Ok(json!({
        "vertices": target.num_vertices(),
        "triangles": target.num_triangles(),
        "bones_transferred": reference.bone_names.len(),
        "transfer_stats": stats_json(&stats),
        "normalized_vertices": normalized,
        "zero_weight_vertices": zero_weight,
        "partition_summary": histogram(&skinned.segment_ids),
    }))
}

pub fn transfer(
    source: &NifFile,
    source_shape: i64,
    target: &mut NifFile,
    target_shape: i64,
    method: &str,
    search_radius: f64,
) -> Result<Value, String> {
    let source_id = find_shape(source, source_shape)?;
    let target_id = find_shape(target, target_shape)?;
    let source_sd = extract(source, &source.blocks[source_id])?;
    let target_sd = extract(target, &target.blocks[target_id])?;
    let (weights, bone_indices, stats) = transfer_weights(&source_sd, &target_sd.vertices, method, search_radius, 0.0);
    let result = SkinData {
        vertices: target_sd.vertices.clone(),
        weights: weights.clone(),
        bone_indices: bone_indices.clone(),
        ..SkinData::default()
    };
    write_back(target, target_id, &result);

    let mut bone_stats = Map::new();
    for (bone, name) in source_sd.bone_names.iter().enumerate() {
        let selected: Vec<f32> = weights
            .iter()
            .zip(&bone_indices)
            .flat_map(|(row, indices)| row.iter().zip(indices).filter(|(_, bi)| **bi == bone as i32).map(|(w, _)| *w))
            .collect();
        if selected.is_empty() {
            continue;
        }
        let positive: Vec<f32> = selected.iter().copied().filter(|w| *w > 0.0).collect();
        let average = if positive.is_empty() { 0.0 } else { f64::from(np_sum_f32(&positive) / positive.len() as f32) };
        bone_stats.insert(name.clone(), json!({"vertex_count": positive.len(), "avg_weight": average}));
    }
    Ok(json!({
        "transfer_stats": stats_json(&stats),
        "target_vertices": target_sd.num_vertices(),
        "bone_stats": bone_stats,
    }))
}

pub fn partitions(nif: &NifFile, shape_id: i64, reference_path: &str, method: &str) -> Result<Value, String> {
    let block_id = find_shape(nif, shape_id)?;
    let sd = extract(nif, &nif.blocks[block_id])?;
    let ids = if method == "from_reference" {
        if reference_path.is_empty() {
            return Err("reference_path is required for 'from_reference' method".to_string());
        }
        let reference = extract_skin_data_from_nif_path(Path::new(reference_path)).map_err(|e| e.to_string())?;
        assign_partitions_from_reference(&sd, &reference)
    } else {
        assign_partitions_from_bones(&sd)
    };
    Ok(json!({"total_triangles": sd.num_triangles(), "partition_map": histogram(&ids), "method": method}))
}

pub fn normalize(nif: &mut NifFile, shape_id: i64, max_bones: usize) -> Result<Value, String> {
    let block_id = find_shape(nif, shape_id)?;
    let sd = extract(nif, &nif.blocks[block_id])?;
    let (weights, bone_indices, modified) = normalize_weights(&sd.weights, &sd.bone_indices, max_bones, &HashSet::new());
    let result = SkinData { vertices: sd.vertices.clone(), weights, bone_indices, ..SkinData::default() };
    write_back(nif, block_id, &result);
    Ok(json!({"total_vertices": sd.num_vertices(), "modified_vertices": modified, "max_bones": max_bones}))
}
