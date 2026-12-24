//! Points B21_Vehicles' shared mods hang parts on (`"fits": { "points": true }`): a vehicle takes such a mod
//! once a points file gives
//! every point its parts use. The file is `{ "points": { "<FURN key>": { ... } } }`, in game units in the
//! vehicle's (or a point's `node`'s) frame.
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::project::STEERING;

pub struct SharedMod {
    pub name: &'static str,
    /// Each part's point and model (under `Meshes\B21_Vehicles\Mods\Shared`).
    pub parts: &'static [(&'static str, &'static str)],
    /// Where a part's origin goes (B21_Vehicles' CUSTOM_VEHICLES.md).
    pub hint: &'static str,
}

/// The shared mods as B21_Vehicles' `vmods/Shared/Weapons.json` and `Jets.json` give them: keep in step with those.
pub const MODS: &[SharedMod] = &[
    SharedMod {
        name: "Machine Guns",
        parts: &[("FrontGunR", "MachineGunR01.nif"), ("FrontGunL", "MachineGunL01.nif")],
        hint: "On the hood or the front of the roof, under the post.",
    },
    SharedMod { name: "Roof Miniguns", parts: &[("RoofGun", "RoofMiniguns01.nif")], hint: "The roof, under the middle of a turntable 31 in radius." },
    SharedMod {
        name: "Roof Rocket Launchers",
        parts: &[("RoofGun", "RoofRockets01.nif")],
        hint: "The roof, under the middle of a turntable 31 in radius.",
    },
    SharedMod { name: "Front Flamethrowers", parts: &[("LanceR", "FlameLanceR01.nif"), ("LanceL", "FlameLanceL01.nif")], hint: "The nose: the plate's back." },
    SharedMod {
        name: "Front Saw Blades",
        parts: &[("SawArmR", "SawArmR01.nif"), ("SawArmL", "SawArmL01.nif"), ("SawR", "SawBlade01.nif"), ("SawL", "SawBlade01.nif")],
        hint: "The arms on the nose, the plate's back; each blade's hub 48 ahead of its arm and 4 up, times the scale (placing an arm puts its blade there).",
    },
    SharedMod {
        name: "Jump Jets",
        parts: &[("JetFR", "JumpJet01.nif"), ("JetRR", "JumpJet01.nif"), ("JetFL", "JumpJet01.nif"), ("JetRL", "JumpJet01.nif")],
        hint: "The pods' middles, 24 out from the sill; the left ones turned 180.",
    },
    SharedMod { name: "Jet Boosters", parts: &[("BoosterR", "JetBooster01.nif"), ("BoosterL", "JetBoosterL01.nif")], hint: "The nozzles, 19 out from the flank." },
    SharedMod {
        name: "Machine Gun (motorcycle)",
        parts: &[("BikeGun", "MachineGunSmall01.nif")],
        hint: "The left of the fork, on the steering node.",
    },
    SharedMod {
        name: "Leather Saddlebags",
        parts: &[("BagR", "SaddlebagR01.nif"), ("BagL", "SaddlebagL01.nif")],
        hint: "Beside the rear wheel, on the node Lean; a bag by the top of its back.",
    },
    SharedMod {
        name: "Mini Boosters",
        parts: &[("MiniBoosterR", "JetBoosterMini01.nif"), ("MiniBoosterL", "JetBoosterMiniL01.nif")],
        hint: "Beside the rear wheel, on the node Lean.",
    },
];

/// The roof guns' turntable, before the scale.
pub const TURNTABLE_RADIUS: f64 = 31.0;
/// A saw blade's hub, from its arm's point, before the scale.
const BLADE_FROM_ARM: [f64; 3] = [0.0, 48.0, 4.0];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModPoint {
    pub name: String,
    /// The node `at` and `yaw_deg` are in; empty: the model's root.
    #[serde(default)]
    pub node: String,
    pub at: [f64; 3],
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub yaw_deg: f64,
}

fn one() -> f64 {
    1.0
}

/// An author's own point: its parts' `point` and the model drawn there (a `parts` name under Meshes, or a
/// file). The points file keeps only where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnPoint {
    pub name: String,
    #[serde(default)]
    pub model: String,
}

impl ModPoint {
    /// A point placed for the first time: a motorcycle's on the node B21_Vehicles hangs them on, a left jet turned round.
    pub fn new(name: &str, at: [f64; 3]) -> Self {
        let node = match name {
            "BikeGun" => STEERING,
            "BagR" | "BagL" | "MiniBoosterR" | "MiniBoosterL" => "Lean",
            _ => "",
        };
        let yaw_deg = if matches!(name, "JetFL" | "JetRL") { 180.0 } else { 0.0 };
        Self { name: name.into(), node: node.into(), at, scale: 1.0, yaw_deg }
    }
}

pub fn known(name: &str) -> bool {
    MODS.iter().any(|m| m.parts.iter().any(|(p, _)| *p == name))
}

