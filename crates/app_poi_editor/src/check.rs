//! What is wrong with a location: the rules of the game's reader and of Fusion World's `tools/locations/check.py`.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use glam::DVec3;
use regex::Regex;
use serde_json::{Map, Value};

use crate::catalog::{Catalog, MASTER, OWN, PERSON, Row, parse_form};
use crate::document::Document;
use crate::pose::{Bounds, Pose};

pub const KINDS: [&str; 9] = ["land", "roadside", "lot", "sea", "seabed", "street", "scene", "wild", "pit"];
pub const OWNERS: [&str; 5] = ["settled", "raiders", "mutants", "ghouls", "empty"];
pub const STYLES: [&str; 4] = ["paved", "scrap", "tents", "bombed"];
pub const DUNGEONS: [&str; 3] = ["sewer", "subway", "vault"];
pub const BIOMES: [&str; 8] = ["forest", "meadow", "scrub", "desert", "shore", "mountain", "island", "nuked"];
pub const DISTRICTS: [&str; 3] = ["downtown", "residential", "industrial"];
const USES: [&str; 12] =
    ["living", "kitchen", "bedroom", "bathroom", "dining", "study", "hall", "shop", "storage", "workshop", "clinic", "armory"];
const SIDES: [&str; 4] = ["south", "east", "north", "west"];
const OBJECT_KEYS: [&str; 13] =
    ["form", "offset", "yaw", "pitch", "roll", "scale", "chance", "follow", "afloat", "lock", "night", "stock", "reach"];
/// What stands on something rather than being part of the place.
const RESTING: [&str; 15] =
    ["NPC_", "CONT", "FURN", "IDLM", "FLOR", "MISC", "TACT", "ALCH", "AMMO", "WEAP", "ARMO", "BOOK", "NOTE", "INGR", "KEYM"];
const SOLID: [&str; 7] = ["STAT", "SCOL", "MSTT", "FURN", "CONT", "ACTI", "DOOR"];
pub const MOST_OBJECTS: usize = 600;

static PLANT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)landscape.(plants|trees|grass)").expect("valid pattern"));

/// Models with a skirt, posts or roots for the soil, by the start of their editor ID: how high the pivot belongs over the ground
/// at scale 1. The bounds cannot tell them from a tyre or a deck on stilts, whose lowest point does belong on the ground.
const SOIL: [(&str, f64); 44] = [
    ("BeachUmbrella", 0.0), ("BonesLeftLeg", 0.0), ("BonesRightLeg", 0.0), ("BOSBarricadePoles", 0.0), ("BranchPile", 0.0), ("Bus", 0.0),
    ("CastleRadioTower", 0.0), ("DeadShrub", 0.0), ("FenceChainlink", 0.0), ("FenceWIPostLarge", 0.0), ("FloraCornStalk", 0.0),
    ("FloraHubFlower", 0.0), ("FloraMutfruit", 0.0), ("FloraTato", 0.0), ("GraveStone07", 0.0), ("GreenHsPlanter", 0.0), ("HedgeRow", 0.0),
    ("HouseKPreFabMedDam", 0.0), ("IndustrialMachine08", 0.0), ("FenceWoodPost", 0.0), ("Machine_TruckTanker", 0.0), ("PicketFence", 0.0),
    ("RoadSCJunkWall", 0.0), ("RockBoulder", 0.0), ("RockCoastSM", 0.0), ("RockPileL", 0.0), ("RRBldSwitchingTower", 0.0), ("SandbagWall", 0.0),
    ("Supermutant_Clutter", 0.0), ("Supermutant-Clutter", 0.0), ("Tent_Forest", 0.0), ("TransitStation", 0.0), ("TreeBlastedForestBurnt", 0.0),
    ("TreeCluster", 0.0), ("TreeDriftwood01", 0.0), ("Cabin01", 78.0), ("DriveinScreen", 28.0), ("GravemarkerRural", 15.0),
    ("IndustrialMachine41", 44.0), ("RedRocketGasSign", 30.0), ("Shovel", 12.0), ("SignRoad25MPH", 60.0), ("TirePile", 40.0), ("TreeLeanDead", -20.0),
];
/// Strewn over the sea floor at any height.
const ANY_HEIGHT: [&str; 3] = ["RockBoulder01_CoastWet", "RockBoulder02_CoastWet", "RockBoulder03_CoastWet"];

#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// The game skips the file, or the object never belongs in a place. Everything else is worth a look.
    pub error: bool,
    pub object: Option<usize>,
    pub text: String,
}

pub fn widest(kind: &str) -> f64 {
    match kind {
        "wild" => 900.0,
        "scene" => 400.0,
        "pit" => 2100.0,
        _ => 6000.0,
    }
}

