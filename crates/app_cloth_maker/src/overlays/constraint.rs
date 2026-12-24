//! One coloured line per link; alpha is the stiffness clamped to 0.2..1.
use super::ColorVertex;
use crate::scene::ConstraintLink;

pub fn type_color(kind: &str) -> [f32; 3] {
    match kind {
        "standard" | "stretch" => [1.0, 0.9, 0.2],
        "bend" => [0.2, 0.9, 0.9],
        "localrange" => [0.9, 0.2, 0.9],
        "volume" => [0.2, 0.9, 0.2],
        _ => [0.5, 0.5, 0.5],
    }
}

/// Two vertices per link; a link with an out-of-range particle stays all zeros.
pub fn constraint_vertices(links: &[ConstraintLink], positions: &[[f32; 3]]) -> Vec<ColorVertex> {
    let mut rows = vec![[0.0; 7]; links.len() * 2];
    let n = positions.len() as i64;
    for (i, link) in links.iter().enumerate() {
        let (a, b) = (link.particle_a, link.particle_b);
        if a < 0 || b < 0 || a >= n || b >= n {
            continue;
        }
        let c = type_color(link.constraint_type);
        let alpha = link.stiffness.clamp(0.2, 1.0);
        for (k, p) in [a, b].into_iter().enumerate() {
            let p = positions[p as usize];
            rows[i * 2 + k] = [p[0], p[1], p[2], c[0], c[1], c[2], alpha];
        }
    }
    rows
}
