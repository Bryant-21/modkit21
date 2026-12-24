use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use nif_core::model::{NifFile, NifValue};
use serde_json::{Value, json};
use ui_kit::dear_app::imgui::{TreeNodeFlags, Ui, WindowFlags};
use ui_kit::dialogs::{pick_file, pick_save_file};
use ui_kit::widgets::{semantic_color, tooltip};

use crate::layout::{button_width, flow, header, row, row_before};
use crate::project::{Preset, Project, UNITS_PER_METRE, Vehicle};

pub const CATALOG: &str = "Catalog##vehicle_maker";
const CATALOG_FILTERS: &[(&str, &str)] = &[("B21_Vehicles catalog", "*.json"), ("All files", "*.*")];
const CHOOSE_POPUP: &str = "Choose the vehicle##vm_choose";
const PRESET_POPUP: &str = "Change vehicle type##vm_preset";
/// Sound events the shipped catalogs use, most used first.
const SOUND_EVENTS: &[&str] = &[
    "motor", "horn", "headlight_on", "headlight_off", "engine_start", "idle", "gear_change", "reverse", "water_idle", "water", "flight",
    "lift", "creak", "jet", "tracks_slow", "tracks", "shift", "stroke", "liftoff", "boost", "vertical_boost",
];

/// The entries of a catalog document: key ("Plugin.esp|000800") and EditorID.
pub fn entries(doc: &Value) -> Vec<(String, String)> {
    let Some(vehicles) = doc["vehicles"].as_object() else { return Vec::new() };
    vehicles.iter().map(|(key, entry)| (key.clone(), entry["editor_id"].as_str().unwrap_or_default().to_string())).collect()
}

/// The document with `entry` under `key`, every other key and entry as it was (in place when the key was there).
pub fn merge(doc: Option<Value>, key: &str, entry: Value) -> Value {
    let mut doc = doc.filter(Value::is_object).unwrap_or_else(|| json!({"version": 1}));
    if !doc["vehicles"].is_object() {
        doc["vehicles"] = json!({});
    }
    doc["vehicles"][key] = entry;
    doc
}

pub fn read(path: &Path) -> anyhow::Result<Value> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

/// Writes `entry` under `key` into the catalog at `path`; a file that does not parse is left alone.
pub fn write(path: &Path, key: &str, entry: Value) -> anyhow::Result<()> {
    let doc = if path.exists() { Some(read(path)?) } else { None };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_string_pretty(&merge(doc, key, entry))? + "\n").with_context(|| format!("writing {}", path.display()))
}

/// The folder to look in (beside the Meshes folder under F4SE/Plugins/B21_Vehicles, or a source mod's
/// `catalog/`) and the files there named like the model (Coupe01.nif: Coupe.json).
pub fn catalogs_near(nif: &Path) -> (Option<PathBuf>, Vec<PathBuf>) {
    let Some(data) = nif.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("meshes"))).and_then(Path::parent) else {
        return (None, Vec::new());
    };
    let dirs: Vec<PathBuf> =
        [Some(data.join("F4SE/Plugins/B21_Vehicles")), data.parent().map(|mod_dir| mod_dir.join("catalog"))].into_iter().flatten().filter(|d| d.is_dir()).collect();
    let stem = nif.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let bare = stem.trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
    let mut found = Vec::new();
    for dir in &dirs {
        for file in fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            let name = file.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) && (name == stem || name == bare) {
                found.push(file);
            }
        }
    }
    (dirs.into_iter().next(), found)
}