/// The keys beside those of every place that a kind reads.
pub fn keys_of(kind: &str) -> &'static [&'static str] {
    match kind {
        "lot" => &["size", "district", "owner", "style"],
        "scene" => &["radius", "owner", "style"],
        "street" => &["radius", "biomes", "style"],
        "wild" => &["radius", "biomes", "hostile"],
        "sea" | "seabed" | "pit" => &["radius", "depth"],
        _ => &["radius", "biomes"],
    }
}

fn within(value: Option<&Value>, low: f64, high: f64) -> bool {
    value.and_then(Value::as_f64).is_some_and(|v| (low..=high).contains(&v))
}

fn whole(value: Option<&Value>, low: f64, high: f64) -> bool {
    value.is_some_and(|v| v.is_i64() || v.is_u64()) && within(value, low, high)
}

fn numbers(value: Option<&Value>, count: usize, low: f64, high: f64) -> bool {
    value.and_then(Value::as_array).is_some_and(|v| v.len() == count && v.iter().all(|v| within(Some(v), low, high)))
}

fn one_of(value: Option<&Value>, names: &[&str]) -> bool {
    value.and_then(Value::as_str).is_some_and(|v| names.contains(&v))
}

fn some_of(value: Option<&Value>, names: &[&str]) -> bool {
    value.and_then(Value::as_array).is_some_and(|v| !v.is_empty() && v.iter().all(|v| one_of(Some(v), names)))
}

fn rising(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v[0].as_f64() < v[1].as_f64())
}

struct Report(Vec<Problem>);

impl Report {
    fn need(&mut self, ok: bool, text: impl Into<String>) {
        self.need_of(None, ok, text);
    }

    fn need_of(&mut self, object: Option<usize>, ok: bool, text: impl Into<String>) {
        if !ok {
            self.0.push(Problem { error: true, object, text: text.into() });
        }
    }

    fn object(&mut self, error: bool, object: usize, text: String) {
        self.0.push(Problem { error, object: Some(object), text });
    }

    fn warn(&mut self, text: impl Into<String>) {
        self.0.push(Problem { error: false, object: None, text: text.into() });
    }
}

fn format_errors(root: &Map<String, Value>, out: &mut Report) {
    let get = |key: &str| root.get(key);
    let optional = |key: &str, ok: &dyn Fn(Option<&Value>) -> bool| get(key).is_none() || ok(get(key));
    let filled = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    let boolean = |v: Option<&Value>| v.is_some_and(Value::is_boolean);

    out.need(filled(get("name")), "name must be a non-empty string");
    let Some(kind) = get("kind").and_then(Value::as_str).filter(|k| KINDS.contains(k)) else {
        return out.need(false, format!("kind must be one of {}", KINDS.join(", ")));
    };
    let common = ["name", "kind", "flat", "weight", "marker", "objects", "rooms", "dungeon", "burnt"];
    for key in root.keys().filter(|k| !common.contains(&k.as_str()) && !keys_of(kind).contains(&k.as_str())) {
        out.need(false, format!("{key} is not used by {kind}"));
    }
    if kind == "lot" {
        out.need(numbers(get("size"), 2, 200.0, 12000.0), "size must be [width, depth], each 200 to 12000");
        out.need(one_of(get("district"), &DISTRICTS), format!("district must be one of {}", DISTRICTS.join(", ")));
    } else {
        out.need(within(get("radius"), 200.0, widest(kind)), format!("radius must be 200 to {}", widest(kind)));
    }
    out.need(optional("owner", &|v| some_of(v, &OWNERS)), format!("owner must list some of {}, or be left out", OWNERS.join(", ")));
    out.need(optional("style", &|v| some_of(v, &STYLES)), format!("style must list some of {}, or be left out", STYLES.join(", ")));
    out.need(optional("hostile", &boolean), "hostile must be true or false");
    if kind == "seabed" || get("depth").is_some() {
        let least = if kind == "pit" { 0.0 } else { 300.0 };
        out.need(numbers(get("depth"), 2, least, 14000.0) && rising(get("depth")), format!("depth must be [least, most], each {least} to 14000"));
    }
    let once = |v: Option<&Value>| v.and_then(Value::as_array).is_some_and(|v| v.iter().collect::<HashSet<_>>().len() == v.len());
    out.need(optional("biomes", &|v| some_of(v, &BIOMES) && once(v)), format!("biomes must list some of {}, or be left out", BIOMES.join(", ")));
    out.need(optional("flat", &boolean), "flat must be true or false");
    out.need(optional("burnt", &boolean), "burnt must be true or false");
    out.need(optional("dungeon", &|v| one_of(v, &DUNGEONS)), format!("dungeon must be one of {}", DUNGEONS.join(", ")));
    out.need(optional("weight", &|v| whole(v, 1.0, 100.0)), "weight must be a whole number from 1 to 100");
    out.need(optional("marker", &filled), "marker must be a non-empty string, or be left out");
    let objects = get("objects").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    if !(1..=MOST_OBJECTS).contains(&objects.len()) {
        return out.need(false, format!("objects must list 1 to {MOST_OBJECTS} entries"));
    }
    for (i, object) in objects.iter().enumerate() {
        object_errors(root, kind, objects.len(), i, object, out);
    }
    room_errors(get("rooms"), out);
}

