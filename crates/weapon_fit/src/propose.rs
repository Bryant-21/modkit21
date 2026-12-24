//! First-guess fit spec for a new weapon against a vanilla base, from part names, connect points and
//! geometry. Every value says how it was found; nothing here is measured against the clips.

use std::collections::BTreeMap;

use glam::{Mat3, Vec3};
use image::RgbaImage;
use max_core::xform::{self, Tm};

use crate::parts::{NifModel, Part, bounds, point, principal_axis};
use crate::render::{Frame, Marker, PALETTE, RenderMesh, Sheet, View, WEAPON_COLOR, contact_sheet};
use crate::spec::{Align, FitSpec, Measure, PartBone};

const CONNECT_POINT: f32 = 0.85;
const NODE: f32 = 0.8;
const PART_NAME: f32 = 0.6;
const GEOMETRY: f32 = 0.25;

pub struct Candidate {
    pub position: Vec3,
    pub confidence: f32,
    pub source: String,
}

type Points = BTreeMap<&'static str, Candidate>;

fn name_has(name: &str, words: &[&str]) -> bool {
    let lower = name.to_ascii_lowercase();
    words.iter().any(|w| lower.contains(w))
}

const GRIP_WORDS: [&str; 2] = ["grip", "pistolgrip"];
const NOT_GRIP: [&str; 3] = ["fore", "carry", "charging"];
const FOREGRIP_WORDS: [&str; 4] = ["foregrip", "handguard", "forend", "forestock"];
const BARREL_WORDS: [&str; 3] = ["barrel", "muzzle", "flash"];
const FEED_WORDS: [&str; 7] = ["feed", "belt", "mag", "drum", "ammo", "cover", "clip"];
const SIGHT_WORDS: [&str; 4] = ["sight", "scope", "optic", "reticle"];

struct Placed<'a> {
    part: &'a Part,
    points: Vec<Vec3>,
}

fn placed<'a>(model: &'a NifModel, transform: &Tm) -> Vec<Placed<'a>> {
    model.parts.iter().map(|part| Placed { points: part.weapon_points().iter().map(|p| point(*p, transform)).collect(), part }).collect()
}

