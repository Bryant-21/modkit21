//! The project rides along in the cut spec under `_maker`, which the cutter skips as a comment.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Game units in a metre, as B21_Vehicles' models are drawn.
pub const UNITS_PER_METRE: f64 = 70.0;
/// The sit puts the hips this far over the FURN marker (B21_Vehicles: the cars' markers are as far under their cushions).
pub const HIPS_OVER_MARKER: f64 = 44.0;
/// A wheel this near the middle is a two-wheeler's: Havok's solver wants two physics wheels an axle, so it gets a pair.
const CENTRED_WHEEL: f64 = 10.0;
pub const STEERING: &str = "SteeringWheel";
/// A boat's screws, as B21_Vehicles' own boats name them: the first one, then a pair either side.
pub const SCREWS: [&str; 3] = ["B21Veh_Propeller", "B21Veh_PropellerL", "B21Veh_PropellerR"];
const PROPELLERS: [&str; 3] = ["Propeller", "PropL", "PropR"];
const ROTORS: [&str; 3] = ["MainRotor", "TailRotor", "Rotor"];
/// Havok's solver wants two axles even on a boat (its wheels touch nothing) or a helicopter (skids stand on them).
const HIDDEN_WHEELS: [(&str, u8); 4] = [("FL", 0), ("FR", 0), ("RL", 1), ("RR", 1)];
/// B21_Vehicles' turret rig: the node it yaws, the one under it that it pitches, and the gun's muzzle under that.
pub const TURRET: &str = "B21Veh_TurretAim";
pub const GUN: &str = "C_Head";
pub const MUZZLE: &str = "B21Veh_Muzzle";
const TRACKS: [&str; 3] = ["TrackL", "TrackR", "Track"];
/// A track's chain may hold at most this many links (VehicleRules.h).
const MAX_LINKS: f64 = 99.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Preset {
    Car,
    Bike,
    Truck,
    Boat,
    Plane,
    Helicopter,
    Tank,
}

