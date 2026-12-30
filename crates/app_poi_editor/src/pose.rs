//! Where an object stands, in the game's angles, and the box around it.

use glam::{DMat3, DVec3, Mat4};
use serde_json::{Map, Value, json};

use crate::document::number;

/// Offsets in units, angles in degrees as the file has them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub at: DVec3,
    /// Pitch, roll and yaw.
    pub turn: [f64; 3],
    pub scale: f64,
}

const ANGLES: [&str; 3] = ["pitch", "roll", "yaw"];

/// The game turns clockwise about Z first, then Y, then X.
pub fn rotation([pitch, roll, yaw]: [f64; 3]) -> DMat3 {
    let [x, y, z] = [pitch, roll, yaw].map(f64::to_radians);
    DMat3::from_rotation_x(-x) * DMat3::from_rotation_y(-y) * DMat3::from_rotation_z(-z)
}

fn angles(m: DMat3) -> [f64; 3] {
    let at = |row: usize, column: usize| m.col(column)[row];
    let roll = (-at(0, 2)).clamp(-1.0, 1.0).asin();
    let (pitch, yaw) = if at(0, 2).abs() < 0.99999 {
        (at(1, 2).atan2(at(2, 2)), at(0, 1).atan2(at(0, 0)))
    } else {
        (0.0, (-at(1, 0)).atan2(at(1, 1)))
    };
    [pitch, roll, yaw].map(f64::to_degrees)
}

impl Pose {
    pub fn read(object: &Value) -> Self {
        let get = |key: &str, default: f64| object.get(key).and_then(Value::as_f64).unwrap_or(default);
        let at = |i: usize| object.get("offset").and_then(|o| o.get(i)).and_then(Value::as_f64).unwrap_or(0.0);
        Self { at: DVec3::new(at(0), at(1), at(2)), turn: ANGLES.map(|key| get(key, 0.0)), scale: get("scale", 1.0) }
    }

    /// Writes only what differs from the object, so numbers nobody touched stay as they were typed.
    pub fn write(&self, object: &mut Map<String, Value>) {
        let old = Self::read(&Value::Object(object.clone()));
        if self.at.distance(old.at) > 0.004 {
            object.insert("offset".into(), json!(self.at.to_array().map(|v| number(v, 2))));
        }
        for (i, key) in ANGLES.into_iter().enumerate() {
            if ((self.turn[i] - old.turn[i] + 180.0).rem_euclid(360.0) - 180.0).abs() > 0.004 {
                object.insert(key.into(), number(self.turn[i], 2));
            }
        }
        if (self.scale - old.scale).abs() > 0.00004 {
            object.insert("scale".into(), number(self.scale.clamp(0.01, 10.0), 4));
        }
    }

    pub fn matrix(&self) -> Mat4 {
        let m = rotation(self.turn) * self.scale;
        Mat4::from_cols(m.x_axis.as_vec3().extend(0.0), m.y_axis.as_vec3().extend(0.0), m.z_axis.as_vec3().extend(0.0), self.at.as_vec3().extend(1.0))
    }

    pub fn from_matrix(matrix: Mat4) -> Self {
        let matrix = matrix.as_dmat4();
        let columns = [matrix.x_axis, matrix.y_axis, matrix.z_axis].map(|c| c.truncate());
        let scale = columns.iter().map(|c| c.length()).sum::<f64>() / 3.0;
        let [x, y, z] = columns.map(DVec3::normalize_or_zero);
        Self { at: matrix.w_axis.truncate(), turn: angles(DMat3::from_cols(x, y, z)), scale }
    }
}

/// The bounds of a placed object, turned with it.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub center: DVec3,
    pub half: DVec3,
    pub axes: [DVec3; 3],
    pub low: DVec3,
    pub high: DVec3,
}

