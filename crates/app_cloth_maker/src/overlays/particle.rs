//! Sprites are ImGui circles drawn over the viewport image; pins are larger red/yellow markers.
use glam::{Mat4, Vec4};
use ui_kit::dear_app::imgui::Ui;

use crate::scene::ParticleData;

const MASS_LO: f32 = 0.01;
const MASS_HI: f32 = 0.5;
const POINT_SCALE: f32 = 8.0;

/// x, y, z, normalised mass, radius, fixed (one vertex-buffer row).
pub type ParticleRow = [f32; 6];

/// Arrays shorter than the positions fall back to mass 0, radius 1, not fixed.
pub fn particle_rows(pd: &ParticleData) -> Vec<ParticleRow> {
    let n = pd.positions.len();
    let (masses_ok, radii_ok, fixed_ok) = (pd.masses.len() == n, pd.radii.len() == n, pd.is_fixed.len() == n);
    (0..n)
        .map(|i| {
            let p = pd.positions[i];
            let mass = if masses_ok { pd.masses[i] } else { 0.0 };
            let radius = if radii_ok { pd.radii[i] } else { 1.0 };
            let fixed = fixed_ok && pd.is_fixed[i];
            let norm = ((mass - MASS_LO) / (MASS_HI - MASS_LO)).clamp(0.0, 1.0);
            [p[0], p[1], p[2], norm, radius, if fixed { 1.0 } else { 0.0 }]
        })
        .collect()
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn mass_color(t: f32) -> [f32; 3] {
    [smoothstep(0.25, 0.75, t), 1.0 - (t - 0.5).abs() * 2.0, 1.0 - smoothstep(0.0, 0.5, t)]
}

pub fn point_size(row: &ParticleRow, show_pins: bool, pins_only: bool) -> f32 {
    let pin = row[5] > 0.5;
    let mut size = row[4] * POINT_SCALE;
    if pin {
        size = (size * if show_pins { 2.2 } else { 1.0 }).max(14.0);
    }
    if pins_only && !pin {
        size = 1.0;
    }
    size.max(4.0)
}

fn rgba(c: [f32; 3], a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], a]
}

pub fn draw_particles(
    ui: &Ui,
    rows: &[ParticleRow],
    view_proj: Mat4,
    origin: [f32; 2],
    size: [f32; 2],
    show_pins: bool,
    pins_only: bool,
) {
    let list = ui.get_window_draw_list();
    list.with_clip_rect([origin[0], origin[1]], [origin[0] + size[0], origin[1] + size[1]], || {
        for row in rows {
            let pin = row[5] > 0.5;
            if pins_only && !pin {
                continue;
            }
            let clip = view_proj * Vec4::new(row[0], row[1], row[2], 1.0);
            if clip.w <= 0.0 {
                continue;
            }
            let (x, y) = (clip.x / clip.w, clip.y / clip.w);
            let center = [origin[0] + (x * 0.5 + 0.5) * size[0], origin[1] + (0.5 - y * 0.5) * size[1]];
            let r = point_size(row, show_pins, pins_only) / 2.0;
            if pin {
                // Squared-distance bands of the shader: dark rim, yellow ring, red core.
                list.add_circle(center, r, [0.05, 0.05, 0.05, 1.0]).filled(true).build();
                list.add_circle(center, r * 0.75f32.sqrt(), [1.0, 0.95, 0.1, 1.0]).filled(true).build();
                list.add_circle(center, r * 0.35f32.sqrt(), [1.0, 0.15, 0.15, 1.0]).filled(true).build();
            } else {
                list.add_circle(center, r, rgba(mass_color(row[3]), 1.0)).filled(true).build();
            }
        }
    });
}
