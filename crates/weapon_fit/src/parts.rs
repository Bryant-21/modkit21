//! A NIF as named parts: mesh geometry, which `Weapon*` bone each part follows, and the measured
//! numbers (`inspect`, render JSON). Weapon space is the `WEAPON` node's frame, which sits on the
//! actor's `Weapon` bone in game.

use glam::{Mat3, Vec3};
use max_core::nif_import::read_scene;
use max_core::xform::{self, Tm};
use serde_json::{Value, json};

pub const WEAPON_BONES: [&str; 14] = [
    "Weapon",
    "WeaponBolt",
    "WeaponExtra1",
    "WeaponExtra2",
    "WeaponExtra3",
    "WeaponMagazine",
    "WeaponMagazineChild1",
    "WeaponMagazineChild2",
    "WeaponMagazineChild3",
    "WeaponMagazineChild4",
    "WeaponMagazineChild5",
    "WeaponOptics1",
    "WeaponOptics2",
    "WeaponTrigger",
];

pub fn weapon_bone(name: &str) -> Option<&'static str> {
    WEAPON_BONES.iter().find(|b| b.eq_ignore_ascii_case(name)).copied()
}

pub struct Skinning {
    pub bones: Vec<String>,
    /// Shape space to each bone's space.
    pub to_bone: Vec<Tm>,
    pub indices: Vec<[u32; 4]>,
    pub weights: Vec<[f32; 4]>,
}

pub struct Part {
    pub name: String,
    /// Nearest `Weapon*` node at or above the mesh; `None` when the NIF has none.
    pub bone: Option<&'static str>,
    /// Mesh space to the anchor bone's space.
    pub bone_local: Tm,
    /// Mesh space to Weapon space.
    pub weapon_local: Tm,
    pub vertices: Vec<Vec3>,
    /// Per vertex, the NIF's own UV (V down the texture); empty when the shape has none.
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
    pub material: String,
    /// Data-relative diffuse texture (`textures/...`); empty unless the model was loaded with a data folder
    /// that has its material, or the NIF names the texture itself.
    pub diffuse: String,
    pub skin: Option<Skinning>,
}

pub struct NifModel {
    pub parts: Vec<Part>,
    /// `P-*` connect points in Weapon space.
    pub connect_points: Vec<(String, Vec3)>,
    /// `Weapon*` nodes present in the NIF and their Weapon-space positions.
    pub weapon_nodes: Vec<(&'static str, Vec3)>,
    pub warnings: Vec<String>,
}

pub fn point(p: Vec3, tm: &Tm) -> Vec3 {
    let (x, y, z) = (f64::from(p.x), f64::from(p.y), f64::from(p.z));
    Vec3::new(
        (x * tm[0][0] + y * tm[1][0] + z * tm[2][0] + tm[3][0]) as f32,
        (x * tm[0][1] + y * tm[1][1] + z * tm[2][1] + tm[3][1]) as f32,
        (x * tm[0][2] + y * tm[1][2] + z * tm[2][2] + tm[3][2]) as f32,
    )
}

/// Row-vector matrix (`p * M`) for a column-vector rotation, uniform scale and translation.
pub fn compose(rotation: Mat3, translation: Vec3, scale: f32) -> Tm {
    let mut tm = xform::IDENTITY;
    for r in 0..3 {
        let row = rotation.col(r) * scale;
        tm[r] = [f64::from(row.x), f64::from(row.y), f64::from(row.z)];
    }
    tm[3] = [f64::from(translation.x), f64::from(translation.y), f64::from(translation.z)];
    tm
}

fn is_connect_point(props: &[(String, String)]) -> bool {
    props.iter().any(|(k, v)| k == "nif_type" && v == "BSConnectPoint::Parents")
}

impl NifModel {
    pub fn load(path: &std::path::Path) -> Result<NifModel, String> {
        Self::load_with_data(path, "")
    }