/// The model drawn at a point (the first mod's that hangs a part there), Data-relative.
pub fn model(point: &str) -> Option<String> {
    MODS.iter().flat_map(|m| m.parts).find(|(p, _)| *p == point).map(|(_, file)| format!("Meshes\\B21_Vehicles\\Mods\\Shared\\{file}"))
}

/// The model to read for a part model a mod or an author names: a file as it is, else under Meshes.
pub fn own_model(model: &str) -> Option<String> {
    let model = model.trim();
    let meshes = model.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("meshes\\") || p.eq_ignore_ascii_case("meshes/"));
    match model {
        "" => None,
        _ if Path::new(model).is_absolute() || meshes => Some(model.into()),
        _ => Some(format!("Meshes\\{model}")),
    }
}

pub fn partner(name: &str, own: &[String]) -> Option<String> {
    let (stem, side) = name.split_at(name.len().checked_sub(1)?);
    let other = format!("{stem}{}", match side {
        "R" => "L",
        "L" => "R",
        _ => return None,
    });
    (known(&other) || own.contains(&other)).then_some(other)
}

/// The jets are one model on both sides, turned round on the left; the other pairs have a left model of their own.
fn mirrored(point: &ModPoint, name: &str, origin: [f64; 3]) -> ModPoint {
    let at = [-(origin[0] + point.at[0]) - origin[0], point.at[1], point.at[2]];
    let yaw = if name.starts_with("Jet") { 180.0 - point.yaw_deg } else { -point.yaw_deg };
    ModPoint { name: name.into(), node: point.node.clone(), at, scale: point.scale, yaw_deg: 180.0 - (180.0 - yaw).rem_euclid(360.0) }
}

fn blade(arm: &ModPoint) -> Option<ModPoint> {
    let side = arm.name.strip_prefix("SawArm")?;
    let at = std::array::from_fn(|k| arm.at[k] + BLADE_FROM_ARM[k] * arm.scale);
    Some(ModPoint { name: format!("Saw{side}"), at, ..arm.clone() })
}

/// Moves `name`'s partner across X (with `mirror`) and a saw arm's blade; `own` are the author's points,
/// `origin` gives a node's origin.
pub fn follow(points: &mut Vec<ModPoint>, name: &str, mirror: bool, own: &[String], origin: impl Fn(&str) -> [f64; 3]) {
    let Some(point) = points.iter().find(|p| p.name == name).cloned() else { return };
    let mut moved = vec![point.clone()];
    if mirror && let Some(other) = partner(name, own) {
        moved.push(mirrored(&point, &other, origin(&point.node)));
    }
    let blades: Vec<ModPoint> = moved.iter().filter_map(blade).collect();
    for p in moved.into_iter().skip(1).chain(blades) {
        match points.iter_mut().find(|q| q.name == p.name) {
            Some(q) => *q = p,
            None => points.push(p),
        }
    }
}

pub fn coverage(points: &[ModPoint]) -> Vec<(&'static SharedMod, usize)> {
    MODS.iter().map(|m| (m, m.parts.iter().filter(|(p, _)| points.iter().any(|q| q.name == *p)).count())).collect()
}

/// `Mods/<catalog name>/Mounts.json` (B21_Vehicles loads every JSON under Mods), or a source mod's
/// `vmods/<catalog name>/` beside its `catalog/`.
pub fn mounts_path(catalog: &Path) -> PathBuf {
    let stem = catalog.file_stem().unwrap_or_default();
    let dir = catalog.parent().unwrap_or(Path::new(""));
    let installed = dir.join("Mods").join(stem).join("Mounts.json");
    let source = dir.parent().map(|d| d.join("vmods").join(stem).join("Mounts.json"));
    source.filter(|p| !installed.exists() && p.exists()).unwrap_or(installed)
}

/// The points a file gives the vehicle `key`; none when the file is missing.
pub fn read(path: &Path, key: &str) -> anyhow::Result<Vec<ModPoint>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let doc: Value = serde_json::from_str(&fs::read_to_string(path)?).with_context(|| format!("parsing {}", path.display()))?;
    let Some(points) = doc["points"][key].as_object() else { return Ok(Vec::new()) };
    Ok(points
        .iter()
        .map(|(name, p)| ModPoint {
            name: name.clone(),
            node: p["node"].as_str().unwrap_or_default().into(),
            at: std::array::from_fn(|k| p["at"][k].as_f64().unwrap_or_default()),
            scale: p["scale"].as_f64().unwrap_or(1.0),
            yaw_deg: p["yaw_deg"].as_f64().unwrap_or_default(),
        })
        .collect())
}