impl Preset {
    pub const ALL: [Preset; 7] = [Preset::Car, Preset::Bike, Preset::Truck, Preset::Boat, Preset::Plane, Preset::Helicopter, Preset::Tank];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Car => "Car",
            Preset::Bike => "Motorcycle",
            Preset::Truck => "Truck",
            Preset::Boat => "Boat",
            Preset::Plane => "Plane",
            Preset::Helicopter => "Helicopter",
            Preset::Tank => "Tank",
        }
    }

    /// The shipped vehicle's catalog entry this one starts from, without what belongs to that model.
    pub fn template(self) -> Value {
        let text = match self {
            Preset::Car => include_str!("presets/car.json"),
            Preset::Bike => include_str!("presets/bike.json"),
            Preset::Truck => include_str!("presets/truck.json"),
            Preset::Boat => include_str!("presets/boat.json"),
            Preset::Plane => include_str!("presets/plane.json"),
            Preset::Helicopter => include_str!("presets/helicopter.json"),
            Preset::Tank => include_str!("presets/tank.json"),
        };
        serde_json::from_str(text).expect("preset JSON")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Region {
    /// A wheel's cylinder about +X.
    Wheel { centre: [f64; 3], radius: f64, width: f64 },
    Box { boxes: Vec<[f64; 6]> },
    Ball { centre: [f64; 3], radius: f64 },
    /// Inside every plane (`n · p <= d`), within the boxes if any.
    Slice { planes: Vec<[f64; 4]>, within: Vec<[f64; 6]> },
    /// The painted triangles' middles.
    Paint { points: Vec<[f64; 3]> },
}

impl Region {
    pub fn label(&self) -> &'static str {
        match self {
            Region::Wheel { .. } => "Wheel",
            Region::Box { .. } => "Box",
            Region::Ball { .. } => "Ball",
            Region::Slice { .. } => "Slice",
            Region::Paint { .. } => "Paint",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub region: Region,
    /// The original cut, so changing a fitted wheel or track link back restores the selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Region>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_name: Option<String>,
    /// Where the part's node goes (what it turns about); none = the middle of what it takes.
    #[serde(default)]
    pub pivot: Option<[f64; 3]>,
    /// `flip` turns the fitted shaft round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screw: Option<ScrewMark>,
    /// `flip` turns the fitted hinge round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<SurfaceMark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tank: Option<TankPart>,
}

impl Part {
    pub fn new(name: String, region: Region) -> Self {
        Self { name, region, selection: None, original_name: None, pivot: None, screw: None, surface: None, tank: None }
    }
}

/// Saved as `tank` in existing projects. Only the track link requires a tracked chassis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TankPart {
    Turret,
    Gun,
    Track,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Aim {
    pub node: String,
    pub pivot: [f64; 3],
    pub muzzle: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Surface {
    Flap,
    Aileron,
    Elevator,
    Rudder,
}

impl Surface {
    pub const ALL: [Surface; 4] = [Surface::Flap, Surface::Aileron, Surface::Elevator, Surface::Rudder];

    pub fn label(self) -> &'static str {
        match self {
            Surface::Flap => "Flap",
            Surface::Aileron => "Aileron",
            Surface::Elevator => "Elevator",
            Surface::Rudder => "Rudder",
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Surface::Flap => "flaps",
            Surface::Aileron => "ailerons",
            Surface::Elevator => "elevators",
            Surface::Rudder => "rudders",
        }
    }

    /// Right-handed turn about a hinge from `fit_hinge`: flaps down, ailerons and rudders at full right,
    /// elevators at full nose up.
    fn deg(self, left: bool) -> f64 {
        match self {
            Surface::Flap => 30.0,
            Surface::Aileron if left => 18.0,
            Surface::Aileron => -18.0,
            Surface::Elevator => -20.0,
            Surface::Rudder => 22.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceMark {
    pub kind: Surface,
    #[serde(default)]
    pub flip: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hinge {
    pub node: String,
    pub kind: Surface,
    pub pivot: [f64; 3],
    pub axis: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ScrewMark {
    #[serde(default)]
    pub flip: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screw {
    pub node: String,
    pub hub: [f64; 3],
    pub axis: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub source: String,
    /// An FBX drawn Y-up is stood on Z when it is read.
    #[serde(default)]
    pub y_up: bool,
    #[serde(default)]
    pub yaw: f64,
    #[serde(default)]
    pub raise: f64,
    #[serde(default = "one")]
    pub scale: f64,
    /// Shapes the chassis collision is fitted to, after the parts leave them; empty = every shape.
    #[serde(default)]
    pub hull: Vec<String>,
    #[serde(default)]
    pub parts: Vec<Part>,
    /// Boxes whose pieces are deleted.
    #[serde(default)]
    pub drop: Vec<[f64; 6]>,
    /// Wheels whose tyre is one piece with the body, sliced out of it round the tyre.
    #[serde(default)]
    pub sliced: Vec<String>,
    /// The top of the driver's cushion.
    #[serde(default)]
    pub seat: Option<[f64; 3]>,
    /// The headlamps' glass middles; their glass is cut as lenses that light up.
    #[serde(default)]
    pub lamps: Vec<[f64; 3]>,
    #[serde(default = "lamp_radius")]
    pub lamp_radius: f64,
    /// Shape -> material path (.bgsm) for an FBX's shapes, which come with none.
    #[serde(default)]
    pub materials: Vec<(String, String)>,
    /// Where B21_Vehicles' shared mods hang their parts (its points file).
    #[serde(default)]
    pub points: Vec<crate::points::ModPoint>,
    #[serde(default)]
    pub own_points: Vec<crate::points::OwnPoint>,
    pub vehicle: Vehicle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vehicle {
    pub name: String,
    /// Names the files, the FURN's EditorID and the model.
    pub id: String,
    /// The light plugin that holds the FURN.
    pub plugin: String,
    pub preset: Preset,
    /// The FURN's object id in the plugin (6 hex digits): with the plugin it keys the catalog entry.
    #[serde(default = "furn_form")]
    pub form: String,
    /// The whole B21_Vehicles catalog entry; export fills in what was marked (wheels, steering, lamps).
    #[serde(default)]
    pub entry: Value,
    /// The catalog JSON the entry was opened from or saved to; empty = none yet.
    #[serde(default)]
    pub catalog: String,
}

fn furn_form() -> String {
    "000800".into()
}

fn one() -> f64 {
    1.0
}

fn lamp_radius() -> f64 {
    8.0
}

impl Default for Project {
    fn default() -> Self {
        Self {
            source: String::new(),
            y_up: false,
            yaw: 0.0,
            raise: 0.0,
            scale: 1.0,
            hull: Vec::new(),
            parts: Vec::new(),
            drop: Vec::new(),
            sliced: Vec::new(),
            seat: None,
            lamps: Vec::new(),
            lamp_radius: lamp_radius(),
            materials: Vec::new(),
            points: Vec::new(),
            own_points: Vec::new(),
            vehicle: Vehicle {
                name: "My Vehicle".into(),
                id: "MyVehicle".into(),
                plugin: "MyVehicle.esp".into(),
                preset: Preset::Car,
                form: furn_form(),
                entry: Preset::Car.template(),
                catalog: String::new(),
            },
        }
    }
}

/// Middles of the parts as the preview took them: part name -> centre, for the parts with no pivot set.
pub type Middles = std::collections::HashMap<String, [f64; 3]>;

/// Keep inferred settings out of the editable entry so removing a Gun also removes its default weapon.
pub(crate) fn turret_defaults(parts: &[Part], entry: &Value) -> Value {
    if entry.get("weapon").is_some() || entry["weapons"].is_array() || !parts.iter().any(|p| p.tank == Some(TankPart::Turret)) {
        return Value::Null;
    }
    if !parts.iter().any(|p| p.tank == Some(TankPart::Gun)) {
        // Without a separate pitch node the runtime would tilt the whole base.
        return json!({"turret": {"pitch_deg_per_s": 0.0}});
    }
    let tank = Preset::Tank.template();
    json!({"weapon": tank["weapon"], "turret": tank["turret"]})
}

impl Project {
    pub fn wheels(&self) -> impl Iterator<Item = (&str, [f64; 3], f64, f64)> {
        self.parts.iter().filter_map(|part| match part.region {
            Region::Wheel { centre, radius, width } => Some((part.name.as_str(), centre, radius, width)),
            _ => None,
        })
    }

    pub fn is_boat(&self) -> bool {
        self.vehicle.entry.get("boat").is_some_and(Value::is_object)
    }

    pub fn is_plane(&self) -> bool {
        self.vehicle.entry.get("plane").is_some_and(Value::is_object)
    }

    pub fn is_rotorcraft(&self) -> bool {
        self.vehicle.entry.get("rotor").is_some_and(Value::is_object)
    }

    pub fn spinner_names(&self) -> [&'static str; 3] {
        if self.is_rotorcraft() {
            ROTORS
        } else if self.is_plane() {
            PROPELLERS
        } else {
            SCREWS
        }
    }

    pub fn next_screw_name(&self) -> String {
        self.next_name(self.spinner_names())
    }

    pub fn next_track_name(&self) -> String {
        self.next_name(TRACKS)
    }

    fn next_name(&self, names: [&str; 3]) -> String {
        let free = |name: &str| !self.parts.iter().any(|p| p.name == name);
        names.into_iter().map(str::to_string).chain((2..).map(|n| format!("{}{n}", names[0]))).find(|n| free(n)).expect("endless")
    }

    /// A tracked vehicle: B21_Vehicles skid-steers only those.
    pub fn is_tank(&self) -> bool {
        self.vehicle.entry.get("skid_steer") == Some(&Value::Bool(true))
    }

    /// The wheels that carry a tank, bottoms level with the lowest; sprockets, idlers and return rollers only
    /// turn with the tracks.
    pub fn road_wheels(&self) -> Vec<(&str, [f64; 3], f64, f64)> {
        let wheels: Vec<_> = self.wheels().collect();
        let ground = wheels.iter().map(|w| w.1[2] - w.2).fold(f64::MAX, f64::min);
        wheels.into_iter().filter(|w| w.1[2] - w.2 - ground < 0.25 * w.2).collect()
    }

    /// Each marked track's link box, and its belt plate's box if it has one.
    pub fn track_links(&self) -> impl Iterator<Item = (&str, [f64; 6], Option<[f64; 6]>)> {
        self.parts.iter().filter(|p| p.tank == Some(TankPart::Track)).filter_map(|p| match &p.region {
            Region::Box { boxes } if !boxes.is_empty() => Some((p.name.as_str(), boxes[0], boxes.get(1).copied())),
            _ => None,
        })
    }

    /// How thick the tread is: the physics wheels reach this far under the road wheels, to the tread's bottom.
    fn tread(&self) -> f64 {
        self.track_links().map(|(_, link, belt)| plate_height(belt.unwrap_or(link))).fold(0.0, f64::max)
    }

    /// Each track's wheel order for `chains`: the one ahead of the road wheels, the road wheels front to rear, the one behind.
    pub fn chains(&self) -> Vec<(String, Value)> {
        let road: Vec<&str> = self.road_wheels().iter().map(|w| w.0).collect();
        self.track_links()
            .map(|(name, link, belt)| {
                let x = (link[0] + link[1]) / 2.0;
                let plate = belt.unwrap_or(link);
                let half = plate_height(plate) / 2.0;
                let side: Vec<_> = self.wheels().filter(|w| w.1[0] * x > 0.0).collect();
                let mut ground: Vec<_> = side.iter().filter(|w| road.contains(&w.0)).collect();
                ground.sort_by(|a, b| b.1[1].total_cmp(&a.1[1]));
                let (front, rear) = (ground.first().map_or(f64::MAX, |w| w.1[1]), ground.last().map_or(f64::MIN, |w| w.1[1]));
                let free = side.iter().filter(|w| !road.contains(&w.0));
                let ahead = free.clone().filter(|w| w.1[1] > front).max_by(|a, b| a.1[1].total_cmp(&b.1[1]));
                let behind = free.filter(|w| w.1[1] < rear).min_by(|a, b| a.1[1].total_cmp(&b.1[1]));
                let pulley = |w: &(&str, [f64; 3], f64, f64)| [w.1[1], w.1[2], w.2 + half].map(round3);
                let mut pulleys: Vec<Value> = ahead.iter().map(|w| json!(pulley(w))).collect();
                pulleys.extend(ground.iter().map(|w| {
                    let [y, z, r] = pulley(w);
                    json!([y, z, r, track_wheel(w.0)])
                }));
                pulleys.extend(behind.iter().map(|w| json!(pulley(w))));
                let yzr: Vec<[f64; 3]> = pulleys.iter().map(|p| [0, 1, 2].map(|k| p[k].as_f64().unwrap_or_default())).collect();
                let pitch = (plate[3] - plate[2]).max(1.0);
                let count = if yzr.len() < 2 { 1.0 } else { (nif_core::vehicle_cut::loop_length(&yzr) / pitch).round().clamp(1.0, MAX_LINKS) };
                let mut chain = json!({"link": link, "pulleys": pulleys, "count": count as u64, "hinged": true, "x": round3(x)});
                if let Some(belt) = belt {
                    chain["belt"] = json!(belt);
                }
                (name.to_string(), chain)
            })
            .collect()
    }

    pub fn spec(&self, middles: &Middles) -> Value {
        let (mut wheels, mut sizes, mut boxes, mut balls, mut halves, mut picks) =
            (Map::new(), Map::new(), Map::new(), Map::new(), Map::new(), Map::new());
        for part in &self.parts {
            let name = part.name.clone();
            let pivot = part.pivot.or_else(|| middles.get(&part.name).copied());
            let centre = pivot.unwrap_or_default();
            match &part.region {
                Region::Wheel { centre, radius, width } => {
                    wheels.insert(name.clone(), json!(centre));
                    sizes.insert(name, json!([radius, width]));
                }
                Region::Box { boxes: b } => {
                    boxes.insert(name, json!({"centre": centre, "boxes": b}));
                }
                Region::Ball { centre, radius } => {
                    balls.insert(name, json!({"centre": centre, "radius": radius, "pivot": pivot}));
                }
                Region::Slice { planes, within } => {
                    halves.insert(name, json!({"centre": centre, "planes": planes, "within": within}));
                }
                Region::Paint { points } => {
                    picks.insert(name, json!({"centre": centre, "points": points}));
                }
            }
        }
        let mut spec = json!({
            "_maker": self,
            "source": self.source,
            "output": format!("meshes/VehicleMaker/{}.nif", self.vehicle.id),
            "yaw": self.yaw,
            "raise": self.raise,
            "scale": self.scale,
            "hull": self.hull,
            "hull_after_cut": true,
            "wheels": wheels,
            "wheel_sizes": sizes,
            "boxes": boxes,
            "balls": balls,
            "halves": halves,
            "picks": picks,
            "drop": self.drop,
            "sliced": self.sliced.iter().filter(|name| self.parts.iter().any(|p| p.name == **name && matches!(p.region, Region::Wheel { .. }))).collect::<Vec<_>>(),
        });
        if !self.lamps.is_empty() {
            spec["lenses"] = json!({"radius": self.lamp_radius, "at": self.lamps});
        }
        if self.vehicle.preset == Preset::Bike {
            spec["lean"] = json!("Lean");
        }
        spec
    }

    pub fn from_spec(text: &str) -> anyhow::Result<Self> {
        let value: Value = serde_json::from_str(text)?;
        let maker = value.get("_maker").ok_or_else(|| anyhow::anyhow!("not a Vehicle Maker project (no `_maker`)"))?;
        let mut project: Self = serde_json::from_value(maker.clone())?;
        // A project saved before the whole entry was kept had only these two of it.
        if project.vehicle.entry.is_null() {
            let mut entry = project.vehicle.preset.template();
            if let Some(mass) = maker["vehicle"]["mass"].as_f64() {
                entry["physics"]["chassis"]["mass"] = json!(mass);
            }
            if let Some(speed) = maker["vehicle"]["top_speed_kmh"].as_f64() {
                entry["physics"]["transmission"]["top_speed_kmh"] = json!(speed);
            }
            project.vehicle.entry = entry;
        }
        Ok(project)
    }

    pub fn marker(&self) -> [f64; 3] {
        let seat = self.seat.unwrap_or([0.0, 0.0, HIPS_OVER_MARKER]);
        [seat[0], seat[1], seat[2] - HIPS_OVER_MARKER]
    }

    pub fn furn_key(&self) -> String {
        format!("{}|{}", self.vehicle.plugin, self.vehicle.form)
    }

    /// Marked wheels keep what the entry sets on a wheel of the same node, surfaces the `deg` of a part of
    /// the same node; none marked leaves the entry's own.
    pub fn entry(&self, steering: Option<&Steering>, screws: &[Screw], hinges: &[Hinge], aims: &[Aim]) -> Value {
        let mut entry = self.vehicle.entry.clone();
        if !entry.is_object() {
            entry = json!({});
        }
        entry["editor_id"] = json!(self.vehicle.id);
        let wheels: Vec<_> = self.wheels().collect();
        if self.is_tank() && !wheels.is_empty() {
            self.tank_wheels(&mut entry);
        } else if !wheels.is_empty() {
            entry["wheels"] = json!(self.marked_wheels(entry["wheels"].as_array().map(Vec::as_slice).unwrap_or_default()));
            let (radius, width) = wheels.iter().fold((0.0, 0.0), |(r, w), wheel| (f64::max(r, wheel.2), f64::max(w, wheel.3)));
            entry["physics"]["wheel"]["radius"] = json!(round3(radius / UNITS_PER_METRE));
            entry["physics"]["wheel"]["width"] = json!(round3(width / UNITS_PER_METRE));
        } else if (self.is_boat() || self.is_rotorcraft()) && entry["wheels"].as_array().is_none_or(|w| w.len() < 2) {
            let prefix = if self.is_boat() { "BoatWheel" } else { "SkidWheel" };
            entry["wheels"] = HIDDEN_WHEELS.iter().map(|(corner, axle)| json!({"node": format!("{prefix}{corner}"), "axle": axle})).collect();
        }
        if !screws.is_empty() && self.is_rotorcraft() {
            // Each rotor has its own axis: a coaxial pair turns opposite ways about axes of opposite signs (the Ka-26's).
            let rotors = &mut entry["rotor"]["rotors"];
            if rotors.get("rpm").is_none() {
                rotors["rpm"] = json!(290);
            }
            rotors["nodes"] = screws.iter().map(|s| json!({"node": s.node, "axis": s.axis.map(round3)})).collect();
        } else if !screws.is_empty() && self.is_plane() {
            spin(&mut entry["plane"]["propeller"], screws, 700.0);
        } else if !screws.is_empty() {
            spin(&mut entry["boat"]["propeller_spin"], screws, 300.0);
            entry["boat"]["propeller"] = json!(push_point(screws).map(round3));
        }
        if self.is_plane() {
            for kind in Surface::ALL {
                let marked: Vec<&Hinge> = hinges.iter().filter(|h| h.kind == kind).collect();
                if marked.is_empty() {
                    continue;
                }
                let group = &mut entry["plane"][kind.group()];
                let old = group["parts"].as_array().cloned().unwrap_or_default();
                group["parts"] = marked
                    .iter()
                    .map(|h| {
                        let kept = old.iter().find(|p| p["node"] == h.node.as_str()).and_then(|p| p["deg"].as_f64());
                        json!({"node": h.node, "axis": h.axis.map(round3), "deg": kept.unwrap_or(kind.deg(h.pivot[0] < 0.0))})
                    })
                    .collect();
            }
        }
        let defaults = turret_defaults(&self.parts, &entry);
        if let Some(weapon) = defaults.get("weapon") {
            entry["weapon"] = weapon.clone();
        }
        if let Some(fields) = defaults["turret"].as_object() {
            for (key, value) in fields {
                if entry["turret"].get(key).is_none() {
                    entry["turret"][key] = value.clone();
                }
            }
        }
        if let Some(gun) = aims.iter().find(|a| a.node == GUN && a.muzzle.is_some()) {
            if entry["turret"].get("muzzle_node").is_none() {
                entry["turret"]["muzzle_node"] = json!(MUZZLE);
            }
            let turret = &mut entry["turret"];
            let travel = turret["muzzles"][0]["travel"].as_f64().unwrap_or(20.0);
            turret["muzzles"] = json!([{"node": MUZZLE, "recoil": gun.node, "travel": travel}]);
        }
        if let Some(steering) = steering {
            let held = &mut entry["rider"]["steering"];
            if !held.is_object() {
                *held = json!({"turn_deg": 80.0});
            }
            held["node"] = json!(STEERING);
            held["axis"] = json!(steering.axis.map(round3));
            held["left_hand"] = json!(steering.left_hand.map(round3));
            held["right_hand"] = json!(steering.right_hand.map(round3));
            held["grip_radius"] = json!(round3(steering.grip_radius));
        }
        if !self.lamps.is_empty() {
            entry["fx"]["lamps"] = json!({"at": self.lamps});
        }
        entry
    }

    /// A hidden physics wheel at each road wheel's hub, reaching to the tread's bottom; the front half is on
    /// axle 0, the rear half holds the handbrake.
    fn tank_wheels(&self, entry: &mut Value) {
        let road = self.road_wheels();
        let mid_y = road.iter().map(|w| w.1[1]).sum::<f64>() / road.len().max(1) as f64;
        let physical = road
            .iter()
            .map(|&(node, centre, _, _)| {
                let front = centre[1] > mid_y;
                let mut wheel = json!({"node": track_wheel(node), "axle": if front { 0 } else { 1 }});
                if !front {
                    wheel["handbrake"] = json!(true);
                }
                wheel
            })
            .collect();
        entry["wheels"] = json!(kept(physical, entry["wheels"].as_array().map(Vec::as_slice).unwrap_or_default()));
        let (radius, width) = road.iter().fold((0.0, 0.0), |(r, w), wheel| (f64::max(r, wheel.2), f64::max(w, wheel.3)));
        entry["physics"]["wheel"]["radius"] = json!(round3((radius + self.tread()) / UNITS_PER_METRE));
        entry["physics"]["wheel"]["width"] = json!(round3(width / UNITS_PER_METRE));
        let chains = self.chains();
        let ends: Vec<&Value> = chains.iter().flat_map(|(_, c)| c["pulleys"].as_array().into_iter().flatten()).filter(|p| p.get(3).is_none()).collect();
        entry["tracks"] = self
            .wheels()
            .map(|(node, centre, radius, _)| {
                // A sprocket's teeth keep pace with the links' middles, a road wheel's rim with the belt's inside.
                let end = ends.iter().find(|p| p[0].as_f64() == Some(round3(centre[1])) && p[1].as_f64() == Some(round3(centre[2])));
                let mut track = json!({"node": node, "radius": end.map_or(json!(round3(radius)), |p| p[2].clone())});
                if road.iter().any(|w| w.0 == node) {
                    track["wheels"] = json!([track_wheel(node)]);
                }
                track
            })
            .collect();
        entry["chains"] = chains
            .into_iter()
            .map(|(node, c)| json!({"node": node, "count": c["count"], "x": c["x"], "hinged": c["hinged"], "pulleys": c["pulleys"]}))
            .collect();
    }

    fn marked_wheels(&self, old: &[Value]) -> Vec<Value> {
        let wheels: Vec<_> = self.wheels().collect();
        let mid_y = wheels.iter().map(|w| w.1[1]).sum::<f64>() / wheels.len().max(1) as f64;
        let mut physical: Vec<Value> = Vec::new();
        for &(node, centre, _, _) in &wheels {
            let front = centre[1] > mid_y;
            let mut wheel = json!({"node": node, "axle": if front { 0 } else { 1 }});
            if front {
                wheel["steers"] = json!(true);
            } else {
                wheel["handbrake"] = json!(true);
            }
            if centre[0].abs() < CENTRED_WHEEL {
                for offset in [-0.3, 0.3] {
                    let mut pair = wheel.clone();
                    pair["track_offset"] = json!(offset);
                    physical.push(pair);
                }
            } else {
                physical.push(wheel);
            }
        }
        kept(physical, old)
    }
}

/// Each wheel with what the entry's wheel of its node (the n-th of that node) already sets.
fn kept(mut physical: Vec<Value>, old: &[Value]) -> Vec<Value> {
    for k in 0..physical.len() {
        let node = physical[k]["node"].clone();
        let nth = physical[..k].iter().filter(|w| w["node"] == node).count();
        if let Some(Value::Object(kept)) = old.iter().filter(|w| w["node"] == node).nth(nth) {
            for (key, value) in kept {
                physical[k][key] = value.clone();
            }
        }
    }
    physical
}

pub fn track_wheel(road_wheel: &str) -> String {
    format!("Track{road_wheel}")
}

fn plate_height(b: [f64; 6]) -> f64 {
    b[5] - b[4]
}

/// A boat's `propeller_spin` or a plane's `propeller`: every screw's node about the first one's axis.
fn spin(group: &mut Value, screws: &[Screw], rpm: f64) {
    if !group.is_object() {
        *group = json!({"rpm": rpm});
    }
    if let Some(group) = group.as_object_mut() {
        group.remove("node");
    }
    group["nodes"] = json!(screws.iter().map(|s| s.node.as_str()).collect::<Vec<_>>());
    group["axis"] = json!(screws[0].axis.map(round3));
}

fn push_point(screws: &[Screw]) -> [f64; 3] {
    if screws.len() % 2 == 1 {
        return screws.iter().min_by(|a, b| a.hub[0].abs().total_cmp(&b.hub[0].abs())).expect("one").hub;
    }
    [0, 1, 2].map(|k| screws.iter().map(|s| s.hub[k]).sum::<f64>() / screws.len() as f64)
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Steering {
    /// The column's axis, pointing at the driver.
    pub axis: [f64; 3],
    /// The grips, in the steering node's frame.
    pub left_hand: [f64; 3],
    pub right_hand: [f64; 3],
    pub grip_radius: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car() -> Project {
        let wheel = |name: &str, x: f64, y: f64| Part::new(name.into(), Region::Wheel { centre: [x, y, 28.0], radius: 28.0, width: 20.0 });
        Project {
            parts: vec![
                wheel("WheelFL", -70.0, 140.0),
                wheel("WheelFR", 70.0, 140.0),
                wheel("WheelRL", -70.0, -140.0),
                wheel("WheelRR", 70.0, -140.0),
                Part::new(STEERING.into(), Region::Paint { points: vec![[1.0, 2.0, 3.0]] }),
            ],
            seat: Some([-30.0, 0.0, 62.0]),
            ..Project::default()
        }
    }

    #[test]
    fn the_spec_cuts_with_the_cutter_and_opens_again() {
        let project = car();
        let middles = Middles::from([(STEERING.to_string(), [-30.0, 30.0, 90.0])]);
        let spec = project.spec(&middles);
        let parsed = nif_core::vehicle_cut::Spec::parse(&spec.to_string()).expect("the cutter takes it");
        assert_eq!(parsed.wheels.len(), 4);
        assert_eq!(parsed.picks[STEERING].centre, [-30.0, 30.0, 90.0]);
        assert_eq!(Project::from_spec(&spec.to_string()).unwrap(), project);
    }

    #[test]
    fn the_front_wheels_steer_and_a_centred_wheel_is_a_pair() {
        let entry = car().entry(None, &[], &[], &[]);
        let wheels = entry["wheels"].as_array().unwrap();
        assert_eq!(wheels.iter().filter(|w| w["steers"] == json!(true)).count(), 2);
        assert_eq!(wheels.iter().filter(|w| w["axle"] == json!(1)).count(), 2);
        assert_eq!(entry["physics"]["wheel"]["radius"], json!(0.4));

        let mut bike = car();
        bike.parts.retain(|p| p.name == "WheelFL" || p.name == "WheelRL");
        for part in &mut bike.parts {
            if let Region::Wheel { centre, .. } = &mut part.region {
                centre[0] = 0.0;
            }
        }
        assert_eq!(bike.entry(None, &[], &[], &[])["wheels"].as_array().unwrap().len(), 4);
        assert_eq!(car().marker(), [-30.0, 0.0, 18.0]);
    }
}