fn object_errors(root: &Map<String, Value>, kind: &str, count: usize, i: usize, object: &Value, out: &mut Report) {
    let get = |key: &str| object.get(key);
    let is = |key: &str| get(key).and_then(Value::as_bool);
    let mut need = |ok: bool, text: &str| out.need_of(Some(i), ok, format!("objects[{i}]: {text}"));
    for key in object.as_object().into_iter().flat_map(|o| o.keys()).filter(|k| !OBJECT_KEYS.contains(&k.as_str())) {
        need(false, &format!("unknown key {key}"));
    }
    need(get("form").and_then(Value::as_str).and_then(parse_form).is_some(), "form must look like Fallout4.esm:1F97C2");
    need(get("offset").is_none() || numbers(get("offset"), 3, -8192.0, 8192.0), "offset must be three numbers within 8192");
    for key in ["yaw", "pitch", "roll"] {
        need(get(key).is_none() || within(get(key), -360.0, 360.0), &format!("{key} must be -360 to 360 degrees"));
    }
    need(get("scale").is_none() || within(get("scale"), 0.01, 10.0), "scale must be 0.01 to 10");
    need(get("chance").is_none() || whole(get("chance"), 1.0, 100.0), "chance must be a whole number from 1 to 100");
    for key in ["follow", "afloat", "night"] {
        need(get(key).is_none() || is(key).is_some(), &format!("{key} must be true or false"));
    }
    let water = kind == "seabed" || kind == "pit" && root.contains_key("depth");
    need(is("afloat") != Some(true) || water && is("follow") != Some(true), "afloat belongs to the seabed or a pit with a depth and excludes follow");
    need(get("reach").is_none() || within(get("reach"), 0.0, 1500.0), "reach must be 0 to 1500");
    need(get("stock").is_none() || whole(get("stock"), 0.0, count as f64 - 1.0), "stock must be the number of a container in the list, starting at 0");
    need(get("lock").is_none() || whole(get("lock"), 1.0, 100.0), "lock must be a whole number from 1 to 100");
}

fn room_errors(rooms: Option<&Value>, out: &mut Report) {
    let Some(rooms) = rooms else { return };
    let Some(rooms) = rooms.as_array().filter(|r| r.len() <= 40) else { return out.need(false, "rooms must list at most 40 entries") };
    for (i, room) in rooms.iter().enumerate() {
        let mut need = |ok: bool, text: &str| out.need(ok, format!("rooms[{i}]: {text}"));
        let Some(room) = room.as_object() else {
            need(false, "must be an object");
            continue;
        };
        for key in room.keys().filter(|k| !["use", "at", "yaw", "size", "gaps"].contains(&k.as_str())) {
            need(false, &format!("unknown key {key}"));
        }
        need(one_of(room.get("use"), &USES), &format!("use must be one of {}", USES.join(", ")));
        need(numbers(room.get("at"), 3, -8192.0, 8192.0), "at must be three numbers within 8192");
        need(numbers(room.get("size"), 3, 64.0, 4096.0), "size must be [width, depth, height], each 64 to 4096");
        need(room.get("yaw").is_none() || within(room.get("yaw"), -360.0, 360.0), "yaw must be -360 to 360 degrees");
        let Some(gaps) = room.get("gaps") else { continue };
        let Some(gaps) = gaps.as_array() else {
            need(false, "gaps must be a list");
            continue;
        };
        for gap in gaps {
            let known = gap.as_object().is_some_and(|g| g.keys().all(|k| ["side", "span", "sill"].contains(&k.as_str())));
            let fits = numbers(gap.get("span"), 2, -2048.0, 2048.0) && rising(gap.get("span"));
            let sill = gap.get("sill").is_none() || within(gap.get("sill"), 0.0, 4096.0);
            need(
                known && fits && sill && one_of(gap.get("side"), &SIDES),
                "a gap needs a side, a span [from, to] within 2048 and at most a sill of 0 to 4096",
            );
        }
    }
}

/// How far an object that is afloat is lifted in the scene: to the surface over water of middling depth.
pub fn water_lift(doc: &Document) -> f64 {
    doc.pair("depth").map_or(0.0, |[least, most]| (least + most) / 2.0)
}

