//! One `SkeletonDisplay` for aligner and bone_editor: a 3D cross per bone, a grey line to its parent,
//! optional IK pole handles and aim line, and projected name labels.
use glam::{Mat4, Vec3, Vec4};
use renderer::overlay::LineBatch;
use ui_kit::dear_app::imgui::Ui;

pub const MARKER_SIZE: f32 = 1.5;
pub const LINE_COLOR: [f32; 4] = [0.5, 0.5, 0.5, 0.6];
pub const AIM_COLOR: [f32; 4] = [1.0, 0.2, 0.2, 0.8];
pub const POLE_LINE_COLOR: [f32; 4] = [1.0, 0.55, 0.1, 0.35];
/// Label-name prefix of pole handles; the bone editor strips it to recover the mid bone.
pub const POLE_HANDLE_PREFIX: &str = "pole:";

/// One drawn bone: its marker, and the parent it connects to (if that parent is drawn too).
#[derive(Debug, Clone)]
pub struct BoneMarker {
    pub name: String,
    pub position: Vec3,
    pub parent: Option<Vec3>,
    pub color: [f32; 4],
    pub size: f32,
}

#[derive(Debug, Clone)]
pub struct Label {
    pub name: String,
    pub position: Vec3,
    pub color: [f32; 4],
}

pub struct SkeletonDisplay {
    pub visible: bool,
    pub labels: Vec<Label>,
}

impl Default for SkeletonDisplay {
    fn default() -> Self {
        Self {
            visible: true,
            labels: Vec::new(),
        }
    }
}

fn push_cross(batch: &mut LineBatch, c: Vec3, size: f32, color: [f32; 4]) {
    for d in [Vec3::X, Vec3::Y, Vec3::Z] {
        batch.push((c - d * size).to_array(), (c + d * size).to_array(), color);
    }
}

impl SkeletonDisplay {
    /// Clears `batch` and the labels, then draws the markers in order.
    pub fn rebuild(&mut self, batch: &mut LineBatch, bones: &[BoneMarker]) {
        batch.clear();
        self.labels.clear();
        for bone in bones {
            push_cross(batch, bone.position, bone.size, bone.color);
            self.labels.push(Label {
                name: bone.name.clone(),
                position: bone.position,
                color: bone.color,
            });
            if let Some(parent) = bone.parent {
                batch.push(bone.position.to_array(), parent.to_array(), LINE_COLOR);
            }
        }
    }

    /// Aligner: a 50-unit line from the camera along +Y.
    pub fn push_aim_line(batch: &mut LineBatch, camera: Vec3) {
        batch.push(
            camera.to_array(),
            (camera + Vec3::Y * 50.0).to_array(),
            AIM_COLOR,
        );
    }

    /// Bone editor IK pole handle: cross plus diagonals, a dotted line to the mid bone, labelled `pole:<mid>`.
    pub fn push_pole(
        &mut self,
        batch: &mut LineBatch,
        mid_name: &str,
        pole: Vec3,
        mid: Option<Vec3>,
        size: f32,
        color: [f32; 4],
    ) {
        push_cross(batch, pole, size, color);
        for d in [
            Vec3::new(size, size, 0.0),
            Vec3::new(size, -size, 0.0),
            Vec3::new(size, 0.0, size),
            Vec3::new(size, 0.0, -size),
            Vec3::new(0.0, size, size),
            Vec3::new(0.0, size, -size),
        ] {
            batch.push((pole - d).to_array(), (pole + d).to_array(), color);
        }
        if let Some(mid) = mid {
            for i in (0..8).step_by(2) {
                let at = |t: f32| (pole + (mid - pole) * t).to_array();
                batch.push(
                    at(i as f32 / 8.0),
                    at((i + 1) as f32 / 8.0),
                    POLE_LINE_COLOR,
                );
            }
        }
        self.labels.push(Label {
            name: format!("{POLE_HANDLE_PREFIX}{mid_name}"),
            position: pole,
            color,
        });
    }

    /// Screen positions of the labels: behind the camera or beyond 1.2 NDC is dropped.
    pub fn project_labels(
        &self,
        view_proj: Mat4,
        viewport_pos: [f32; 2],
        viewport_size: [f32; 2],
    ) -> Vec<(String, [f32; 2], [f32; 4])> {
        self.labels
            .iter()
            .filter_map(|label| {
                let clip = view_proj * Vec4::from((label.position, 1.0));
                if clip.w <= 0.0 {
                    return None;
                }
                let (x, y) = (clip.x / clip.w, clip.y / clip.w);
                if x.abs() > 1.2 || y.abs() > 1.2 {
                    return None;
                }
                let sx = viewport_pos[0] + (x * 0.5 + 0.5) * viewport_size[0];
                let sy = viewport_pos[1] + (1.0 - (y * 0.5 + 0.5)) * viewport_size[1];
                Some((label.name.clone(), [sx, sy], label.color))
            })
            .collect()
    }

    /// Text beside each marker; pole handles read "pole". `visible` limits which names are drawn.
    pub fn draw_labels(
        ui: &Ui,
        projected: &[(String, [f32; 2], [f32; 4])],
        visible: Option<&dyn Fn(&str) -> bool>,
    ) {
        let draw = ui.get_window_draw_list();
        for (name, [sx, sy], color) in projected {
            if visible.is_some_and(|f| !f(name)) {
                continue;
            }
            let text = if name.starts_with(POLE_HANDLE_PREFIX) {
                "pole"
            } else {
                name.as_str()
            };
            draw.add_text([sx + 8.0, sy - 6.0], *color, text);
        }
    }
}