/// Replaces the vehicle `key`'s points, keeping the rest of the file; true when it wrote (an unparsable file
/// is left alone, none is made for no points).
pub fn write(path: &Path, key: &str, points: &[ModPoint]) -> anyhow::Result<bool> {
    let mut doc: Value = match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?,
        Err(_) if points.is_empty() => return Ok(false),
        Err(_) => json!({}),
    };
    if !doc["points"].is_object() {
        doc["points"] = json!({});
    }
    let all = doc["points"].as_object_mut().expect("an object");
    if points.is_empty() {
        all.remove(key);
    } else {
        all.insert(key.into(), Value::Object(points.iter().map(|p| (p.name.clone(), entry(p))).collect()));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_string_pretty(&doc)? + "\n").with_context(|| format!("writing {}", path.display()))?;
    Ok(true)
}

/// A point as the shipped files write it: only what differs from B21_Vehicles' defaults.
fn entry(p: &ModPoint) -> Value {
    let mut out = Map::new();
    if !p.node.is_empty() {
        out.insert("node".into(), json!(p.node));
    }
    out.insert("at".into(), json!(p.at.map(round2)));
    if p.scale != 1.0 {
        out.insert("scale".into(), json!(round2(p.scale)));
    }
    if p.yaw_deg != 0.0 {
        out.insert("yaw_deg".into(), json!(round2(p.yaw_deg)));
    }
    Value::Object(out)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(points: &[ModPoint]) -> Vec<&str> {
        points.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn a_placed_point_mirrors_its_partner_and_an_arm_carries_its_blade() {
        assert_eq!(partner("JetRR", &[]).as_deref(), Some("JetRL"));
        assert_eq!(partner("FrontGunL", &[]).as_deref(), Some("FrontGunR"));
        assert_eq!(partner("RoofGun", &[]), None);

        let mut points = vec![ModPoint::new("JetFR", [140.0, 80.0, 8.0])];
        follow(&mut points, "JetFR", true, &[], |_| [0.0; 3]);
        assert_eq!(points[1], ModPoint { name: "JetFL".into(), node: String::new(), at: [-140.0, 80.0, 8.0], scale: 1.0, yaw_deg: 180.0 });

        points.push(ModPoint { scale: 0.5, ..ModPoint::new("SawArmL", [-28.0, 297.0, 46.0]) });
        follow(&mut points, "SawArmL", true, &[], |_| [0.0; 3]);
        assert_eq!(names(&points), ["JetFR", "JetFL", "SawArmL", "SawArmR", "SawL", "SawR"]);
        assert_eq!(points[5].at, [28.0, 321.0, 48.0]);
        assert_eq!(points[3].yaw_deg, 0.0, "only the jets turn round");

        // A node off the middle mirrors about the vehicle's middle, not the node's.
        let mut bags = vec![ModPoint::new("BagR", [5.0, -44.0, 47.0])];
        follow(&mut bags, "BagR", true, &[], |_| [2.0, 0.0, 0.0]);
        assert_eq!(bags[1].at[0], -9.0);
        assert_eq!(bags[1].node, "Lean");

        // An author's own pair mirrors once both are theirs; a lone one has no partner.
        let own = ["MyGunR".to_string(), "MyGunL".to_string()];
        let mut mine = vec![ModPoint { yaw_deg: 30.0, ..ModPoint::new("MyGunR", [20.0, 100.0, 90.0]) }];
        follow(&mut mine, "MyGunR", true, &own, |_| [0.0; 3]);
        assert_eq!(mine[1], ModPoint { name: "MyGunL".into(), node: String::new(), at: [-20.0, 100.0, 90.0], scale: 1.0, yaw_deg: -30.0 });
        assert_eq!(partner("MyGunR", &own[..1]), None);
    }

    #[test]
    fn the_file_keeps_other_vehicles_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = mounts_path(&dir.path().join("MyCar.json"));
        assert!(path.ends_with("Mods/MyCar/Mounts.json"));
        assert!(!write(&path, "MyCar.esp|000800", &[]).unwrap(), "no file for no points");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{ "points": { "Other.esp|000801": { "RoofGun": { "at": [0, 1, 2] } } } }"#).unwrap();
        let points = vec![ModPoint { scale: 0.85, ..ModPoint::new("BikeGun", [-19.0, 13.0, -11.123]) }, ModPoint::new("JetFL", [1.0, 2.0, 3.0])];
        assert!(write(&path, "MyCar.esp|000800", &points).unwrap());
        let doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(doc["points"]["Other.esp|000801"]["RoofGun"]["at"], json!([0, 1, 2]));
        assert_eq!(doc["points"]["MyCar.esp|000800"]["BikeGun"], json!({"node": STEERING, "at": [-19.0, 13.0, -11.12], "scale": 0.85}));
        let back = read(&path, "MyCar.esp|000800").unwrap();
        assert_eq!(names(&back), ["BikeGun", "JetFL"]);
        assert_eq!(back[1], points[1]);
        write(&path, "MyCar.esp|000800", &[]).unwrap();
        assert!(read(&path, "MyCar.esp|000800").unwrap().is_empty());
        assert!(!read(&path, "Other.esp|000801").unwrap().is_empty());
    }
}