pub fn is_set(object: &Value, key: &str) -> bool {
    object.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Whether z counts from the ground under the object, as it does in a wild group unless the file says otherwise.
pub fn follows(kind: &str, object: &Value) -> bool {
    object.get("follow").and_then(Value::as_bool).unwrap_or(kind == "wild")
}

/// The height its pivot belongs at over the ground, for a model that is made to reach into the soil.
fn soil(row: &Row) -> Option<f64> {
    if ANY_HEIGHT.iter().any(|start| row.id.starts_with(start)) {
        return None;
    }
    SOIL.iter().find(|(start, _)| row.id.starts_with(start)).map(|(_, height)| *height)
}

/// How high the pivot goes over the surface an object is put on. Most models stand on their pivot, and what reaches below it is made
/// for the soil; only one with its pivot near the middle or the top rests on its lowest point.
pub fn rest_height(row: &Row, scale: f64) -> f64 {
    let (low, high) = (row.bounds[2], row.bounds[5]);
    let height = soil(row).unwrap_or(if low > 0.0 || -low > (high - low) * 0.35 { -low } else { 0.0 });
    height * scale
}

fn is_wall(b: &Bounds) -> bool {
    let size = b.size();
    size.x.min(size.y) <= 32.0 && size.x.max(size.y) >= 100.0 && size.z >= 100.0 && b.axes[2].z.abs() > 0.9
}

/// Two flat pieces whose faces lie in the same plane, facing the same way, over a third of the smaller one. Different upright pieces
/// are made to sit in each other, such as a door in its frame. Paper-thin ones are decals.
fn flickers(a: &Bounds, b: &Bounds, same: bool) -> bool {
    let (size_a, size_b) = (a.size(), b.size());
    for (i, axis) in a.axes.iter().enumerate() {
        for (j, other) in b.axes.iter().enumerate() {
            let turn = axis.dot(*other);
            if turn.abs() < 0.9999 || size_a[i] > 48.0 || size_b[j] > 48.0 || size_a[i].min(size_b[j]) < 4.0 || !same && axis.z.abs() < 0.99 {
                continue;
            }
            let gap = (b.center - a.center).dot(*axis);
            if (gap + b.half[j] - a.half[i]).abs().min((gap - b.half[j] + a.half[i]).abs()) > 0.3 {
                continue;
            }
            let area = |size: DVec3, without: usize| (0..3).filter(|&k| k != without).map(|k| size[k]).product::<f64>();
            let mut shared = 1.0;
            for k in (0..3).filter(|&k| k != i) {
                let Some(m) = (0..3).find(|&m| m != j && a.axes[k].dot(b.axes[m]).abs() > 0.999) else { return false };
                let apart = (b.center - a.center).dot(a.axes[k]).abs();
                shared *= (a.half[k] + b.half[m] - apart).min(2.0 * a.half[k]).min(2.0 * b.half[m]).max(0.0);
            }
            return shared > area(size_a, i).min(area(size_b, j)) / 3.0;
        }
    }
    false
}

struct Craft<'a> {
    doc: &'a Document,
    kind: &'a str,
    rows: &'a [&'a Row],
    poses: Vec<Pose>,
    boxes: Vec<Bounds>,
    label: Vec<String>,
    /// Numbers of the objects something can stand on.
    solid: Vec<usize>,
    out: &'a mut Report,
}

/// Where each object is drawn: those afloat at the surface.
pub fn poses(doc: &Document) -> Vec<Pose> {
    let lift = water_lift(doc);
    let pose = |object: &Value| {
        let mut pose = Pose::read(object);
        if is_set(object, "afloat") {
            pose.at.z += lift;
        }
        pose
    };
    doc.objects().iter().map(pose).collect()
}

/// The box around an object; a person's record has none.
pub fn bounds_of(row: &Row, pose: &Pose) -> Bounds {
    Bounds::new(if row.kind == "NPC_" { PERSON } else { row.bounds }, pose)
}