impl Bounds {
    pub fn new(bounds: [f64; 6], pose: &Pose) -> Self {
        let turn = rotation(pose.turn);
        let (low, high) = (DVec3::from_slice(&bounds[..3]), DVec3::from_slice(&bounds[3..]));
        let center = pose.at + turn * ((low + high) / 2.0 * pose.scale);
        let half = ((high - low) / 2.0 * pose.scale).max(DVec3::splat(0.5));
        let axes = [turn.x_axis, turn.y_axis, turn.z_axis];
        let reach = axes[0].abs() * half.x + axes[1].abs() * half.y + axes[2].abs() * half.z;
        Self { center, half, axes, low: center - reach, high: center + reach }
    }

    pub fn size(&self) -> DVec3 {
        self.half * 2.0
    }

    pub fn corners(&self) -> [DVec3; 8] {
        std::array::from_fn(|i| {
            let side = |k: usize| if i >> k & 1 == 0 { -self.half[k] } else { self.half[k] };
            self.center + self.axes[0] * side(0) + self.axes[1] * side(1) + self.axes[2] * side(2)
        })
    }

    pub fn contains(&self, point: DVec3, margin: f64) -> bool {
        (0..3).all(|k| self.axes[k].dot(point - self.center).abs() <= self.half[k] + margin)
    }

    /// Separating axis test, with `gap` between the boxes still counting as a touch.
    pub fn touches(&self, other: &Self, gap: f64) -> bool {
        if (0..3).any(|i| self.low[i] > other.high[i] + gap || other.low[i] > self.high[i] + gap) {
            return false;
        }
        let between = other.center - self.center;
        let reach = |b: &Self, axis: DVec3| (0..3).map(|k| b.half[k] * b.axes[k].dot(axis).abs()).sum::<f64>();
        self.axes.iter().chain(&other.axes).all(|&axis| between.dot(axis).abs() <= reach(self, axis) + reach(other, axis) + gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_turns_clockwise_seen_from_above() {
        assert!((rotation([0.0, 0.0, 90.0]) * DVec3::Y - DVec3::X).length() < 1e-9);
    }

    #[test]
    fn a_pose_survives_the_gizmo() {
        for turn in [[0.0, 0.0, 200.0], [12.0, -35.0, 70.0], [170.0, 20.0, -100.0], [0.0, 90.0, 30.0]] {
            let pose = Pose { at: DVec3::new(10.0, -20.0, 30.0), turn, scale: 1.5 };
            let back = Pose::from_matrix(pose.matrix());
            assert!((back.scale - 1.5).abs() < 1e-4 && back.at.distance(pose.at) < 1e-4);
            let (a, b) = (rotation(turn), rotation(back.turn));
            assert!((0..3).all(|i| a.col(i).distance(b.col(i)) < 1e-3), "{turn:?} came back as {:?}", back.turn);
        }
    }

    #[test]
    fn writing_a_pose_touches_only_what_moved() {
        let Value::Object(mut object) = json!({"form": "A.esm:1", "yaw": 200.0, "offset": [1.234, 0, 0]}) else { unreachable!() };
        let mut pose = Pose::read(&Value::Object(object.clone()));
        pose.turn[2] = -160.0;
        pose.write(&mut object);
        assert_eq!(Value::Object(object.clone()).to_string(), r#"{"form":"A.esm:1","yaw":200.0,"offset":[1.234,0,0]}"#);
        pose.at.z = 8.0;
        pose.write(&mut object);
        assert_eq!(object["offset"], json!([1.23, 0, 8]));
    }

    #[test]
    fn boxes_touch_by_their_turned_sides() {
        let at = |x: f64, yaw: f64| Bounds::new([-10.0, -10.0, 0.0, 10.0, 10.0, 10.0], &Pose { at: DVec3::new(x, 0.0, 0.0), turn: [0.0, 0.0, yaw], scale: 1.0 });
        assert!(!at(0.0, 0.0).touches(&at(23.0, 0.0), 1.0));
        assert!(at(0.0, 0.0).touches(&at(23.0, 45.0), 0.0));
        assert!(at(0.0, 45.0).contains(DVec3::new(13.0, 0.0, 5.0), 0.0));
    }
}
