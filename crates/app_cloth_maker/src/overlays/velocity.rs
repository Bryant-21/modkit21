use super::ColorVertex;

pub fn speed_color(t: f32) -> [f32; 3] {
    [
        ((t - 0.25) * 2.0).clamp(0.0, 1.0),
        (1.0 - (t - 0.5).abs() * 2.0).clamp(0.0, 1.0),
        (1.0 - t * 2.0).clamp(0.0, 1.0),
    ]
}

/// Start (alpha 0.8) and tip (alpha 0.3) per particle faster than 1e-4.
pub fn velocity_vertices(positions: &[[f32; 3]], velocities: &[[f32; 3]], arrow_scale: f32) -> Vec<ColorVertex> {
    if positions.is_empty() || velocities.len() != positions.len() {
        return Vec::new();
    }
    let speed = |v: &[f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let max = velocities.iter().map(speed).fold(0.0f32, f32::max);
    let mut rows = Vec::new();
    for (p, v) in positions.iter().zip(velocities) {
        let s = speed(v);
        if s <= 1e-4 {
            continue;
        }
        let [r, g, b] = speed_color(if max > 1e-6 { s / max } else { 0.0 });
        let tip = [0, 1, 2].map(|k| p[k] + v[k] * arrow_scale);
        rows.push([p[0], p[1], p[2], r, g, b, 0.8]);
        rows.push([tip[0], tip[1], tip[2], r, g, b, 0.3]);
    }
    rows
}