impl<'a> Craft<'a> {
    fn new(doc: &'a Document, rows: &'a [&'a Row], out: &'a mut Report) -> Self {
        let poses = poses(doc);
        let boxes = rows.iter().zip(&poses).map(|(row, pose)| bounds_of(row, pose)).collect();
        let label = rows.iter().enumerate().map(|(i, r)| format!("objects[{i}] {}", r.id)).collect();
        let solid = (0..rows.len()).filter(|&i| SOLID.contains(&rows[i].kind) || rows[i].kind == "TERM").collect();
        Self { doc, kind: doc.text("kind"), rows, poses, boxes, label, solid, out }
    }

    fn flat(&self) -> bool {
        self.doc.root.get("flat").and_then(Value::as_bool).unwrap_or(true) && self.kind != "sea"
    }

    fn footprint(&mut self) {
        let half = self.doc.pair("size").filter(|_| self.kind == "lot").map(|size| size.map(|v| v / 2.0));
        let radius = self.doc.number("radius").unwrap_or(0.0);
        // Steps, awnings and signs may hang over the pavement in front of a lot.
        let beyond = |x: f64, y: f64, pavement: f64| match half {
            Some([w, d]) => (x.abs() - w).max(y - d).max(-y - d - pavement),
            None => x.hypot(y) - radius,
        };
        let mut reach = 0.0f64;
        for i in 0..self.rows.len() {
            if beyond(self.poses[i].at.x, self.poses[i].at.y, 0.0) > 0.0 {
                self.out.object(true, i, format!("{} stands outside the footprint", self.label[i]));
                continue;
            }
            let corners = self.boxes[i].corners();
            let over = corners.iter().map(|c| beyond(c.x, c.y, 40.0)).fold(f64::MIN, f64::max);
            let plant = self.rows[i].model.to_lowercase().contains("landscape") || self.rows[i].id.to_lowercase().contains("tree");
            if over > 64.0 && !plant {
                self.out.object(false, i, format!("{} reaches {over:.0} units past the footprint", self.label[i]));
            }
            reach = corners.iter().map(|c| c.x.hypot(c.y)).fold(reach, f64::max);
        }
        if !["lot", "street", "scene", "wild"].contains(&self.kind) && reach < radius * 0.5 {
            self.out.warn(format!("the objects only reach {reach:.0} units; radius {radius} levels far more ground than it needs"));
        }
    }

    fn soil(&mut self) {
        for i in 0..self.rows.len() {
            let (b, pose, row) = (&self.boxes[i], &self.poses[i], self.rows[i]);
            let Some(right) = soil(row) else { continue };
            if self.kind == "sea" || is_set(&self.doc.objects()[i], "afloat") || b.axes[2].z < 0.98 || b.low.z > 12.0 {
                continue;
            }
            // On a deck or a heap, or as a pillar under a roof, it stands higher on purpose.
            let on_purpose = |j: usize| {
                let under = &self.boxes[j];
                soil(self.rows[j]).is_none()
                    && !PLANT.is_match(&self.rows[j].model)
                    && (under.contains(pose.at - DVec3::Z * right * pose.scale, 8.0) || under.touches(b, 8.0) && (under.low.z - b.high.z).abs() <= 8.0)
            };
            if pose.at.z > ((right - row.bounds[2]) / 2.0).max(right + 4.0) * pose.scale && !self.solid.iter().any(|&j| on_purpose(j)) {
                self.out.object(false, i, format!("{} shows a part that belongs in the ground: z {:.0} would hide it", self.label[i], right * pose.scale));
            }
        }
    }

    /// Whatever touches the ground, or touches something that does, is held up.
    fn support(&mut self) {
        let flat = self.flat();
        let objects = self.doc.objects();
        let slack = if flat { 8.0 } else if self.kind == "sea" { 0.0 } else { 160.0 };
        let free = |i: usize| follows(self.kind, &objects[i]) || is_set(&objects[i], "afloat");
        let held = |i: usize| free(i) || self.boxes[i].low.z <= slack || self.rows[i].kind == "LIGH" || !self.rows[i].has_bounds();
        let mut queue: Vec<usize> = self.solid.iter().copied().filter(|&i| held(i)).collect();
        let mut loose: Vec<usize> = (0..self.rows.len()).filter(|&i| !held(i)).collect();
        while let Some(i) = queue.pop() {
            loose.retain(|&j| {
                let reached = self.boxes[i].touches(&self.boxes[j], 10.0);
                if reached && self.solid.contains(&j) {
                    queue.push(j);
                }
                !reached
            });
        }
        for &i in &loose {
            self.out.object(false, i, format!("{} floats: nothing touches it, {:.0} units up", self.label[i], self.boxes[i].low.z));
        }
        let hidden = stocks(self.doc);
        for &i in &hidden {
            if self.rows[i].kind != "CONT" {
                self.out.object(true, i, format!("{} cannot be sold from: only containers can", self.label[i]));
            }
        }
        for i in 0..self.rows.len() {
            let (row, b) = (self.rows[i], &self.boxes[i]);
            if !RESTING.contains(&row.kind) || loose.contains(&i) || hidden.contains(&i) || free(i) {
                continue;
            }
            let low = b.low.z;
            if self.kind != "sea" && row.kind != "FLOR" && low < if flat { -24.0 } else { -200.0 } {
                self.out.object(false, i, format!("{} is sunk {:.0} units into the ground", self.label[i], -low));
            }
            if low <= slack {
                continue;
            }
            let carries = |j: usize| {
                let under = &self.boxes[j];
                let foot = DVec3::new(b.center.x, b.center.y, low.max(under.low.z).min(under.high.z));
                j != i
                    && under.low.z <= low + 8.0
                    && under.high.z >= low - 14.0
                    && !(is_wall(under) && under.high.z > low + 14.0)
                    && under.contains(foot, 12.0)
            };
            if !self.solid.iter().any(|&j| carries(j)) {
                self.out.object(false, i, format!("{} has nothing under it, {low:.0} units up", self.label[i]));
            }
        }
        for i in 0..self.rows.len() {
            let (row, b) = (self.rows[i], &self.boxes[i]);
            if !flat || !(row.is_static() || row.kind == "MSTT") || !row.has_bounds() || follows(self.kind, &objects[i]) {
                continue;
            }
            if b.high.z.abs() <= 1.0 && b.size().z < 48.0 {
                self.out.object(false, i, format!("{} ends level with the ground, which will flicker through it: raise it by 2 or more", self.label[i]));
            } else if b.high.z < 0.0 {
                self.out.object(false, i, format!("{} is entirely under the ground", self.label[i]));
            }
        }
    }

    fn settings(&mut self) {
        for i in 0..self.rows.len() {
            let (object, kind) = (&self.doc.objects()[i], self.rows[i].kind);
            if object.get("lock").is_some() && !matches!(kind, "DOOR" | "CONT") {
                self.out.object(true, i, format!("{} cannot be locked: only doors and containers can", self.label[i]));
            }
            if is_set(object, "night") && !matches!(kind, "LIGH" | "MSTT") {
                self.out.object(true, i, format!("{} cannot be put out by day: only lights and effects can", self.label[i]));
            }
            if object.get("reach").is_some() && kind != "LIGH" {
                self.out.object(true, i, format!("{} cannot have a reach: only lights can", self.label[i]));
            }
        }
    }

    fn overlaps(&mut self) {
        let count = self.rows.len();
        for i in (0..count).filter(|&i| matches!(self.rows[i].kind, "NPC_" | "CONT")) {
            for &j in &self.solid {
                let around = &self.boxes[j];
                let small = self.rows[i].kind == "NPC_" && around.size().max_element() < 200.0;
                if j != i && self.rows[j].is_static() && around.contains(self.boxes[i].center, 0.0) && (is_wall(around) || small) {
                    self.out.object(false, i, format!("{} is inside {}", self.label[i], self.label[j]));
                }
            }
        }
        let turned = |a: f64, b: f64| ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs();
        for i in 0..count {
            for j in i + 1..count {
                let (a, b) = (&self.poses[i], &self.poses[j]);
                if self.rows[i].form == self.rows[j].form && a.at.distance(b.at) < 4.0 && (0..3).all(|k| turned(a.turn[k], b.turn[k]) < 5.0) {
                    self.out.object(true, j, format!("{} and objects[{j}] are the same object in the same spot", self.label[i]));
                } else if self.rows[i].is_static()
                    && self.rows[j].is_static()
                    && self.boxes[i].touches(&self.boxes[j], 0.0)
                    && flickers(&self.boxes[i], &self.boxes[j], self.rows[i].model == self.rows[j].model)
                {
                    self.out.object(false, i, format!("{} and {} share a surface and may flicker", self.label[i], self.label[j]));
                }
            }
        }
    }

    /// The front of a lot, towards -Y, must be open to the street.
    fn front(&mut self) {
        let Some([width, depth]) = self.doc.pair("size").filter(|_| self.kind == "lot") else { return };
        let boxes = &self.boxes;
        let tall: Vec<usize> = (0..boxes.len()).filter(|&i| self.rows[i].kind != "NPC_" && boxes[i].high.z > 60.0 && boxes[i].low.z < 90.0).collect();
        let building = |i: usize| boxes[i].size().z > 200.0 && boxes[i].size().x.max(boxes[i].size().y) > 200.0;
        let edge = tall.iter().filter(|&&i| building(i)).map(|&i| boxes[i].low.y).reduce(f64::min).unwrap_or(0.0);
        let blockers: Vec<usize> = tall.iter().copied().filter(|&i| !building(i) && boxes[i].high.y < edge + 16.0).collect();
        let lanes = (0..32).map(|n| -width / 2.0 + (f64::from(n) + 0.5) * width / 32.0);
        let shut = lanes.filter(|&x| blockers.iter().any(|&i| boxes[i].low.x < x && x < boxes[i].high.x)).count();
        if shut > 26 {
            let names: Vec<&str> = blockers.iter().take(4).map(|&i| self.label[i].as_str()).collect();
            self.out.warn(format!("the front (-Y) of the lot is walled off: {}", names.join(", ")));
        }
        for i in (0..boxes.len()).filter(|&i| self.rows[i].kind == "DOOR") {
            let at = boxes[i].center;
            let in_the_way = |&&j: &&usize| {
                let b = &boxes[j];
                j != i
                    && b.high.y < at.y - 24.0
                    && b.high.y > -depth / 2.0
                    && b.low.x < at.x + 24.0
                    && b.high.x > at.x - 24.0
                    && b.low.z < at.z
                    && at.z < b.high.z + 40.0
            };
            if at.y < (edge + 128.0).min(0.0)
                && let Some(&j) = tall.iter().find(in_the_way)
            {
                self.out.object(false, i, format!("{} is blocked by {}", self.label[i], self.label[j]));
            }
        }
    }

    fn totals(&mut self) {
        let count = self.rows.len();
        let of = |kinds: &[&str]| self.rows.iter().filter(|r| kinds.contains(&r.kind)).count();
        if self.boxes.iter().any(|b| b.high.z > 250.0) && !self.rows.iter().any(|r| r.lod) {
            self.out.warn("nothing here has a distant model, so all of it vanishes from afar; find.py --lod lists what stays visible");
        }
        if self.kind != "wild" && count < 8 && of(&["SCOL"]) == 0 {
            self.out.warn(format!("only {count} objects: it will look bare"));
        }
        let people = of(&["NPC_"]);
        if self.kind == "lot" && people > 0 && !self.doc.root.contains_key("owner") {
            self.out.need(false, "somebody lives here, so owner has to say whose towns the house belongs to");
        }
        if self.kind == "pit" && self.rows.iter().any(|r| r.plugin().eq_ignore_ascii_case(OWN)) {
            for i in (0..count).filter(|&i| self.rows[i].kind == "NPC_" && !self.rows[i].plugin().eq_ignore_ascii_case(OWN)) {
                self.out.object(true, i, format!("{} would fight the people who live here", self.label[i]));
            }
        }
        if people > 14 {
            self.out.warn(format!("{people} NPCs is a lot for one place"));
        }
        let kept = count - of(&["STAT", "SCOL"]);
        if kept > 120 {
            self.out.warn(format!("{kept} objects keep their state in the save; use statics for set dressing"));
        }
        if self.rows.iter().filter(|r| r.shadow).count() > 4 {
            self.out.warn("more than 4 shadow lights in one place cost a lot of performance");
        }
    }
}

/// The chests that traders sell from, which nobody sees.
fn stocks(doc: &Document) -> Vec<usize> {
    let mut stocks: Vec<usize> = doc.objects().iter().filter_map(|o| Some(o.get("stock")?.as_u64()? as usize)).collect();
    stocks.sort_unstable();
    stocks.dedup();
    stocks
}

/// `unread` says of a plugin (in lower case) why its objects are not in the catalog yet, or `None` if they never will be.
pub fn check(doc: &Document, catalog: &Catalog, unread: impl Fn(&str) -> Option<String>) -> Vec<Problem> {
    let mut out = Report(Vec::new());
    format_errors(&doc.root, &mut out);
    if !out.0.is_empty() {
        return out.0;
    }
    let hidden = stocks(doc);
    let mut rows = Vec::new();
    let mut elsewhere: HashMap<String, usize> = HashMap::new();
    let mut whole = true;
    for (i, object) in doc.objects().iter().enumerate() {
        let form = object["form"].as_str().unwrap_or("");
        let plugin = form.split(':').next().unwrap_or("");
        let own = plugin.eq_ignore_ascii_case(OWN);
        if !own && !plugin.eq_ignore_ascii_case(MASTER) {
            *elsewhere.entry(plugin.to_owned()).or_default() += 1;
        }
        match catalog.find(form) {
            Some(row) => {
                let reason = row.reserved().filter(|_| !own && !hidden.contains(&i));
                if let Some(reason) = reason {
                    // Only the names of the game's own objects follow the patterns this goes by; a unique person the game refuses anywhere.
                    let error = plugin.eq_ignore_ascii_case(MASTER) || row.kind == "NPC_" && row.unique;
                    out.object(error, i, format!("objects[{i}] {} is {reason}", row.id));
                }
                rows.push(row);
            }
            None => {
                whole = false;
                match unread(&plugin.to_lowercase()) {
                    Some(why) => out.object(false, i, format!("objects[{i}]: {form} is not known: {why}")),
                    None => out.object(true, i, format!("objects[{i}]: {form} is not an object that can be placed")),
                }
            }
        }
    }
    let mut elsewhere: Vec<_> = elsewhere.into_iter().collect();
    elsewhere.sort();
    for (plugin, count) in elsewhere {
        out.warn(format!("{count} objects come from {plugin}: the game skips the whole file for players without it"));
    }
    if whole {
        let mut craft = Craft::new(doc, &rows, &mut out);
        craft.footprint();
        craft.soil();
        craft.support();
        craft.settings();
        craft.overlaps();
        craft.front();
        craft.totals();
    }
    out.0.sort_by_key(|p| !p.error);
    out.0
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::catalog::test_row;

    fn catalog() -> Catalog {
        let mut catalog = Catalog::default();
        catalog.add(MASTER, vec![
            Row { lod: true, ..test_row("Fallout4.esm:000001", "SCOL", "House", [-200.0, -200.0, 0.0, 200.0, 200.0, 300.0]) },
            test_row("Fallout4.esm:000002", "CONT", "Crate", [-20.0, -20.0, 0.0, 20.0, 20.0, 30.0]),
            Row { leveled: true, ..test_row("Fallout4.esm:000003", "NPC_", "LvlScavenger", [0.0; 6]) },
            Row { unique: true, ..test_row("Fallout4.esm:000004", "NPC_", "Piper", [0.0; 6]) },
            test_row("Fallout4.esm:000005", "STAT", "SandbagWall01", [-60.0, -15.0, -31.0, 60.0, 15.0, 40.0]),
            test_row("Fallout4.esm:000006", "STAT", "Tire01", [-20.0, -20.0, -20.0, 20.0, 20.0, 20.0]),
        ]);
        catalog
    }

    fn doc(edit: impl FnOnce(&mut Value)) -> Document {
        let mut place = json!({"name": "A", "kind": "land", "radius": 300, "objects": [{"form": "Fallout4.esm:000001", "offset": [0, 0, 0]}]});
        edit(&mut place);
        Document::parse(&place.to_string()).unwrap()
    }

    fn found(edit: impl FnOnce(&mut Value)) -> Vec<(bool, String)> {
        check(&doc(edit), &catalog(), |_| None).into_iter().map(|p| (p.error, p.text)).collect()
    }

    #[track_caller]
    fn refused(edit: impl FnOnce(&mut Value), part: &str) {
        let found = found(edit);
        assert!(found.iter().any(|(error, text)| *error && text.contains(part)), "{part:?} is not among {found:?}");
    }

    #[test]
    fn a_sound_place_has_no_problems() {
        assert_eq!(found(|_| {}), []);
    }

    #[test]
    fn what_the_game_refuses_is_an_error() {
        refused(|d| d["name"] = "".into(), "name");
        refused(|d| d["kind"] = "castle".into(), "kind must be");
        refused(|d| d["radius"] = 199.into(), "radius must be 200 to 6000");
        refused(|d| { d["kind"] = "scene".into(); d["radius"] = 401.into() }, "radius must be 200 to 400");
        refused(|d| d["kind"] = "lot".into(), "size must be");
        refused(|d| d["kind"] = "seabed".into(), "depth must be");
        refused(|d| d["weight"] = 2.5.into(), "weight");
        refused(|d| d["biomes"] = json!([]), "biomes");
        refused(|d| d["owner"] = json!(["settled"]), "owner is not used by land");
        refused(|d| d["objects"] = json!([]), "1 to 600");
        refused(|d| d["objects"][0]["chance"] = 0.into(), "chance");
        refused(|d| d["objects"][0]["yaw"] = 361.into(), "yaw");
        refused(|d| d["objects"][0]["scale"] = 11.into(), "scale");
        refused(|d| d["objects"][0]["offset"] = json!([0, 0]), "offset");
        refused(|d| d["objects"][0]["afloat"] = true.into(), "afloat belongs");
        refused(|d| d["objects"][0]["stock"] = 1.into(), "stock");
        refused(|d| d["objects"][0]["offset"] = json!([301, 0, 0]), "outside the footprint");
        refused(|d| d["objects"][0]["form"] = "Fallout4.esm:000004".into(), "a unique person");
        refused(|d| d["objects"][0]["form"] = "Fallout4.esm:0000FF".into(), "not an object that can be placed");
        refused(|d| d["objects"][0]["lock"] = 5.into(), "cannot be locked");
        refused(|d| d["objects"][0]["night"] = true.into(), "only lights and effects");
        refused(|d| d["rooms"] = json!([{"use": "attic", "at": [0, 0, 0], "size": [100, 100, 100]}]), "rooms[0]: use");
        refused(|d| { d["kind"] = "lot".into(); d["size"] = json!([500, 500]); d["district"] = "downtown".into(); d.as_object_mut().unwrap().remove("radius");
            d["objects"] = json!([{"form": "Fallout4.esm:000003"}]) }, "somebody lives here");
    }

    #[test]
    fn craft_mistakes_are_warnings() {
        let with = |object: Value| {
            let mut found = found(|d| d["objects"].as_array_mut().unwrap().push(object));
            found.retain(|(_, text)| text.contains("objects[1]"));
            found
        };
        assert_eq!(with(json!({"form": "Fallout4.esm:000002", "offset": [0, 0, 300]})), []);
        assert_eq!(with(json!({"form": "Fallout4.esm:000002", "offset": [0, 0, 400]})), [(false, "objects[1] Crate floats: nothing touches it, 400 units up".to_owned())]);
        assert!(with(json!({"form": "Fallout4.esm:000002", "offset": [0, 0, -40]}))[0].1.contains("sunk 40 units"));
        assert!(with(json!({"form": "Fallout4.esm:000005", "offset": [0, 240, 31]}))[0].1.contains("z 0 would hide it"));
        assert_eq!(with(json!({"form": "Fallout4.esm:000001", "offset": [1, 0, 0], "yaw": 359}))[0].0, true);
    }

    #[test]
    fn a_plugin_that_is_not_read_is_no_mistake_of_the_place() {
        let doc = doc(|d| d["objects"][0]["form"] = "SeventySix.esm:000001".into());
        let found = check(&doc, &catalog(), |_| Some("still reading".into()));
        assert!(!found.is_empty() && found.iter().all(|p| !p.error), "{found:?}");
    }

    #[test]
    fn things_rest_on_their_pivot_unless_it_is_in_their_middle() {
        let catalog = catalog();
        let rest = |form: &str| rest_height(catalog.find(form).unwrap(), 2.0);
        assert_eq!(["Fallout4.esm:2", "Fallout4.esm:5", "Fallout4.esm:6"].map(rest), [0.0, 0.0, 40.0]);
    }
}