    /// `data_dir` (`;`-separated Data folders, loose or BA2) resolves each mesh's material, and so its diffuse.
    pub fn load_with_data(path: &std::path::Path, data_dir: &str) -> Result<NifModel, String> {
        Self::read(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?, data_dir)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<NifModel, String> {
        Self::read(bytes, "")
    }

    fn read(bytes: &[u8], data_dir: &str) -> Result<NifModel, String> {
        let scene = read_scene(bytes, data_dir)?;
        let mut world: Vec<Tm> = Vec::with_capacity(scene.nodes.len());
        for node in &scene.nodes {
            let parent = node.parent.map_or(xform::IDENTITY, |p| world[p]);
            world.push(xform::mul(&node.local, &parent));
        }
        let weapon_inverse = scene
            .nodes
            .iter()
            .position(|n| weapon_bone(&n.name) == Some("Weapon"))
            .map_or(xform::IDENTITY, |i| xform::inverse(&world[i]));

        // Parents precede children, so each node's anchor builds on its parent's.
        let mut anchors: Vec<(Option<&'static str>, Tm)> = Vec::with_capacity(scene.nodes.len());
        let (mut parts, mut connect_points, mut weapon_nodes) = (Vec::new(), Vec::new(), Vec::new());
        for (index, node) in scene.nodes.iter().enumerate() {
            let inherited = node.parent.map_or((None, xform::IDENTITY), |p| anchors[p]);
            let anchor = match weapon_bone(&node.name).filter(|_| node.mesh.is_none()) {
                Some(bone) => (Some(bone), xform::IDENTITY),
                None => (inherited.0, xform::mul(&node.local, &inherited.1)),
            };
            anchors.push(anchor);
            let in_weapon = xform::mul(&world[index], &weapon_inverse);
            if let Some(bone) = weapon_bone(&node.name).filter(|_| node.mesh.is_none()) {
                weapon_nodes.push((bone, point(Vec3::ZERO, &in_weapon)));
            }
            if is_connect_point(&node.props) {
                connect_points.push((node.name.clone(), point(Vec3::ZERO, &in_weapon)));
            }
            let collision = node.props.iter().any(|(k, _)| k == max_core::nif_collision::SHAPE_PROP);
            let Some(mesh) = node.mesh.as_ref().filter(|m| !collision && !node.hidden && !m.triangles.is_empty()) else { continue };
            let skin = mesh.skin.as_ref().map(|s| Skinning {
                bones: s.bones.iter().map(|b| scene.nodes[*b].name.clone()).collect(),
                to_bone: s.bind.iter().map(xform::inverse).collect(),
                indices: s.indices.clone(),
                weights: s.weights.clone(),
            });
            let material = node.material.and_then(|m| scene.materials.get(m));
            parts.push(Part {
                name: node.name.clone(),
                bone: anchor.0,
                bone_local: anchor.1,
                weapon_local: in_weapon,
                vertices: mesh.vertices.iter().map(|v| Vec3::from_array(*v)).collect(),
                // read_scene flips V for Max.
                uvs: mesh.uvs.iter().map(|[u, v]| [*u, 1.0 - *v]).collect(),
                triangles: mesh.triangles.clone(),
                material: material.map_or(String::new(), |m| m.name.clone()),
                diffuse: material.map_or(String::new(), |m| m.diffuse.clone()),
                skin,
            });
        }
        if parts.is_empty() {
            return Err("the NIF has no meshes".into());
        }
        Ok(NifModel { parts, connect_points, weapon_nodes, warnings: scene.warnings })
    }

    pub fn report(&self) -> Value {
        json!({
            "parts": self.parts.iter().enumerate().map(|(i, p)| p.report(i)).collect::<Vec<_>>(),
            "connect_points": self.connect_points.iter().map(|(n, p)| json!({"name": n, "position": round3(*p)})).collect::<Vec<_>>(),
            "weapon_nodes": self.weapon_nodes.iter().map(|(n, p)| json!({"name": n, "position": round3(*p)})).collect::<Vec<_>>(),
            "warnings": self.warnings,
        })
    }
}

pub fn round3(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z].map(|c| (c * 1000.0).round() / 1000.0 + 0.0)
}

pub fn bounds(points: impl IntoIterator<Item = Vec3>) -> (Vec3, Vec3) {
    points.into_iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)))
}