fn group_center(parts: &[&Placed<'_>]) -> Option<Vec3> {
    if parts.is_empty() {
        return None;
    }
    let (lo, hi) = bounds(parts.iter().flat_map(|p| p.points.iter().copied()));
    Some((lo + hi) * 0.5)
}

/// In Weapon-convention space: +Y forward, +Z up.
fn find_points(model: &NifModel, parts: &[Placed<'_>], transform: &Tm) -> Points {
    let mut out = Points::new();
    let connect = |names: &[&str]| model.connect_points.iter().find(|(n, _)| name_has(n, names)).map(|(n, p)| (n.clone(), point(*p, transform)));
    let node = |bone: &str| model.weapon_nodes.iter().find(|(n, _)| *n == bone).map(|(_, p)| point(*p, transform));
    let named = |words: &[&str], not: &[&str]| -> Vec<&Placed<'_>> { parts.iter().filter(|p| name_has(&p.part.name, words) && !name_has(&p.part.name, not)).collect() };
    let mut put = |key: &'static str, position: Vec3, confidence: f32, source: String| {
        out.insert(key, Candidate { position, confidence, source });
    };
    let all: Vec<Vec3> = parts.iter().flat_map(|p| p.points.iter().copied()).collect();
    let (lo, hi) = bounds(all.iter().copied());

    let barrels = named(&BARREL_WORDS, &[]);
    if let Some((n, p)) = connect(&["muzzle"]) {
        put("muzzle", p, CONNECT_POINT, format!("connect point {n}"));
    } else if !barrels.is_empty() {
        let tip = barrels.iter().flat_map(|p| p.points.iter()).copied().max_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or(hi);
        put("muzzle", tip, PART_NAME, format!("front of barrel-named mesh {}", barrels[0].part.name));
    } else {
        put("muzzle", Vec3::new((lo.x + hi.x) * 0.5, hi.y, (lo.z + hi.z) * 0.5), GEOMETRY, "front of the bounding box (geometry only)".into());
    }

    let grips = named(&GRIP_WORDS, &NOT_GRIP);
    let grip = if let Some((n, p)) = connect(&["p-grip"]) {
        put("pistol_grip", p, CONNECT_POINT, format!("connect point {n}"));
        p
    } else if let Some(center) = group_center(&grips) {
        put("pistol_grip", center, PART_NAME, format!("centre of grip-named mesh {}", grips[0].part.name));
        center
    } else {
        // Around the lowest vertex of the rear half: a stock's heel can win here, which is why this is weak.
        let middle = (lo.y + hi.y) * 0.5;
        let rear: Vec<Vec3> = all.iter().copied().filter(|p| p.y < middle).collect();
        let lowest = rear.iter().copied().min_by(|a, b| a.z.total_cmp(&b.z)).unwrap_or(lo);
        let low: Vec<Vec3> = rear.into_iter().filter(|p| (p.y - lowest.y).abs() < 4.0 && p.z < lowest.z + (hi.z - lo.z) * 0.25).collect();
        let position = low.iter().copied().sum::<Vec3>() / low.len().max(1) as f32;
        put("pistol_grip", position, GEOMETRY, "lowest stretch of the rear half (geometry only)".into());
        position
    };

    let triggers = named(&["trigger"], &[]);
    if let Some(p) = node("WeaponTrigger") {
        put("trigger", p, NODE, "WeaponTrigger node".into());
    } else if let Some(center) = group_center(&triggers) {
        put("trigger", center, PART_NAME, format!("trigger-named mesh {}", triggers[0].part.name));
    }

    let foregrips = named(&FOREGRIP_WORDS, &[]);
    if let Some(center) = group_center(&foregrips) {
        put("support_hand", center, PART_NAME, format!("centre of mesh {}", foregrips[0].part.name));
    } else {
        let muzzle = out_position(&barrels, hi.y);
        let y = grip.y + (muzzle - grip.y) * 0.45;
        let band: Vec<Vec3> = all.iter().copied().filter(|p| (p.y - y).abs() < 3.0).collect();
        if !band.is_empty() {
            let bottom = band.iter().map(|p| p.z).fold(f32::MAX, f32::min);
            let x = band.iter().map(|p| p.x).sum::<f32>() / band.len() as f32;
            put("support_hand", Vec3::new(x, y, bottom), GEOMETRY, "under the weapon 45% from grip to muzzle (geometry only)".into());
        }
    }

    let sights = named(&SIGHT_WORDS, &[]);
    if let Some((n, p)) = connect(&["scope", "sight"]) {
        put("sight_line", p, CONNECT_POINT, format!("connect point {n}"));
    } else if let Some(center) = group_center(&sights) {
        let top = sights.iter().flat_map(|p| p.points.iter().map(|v| v.z)).fold(f32::MIN, f32::max);
        put("sight_line", Vec3::new(center.x, center.y, top), PART_NAME, format!("top of sight-named mesh {}", sights[0].part.name));
    }

    let handles = named(&["charging", "cocking"], &[]);
    let bolts = named(&["bolt"], &[]);
    if let Some(center) = group_center(&handles) {
        put("charging_handle", center, PART_NAME, format!("mesh {}", handles[0].part.name));
    } else if let Some(center) = group_center(&bolts) {
        put("charging_handle", center, 0.4, format!("centre of bolt mesh {}: a real handle may be elsewhere", bolts[0].part.name));
    } else if let Some(p) = node("WeaponBolt") {
        put("charging_handle", p, 0.4, "WeaponBolt node: a real handle may be elsewhere".into());
    }

    let feeds = named(&FEED_WORDS, &[]);
    if let Some((n, p)) = connect(&["p-mag"]) {
        put("feed", p, CONNECT_POINT, format!("connect point {n}"));
    } else if let Some(p) = node("WeaponMagazine") {
        put("feed", p, NODE, "WeaponMagazine node".into());
    } else if let Some(center) = group_center(&feeds) {
        put("feed", center, PART_NAME, format!("mesh {}", feeds[0].part.name));
    }

    let bipods = named(&["bipod"], &[]);
    if let Some(center) = group_center(&bipods) {
        put("bipod", center, PART_NAME, format!("mesh {}", bipods[0].part.name));
    }
    out
}

fn out_position(barrels: &[&Placed<'_>], fallback: f32) -> f32 {
    barrels.iter().flat_map(|p| p.points.iter().map(|v| v.y)).fold(f32::MIN, f32::max).max(if barrels.is_empty() { fallback } else { f32::MIN })
}

/// Rotation taking the new weapon's axes to +Y forward, +Z up, and how sure that is.
fn orientation(model: &NifModel) -> (Mat3, f32, String) {
    let parts = placed(model, &xform::IDENTITY);
    let all: Vec<Vec3> = parts.iter().flat_map(|p| p.points.iter().copied()).collect();
    let center = all.iter().copied().sum::<Vec3>() / all.len().max(1) as f32;
    let mut forward = principal_axis(&all);
    let toward = |words: &[&str], not: &[&str]| -> Option<Vec3> {
        let found: Vec<&Placed<'_>> = parts.iter().filter(|p| name_has(&p.part.name, words) && !name_has(&p.part.name, not)).collect();
        group_center(&found)
    };
    let mut notes = Vec::new();
    let mut confidence = 0.3;
    if let Some(barrel) = toward(&BARREL_WORDS, &[]) {
        if (barrel - center).dot(forward) < 0.0 {
            forward = -forward;
        }
        confidence = 0.6;
        notes.push("forward from barrel-named meshes");
    } else if let Some(stock) = toward(&["stock", "butt"], &[]) {
        if (stock - center).dot(forward) > 0.0 {
            forward = -forward;
        }
        confidence = 0.5;
        notes.push("forward from stock-named meshes");
    } else {
        if forward.y < 0.0 {
            forward = -forward;
        }
        notes.push("forward is the longest axis, sign is a guess");
    }
    // Up: mesh evidence below or above the centre, else the NIF's +Z.
    let mut up_hint = Vec3::Z;
    if let Some(sight) = toward(&SIGHT_WORDS, &[]) {
        up_hint = sight - center;
        notes.push("up from sight-named meshes");
    } else if let Some(grip) = toward(&GRIP_WORDS, &NOT_GRIP) {
        up_hint = center - grip;
        notes.push("up from grip-named meshes");
    } else {
        confidence = f32::min(confidence, 0.3);
        notes.push("up is the NIF's +Z, a guess");
    }
    let forward = snap_to_axis(forward);
    let side = forward.cross(up_hint).normalize_or_zero();
    let side = snap_to_axis(if side == Vec3::ZERO { forward.cross(Vec3::X).normalize() } else { side });
    let up = side.cross(forward).normalize();
    // Rows are the weapon's axes, so the rotation sends (side, forward, up) to (+X, +Y, +Z).
    (Mat3::from_cols(side, forward, up).transpose(), confidence, notes.join("; "))
}

/// Weapons are modelled axis-aligned, and a principal axis tilts a few degrees with the mesh's mass.
fn snap_to_axis(v: Vec3) -> Vec3 {
    let largest = (0..3).max_by(|a, b| v[*a].abs().total_cmp(&v[*b].abs())).unwrap_or(0);
    let mut axis = Vec3::ZERO;
    axis[largest] = v[largest].signum();
    if v.dot(axis) > 15f32.to_radians().cos() { axis } else { v }
}

fn bone_for(mesh: &str) -> &'static str {
    let rules: [(&[&str], &'static str); 6] = [
        (&["trigger"], "WeaponTrigger"),
        (&["bolt", "charging"], "WeaponBolt"),
        (&["belt", "cover", "feedtray", "feed"], "WeaponExtra1"),
        (&["mag", "drum", "ammobox"], "WeaponMagazine"),
        (&["sight", "scope", "optic"], "WeaponOptics1"),
        (&["safety", "selector", "hammer"], "WeaponExtra2"),
    ];
    rules.iter().find(|(words, _)| name_has(mesh, words)).map_or("Weapon", |(_, bone)| bone)
}

pub struct Proposal {
    pub spec: FitSpec,
    pub image: RgbaImage,
}

/// `new_path` and `base_path` are stored in the spec as given.
pub fn propose(new_path: &str, base_path: &str) -> Result<Proposal, String> {
    let new = NifModel::load(new_path.as_ref()).map_err(|e| format!("{new_path}: {e}"))?;
    let base = NifModel::load(base_path.as_ref()).map_err(|e| format!("{base_path}: {e}"))?;
    let base_parts = placed(&base, &xform::IDENTITY);
    let base_points = find_points(&base, &base_parts, &xform::IDENTITY);

    let (rotation, orientation_confidence, note) = orientation(&new);
    let mut align = Align { confidence: orientation_confidence, note, ..Align::default() };
    align.set_rotation(rotation);
    let rotated = align.matrix();
    let rotated_parts = placed(&new, &rotated);
    let rotated_points = find_points(&new, &rotated_parts, &rotated);
    let translation = match (base_points.get("pistol_grip"), rotated_points.get("pistol_grip")) {
        (Some(b), Some(n)) => {
            align.note.push_str(&format!("; origin puts the new pistol grip on the base's (confidence {:.2})", b.confidence.min(n.confidence)));
            b.position - n.position
        }
        _ => {
            align.note.push_str("; origin centres the bounding boxes");
            let (lo_b, hi_b) = bounds(base_parts.iter().flat_map(|p| p.points.iter().copied()));
            let (lo_n, hi_n) = bounds(rotated_parts.iter().flat_map(|p| p.points.iter().copied()));
            (lo_b + hi_b - lo_n - hi_n) * 0.5
        }
    };
    align.translation = translation.to_array().map(|c| (c * 1000.0).round() / 1000.0 + 0.0);
    let (lo_b, hi_b) = bounds(base_parts.iter().flat_map(|p| p.points.iter().copied()));
    let (lo_n, hi_n) = bounds(rotated_parts.iter().flat_map(|p| p.points.iter().copied()));
    let length_ratio = (hi_n.y - lo_n.y) / (hi_b.y - lo_b.y).max(1e-3);
    if !(0.5..=2.0).contains(&length_ratio) {
        align.note.push_str(&format!("; new weapon is {length_ratio:.2}x the base length: check its units, scale stays 1"));
    }

    let matrix = align.matrix();
    let parts = placed(&new, &matrix);
    let new_points = find_points(&new, &parts, &matrix);
    let mut spec = FitSpec { base_nif: base_path.to_string(), new_nif: new_path.to_string(), align, ..FitSpec::default() };
    for key in ["pistol_grip", "trigger", "support_hand", "muzzle", "sight_line", "charging_handle", "feed", "bipod"] {
        let (b, n) = (base_points.get(key), new_points.get(key));
        spec.points.insert(
            key.to_string(),
            Measure {
                base: b.map(|c| c.position.to_array()),
                new: n.map(|c| c.position.to_array()),
                confidence: b.zip(n).map_or(0.0, |(a, c)| a.confidence.min(c.confidence)),
                source: format!("base: {}; new: {}", b.map_or("not found", |c| c.source.as_str()), n.map_or("not found", |c| c.source.as_str())),
            },
        );
    }
    let assigned: Vec<(&str, &str, &[Vec3])> = parts
        .iter()
        .map(|p| (p.part.name.as_str(), p.part.bone.filter(|b| *b != "Weapon").unwrap_or_else(|| bone_for(&p.part.name)), p.points.as_slice()))
        .collect();
    for (mesh, bone, _) in &assigned {
        spec.parts.push(PartBone { mesh: (*mesh).to_string(), bone: (*bone).to_string() });
    }
    spec.pivots.insert("Weapon".to_string(), Measure { base: Some([0.0; 3]), new: Some([0.0; 3]), confidence: 1.0, source: "the WEAPON root is the bone".into() });
    let mut grouped: BTreeMap<&str, Vec<Vec3>> = BTreeMap::new();
    for (_, bone, points) in &assigned {
        if *bone != "Weapon" {
            grouped.entry(bone).or_default().extend_from_slice(points);
        }
    }
    for (bone, points) in &grouped {
        let base_pivot = base.weapon_nodes.iter().find(|(n, _)| n == bone).map(|(_, p)| *p);
        let existing = new.weapon_nodes.iter().find(|(n, _)| n == bone).map(|(_, p)| point(*p, &matrix));
        let (lo, hi) = bounds(points.iter().copied());
        let (position, confidence, source) = match existing {
            Some(p) => (p, NODE, format!("{bone} node in the new NIF")),
            None => ((lo + hi) * 0.5, GEOMETRY, "centre of the assigned meshes: the real pivot is usually elsewhere".to_string()),
        };
        spec.pivots.insert((*bone).to_string(), Measure { base: base_pivot.map(|p| p.to_array()), new: Some(position.to_array()), confidence, source });
    }

    let markers = |points: &Points| -> Vec<Marker> { points.iter().map(|(k, c)| Marker { label: format!("{k} {:.2}", c.confidence), position: c.position, color: if c.confidence >= 0.5 { [0, 140, 60] } else { [220, 0, 0] }, small: false }).collect() };
    let mut legend: Vec<(String, [u8; 3])> = vec![("green marker: name or node evidence".into(), [0, 140, 60]), ("red marker: weak geometry guess".into(), [220, 0, 0])];
    let mut new_frame = Frame { label: "new (aligned)".into(), meshes: Vec::new(), markers: markers(&new_points), weapon: None, eye: None, hands: [None, None] };
    for (i, p) in parts.iter().enumerate() {
        let color = PALETTE[i % PALETTE.len()];
        new_frame.meshes.push(RenderMesh::new(color, &p.points, &p.part.triangles));
        legend.push((format!("{i} {} ({})", p.part.name, assigned[i].1), color));
    }
    let mut base_frame = Frame { label: "base".into(), meshes: Vec::new(), markers: markers(&base_points), weapon: None, eye: None, hands: [None, None] };
    for p in &base_parts {
        base_frame.meshes.push(RenderMesh::new(WEAPON_COLOR, &p.points, &p.part.triangles));
    }
    let title = format!("fit proposal: {new_path}");
    let image = contact_sheet(&Sheet { title: &title, frames: &[new_frame, base_frame], views: &[View::Side, View::Top, View::Front], legend: &legend, cell: None })?;
    Ok(Proposal { spec, image })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vanilla gun against itself: the alignment is identity and shape-based points agree exactly.
    #[test]
    fn a_weapon_proposed_against_itself_aligns_to_identity_when_extracted() {
        let Some(root) = std::env::var("FO4_EXTRACTED_DIR").ok() else { return };
        let nif = format!("{root}/meshes/weapons/machinegun/machinegun01.nif");
        if !std::path::Path::new(&nif).exists() {
            return;
        }
        let proposal = propose(&nif, &nif).unwrap();
        for (name, point) in &proposal.spec.points {
            if let Some(delta) = point.delta() {
                assert!(delta.length() < 0.01, "{name}: {delta}");
            }
        }
        assert!(proposal.spec.align.rotation_xyz_degrees.iter().all(|a| a.abs() < 0.5), "{:?}", proposal.spec.align);
        assert!(Vec3::from_array(proposal.spec.align.translation).length() < 0.01);
        assert_eq!(proposal.spec.parts.iter().find(|p| p.mesh == "MachineGunBolt:0").unwrap().bone, "WeaponBolt");
        assert!(proposal.spec.points["muzzle"].new.is_some());
    }
}