/// The NIF is the source, saved unchanged unless parts are marked.
pub fn opened(nif: &Path, catalog: &Path, key: &str, entry: Value) -> Project {
    let (plugin, form) = key.split_once('|').unwrap_or((key, "000800"));
    let id = entry["editor_id"].as_str().map(str::to_string).unwrap_or_else(|| nif.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let preset = if entry.get("plane").is_some() {
        Preset::Plane
    } else if entry.get("rotor").is_some() {
        Preset::Helicopter
    } else if entry["boat"].is_object() {
        Preset::Boat
    } else if entry.get("skid_steer") == Some(&Value::Bool(true)) {
        Preset::Tank
    } else if entry.get("lean_node").is_some() {
        Preset::Bike
    } else {
        Preset::Car
    };
    let mounts = crate::points::mounts_path(catalog);
    let points = crate::points::read(&mounts, key).unwrap_or_else(|err| {
        log::warn!("vehicle maker: {err:#}");
        Vec::new()
    });
    Project {
        source: nif.to_string_lossy().into_owned(),
        points,
        vehicle: Vehicle { name: id.clone(), id, plugin: plugin.into(), preset, form: form.into(), entry, catalog: catalog.to_string_lossy().into_owned() },
        ..Project::default()
    }
}

pub fn node_names(bytes: &[u8]) -> Vec<String> {
    let Ok(nif) = NifFile::from_bytes(bytes, None) else { return Vec::new() };
    nif.blocks
        .iter()
        .filter(|b| b.type_name.ends_with("Node"))
        .filter_map(|b| match b.get_field("Name") {
            Some(NifValue::String(name)) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// Saves the entry into the project's catalog file, or a picked one; `None` when the pick was cancelled.
pub fn save(project: &mut Project, entry: Value, pick: bool) -> anyhow::Result<Option<PathBuf>> {
    let path = if pick || project.vehicle.catalog.is_empty() {
        let name = format!("{}.json", project.vehicle.id);
        let Some(path) = pick_save_file("Save the catalog", CATALOG_FILTERS, "json", &name, &project.vehicle.catalog) else { return Ok(None) };
        path
    } else {
        PathBuf::from(&project.vehicle.catalog)
    };
    write(&path, &project.furn_key(), entry)?;
    project.vehicle.catalog = path.to_string_lossy().into_owned();
    Ok(Some(path))
}

/// Seat offsets are metres from the first (the driver's) seat.
pub fn add_seat(project: &mut Project, cushion: [f64; 3]) -> Result<usize, &'static str> {
    let driver = project.seat.ok_or("Mark the driver's seat first (the Seat tool): the others are placed from it.")?;
    let seats = &mut project.vehicle.entry["seats"];
    if !seats.as_array().is_some_and(|s| !s.is_empty()) {
        *seats = json!([{"offset": [0.0, 0.0, 0.0]}]);
    }
    let seats = seats.as_array_mut().expect("seats");
    let first = vec3(&seats[0]["offset"]);
    let offset: [f64; 3] = std::array::from_fn(|k| round3(first[k] + (cushion[k] - driver[k]) / UNITS_PER_METRE));
    seats.push(json!({"offset": offset}));
    Ok(seats.len())
}

pub fn seat_cushions(project: &Project) -> Vec<[f64; 3]> {
    let (Some(driver), Some(seats)) = (project.seat, project.vehicle.entry["seats"].as_array()) else { return Vec::new() };
    let first = seats.first().map(|s| vec3(&s["offset"])).unwrap_or_default();
    seats.iter().skip(1).map(|s| std::array::from_fn(|k| driver[k] + (vec3(&s["offset"])[k] - first[k]) * UNITS_PER_METRE)).collect()
}

pub fn seat_guides(lines: &mut mesh_workspace::lines::Lines, project: &Project) {
    for at in seat_cushions(project) {
        for k in 0..3 {
            let (mut a, mut b) = (at.map(|c| c as f32), at.map(|c| c as f32));
            a[k] -= 8.0;
            b[k] += 8.0;
            lines.batch.push(a, b, [0.3, 0.7, 1.0, 1.0]);
        }
    }
}

fn vec3(v: &Value) -> [f64; 3] {
    std::array::from_fn(|k| v[k].as_f64().unwrap_or(0.0))
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, k| v.get(k)).filter(|v| !v.is_null())
}

fn set(v: &mut Value, path: &str, new: Value) {
    let mut at = v;
    for key in path.split('.') {
        if !at.is_object() {
            *at = json!({});
        }
        at = &mut at[key];
    }
    *at = new;
}

/// Removes the key, and the groups it leaves empty.
fn unset(v: &mut Value, path: &str) {
    fn remove(v: &mut Value, keys: &[&str]) {
        let Some(map) = v.as_object_mut() else { return };
        if let [key] = keys {
            map.shift_remove(*key);
            return;
        }
        if let Some(child) = map.get_mut(keys[0]) {
            remove(child, &keys[1..]);
            if child.as_object().is_some_and(|c| c.is_empty()) {
                map.shift_remove(keys[0]);
            }
        }
    }
    remove(v, &path.split('.').collect::<Vec<_>>());
}

fn is_key(text: &str) -> bool {
    text.split_once('|').is_some_and(|(plugin, id)| {
        let plugin = plugin.to_ascii_lowercase();
        (plugin.ends_with(".esp") || plugin.ends_with(".esm") || plugin.ends_with(".esl")) && (1..=8).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit())
    })
}

#[derive(Clone, Copy)]
enum Kind {
    Float(f64),
    Int(i64),
    Bool(bool),
    Text,
    /// A FormKey, "Plugin.esp|00ABCD".
    Key,
    Vec3([f64; 3]),
    Pair([f64; 2]),
    Choice(&'static [&'static str]),
    Floats(&'static [f64]),
    /// Strings (FormKeys or node names), one a line.
    Lines,
}

struct Field {
    /// Dotted path in the entry (or in a wheel, a seat, a sound, a paint).
    key: &'static str,
    label: &'static str,
    kind: Kind,
    tip: &'static str,
}

const fn f(key: &'static str, label: &'static str, kind: Kind, tip: &'static str) -> Field {
    Field { key, label, kind, tip }
}

use Kind::*;

const VEHICLE: &[Field] = &[
    f("health", "Health", Int(1000), "The engine's destructible-object health (DEST) the plugin gives the FURN."),
    f("explosion", "Explosion", Key, "What it goes off with at 0 health. Absent: vanilla's car nuke (Fallout4.esm|023D3B)."),
    f("armor", "Armor", Float(1.0), "The share of its riders' damage it takes on its own health: 1 an enclosed cab, less for an open seat. Absent: 0.25 on a two-wheeler (lean_node), else 1."),
    f("armored", "Armored", Bool(false), "Building and repairing it asks Armorer 1-3 in place of its class's Blacksmith rank (the tanks, the APCs)."),
    f("trunk", "Trunk weight", Float(0.0), "The weight its trunk holds; 0: no trunk."),
    f("flood_depth", "Flood depth", Float(0.0), "Water this far above the origin (game units) floods it: where its engine breathes. Absent: half its height."),
    f("wreck", "Wreck model", Key, "The STAT it is swapped to when destroyed. Absent: it keeps its own model, charred."),
    f("wreck_loot", "Wreck loot", Key, "The container (CONT) a searched hulk of it holds. Absent: B21_Veh_WreckLoot."),
    f("hulks", "Hulks", Lines, "Vanilla wreck bases (burned-out hulk statics) a placed one of which the player can restore into this vehicle. One FormKey a line."),
    f("kept_wrecks", "Kept wrecks", Lines, "Placed wrecks of those bases a quest or a room needs where they are: never restored or looted. One FormKey a line."),
    f("repair.steel", "Repair: steel", Int(0), "The scrap a full repair takes. With no repair key at all: a default bill from the health."),
    f("repair.rubber", "Repair: rubber", Int(0), "The scrap a full repair takes; a part not given takes none."),
    f("repair.oil", "Repair: oil", Int(0), "The scrap a full repair takes; a part not given takes none."),
    f("repair.gears", "Repair: gears", Int(0), "The scrap a full repair takes; a part not given takes none."),
    f("repair.screws", "Repair: screws", Int(0), "The scrap a full repair takes; a part not given takes none."),
    f("repair.circuitry", "Repair: circuitry", Int(0), "The scrap a full repair takes; a part not given takes none."),
];

const FUEL: &[Field] = &[
    f("fuel", "Burns fuel", Bool(true), "Off: it runs on nothing (the bicycle)."),
    f("fuel_rate", "Fuel rate", Float(1.0), "Fusion cores (or tanks) it burns per half hour at full load: 1 is a car's."),
    f("fuel_type", "Fuel type", Choice(&["core", "coolant", "oil"]), "core: fusion cores; coolant or oil burns the player's item from a tank instead."),
    f("pedal_fallback.max_torque", "Pedal torque", Float(0.0), "With its fuel spent the rider pedals it (a gas bicycle) with this engine torque; 0 with the top speed: no pedalling."),
    f("pedal_fallback.top_speed_kmh", "Pedal top speed (km/h)", Float(0.0), "The top speed pedalling it with its fuel spent."),
];

const DRIVING: &[Field] = &[
    f("first_person", "First person", Bool(true), "Off for a vehicle with no interior to look out of: it is driven from the chase view only."),
    f("hide_driver", "Hide driver", Bool(false), "The driver is hidden while seated. Absent: hidden when there is no first person."),
    f("first_person_eye", "First-person eye", Vec3([0.0; 3]), "Moves the first-person camera from the engine's spot above the seat marker (chassis axes, game units): to the seated driver's head."),
    f("chase_distance", "Chase distance", Float(650.0), "How far behind the driver the chase view starts (game units)."),
    f("lean_node", "Lean node", Text, "A node under the NIF root, at its origin, that everything drawn hangs under: a two-wheeler leans into its turns by it, rider and all."),
    f("hop_height", "Hop height", Float(0.3), "How far the front-wheel hop lifts the front axle (metres); 0: it does not hop."),
    f("pivot_deg_per_s", "Pivot rate (deg/s)", Float(0.0), "Turns on the spot at this rate at full lock when stopped with no pedal: a tracked vehicle."),
    f("skid_steer", "Skid steer", Bool(false), "Its wheels stay straight and the steering slows the inner track, driving too."),
    f("wheel_collide", "Wheel collide", Choice(&["", "raycast", "linearcast"]), "How the wheels find the ground: a ray down from each hardpoint, or the tyre's cylinder swept down. Absent: the [Vehicles] bRayCastWheels setting."),
    f("reorient.strength", "Reorient strength", Float(10.0), "How hard it rights itself when tipped."),
    f("reorient.damping", "Reorient damping", Float(4.0), "Damping of the righting."),
    f("skid.marks", "Skid marks", Bool(true), "Whether its skids leave tyre marks."),
    f("skid.width", "Skid mark width", Float(0.0), "Their width (game units). Absent: the tyre's."),
    f("back", "Room in the back", Bool(false), "It has room out of sight (a van's cargo space, a tank's hull): companions left without a seat ride hidden."),
    f("boost", "Boost", Bool(false), "Rover ability: forward and vertical boost."),
    f("survey", "Survey", Bool(false), "Rover ability: the survey pulse."),
    f("boost_tuning.vertical_force", "Boost vertical force", Float(20000.0), "Rover boost tuning."),
    f("boost_tuning.forward_force", "Boost forward force", Float(15000.0), "Rover boost tuning."),
    f("boost_tuning.vertical_accel", "Boost vertical accel", Float(0.0), "m/s², times the vehicle's physics mass: over 0, it is used in place of the vertical force, so one value suits any mass."),
    f("boost_tuning.forward_accel", "Boost forward accel", Float(0.0), "m/s², times the vehicle's physics mass: over 0, it is used in place of the forward force, so one value suits any mass."),
    f("boost_tuning.forward_max_speed", "Boost forward max speed", Float(35.0), "Rover boost tuning."),
    f("boost_tuning.forward_seconds", "Boost forward seconds", Float(3.0), "Rover boost tuning; 0 or less drops the tuning."),
    f("boost_tuning.vertical_seconds", "Boost vertical seconds", Float(1.75), "Rover boost tuning; 0 or less drops the tuning."),
    f("boost_tuning.recharge_delay", "Boost recharge delay", Float(1.5), "Rover boost tuning."),
    f("boost_tuning.recharge_seconds", "Boost recharge seconds", Float(5.0), "Rover boost tuning."),
];

const CHASSIS: &[Field] = &[
    f("physics.chassis.mass", "Mass (kg)", Float(1000.0), "The chassis' mass."),
    f("physics.chassis.gravity", "Gravity", Vec3([0.0, 0.0, -9.8]), "m/s^2."),
    f("physics.chassis.unit_inertia_yaw", "Unit inertia yaw", Float(1.0), "Havok chassis inertia, per unit mass."),
    f("physics.chassis.unit_inertia_roll", "Unit inertia roll", Float(1.0), "Havok chassis inertia, per unit mass."),
    f("physics.chassis.unit_inertia_pitch", "Unit inertia pitch", Float(1.0), "Havok chassis inertia, per unit mass."),
    f("physics.chassis.torque_roll_factor", "Torque roll factor", Float(0.625), "How much the wheels' forces roll the chassis; lower is steadier in turns."),
    f("physics.chassis.torque_pitch_factor", "Torque pitch factor", Float(0.5), "How much the wheels' forces pitch the chassis."),
    f("physics.chassis.torque_yaw_factor", "Torque yaw factor", Float(0.35), "How much the wheels' forces yaw the chassis."),
    f("physics.chassis.extra_torque_factor", "Extra torque factor", Float(-0.5), "Havok extra torque factor."),
    f("physics.chassis.friction_equalizer", "Friction equalizer", Float(0.5), "Havok friction equalizer."),
    f("physics.chassis.normal_clipping_angle_cos", "Normal clipping angle cos", Float(0.1), "Havok normal clipping angle (cosine)."),
    f("physics.chassis.max_friction_solver_mass_ratio", "Max friction solver mass ratio", Float(30.0), "Havok friction solver mass ratio."),
    f("physics.chassis.max_velocity_for_positional_friction", "Max velocity for positional friction", Float(0.0), "Havok positional friction speed."),
    f("physics.driver_input.steer_seconds", "Steer seconds", Float(0.0), "Seconds a steering key takes from centre to full lock; 0 = at once."),
    f("physics.driver_input.slope_change_point_x", "Input slope change point", Float(0.8), "Havok driver input curve."),
    f("physics.driver_input.initial_slope", "Input initial slope", Float(0.7), "Havok driver input curve."),
    f("physics.driver_input.dead_zone", "Input dead zone", Float(0.0), "Havok driver input dead zone."),
    f("physics.driver_input.auto_reverse", "Auto reverse", Bool(true), "Braking at a stop reverses."),
    f("physics.steering.max_steering_angle_deg", "Max steering angle (deg)", Float(35.0), "The steered wheels' angle at full lock."),
    f("physics.steering.max_speed_full_steering_angle_kmh", "Full lock up to (km/h)", Float(70.0), "Above this speed the lock narrows."),
    f("physics.steering.shown_steering_angle_deg", "Shown steering angle (deg)", Float(0.0), "How far the wheel models turn at full lock, for wheels boxed in by fenders; 0 = as far as the steering."),
    f("physics.aerodynamics.air_density", "Air density", Float(1.3), "Havok aerodynamics."),
    f("physics.aerodynamics.frontal_area", "Frontal area", Float(1.0), "Havok aerodynamics (m^2)."),
    f("physics.aerodynamics.drag_coefficient", "Drag coefficient", Float(0.7), "Havok aerodynamics."),
    f("physics.aerodynamics.lift_coefficient", "Lift coefficient", Float(-0.3), "Havok aerodynamics; negative presses it down."),
    f("physics.aerodynamics.extra_gravity", "Extra gravity", Vec3([0.0, 0.0, -5.0]), "Havok aerodynamics: extra gravity on the chassis (m/s^2)."),
    f("physics.velocity_damper.normal_spin_damping", "Normal spin damping", Float(0.0), "Havok velocity damper."),
    f("physics.velocity_damper.collision_spin_damping", "Collision spin damping", Float(4.0), "Havok velocity damper."),
    f("physics.velocity_damper.collision_threshold", "Collision threshold", Float(1.0), "Havok velocity damper."),
];

const ENGINE: &[Field] = &[
    f("physics.engine.max_torque", "Max torque", Float(500.0), "The engine's torque at the top of its curve."),
    f("physics.engine.min_rpm", "Min rpm", Float(1000.0), "Havok engine."),
    f("physics.engine.opt_rpm", "Optimal rpm", Float(5500.0), "Havok engine."),
    f("physics.engine.max_rpm", "Max rpm", Float(7500.0), "Havok engine."),
    f("physics.engine.torque_factor_at_min_rpm", "Torque factor at min rpm", Float(1.0), "A flat low end: 0.8 of the torque at min rpm stalled vehicles on a garage ramp."),
    f("physics.engine.torque_factor_at_max_rpm", "Torque factor at max rpm", Float(0.8), "Havok engine."),
    f("physics.engine.resistance_factor_at_min_rpm", "Resistance at min rpm", Float(0.05), "Havok engine."),
    f("physics.engine.resistance_factor_at_opt_rpm", "Resistance at optimal rpm", Float(0.1), "Havok engine."),
    f("physics.engine.resistance_factor_at_max_rpm", "Resistance at max rpm", Float(0.3), "Havok engine."),
    f("physics.engine.clutch_slip_rpm", "Clutch slip rpm", Float(0.0), "0 = no clutch slip: with slip the rpm meter and the engine sound jump about in the first few km/h."),
    f("physics.transmission.top_speed_kmh", "Top speed (km/h)", Float(130.0), "The gearing is made for this top speed."),
    f("physics.transmission.gear_ratios", "Gear ratios", Floats(&[2.0, 1.5, 1.15, 0.9, 0.75]), "Comma separated, first gear first."),
    f("physics.transmission.downshift_rpm", "Downshift rpm", Float(3500.0), "Havok transmission."),
    f("physics.transmission.upshift_rpm", "Upshift rpm", Float(6500.0), "Havok transmission."),
    f("physics.transmission.clutch_delay_time", "Clutch delay (s)", Float(0.2), "The shift: Havok sends no torque while it runs."),
    f("physics.transmission.reverse_gear_ratio", "Reverse gear ratio", Float(0.0), "0 = first gear's ratio."),
    f("physics.transmission.primary_transmission_ratio", "Primary ratio", Float(0.0), "0 = derived from the top speed."),
    f("physics.brake.wheels_min_time_to_block", "Wheels min time to block", Float(1000.0), "Havok brake: seconds of hard braking before the wheels lock."),
];

/// Every wheel's defaults: the physics `wheel`, `suspension` and `brake` groups, which a wheel entry overrides key by key.
const WHEEL: &[Field] = &[
    f("physics.wheel.radius", "Radius (m)", Float(0.4), "Set from the marked wheels on export."),
    f("physics.wheel.width", "Width (m)", Float(0.2), "Set from the marked wheels on export."),
    f("physics.wheel.mass", "Mass (kg)", Float(10.0), "A wheel's mass."),
    f("physics.wheel.friction", "Friction", Float(1.5), "Tyre grip."),
    f("physics.wheel.max_friction", "Max friction", Float(3.0), "Absent: twice the friction."),
    f("physics.wheel.viscosity_friction", "Viscosity friction", Float(0.25), "Havok wheel."),
    f("physics.wheel.slip_angle", "Slip angle", Float(0.0), "Havok wheel."),
    f("physics.wheel.force_feedback_multiplier", "Force feedback multiplier", Float(0.1), "Havok wheel."),
    f("physics.wheel.max_contact_body_acceleration", "Max contact body acceleration", Float(19.6), "Havok wheel."),
    f("physics.wheel.torque_ratio", "Torque ratio", Float(-1.0), "A wheel's share of the engine torque; negative = an equal share."),
    f("physics.suspension.suspension_length", "Suspension length (m)", Float(0.35), "Spring travel."),
    f("physics.suspension.suspension_strength", "Suspension strength", Float(50.0), "Spring stiffness."),
    f("physics.suspension.damping_compression", "Damping compression", Float(2.0), "Havok suspension."),
    f("physics.suspension.damping_relaxation", "Damping relaxation", Float(2.0), "Havok suspension."),
    f("physics.suspension.suspension_sag", "Suspension sag (m)", Float(0.0), "How far the suspension is already compressed in the pose the model shows, so how far the wheel droops below it with nothing under it; 0 = the model shows it fully extended."),
    f("physics.brake.max_braking_torque", "Max braking torque", Float(1500.0), "Havok brake."),
    f("physics.brake.min_pedal_input_to_block", "Min pedal to block", Float(0.9), "Havok brake: the pedal that locks the wheels."),
];

/// One wheel's keys; those of WHEEL may be given too (the wheel's own value over the group's).
const A_WHEEL: &[Field] = &[
    f("node", "Node", Text, "The wheel's node in the NIF."),
    f("axle", "Axle", Int(0), "0 (front) or 1 (rear); both axles need a wheel."),
    f("steers", "Steers", Bool(false), "It turns with the steering."),
    f("counter_steers", "Counter-steers", Bool(false), "It turns against the steering (a forklift's, a tracked vehicle's rear hidden wheels)."),
    f("steer_ratio", "Steer ratio", Float(0.0), "Its steering angle's tangent as a share of the steering wheels' (1 steers, -1 counter-steers); over steers."),
    f("handbrake", "Handbrake", Bool(false), "The handbrake holds it."),
    f("track_offset", "Track offset (m)", Float(0.0), "The physics wheel sits this far right of its node: two entries on one node, one each side, are the unseen pair that holds a two-wheeler up."),
    f("ahead_offset", "Ahead offset (m)", Float(0.0), "And this far ahead of it: a single-axle cart's wheel is two entries, one each side of its axle."),
    f("ik_driver", "IK driver", Text, "A node that drives IK from the wheel."),
    f("hardpoint_up_offset", "Hardpoint up offset", Float(0.0), "A converted Starfield wheel's VCCD UpOffset; the sag is its negative (suspension_sag wins)."),
];

const RIDER: &[Field] = &[
    f("rider.lean_deg_per_g", "Lean (deg per g)", Float(10.0), "Spine lean per g of acceleration felt in the seat; negative leans into a turn."),
    f("rider.looseness", "Looseness", Float(0.25), "How loosely the body rides the seat, 0..1: 0 stiff, 1 a lively spring that lags, overshoots and bounces."),
    f("rider.arm_reach", "Arm reach", Float(0.95), "First person: the share of their length the arms reach to the grips with, 0.8..0.99 (0.98 for handlebars)."),
    f("rider.roof", "Roof", Float(0.0), "The underside of the roof over the seat (chassis z, game units): the third-person head ducks under it. Absent: open."),
    f("rider.steering.node", "Steering node", Text, "The node that turns with the steering (a wheel, a handlebar), directly under the NIF root. Set on export from the marked steering wheel."),
    f("rider.steering.axis", "Steering axis", Vec3([0.0, 1.0, 0.0]), "Chassis space, pointing away from the driver: the node turns clockwise about it for a right turn."),
    f("rider.steering.turn_deg", "Steering turn (deg)", Float(80.0), "The node's turn at full lock."),
    f("rider.steering.pitch_deg", "Stick pitch (deg)", Float(0.0), "A stick (a rotorcraft's cyclic): its tilt toward the nose at full W."),
    f("rider.steering.left_hand", "Left hand", Vec3([0.0; 3]), "The middle of what the left hand holds, offset from the node's rest position (chassis axes, game units)."),
    f("rider.steering.right_hand", "Right hand", Vec3([0.0; 3]), "The middle of what the right hand holds."),
    f("rider.steering.left_grip", "Left grip", Vec3([0.0; 3]), "The way the held tube runs under the left hand, index finger to little finger; zero = down the rim of a wheel."),
    f("rider.steering.right_grip", "Right grip", Vec3([0.0; 3]), "The same for the right hand."),
    f("rider.steering.grip_radius", "Grip radius", Float(1.2), "The held tube's radius, game units."),
    f("rider.feet.left", "Left footrest", Vec3([0.0; 3]), "Fixed footrests (a motorcycle's footpegs): the middle of each, chassis frame, game units. Both needed."),
    f("rider.feet.right", "Right footrest", Vec3([0.0; 3]), "The right footrest."),
    f("rider.pedals.crank", "Pedal crank", Text, "A bicycle's crank node at the bottom bracket: it turns with the rear wheel while pedalling."),
    f("rider.pedals.left", "Left pedal", Text, "The left pedal node under the crank."),
    f("rider.pedals.right", "Right pedal", Text, "The right pedal node under the crank."),
    f("rider.pedals.metres_per_turn", "Metres per crank turn", Float(0.0), "How far one turn of the crank carries it."),
];

const FX: &[Field] = &[
    f("fx.headlight", "Headlight", Key, "The headlight's light."),
    f("fx.boost", "Boost effect", Key, "The boost effect, on the thrusters' nodes."),
    f("fx.vertical_boost", "Vertical boost effect", Key, "The vertical boost effect."),
    f("fx.thrusters", "Thruster nodes", Lines, "Nodes the boost effects sit on, one a line; names containing \"Vertical\" carry the vertical boost."),
    f("fx.vertical_thrusters", "Vertical thruster nodes", Lines, "Nodes that carry the vertical boost whatever their names."),
];

const A_SOUND: &[Field] = &[
    f("start_sndr", "Start", Key, "The SNDR played when it starts (a loop for the motor)."),
    f("stop_sndr", "Stop", Key, "The SNDR played when it ends."),
    f("rtpc", "Follows", Choice(&["", "rpm", "speed", "throttle"]), "The loop's pitch follows this."),
    f("pitch", "Pitch", Pair([1.0, 1.0]), "The loop's pitch at the bottom and top of what it follows. A recorded idle wants 1 at idle."),
    f("throttle_db", "Loudness (dB)", Pair([0.0, 0.0]), "dB at the bottom and top of what it follows (replaces the SNDR's static attenuation)."),
    f("loops_after", "Loops after (s)", Float(0.0), "engine_start only: seconds in when the loops start. Absent: once it has ended."),
];

const A_SEAT: &[Field] = &[
    f("offset", "Offset (m)", Vec3([0.0; 3]), "Where the seat is: metres, chassis axes, relative to the first seat's offset (the driver sits on the FURN's marker)."),
    f("marker", "Marker", Text, "A node marking the seat."),
    f("keyword", "Keyword", Text, "A keyword for the seat."),
    f("stand", "Stand", Bool(false), "A deck or cabin floor: a person stands there."),
];

const A_PAINT: &[Field] = &[
    f("name", "Name", Text, "Shown in Customize."),
    f("swap", "Material swap", Key, "The MSWP it applies; absent: the model's own look (the first paint)."),
    f("vehicle_name", "Vehicle name", Text, "The vehicle's name in this paint."),
];

const TURRET: &[Field] = &[
    f("weapon", "Weapon", Key, "The one weapon (WEAP), on the turret, with its meter and sound below; a weapons list replaces it."),
    f("turret.name", "Weapon name", Text, "Shown instead of the WEAP's name."),
    f("turret.ammo", "Ammo", Key, "The ammo it uses."),
    f("turret.projectile", "Projectile", Key, "The PROJ it fires in place of its ammo's; absent: the WEAP's own."),
    f("turret.recharge_seconds", "Recharge (s)", Float(2.0), "Its meter refills over this once the trigger has rested 0.25 s."),
    f("turret.shots_per_charge", "Shots per charge", Float(10.0), "Shots a full meter holds."),
    f("turret.fire_sndr", "Fire sound", Key, "The SNDR it fires with; absent: the WEAP's attack sound."),
    f("turret.model", "Model", Text, "Meshes-relative NIF; absent = the weapon's own model."),
    f("turret.muzzle_node", "Muzzle node", Text, "The muzzle's node."),
    f("turret.offset", "Offset", Vec3([0.0; 3]), "Under the vehicle's TurretBase node, game units."),
    f("turret.pitch", "Pitch (deg)", Float(0.0), "VCTT angle."),
    f("turret.yaw", "Yaw (deg)", Float(0.0), "VCTT angle."),
    f("turret.roll", "Roll (deg)", Float(0.0), "VCTT angle."),
    f("turret.scale", "Scale", Float(1.0), "The turret model's scale."),
    f("turret.yaw_deg_per_s", "Yaw rate (deg/s)", Float(60.0), "How fast it turns at most."),
    f("turret.pitch_deg_per_s", "Pitch rate (deg/s)", Float(40.0), "0 keeps it level (a crane's cab, which only slews)."),
    f("turret.carries_driver", "Carries the driver", Bool(false), "The driver sits in it (a crane's cab) and turns with it."),
];

const WATER: &[Field] = &[
    f("boat.draft", "Boat: draft", Float(0.0), "How deep the keel sits at rest."),
    f("boat.half_beam", "Boat: half beam", Float(0.0), "Half the width of the box the hull floats on."),
    f("boat.half_length", "Boat: half length", Float(0.0), "Half the length of that box."),
    f("boat.propeller", "Boat: propeller", Vec3([0.0; 3]), "It pushes only while under water."),
    f("boat.propeller_spin.nodes", "Boat: screw nodes", Lines, "The screws drawn turning: each node (origin at its hub) spins right-handed about the axis. The Screw parts fill it on export."),
    f("boat.propeller_spin.axis", "Boat: screw axis", Vec3([0.0, 1.0, 0.0]), "The axis the screws spin about (their parent's axes); none without an axis."),
    f("boat.propeller_spin.rpm", "Boat: screw rpm", Float(0.0), "They spin at up to this rpm; none without a positive rpm."),
    f("boat.thrust", "Boat: thrust", Float(1.0), "m/s^2 at full throttle, which quadratic drag stops at the top speed."),
    f("boat.top_speed_kmh", "Boat: top speed (km/h)", Float(25.0), "Its top speed."),
    f("boat.turn_deg_per_s", "Boat: turn rate (deg/s)", Float(20.0), "The yaw rate at full rudder."),
    f("boat.turns_at_rest", "Boat: turns at rest", Bool(false), "A rowboat turns with no way on."),
    f("boat.spray", "Boat: spray", Bool(true), "Spray at the stem under way."),
    f("boat.trim_deg", "Boat: trim (deg)", Float(0.0), "A planing hull's bow lift at the top speed."),
    f("hover.height", "Hover: height", Float(0.0), "Ride height."),
    f("hover.half_beam", "Hover: half beam", Float(0.0), "Half its width."),
    f("hover.half_length", "Hover: half length", Float(0.0), "Half its length."),
    f("hover.thrust", "Hover: thrust", Float(1.0), "m/s^2 at full throttle."),
    f("hover.top_speed_kmh", "Hover: top speed (km/h)", Float(60.0), "Its top speed."),
    f("hover.turn_deg_per_s", "Hover: turn rate (deg/s)", Float(40.0), "Its yaw rate."),
];

const PLANE: &[Field] = &[
    f("plane.flight.stall_kmh", "Plane: stall (km/h)", Float(90.0), "It flies above this speed. A flight block that makes no sense (top at or under stall, a rate at 0) keeps the default airframe's."),
    f("plane.flight.top_speed_kmh", "Plane: top speed (km/h)", Float(198.0), "Its top speed at full throttle, where quadratic drag stops the thrust."),
    f("plane.flight.thrust", "Plane: thrust", Float(8.0), "m/s^2 at full throttle."),
    f("plane.flight.roll_deg_per_s", "Plane: roll rate (deg/s)", Float(85.9), "The roll rate at full aileron."),
    f("plane.flight.pitch_deg_per_s", "Plane: pitch rate (deg/s)", Float(45.8), "The pitch rate at full elevator."),
    f("plane.trim.pitch_deg", "Plane: trim pitch (deg)", Float(0.0), "The airframe's pitch in the model: a model parked nose-up is flown level."),
    f("plane.trim.roll_deg", "Plane: trim roll (deg)", Float(0.0), "The airframe's bank in the model."),
    f("plane.flaps.seconds", "Plane: flaps seconds", Float(3.0), "Seconds the flaps take to go down (each part's deg, down)."),
    f("plane.ailerons.seconds", "Plane: ailerons seconds", Float(3.0), "Seconds the ailerons take to their full turn (each part's deg at full right)."),
    f("plane.elevators.seconds", "Plane: elevators seconds", Float(3.0), "Seconds the elevators take to their full turn (each part's deg at full nose up)."),
    f("plane.rudders.seconds", "Plane: rudders seconds", Float(3.0), "Seconds the rudders take to their full turn (each part's deg at full right)."),
    f("plane.propeller.nodes", "Plane: propeller nodes", Lines, "Each node (origin at its hub) spins right-handed about the axis. The propeller parts fill it on export."),
    f("plane.propeller.axis", "Plane: propeller axis", Vec3([0.0, 1.0, 0.0]), "The axis they spin about (their parent's axes); none without an axis."),
    f("plane.propeller.rpm", "Plane: propeller rpm", Float(0.0), "They spin at up to this rpm; none without a positive rpm."),
];

const ROTOR: &[Field] = &[
    f("rotor.flight.cruise_kmh", "Rotor: cruise (km/h)", Float(72.0), "Its cruise speed. A cruise, climb, sink or turn rate at 0 or under: B21_Vehicles refuses the vehicle."),
    f("rotor.flight.boost_kmh", "Rotor: boost (km/h)", Float(113.0), "Its speed flying fast (Shift); at least the cruise."),
    f("rotor.flight.climb", "Rotor: climb (m/s)", Float(8.6), "Its climb rate."),
    f("rotor.flight.sink", "Rotor: sink (m/s)", Float(7.1), "Its descent rate."),
    f("rotor.flight.turn_deg_per_s", "Rotor: turn rate (deg/s)", Float(51.6), "Its yaw rate."),
    f("rotor.flight.cruise_lean_deg", "Rotor: cruise lean (deg)", Float(0.0), "Nose down held at the cruise speed, more or less with the speed."),
    f("rotor.rotors.rpm", "Rotor: rpm", Float(0.0), "The rotors spin at up to this rpm with the spool. The rotor parts fill the nodes, each with its own axis, on export."),
];

const A_MUZZLE: &[Field] = &[
    f("node", "Muzzle node", Text, "Where its shots leave; under the turret's C_Head it fires where the turret aims. The Gun part fills it on export."),
    f("recoil", "Recoil node", Text, "A node that slides back along its parent's -Y as it fires."),
    f("travel", "Recoil travel", Float(0.0), "How far it slides back (game units)."),
];

const A_TRACK: &[Field] = &[
    f("node", "Node", Text, "A road wheel or sprocket under the NIF root: it turns about X as a wheel of its radius rolling with its track."),
    f("radius", "Radius", Float(0.0), "Game units; a sprocket's is the links' loop radius, so its teeth keep pace with them."),
    f("wheels", "Rides on", Lines, "The physics wheel it rises and falls with (or two: it stays midway)."),
];

/// A track's tread, in `chains`; its pulleys ([y, z, r] from the front, a fourth entry the physics wheel lifting one) are in the raw JSON.
const A_CHAIN: &[Field] = &[
    f("node", "Node", Text, "The links' nodes are this and two digits."),
    f("count", "Links", Int(0), "How many links go round the loop (1-99)."),
    f("x", "Centre line x", Float(0.0), "The track's distance from the centre line (game units): how far it runs turning."),
    f("hinged", "Hinged", Bool(false), "Track plates pinned at their ends: they lie straight between their pins."),
];

const A_HINGED: &[Field] = &[
    f("node", "Node", Text, "The node (its origin on the hinge) it turns."),
    f("axis", "Axis", Vec3([0.0; 3]), "It turns right-handed about this axis (its parent's axes); none: it does not turn."),
    f("deg", "Turn (deg)", Float(0.0), "Flaps: down. Ailerons and rudders: at full right. Elevators: at full nose up."),
];

const RIGS: &[Field] = &[
    f("lift.node", "Lift node", Text, "The node the lift turns (a loader's arms)."),
    f("lift.level_node", "Lift level node", Text, "A node kept level as it lifts (the bucket)."),
    f("lift.max_deg", "Lift max (deg)", Float(0.0), "Its travel; 0: no lift."),
    f("lift.seconds", "Lift seconds", Float(3.0), "Seconds for the full travel."),
    f("hook.node", "Hook node", Text, "A crane's hook node."),
    f("hook.reach", "Hook reach", Float(150.0), "How far it reaches."),
    f("hook.beam", "Hook beam", Bool(false), "Draws a beam to what it holds."),
];

#[derive(Default)]
pub struct CatalogEditor {
    raw: String,
    raw_of: Value,
    raw_error: String,
    new_sound: usize,
    pending_preset: Option<Preset>,
    choice: Option<Pending>,
    nodes_of: String,
    nodes: Vec<String>,
}

struct Pending {
    /// A finished vehicle being opened; none = the entry goes into the current project.
    nif: Option<PathBuf>,
    catalog: PathBuf,
    doc: Value,
    pick: usize,
}

pub enum Action {
    Open(Project),
    ChangeType(Preset),
    Save { pick: bool },
    Status(String),
}

impl CatalogEditor {
    /// `nif` set opens a finished vehicle, else loads an entry into `project`; returns the project to open
    /// once nothing more is asked.
    pub fn start_open(&mut self, nif: Option<&Path>, catalog: Option<&Path>, project: &mut Project) -> anyhow::Result<Option<Project>> {
        let catalog = match catalog {
            Some(path) => path.to_path_buf(),
            None => {
                let (dir, found) = nif.map(catalogs_near).unwrap_or_default();
                match found.as_slice() {
                    [one] => one.clone(),
                    _ => {
                        let start = dir.map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                        let Some(path) = pick_file("Its B21_Vehicles catalog", CATALOG_FILTERS, &start) else { return Ok(None) };
                        path
                    }
                }
            }
        };
        let doc = read(&catalog)?;
        let listed = entries(&doc);
        if listed.is_empty() {
            bail!("{} has no vehicles", catalog.display());
        }
        let stem = nif.and_then(Path::file_stem).map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let pick = listed.iter().position(|(_, id)| !stem.is_empty() && id.to_ascii_lowercase().contains(stem.trim_end_matches(|c: char| c.is_ascii_digit()))).unwrap_or(0);
        let choice = Pending { nif: nif.map(Path::to_path_buf), catalog, doc, pick };
        if listed.len() == 1 {
            return Ok(Self::take(choice, project));
        }
        self.choice = Some(choice);
        Ok(None)
    }

    fn take(choice: Pending, project: &mut Project) -> Option<Project> {
        let (key, _) = entries(&choice.doc).swap_remove(choice.pick);
        let entry = choice.doc["vehicles"][&key].clone();
        match &choice.nif {
            Some(nif) => Some(opened(nif, &choice.catalog, &key, entry)),
            None => {
                let loaded = opened(Path::new(&project.source), &choice.catalog, &key, entry);
                project.vehicle = Vehicle { name: project.vehicle.name.clone(), ..loaded.vehicle };
                if !loaded.points.is_empty() {
                    project.points = loaded.points;
                }
                None
            }
        }
    }

    pub fn draw_popups(&mut self, ui: &Ui, project: &mut Project) -> Option<Action> {
        let mut action = None;
        if let Some(choice) = &mut self.choice {
            if !ui.is_popup_open(CHOOSE_POPUP) {
                ui.open_popup(CHOOSE_POPUP);
            }
            if let Some(_popup) = ui.begin_modal_popup_config(CHOOSE_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() {
                ui.text(format!("{} holds several vehicles:", choice.catalog.display()));
                for (k, (key, id)) in entries(&choice.doc).iter().enumerate() {
                    if ui.selectable_config(format!("{id}   ({key})##choose{k}")).selected(choice.pick == k).build() {
                        choice.pick = k;
                    }
                }
                let (ok, cancel) = (ui.button("Open"), {
                    ui.same_line();
                    ui.button("Cancel")
                });
                if ok || cancel {
                    ui.close_current_popup();
                    let choice = self.choice.take().expect("a choice");
                    if ok {
                        let loaded = choice.catalog.display().to_string();
                        action = Some(match Self::take(choice, project) {
                            Some(opened) => Action::Open(opened),
                            None => Action::Status(format!("Loaded the entry from {loaded}")),
                        });
                    }
                }
            }
        }
        if let Some(preset) = self.pending_preset {
            if !ui.is_popup_open(PRESET_POPUP) {
                ui.open_popup(PRESET_POPUP);
            }
            if let Some(_popup) = ui.begin_modal_popup_config(PRESET_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() {
                ui.text(format!("Switch from {} to {}?", project.vehicle.preset.label(), preset.label()));
                ui.text("This replaces your catalog settings. Your model and marked parts stay.");
                let switch = ui.button(format!("Switch to {}", preset.label()));
                ui.same_line();
                if switch || ui.button("Cancel") {
                    if switch {
                        action = Some(Action::ChangeType(preset));
                    }
                    self.pending_preset = None;
                    ui.close_current_popup();
                }
            }
        }
        action
    }

    pub fn draw_vehicle_type(&mut self, ui: &Ui, vehicle: &Vehicle) -> Option<Action> {
        let mut index = Preset::ALL.iter().position(|p| *p == vehicle.preset).unwrap_or(0);
        let changed = ui.combo_simple_string(row(ui, "Vehicle type", false), &mut index, &Preset::ALL.map(Preset::label));
        tooltip(
            ui,
            "This sets the driving and part options for the whole vehicle.\nTurret and Gun work on every type.\n\
             Boat adds Screw. Helicopter adds Rotor.\nPlane adds Propeller, Flap, Aileron, Elevator and Rudder.\nTank adds Track link.",
        );
        let chosen = Preset::ALL[index];
        if !changed || chosen == vehicle.preset {
            return None;
        }
        if vehicle.entry != vehicle.preset.template() {
            self.pending_preset = Some(chosen);
            return None;
        }
        Some(Action::ChangeType(chosen))
    }

    /// `source` is the model's bytes, for the part nodes a finished vehicle has.
    pub fn draw(&mut self, ui: &Ui, project: &mut Project, source: Option<&[u8]>) -> Option<Action> {
        let _wrap = ui.push_text_wrap_pos(0.0);
        let mut action = None;
        if ui.button("Save") {
            action = Some(Action::Save { pick: false });
        }
        tooltip(ui, "Writes the entry (and the mod points) into its catalog file, keeping the file's other entries.");
        flow(ui, button_width(ui, "Save as..."));
        if ui.button("Save as...") {
            action = Some(Action::Save { pick: true });
        }
        flow(ui, button_width(ui, "Load entry..."));
        if ui.button("Load entry...") {
            if let Err(err) = self.start_open(None, None, project) {
                action = Some(Action::Status(format!("Could not load the entry: {err:#}")));
            }
        }
        tooltip(ui, "Take a vehicle's entry from a catalog file into this project (the model stays).");
        let file = if project.vehicle.catalog.is_empty() { "not saved yet".to_string() } else { project.vehicle.catalog.clone() };
        ui.text_disabled(format!("{file}, entry {}", project.furn_key()));

        action = self.draw_vehicle_type(ui, &project.vehicle).or(action);
        ui.input_text(row(ui, "FURN id", false), &mut project.vehicle.form).build();
        tooltip(ui, "The FURN's object id in the plugin (6 hex digits); with the plugin it keys the entry.");

        self.draw_part_nodes(ui, project, source);
        let entry = &mut project.vehicle.entry;
        if !entry.is_object() {
            *entry = json!({});
        }
        section(ui, "Vehicle, health and repair", entry, VEHICLE);
        section(ui, "Fuel", entry, FUEL);
        section(ui, "Driving and camera", entry, DRIVING);
        if header(ui, "Physics", TreeNodeFlags::empty()) {
            ui.indent();
            section(ui, "Chassis, steering and aerodynamics", entry, CHASSIS);
            section(ui, "Engine, transmission and brake", entry, ENGINE);
            section(ui, "Wheel and suspension (every wheel)", entry, WHEEL);
            ui.unindent();
        }
        if header(ui, "Wheels", TreeNodeFlags::empty()) {
            self.draw_wheels(ui, project);
        }
        let entry = &mut project.vehicle.entry;
        section(ui, "Rider", entry, RIDER);
        if header(ui, "Seats and passengers", TreeNodeFlags::empty()) {
            ui.text_wrapped("The first seat is the driver's. The Passenger tool adds a seat where you click a cushion.");
            list(ui, entry, "seats", A_SEAT, |_, s| s["marker"].as_str().unwrap_or("Seat").to_string(), json!({"offset": [0.0, 0.0, 0.0]}));
        }
        if header(ui, "Sounds", TreeNodeFlags::empty()) {
            self.draw_sounds(ui, entry);
        }
        if header(ui, "Effects and lamps", TreeNodeFlags::empty()) {
            fields(ui, entry, FX, "fx");
            ui.text_disabled("Headlamp lens middles (set on export from the Headlamp tool's clicks):");
            vec3_list(ui, entry, "fx.lamps.at");
        }
        if header(ui, "Paints", TreeNodeFlags::empty()) {
            ui.text_wrapped("The paint jobs Customize offers, the model's own first; fewer than two: no choice.");
            list(ui, entry, "paints", A_PAINT, |_, p| p["name"].as_str().unwrap_or("Paint").to_string(), json!({"name": "New paint"}));
        }
        if header(ui, "Turret", TreeNodeFlags::empty()) {
            let defaults = crate::project::turret_defaults(&project.parts, entry);
            if defaults.get("weapon").is_some() {
                ui.text_disabled("The Gun part uses the tank cannon until you set a weapon here.");
            }
            for field in TURRET {
                widget(ui, entry, field, get(&defaults, field.key), "turret");
            }
            if let Some(turret) = entry.get_mut("turret").filter(|t| t.is_object()) {
                ui.text_disabled("Muzzles (the Gun part fills them on export):");
                list(ui, turret, "muzzles", A_MUZZLE, |_, m| m["node"].as_str().unwrap_or("Muzzle").to_string(), json!({"node": ""}));
            }
        }
        if header(ui, "Tracks", TreeNodeFlags::empty()) {
            ui.text_wrapped("A tank's: the marked wheels and Track links fill them on export.");
            list(ui, entry, "tracks", A_TRACK, |_, t| t["node"].as_str().unwrap_or("Part").to_string(), json!({"node": "", "radius": 10.0}));
            list(ui, entry, "chains", A_CHAIN, |_, c| c["node"].as_str().unwrap_or("Chain").to_string(), json!({"node": "", "count": 1, "hinged": true, "pulleys": []}));
        }
        section(ui, "Boat and hover", entry, WATER);
        // Only the section the preset has: an entry with both a plane and a rotor is refused.
        if entry.get("rotor").is_some() {
            section(ui, "Helicopter", entry, ROTOR);
        }
        if entry.get("plane").is_some() && header(ui, "Plane", TreeNodeFlags::empty()) {
            fields(ui, entry, PLANE, "plane");
            for group in ["flaps", "ailerons", "elevators", "rudders"] {
                let Some(hinged) = entry.get_mut("plane").and_then(|p| p.get_mut(group)).filter(|g| g.is_object()) else { continue };
                let _id = ui.push_id(group);
                ui.text_disabled(format!("{group} (the control surfaces fill them on export, keeping a node's turn):"));
                list(ui, hinged, "parts", A_HINGED, |_, p| p["node"].as_str().unwrap_or("Part").to_string(), json!({"node": "", "axis": [1.0, 0.0, 0.0], "deg": 0.0}));
            }
        }
        section(ui, "Lift and hook", entry, RIGS);
        self.draw_raw(ui, entry);
        action
    }

    fn draw_part_nodes(&mut self, ui: &Ui, project: &Project, source: Option<&[u8]>) {
        if self.nodes_of != project.source {
            self.nodes_of = project.source.clone();
            self.nodes = source.map(node_names).unwrap_or_default();
        }
        let entry = &project.vehicle.entry;
        let mut named: Vec<&str> = entry["wheels"].as_array().into_iter().flatten().filter_map(|w| w["node"].as_str()).collect();
        named.extend(["rider.steering.node", "lean_node"].iter().filter_map(|k| get(entry, k).and_then(Value::as_str)));
        named.dedup();
        if named.is_empty() || !header(ui, "Part nodes in the model", TreeNodeFlags::empty()) {
            return;
        }
        ui.text_wrapped("The nodes the entry names. A finished model keeps them: it is saved unchanged unless you mark parts and export it again.");
        for name in named {
            if self.nodes.iter().any(|n| n == name) {
                ui.text(format!("  {name}"));
            } else {
                ui.text_colored(semantic_color(ui, "warning"), format!("  {name} (not in the model)"));
            }
        }
    }

    fn draw_wheels(&mut self, ui: &Ui, project: &mut Project) {
        ui.text_wrapped("Exporting writes one wheel for each marked Wheel part (two for a centred one); what you set on a wheel here stays with it.");
        if project.wheels().next().is_some() && ui.small_button("Fill from the marked wheels") {
            project.vehicle.entry["wheels"] = project.entry(None, &[], &[], &[])["wheels"].clone();
        }
        let entry = &mut project.vehicle.entry;
        let mut shared = entry["physics"]["wheel"].clone();
        for group in ["suspension", "brake"] {
            if let (Some(into), Some(from)) = (shared.as_object_mut(), entry["physics"][group].as_object()) {
                into.extend(from.clone());
            } else if shared.is_null() {
                shared = entry["physics"][group].clone();
            }
        }
        let overrides: Vec<Field> = WHEEL.iter().map(|w| f(w.key.rsplit('.').next().expect("a key"), w.label, w.kind, w.tip)).collect();
        let Some(wheels) = entry.get_mut("wheels").and_then(Value::as_array_mut) else {
            if ui.small_button("+ Wheel") {
                entry["wheels"] = json!([{"node": "", "axle": 0}]);
            }
            return;
        };
        let mut remove = None;
        for (k, wheel) in wheels.iter_mut().enumerate() {
            let title = format!("{} (axle {})##wheel{k}", wheel["node"].as_str().unwrap_or("?"), wheel["axle"]);
            let Some(_node) = ui.tree_node(title) else { continue };
            fields(ui, wheel, A_WHEEL, &format!("w{k}"));
            ui.text_disabled("Over the shared wheel and suspension:");
            for field in &overrides {
                widget(ui, wheel, field, shared.get(field.key), &format!("w{k}"));
            }
            if ui.small_button(format!("Remove wheel##rmw{k}")) {
                remove = Some(k);
            }
        }
        if let Some(k) = remove {
            wheels.remove(k);
        }
        if ui.small_button("+ Wheel") {
            wheels.push(json!({"node": "", "axle": 0}));
        }
    }

    fn draw_sounds(&mut self, ui: &Ui, entry: &mut Value) {
        if !entry["sounds"].is_object() {
            entry["sounds"] = json!({});
        }
        let sounds = entry["sounds"].as_object_mut().expect("sounds");
        let mut remove = None;
        for (event, sound) in sounds.iter_mut() {
            let Some(_node) = ui.tree_node(format!("{event}##sound_{event}")) else { continue };
            fields(ui, sound, A_SOUND, &format!("s{event}"));
            if ui.small_button(format!("Remove##rms{event}")) {
                remove = Some(event.clone());
            }
        }
        if let Some(event) = remove {
            sounds.shift_remove(&event);
        }
        let free: Vec<&str> = SOUND_EVENTS.iter().copied().filter(|e| !sounds.contains_key(*e)).collect();
        if free.is_empty() {
            return;
        }
        self.new_sound = self.new_sound.min(free.len() - 1);
        ui.set_next_item_width(-(button_width(ui, "+ Sound") + ui.clone_style().item_spacing()[0]));
        ui.combo_simple_string("##new_sound", &mut self.new_sound, &free);
        ui.same_line();
        if ui.button("+ Sound") {
            sounds.insert(free[self.new_sound].to_string(), json!({}));
        }
        if sounds.is_empty() {
            entry.as_object_mut().expect("an entry").shift_remove("sounds");
        }
    }

    fn draw_raw(&mut self, ui: &Ui, entry: &mut Value) {
        if !header(ui, "Advanced (raw JSON)", TreeNodeFlags::empty()) {
            return;
        }
        ui.text_wrapped("The whole entry, for what the form does not cover (planes, rotorcraft, airships, tracks, links, weapons, trailers, docking...).");
        if self.raw_of != *entry {
            self.raw = serde_json::to_string_pretty(entry).expect("an entry serialises");
            self.raw_of = entry.clone();
            self.raw_error.clear();
        }
        ui.input_text_multiline("##raw_entry", &mut self.raw, [-1.0, ui_kit::widgets::scaled(ui, 320.0)]).build();
        if ui.button("Apply") {
            match serde_json::from_str::<Value>(&self.raw) {
                Ok(parsed) if parsed.is_object() => *entry = parsed,
                Ok(_) => self.raw_error = "The entry is a JSON object.".into(),
                Err(err) => self.raw_error = err.to_string(),
            }
        }
        ui.same_line();
        if ui.button("Revert") {
            self.raw_of = Value::Null;
        }
        if !self.raw_error.is_empty() {
            ui.text_colored(semantic_color(ui, "error"), &self.raw_error);
        }
    }
}

fn section(ui: &Ui, title: &str, entry: &mut Value, list: &[Field]) {
    if header(ui, title, TreeNodeFlags::empty()) {
        fields(ui, entry, list, title);
    }
}

fn fields(ui: &Ui, obj: &mut Value, list: &[Field], id: &str) {
    for field in list {
        widget(ui, obj, field, None, id);
    }
}

fn list(ui: &Ui, entry: &mut Value, key: &str, list: &[Field], title: impl Fn(usize, &Value) -> String, new: Value) {
    let mut remove = None;
    if let Some(items) = entry.get_mut(key).and_then(Value::as_array_mut) {
        for (k, item) in items.iter_mut().enumerate() {
            let Some(_node) = ui.tree_node(format!("{} {k}##{key}{k}", title(k, item))) else { continue };
            fields(ui, item, list, &format!("{key}{k}"));
            if ui.small_button(format!("Remove##rm{key}{k}")) {
                remove = Some(k);
            }
        }
    }
    if let (Some(k), Some(items)) = (remove, entry.get_mut(key).and_then(Value::as_array_mut)) {
        items.remove(k);
        if items.is_empty() {
            unset(entry, key);
        }
    }
    if ui.small_button(format!("+ Add##add{key}")) {
        if !entry[key].is_array() {
            entry[key] = json!([]);
        }
        entry[key].as_array_mut().expect("a list").push(new);
    }
}

fn vec3_list(ui: &Ui, entry: &mut Value, key: &str) {
    let mut points: Vec<[f64; 3]> = get(entry, key).and_then(Value::as_array).into_iter().flatten().map(vec3).collect();
    let mut changed = false;
    let mut remove = None;
    for (k, p) in points.iter_mut().enumerate() {
        ui.set_next_item_width(-(button_width(ui, "x") + ui.clone_style().item_spacing()[0]));
        changed |= ui.input_scalar_n(format!("##{key}{k}"), &mut p[..]).try_display_format("%.6g").is_ok_and(|w| w.build());
        ui.same_line();
        if ui.button(format!("x##rm{key}{k}")) {
            remove = Some(k);
        }
    }
    if let Some(k) = remove {
        points.remove(k);
        changed = true;
    }
    if ui.small_button(format!("+ Add##add{key}")) {
        points.push([0.0; 3]);
        changed = true;
    }
    if changed {
        if points.is_empty() { unset(entry, key) } else { set(entry, key, json!(points)) }
    }
}

/// Shows the key's value, else the fallback (a wheel's shared group), else B21_Vehicles' default; a set key gets a remove button.
fn widget(ui: &Ui, obj: &mut Value, field: &Field, fallback: Option<&Value>, id: &str) {
    let present = get(obj, field.key).cloned();
    let shown = present.as_ref().or(fallback);
    let label = format!("{}##{id}.{}", field.label, field.key);
    let wide = matches!(field.kind, Vec3(_) | Pair(_) | Floats(_) | Lines);
    let label = if present.is_some() { row_before(ui, &label, wide, "x") } else { row(ui, &label, wide) };
    let mut bad_key = false;
    let number = |d: f64| shown.and_then(Value::as_f64).unwrap_or(d);
    let mut new = None;
    match field.kind {
        Float(d) => {
            let mut v = number(d);
            if ui.input_scalar(&label, &mut v).try_display_format("%.6g").is_ok_and(|w| w.build()) {
                new = Some(json!(v));
            }
        }
        Int(d) => {
            let mut v = number(d as f64).round() as i32;
            if ui.input_int(&label, &mut v) {
                new = Some(json!(v));
            }
        }
        Bool(d) => {
            let mut v = shown.and_then(Value::as_bool).unwrap_or(d);
            if ui.checkbox(&label, &mut v) {
                new = Some(json!(v));
            }
        }
        Text | Key => {
            let mut v = shown.and_then(Value::as_str).unwrap_or_default().to_string();
            if ui.input_text(&label, &mut v).build() {
                new = Some(if v.is_empty() { Value::Null } else { json!(v) });
            }
            bad_key = matches!(field.kind, Key) && !v.is_empty() && !is_key(&v);
        }
        Vec3(d) => {
            let mut v = shown.map(vec3).unwrap_or(d);
            if ui.input_scalar_n(&label, &mut v[..]).try_display_format("%.6g").is_ok_and(|w| w.build()) {
                new = Some(json!(v));
            }
        }
        Pair(d) => {
            let mut v = shown.map(|p| [p[0].as_f64().unwrap_or(d[0]), p[1].as_f64().unwrap_or(d[1])]).unwrap_or(d);
            if ui.input_scalar_n(&label, &mut v[..]).try_display_format("%.6g").is_ok_and(|w| w.build()) {
                new = Some(json!(v));
            }
        }
        Choice(options) => {
            let text = shown.and_then(Value::as_str).unwrap_or_default();
            let mut k = options.iter().position(|o| *o == text).unwrap_or(0);
            if ui.combo_simple_string(&label, &mut k, options) {
                new = Some(if options[k].is_empty() { Value::Null } else { json!(options[k]) });
            }
        }
        Floats(d) => {
            let numbers: Vec<f64> = shown.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_else(|| d.to_vec());
            let mut v = numbers.iter().map(f64::to_string).collect::<Vec<_>>().join(", ");
            if ui.input_text(&label, &mut v).build() {
                let parsed: Result<Vec<f64>, _> = v.split(',').map(|n| n.trim().parse::<f64>()).collect();
                if let Some(parsed) = parsed.ok().filter(|p| !p.is_empty()) {
                    new = Some(json!(parsed));
                }
            }
        }
        Lines => {
            let mut v = shown.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            let rows = v.lines().count().clamp(2, 8) as f32;
            if ui.input_text_multiline(&label, &mut v, [0.0, ui.text_line_height_with_spacing() * (rows + 0.5)]).build() {
                let items: Vec<&str> = v.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                new = Some(if items.is_empty() { Value::Null } else { json!(items) });
            }
        }
    }
    tooltip(ui, field.tip);
    if present.is_some() {
        ui.same_line();
        if ui.button(format!("x##unset{id}.{}", field.key)) {
            new = Some(Value::Null);
        }
        tooltip(ui, "Remove the key: B21_Vehicles takes its default");
    }
    if bad_key {
        ui.text_colored(semantic_color(ui, "warning"), "A FormKey is Plugin.esp|00ABCD");
    }
    match new {
        Some(Value::Null) => unset(obj, field.key),
        Some(value) => set(obj, field.key, value),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(name: &str) -> PathBuf {
        // `mods/` is not in a worktree: the shipped catalogs are in the main checkout's.
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        here.ancestors().map(|a| a.join("mods/B21_Vehicles/catalog").join(name)).find(|p| p.exists()).unwrap_or_else(|| {
            let main = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/B21_Vehicles/catalog")).join(name);
            assert!(main.exists(), "no shipped {name}");
            main
        })
    }

    #[test]
    fn opening_a_catalog_identifies_the_vehicle_type_independently_of_its_turret() {
        let dir = tempfile::tempdir().unwrap();
        for preset in [Preset::Car, Preset::Tank, Preset::Boat, Preset::Plane, Preset::Helicopter, Preset::Bike] {
            let mut entry = preset.template();
            entry["turret"] = Preset::Tank.template()["turret"].clone();
            let project = opened(Path::new("Model.nif"), &dir.path().join("Vehicle.json"), "Test.esp|000800", entry);
            assert_eq!(project.vehicle.preset, preset);
        }
    }

    #[test]
    fn a_shipped_entry_saves_back_as_it_was() {
        let path = shipped("Coupe.json");
        let doc = read(&path).unwrap();
        let (key, id) = entries(&doc).remove(0);
        assert_eq!(id, "B21_Veh_Coupe");
        let mut editor = CatalogEditor::default();
        let mut project = Project::default();
        let nif = path.parent().unwrap().parent().unwrap().join("data/Meshes/B21_Vehicles/Coupe01.nif");
        assert_eq!(catalogs_near(&nif).1, [path.clone()], "the catalog is found beside the model");
        let opened = editor.start_open(Some(&nif), None, &mut project).unwrap().expect("one entry needs no choice");
        let bytes = crate::export::source_bytes(&opened).unwrap();
        let nodes = node_names(&bytes);
        assert!(["WheelFL", "WheelRR", "SteeringWheel"].iter().all(|n| nodes.iter().any(|m| m == n)), "{nodes:?}");
        // A finished model previews with nothing marked: every triangle stays on the body.
        let spec = nif_core::vehicle_cut::Spec::parse(&opened.spec(&Default::default()).to_string()).unwrap();
        let shown = nif_core::vehicle_cut::preview(&bytes, &[], &spec).unwrap();
        assert!(shown.shapes.iter().any(|s| !s.triangles.is_empty()) && shown.shapes.iter().all(|s| s.part.iter().all(Option::is_none)));
        assert_eq!(opened.furn_key(), key);
        assert_eq!(opened.vehicle.id, "B21_Veh_Coupe");
        assert!(opened.points.iter().any(|p| p.name == "RoofGun"), "its vmods/Coupe/Mounts.json is read");

        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("Coupe.json");
        fs::copy(&path, &copy).unwrap();
        // Nothing marked: the entry goes back as it came.
        write(&copy, &opened.furn_key(), opened.entry(None, &[], &[], &[])).unwrap();
        let saved = read(&copy).unwrap();
        assert_eq!(saved, doc);
        let keys = |v: &Value| v["vehicles"][&key].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&saved), keys(&doc), "the keys keep their order");
    }

    #[test]
    fn saving_one_entry_keeps_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Pack.json");
        let doc = json!({"version": 1, "paints": [{"name": "x"}], "vehicles": {
            "A.esp|000800": {"editor_id": "A", "health": 10},
            "A.esp|000801": {"editor_id": "B", "health": 20},
            "A.esp|000802": {"editor_id": "C", "health": 30},
        }});
        fs::write(&path, doc.to_string()).unwrap();
        write(&path, "A.esp|000801", json!({"editor_id": "B", "health": 99})).unwrap();
        write(&path, "A.esp|000803", json!({"editor_id": "D"})).unwrap();
        let saved = read(&path).unwrap();
        assert_eq!(saved["paints"], doc["paints"]);
        assert_eq!(saved["vehicles"]["A.esp|000800"], doc["vehicles"]["A.esp|000800"]);
        assert_eq!(saved["vehicles"]["A.esp|000801"]["health"], json!(99));
        assert_eq!(entries(&saved).into_iter().map(|e| e.1).collect::<Vec<_>>(), ["A", "B", "C", "D"]);

        fs::write(&path, "{ not json").unwrap();
        assert!(write(&path, "A.esp|000800", json!({})).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json", "a file that does not parse is left alone");
    }

    #[test]
    fn marked_wheels_keep_their_edits_and_seats_follow_the_driver() {
        let wheel = |name: &str, x: f64, y: f64| crate::project::Part::new(name.into(), crate::project::Region::Wheel { centre: [x, y, 28.0], radius: 28.0, width: 20.0 });
        let mut project = Project { parts: vec![wheel("WheelFL", -70.0, 140.0), wheel("WheelRL", -70.0, -140.0)], seat: Some([-30.0, 0.0, 62.0]), ..Project::default() };
        project.vehicle.entry["wheels"] = json!([{"node": "WheelRL", "axle": 1, "suspension_sag": 0.1, "steers": true}]);
        let wheels = project.entry(None, &[], &[], &[])["wheels"].clone();
        assert_eq!(wheels[0]["steers"], json!(true));
        assert_eq!(wheels[1], json!({"node": "WheelRL", "axle": 1, "handbrake": true, "suspension_sag": 0.1, "steers": true}));

        assert_eq!(add_seat(&mut project, [40.0, 0.0, 62.0]), Ok(2));
        assert_eq!(project.vehicle.entry["seats"][1]["offset"], json!([1.0, 0.0, 0.0]));
        assert_eq!(seat_cushions(&project), vec![[40.0, 0.0, 62.0]]);
    }
}