/// Unit axis of largest spread, by power iteration on the covariance; the sign is arbitrary but stable.
pub fn principal_axis(points: &[Vec3]) -> Vec3 {
    let center = points.iter().copied().sum::<Vec3>() / points.len().max(1) as f32;
    let mut covariance = Mat3::ZERO;
    for p in points {
        let d = *p - center;
        covariance += Mat3::from_cols(d * d.x, d * d.y, d * d.z);
    }
    let mut axis = Vec3::new(0.577, 0.578, 0.579);
    for _ in 0..64 {
        let next = covariance * axis;
        if next.length_squared() < 1e-12 {
            return Vec3::X;
        }
        axis = next.normalize();
    }
    let largest = (0..3).max_by(|a, b| axis[*a].abs().total_cmp(&axis[*b].abs())).unwrap_or(0);
    if axis[largest] < 0.0 { -axis } else { axis }
}

impl Part {
    /// Vertices in Weapon space (NIF rest pose).
    pub fn weapon_points(&self) -> Vec<Vec3> {
        self.vertices.iter().map(|v| point(*v, &self.weapon_local)).collect()
    }

    pub fn report(&self, index: usize) -> Value {
        let points = self.weapon_points();
        let (lo, hi) = bounds(points.iter().copied());
        json!({
            "index": index,
            "name": self.name,
            "bone": self.bone,
            "vertices": self.vertices.len(),
            "triangles": self.triangles.len(),
            "bbox": {"min": round3(lo), "max": round3(hi)},
            "center": round3((lo + hi) * 0.5),
            "principal_axis": round3(principal_axis(&points)),
            "material": self.material,
        })
    }

    /// Posed vertices. `bone_world` looks a bone up by name; rigid parts with no anchor use `fallback`.
    pub fn posed(&self, bone_world: &dyn Fn(&str) -> Option<Tm>, fallback: &Tm) -> Vec<Vec3> {
        if let Some(skin) = &self.skin {
            let bones: Vec<Option<Tm>> = skin.bones.iter().zip(&skin.to_bone).map(|(b, to_bone)| bone_world(b).map(|w| xform::mul(to_bone, &w))).collect();
            return self
                .vertices
                .iter()
                .enumerate()
                .map(|(v, p)| {
                    let (mut sum, mut total) = (Vec3::ZERO, 0.0);
                    for (slot, weight) in skin.indices[v].iter().zip(skin.weights[v]) {
                        if let (true, Some(Some(tm))) = (weight > 0.0, bones.get(*slot as usize)) {
                            sum += point(*p, tm) * weight;
                            total += weight;
                        }
                    }
                    if total > 0.0 { sum / total } else { point(*p, &self.weapon_local) }
                })
                .collect();
        }
        let anchor = self.bone.and_then(bone_world).unwrap_or(*fallback);
        let tm = xform::mul(&self.bone_local, &anchor);
        self.vertices.iter().map(|v| point(*v, &tm)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Part-to-bone pairing on weapons of different structure: root-is-WEAPON with empty Bolt (44),
    /// mesh parts under Bolt (10mm), a WEAPON node below the root (assault rifle).
    #[test]
    fn inspect_pairs_parts_with_weapon_bones_when_extracted() {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap_or_default();
        let cases = [
            ("44/44.nif", "44MagnumCylinder:0", Some("WeaponMagazineChild1")),
            ("44/44.nif", "44MagnumHammer:0", Some("WeaponExtra1")),
            ("10mmpistol/10mmpistol.nif", "Pistol10mmBolt:0", Some("WeaponBolt")),
            ("10mmpistol/10mmpistol.nif", "Pistol10mmRelease:0", Some("WeaponExtra1")),
            ("machinegun/machinegun01.nif", "MachineGunBolt:0", Some("WeaponBolt")),
            ("machinegun/machinegun01.nif", "MachineGunMagStraight:3", Some("WeaponMagazine")),
        ];
        for (nif, part, bone) in cases {
            let path = format!("{root}/meshes/weapons/{nif}");
            if !std::path::Path::new(&path).exists() {
                return;
            }
            let model = NifModel::load(path.as_ref()).unwrap();
            let found = model.parts.iter().find(|p| p.name == part).unwrap_or_else(|| panic!("{nif}: {part} missing"));
            assert_eq!(found.bone, bone, "{nif} {part}");
            assert!(model.parts.iter().all(|p| p.bone.is_some()), "{nif}: a part has no Weapon anchor");
            assert_eq!(model.weapon_nodes[0].0, "Weapon", "{nif}");
        }
    }
}
