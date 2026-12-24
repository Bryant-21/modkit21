//! Moved cloth particles: the blob data derived from the rest pose (link lengths, bend weights, the
//! skinned reference vertices and the bones riding sim triangles), rewritten only where a particle moved.

use havok_native::cloth::{bake, rig};
use havok_native::hkx::HkxFile;
use havok_native::hkx::types::HkxValue;

use crate::nif_cloth::{MOVE_TOLERANCE, cloth_operators, index, items, member, member_mut, move_operators, number, pointers, set_number};

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn distance(a: P, b: P) -> f64 {
    dot(sub(a, b), sub(a, b)).sqrt()
}

fn scale_links(hkx: &mut HkxFile, set: usize, old: &[P], new: &[P], moved: &[bool]) {
    let Some(HkxValue::Array(links)) = member_mut(&mut hkx.objects_mut()[set].members, "links") else { return };
    for link in links.iter_mut() {
        let HkxValue::Object(m) = link else { continue };
        let (a, b) = (index(member(m, "particleA").unwrap()), index(member(m, "particleB").unwrap()));
        if !(moved[a] || moved[b]) {
            continue;
        }
        let (before, after) = (distance(old[a], old[b]), distance(new[a], new[b]));
        for field in ["restLength", "bendMinLength", "stretchMaxLength", "compressionLength", "stretchLength"] {
            if let Some(slot) = member_mut(m, field) {
                let v = number(Some(slot));
                set_number(slot, if before > 1e-9 { v * (after / before) as f32 } else { after as f32 });
            }
        }
    }
}

fn rebuild_bend_links(hkx: &mut HkxFile, set: usize, new: &[P], moved: &[bool]) {
    let Some(HkxValue::Array(links)) = member_mut(&mut hkx.objects_mut()[set].members, "links") else { return };
    for link in links.iter_mut() {
        let HkxValue::Object(m) = link else { continue };
        let at = |name: &str| index(member(m, name).unwrap());
        let ids = [at("particleA"), at("particleB"), at("particleC"), at("particleD")];
        if !ids.iter().any(|&p| moved[p]) {
            continue;
        }
        let (w, curvature) = bake::bend_link_rest(new[ids[0]], new[ids[1]], new[ids[2]], new[ids[3]]);
        for (name, value) in ["weightA", "weightB", "weightC", "weightD"].into_iter().zip(w) {
            set_number(member_mut(m, name).unwrap(), value as f32);
        }
        set_number(member_mut(m, "restCurvature").unwrap(), curvature as f32);
    }
}

/// Skinned scratch vertices at a moved particle's old position take its new one, or the particle
/// would snap back: fixed particles copy them and local ranges measure from them. Returns the
/// particles that found no vertex.
fn move_skin_vertices(hkx: &mut HkxFile, s: usize, old: &[P], new: &[P], moved: &[bool]) -> Vec<usize> {
    let buffer = move_operators(hkx, s).first().map_or(0, |&o| number(member(&hkx.objects()[o].members, "refBufferIdx")) as u32);
    let mut found = vec![false; old.len()];
    for op in cloth_operators(hkx, "hclObjectSpaceSkinPNOperator") {
        if number(member(&hkx.objects()[op].members, "outputBufferIndex")) as u32 != buffer {
            continue;
        }
        let Some(HkxValue::Array(blocks)) = member_mut(&mut hkx.objects_mut()[op].members, "localPNs") else { continue };
        for block in blocks.iter_mut() {
            let HkxValue::Object(m) = block else { continue };
            let Some(HkxValue::Array(lanes)) = member_mut(m, "localPosition") else { continue };
            for lane in lanes.chunks_exact_mut(4) {
                let packed: [i16; 4] = std::array::from_fn(|i| number(Some(&lane[i])) as i16);
                let v = rig::unpack_vector(packed);
                let step = v.iter().fold(0.0f64, |a, x| a.max(x.abs())) / 16384.0;
                for p in (0..old.len()).filter(|&p| moved[p]) {
                    if distance(v, old[p]) <= (step * 2.0).max(1.0 / 128.0) {
                        found[p] = true;
                        for (slot, value) in lane.iter_mut().zip(rig::pack_vector(new[p])) {
                            *slot = HkxValue::I16(value);
                        }
                        break;
                    }
                }
            }
        }
    }
    (0..old.len()).filter(|&p| moved[p] && !found[p]).collect()
}

