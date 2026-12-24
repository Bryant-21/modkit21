use serde_json::{Value, json};

use crate::project::UNITS_PER_METRE;

/// What a vehicle of this size probably weighs and rides on (metres, kg, kg·m²).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Derived {
    pub mass: f64,
    pub wheel_radius: f64,
    pub wheel_width: f64,
    pub suspension_length: f64,
    /// About X (across: pitch), Y (along: roll) and Z (up: yaw).
    pub inertia: [f64; 3],
    /// A hull's draft, half beam and half length (game units): the box a boat floats on.
    pub hull: [f64; 3],
}

/// Bounding-box density: 1.5 t for a 4.5 x 1.8 x 1.5 m car, a quarter tonne for a 2 x 0.8 x 1.2 m bike.
const KG_PER_CUBIC_METRE: f64 = 125.0;

/// An aircraft's bounds are mostly air (wings, a rotor disc): 3.2 t for a light plane spanning 12 x 9 x 3 m.
const AIRFRAME_KG_PER_CUBIC_METRE: f64 = 10.0;

/// The guess for an aircraft of the same bounds: lighter, its inertia per unit mass the same.
pub fn airframe(d: Derived) -> Derived {
    let k = AIRFRAME_KG_PER_CUBIC_METRE / KG_PER_CUBIC_METRE;
    Derived { mass: (d.mass * k).max(10.0), inertia: d.inertia.map(|i| i * k), ..d }
}

/// `extent` is the kept model's (lo, hi) in game units; `wheels` are (radius, width) in game units.
pub fn derive(extent: ([f64; 3], [f64; 3]), wheels: &[(f64, f64)]) -> Derived {
    let size = [0, 1, 2].map(|k| (extent.1[k] - extent.0[k]).max(0.0) / UNITS_PER_METRE);
    let [w, l, h] = size;
    let mass = (w * l * h * KG_PER_CUBIC_METRE).max(10.0);
    let n = wheels.len().max(1) as f64;
    // Wheel radius and width: the marked wheels' mean; none marked = a quarter of the height and a tenth of the width.
    let (wheel_radius, wheel_width) = if wheels.is_empty() {
        (h / 4.0, w / 10.0)
    } else {
        (wheels.iter().map(|w| w.0).sum::<f64>() / n / UNITS_PER_METRE, wheels.iter().map(|w| w.1).sum::<f64>() / n / UNITS_PER_METRE)
    };
    let suspension_length = wheel_radius / 2.0;
    // Inertia: a solid box of that mass, I = m (a² + b²) / 12 over the two sides across each axis.
    let inertia = [mass * (l * l + h * h) / 12.0, mass * (w * w + h * h) / 12.0, mass * (w * w + l * l) / 12.0];
    // Hull: the bounds' half width and half length, drawing a third of its height (B21_Vehicles' boats draw about that).
    let hull = [(extent.1[2] - extent.0[2]) / 3.0, (extent.1[0] - extent.0[0]) / 2.0, (extent.1[1] - extent.0[1]) / 2.0];
    Derived { mass, wheel_radius, wheel_width, suspension_length, inertia, hull }
}

/// Havok takes the chassis inertia per unit mass; a boat's wheels touch nothing, so it gets its hull's box instead of their size.
pub fn fill(entry: &mut Value, d: &Derived) {
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    if entry.get("boat").is_some_and(Value::is_object) {
        for (key, v) in ["draft", "half_beam", "half_length"].into_iter().zip(d.hull) {
            entry["boat"][key] = json!(round(v));
        }
    }
    let boat = entry.get("boat").is_some();
    let physics = &mut entry["physics"];
    physics["chassis"]["mass"] = json!(d.mass.round());
    let [pitch, roll, yaw] = d.inertia.map(|i| round(i / d.mass.round()));
    physics["chassis"]["unit_inertia_pitch"] = json!(pitch);
    physics["chassis"]["unit_inertia_roll"] = json!(roll);
    physics["chassis"]["unit_inertia_yaw"] = json!(yaw);
    if !boat {
        physics["wheel"]["radius"] = json!(round(d.wheel_radius));
        physics["wheel"]["width"] = json!(round(d.wheel_width));
        physics["suspension"]["suspension_length"] = json!(round(d.suspension_length));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guess_lands_in_the_catalog_keys_and_keeps_the_rest() {
        let d = Derived { mass: 1499.6, wheel_radius: 0.4, wheel_width: 0.3, suspension_length: 0.2, inertia: [3000.0, 1500.0, 4500.0], hull: [0.0; 3] };
        let mut entry = json!({"physics": {"chassis": {"torque_roll_factor": 0.3}, "suspension": {"suspension_strength": 35.0}}});
        fill(&mut entry, &d);
        let p = &entry["physics"];
        assert_eq!(p["chassis"]["mass"], json!(1500.0));
        assert_eq!(p["chassis"]["torque_roll_factor"], json!(0.3));
        assert_eq!(p["chassis"]["unit_inertia_pitch"], json!(2.0));
        assert_eq!(p["chassis"]["unit_inertia_roll"], json!(1.0));
        assert_eq!(p["chassis"]["unit_inertia_yaw"], json!(3.0));
        assert_eq!(p["wheel"]["radius"], json!(0.4));
        assert_eq!(p["suspension"]["suspension_length"], json!(0.2));
        assert_eq!(p["suspension"]["suspension_strength"], json!(35.0));
    }

    #[test]
    fn a_boat_gets_its_hulls_box_and_keeps_its_wheels() {
        let d = derive(([-150.0, -700.0, -60.0], [150.0, 700.0, 270.0]), &[]);
        let mut entry = json!({"boat": {"thrust": 1.5}, "physics": {"wheel": {"radius": 0.3}}});
        fill(&mut entry, &d);
        assert_eq!(entry["boat"], json!({"thrust": 1.5, "draft": 110.0, "half_beam": 150.0, "half_length": 700.0}));
        assert_eq!(entry["physics"]["wheel"], json!({"radius": 0.3}));
    }
}