/// Bones riding a triangle a moved particle belongs to keep their bind pose:
/// `local' = frame'^-1 * frame * local`.
fn reseat_bones(hkx: &mut HkxFile, sim: usize, old: &[P], new: &[P], moved: &[bool]) {
    let triangles: Vec<usize> = items(member(&hkx.objects()[sim].members, "triangleIndices")).iter().map(index).collect();
    for op in cloth_operators(hkx, "hclSimpleMeshBoneDeformOperator") {
        let offsets: Vec<usize> = items(member(&hkx.objects()[op].members, "triangleBonePairs")).iter().map(|p| number(p.as_object_members().and_then(|m| member(m, "triangleOffset"))) as usize / 2).collect();
        let Some(HkxValue::Array(locals)) = member_mut(&mut hkx.objects_mut()[op].members, "localBoneTransforms") else { continue };
        for (first, local) in offsets.into_iter().zip(locals.iter_mut()) {
            let (Some(tri), HkxValue::F32List(values)) = (triangles.get(first..first + 3), local) else { continue };
            let Ok(cols) = <[f32; 16]>::try_from(values.as_slice()) else { continue };
            if !tri.iter().any(|&p| moved[p]) {
                continue;
            }
            let frame = |pose: &[P]| rig::triangle_frame(pose[tri[0]], pose[tri[1]], pose[tri[2]]);
            let Some(inverse) = rig::invert_affine(&frame(new)) else { continue };
            *values = rig::to_havok(&rig::mul(&inverse, &rig::mul(&frame(old), &rig::from_havok(&cols))));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn apply(hkx: &mut HkxFile, s: usize, sim: usize, old: &[[f32; 3]], new: &[[f32; 3]], fixed: &[bool], name: &str, warnings: &mut Vec<String>) -> bool {
    let moved: Vec<bool> = old.iter().zip(new).map(|(a, b)| (0..3).any(|k| (a[k] - b[k]).abs() > MOVE_TOLERANCE)).collect();
    if !moved.contains(&true) {
        return false;
    }
    let (old_p, new_p): (Vec<P>, Vec<P>) = (old.iter().map(|p| p.map(f64::from)).collect(), new.iter().map(|p| p.map(f64::from)).collect());
    let pose = pointers(member(&hkx.objects()[sim].members, "simClothPoses")).first().copied();
    if let Some(HkxValue::Array(positions)) = pose.and_then(|p| member_mut(&mut hkx.objects_mut()[p].members, "positions")) {
        for (p, slot) in positions.iter_mut().enumerate().filter(|(p, _)| moved[*p]) {
            if let HkxValue::F32List(v) = slot {
                v[..3].copy_from_slice(&new[p]);
            }
        }
    }
    for set in pointers(member(&hkx.objects()[sim].members, "staticConstraintSets")) {
        match hkx.objects()[set].class_name.as_str() {
            "hclStandardLinkConstraintSet" | "hclStretchLinkConstraintSet" | "hclBendLinkConstraintSet" | "hclCompressibleLinkConstraintSet" => scale_links(hkx, set, &old_p, &new_p, &moved),
            "hclBendStiffnessConstraintSet" => rebuild_bend_links(hkx, set, &new_p, &moved),
            "hclLocalRangeConstraintSet" => {}
            other => warnings.push(format!("{name}: {other} keeps the old rest pose")),
        }
    }
    let missing = move_skin_vertices(hkx, s, &old_p, &new_p, &moved);
    if let Some(p) = missing.into_iter().find(|&p| fixed[p]) {
        warnings.push(format!("{name}: fixed particle {p} has no skinned vertex at its old position, it will snap back in game"));
    }
    if crate::nif_cloth::sim_objects(hkx).len() == 1 {
        reseat_bones(hkx, sim, &old_p, &new_p, &moved);
    } else {
        warnings.push(format!("{name}: several sim cloths share the bone-driving triangles, bones keep their old offsets"));
    }
    true
}
