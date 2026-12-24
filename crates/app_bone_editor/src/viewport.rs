use std::collections::BTreeSet;

use dear_imguizmo::Operation;
use glam::Vec3;
use mesh_workspace::MeshViewport;
use mesh_workspace::lines::{LinesHandle, LinesOverlay};
use mesh_workspace::skeleton::crosshair::draw_crosshair;
use mesh_workspace::skeleton::display::{BoneMarker, MARKER_SIZE, POLE_HANDLE_PREFIX};
use mesh_workspace::skeleton::{CameraMode, SkeletonDisplay};
use mesh_workspace::skinned::SkinnedOverlay;
use nif_core::bone_edit::bone_classifier::BoneCategory;
use renderer::overlay::DrawStyle;

use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{StyleColor, Ui};
use ui_kit::gizmo::GizmoInput;
use ui_kit::widgets::{scaled, semantic_color};

use crate::app::BoneEditorApp;
use crate::pose_session::PoseSession;

const COLOR_SELECTED: [f32; 4] = [0.2, 1.0, 0.4, 1.0];
const COLOR_POLE_TARGET: [f32; 4] = [1.0, 0.55, 0.1, 1.0];

pub fn category_color(cat: BoneCategory) -> [f32; 4] {
    match cat {
        BoneCategory::LimbSegment => [0.45, 0.45, 0.45, 1.0],
        BoneCategory::IkTip => [0.2, 0.85, 1.0, 1.0],
        BoneCategory::IkPole => [1.0, 0.3, 0.95, 1.0],
        BoneCategory::Mount => [0.95, 0.85, 0.2, 1.0],
    }
}

fn vec3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

/// Markers coloured by category (selected green and doubled, edited 1.6x), parent lines between drawn bones, then pole handles.
pub fn rebuild_overlay(
    display: &mut SkeletonDisplay,
    lines: &LinesHandle,
    session: &mut PoseSession,
    selected: Option<&str>,
    hidden: &BTreeSet<String>,
    show_poles: bool,
) {
    let world = session.get_world_pose();
    let edited = session.pose.edited_bones();
    let skeleton = &session.skeleton;
    let mut markers = Vec::new();
    for (i, name) in skeleton.bone_names.iter().enumerate() {
        let Some((_, pos)) = world.get(name).filter(|_| !hidden.contains(name)) else {
            continue;
        };
        let (color, size) = if Some(name.as_str()) == selected {
            (COLOR_SELECTED, MARKER_SIZE * 2.0)
        } else {
            let scale = if edited.contains(name.as_str()) {
                1.6
            } else {
                1.0
            };
            (category_color(session.category(name)), MARKER_SIZE * scale)
        };
        let parent = usize::try_from(skeleton.parent_indices[i])
            .ok()
            .and_then(|p| skeleton.bone_names.get(p))
            .filter(|p| !hidden.contains(*p))
            .and_then(|p| world.get(p))
            .map(|(_, p)| vec3(*p));
        markers.push(BoneMarker {
            name: name.clone(),
            position: vec3(*pos),
            parent,
            color,
            size,
        });
    }
    let mut lines = lines.borrow_mut();
    display.rebuild(&mut lines.batch, &markers);
    if !show_poles {
        return;
    }
    let pole_size = MARKER_SIZE * 2.2;
    for (mid, pole) in session.get_pole_targets() {
        if hidden.contains(&mid) {
            continue;
        }
        let (color, size) = if selected == Some(format!("{POLE_HANDLE_PREFIX}{mid}").as_str()) {
            (COLOR_SELECTED, pole_size * 1.4)
        } else {
            (COLOR_POLE_TARGET, pole_size)
        };
        let mid_pos = world.get(&mid).map(|(_, p)| vec3(*p));
        display.push_pole(&mut lines.batch, &mid, vec3(pole), mid_pos, size, color);
    }
}

#[derive(Default)]
pub struct BoneViewport {
    pub view: MeshViewport,
    pub display: SkeletonDisplay,
    lines: Option<LinesHandle>,
}

impl BoneViewport {
    /// Returns true when "Load Body..." was clicked.
    pub fn draw(
        &mut self,
        ui: &Ui,
        gpu: &mut GpuApi<'_>,
        app: &mut BoneEditorApp,
        hidden: &BTreeSet<String>,
        show_poles: bool,
    ) -> bool {
        let lines_slot = &mut self.lines;
        let skinned = &mut app.skinned;
        let view = self.view.ensure(gpu, |view| {
            view.renderer.init_grid(0.0);
            view.renderer.grid_visible = true;
            let (lines, handle) = LinesOverlay::new(
                1.0,
                DrawStyle {
                    depth_test: false,
                    blend: true,
                },
            );
            view.renderer.overlays.push(lines);
            *lines_slot = Some(handle);
            let (overlay, handle) = SkinnedOverlay::new();
            view.renderer.overlays.push(overlay);
            handle.replace(skinned.take());
            *skinned = handle;
        });
        if let Some(weapon) = app.pending_weapon.take() {
            view.renderer.scene_root = Some(weapon);
        }
        if app.camera.mode == CameraMode::ScopeView {
            app.update_camera_bone_pos();
        }
        if let Some(root) = view.renderer.scene_root.as_mut().filter(|_| app.has_weapon) {
            app.apply_weapon_bone_transform(root);
        }
        app.update_body_pose();
        let selected = app.interact.selected_bone.clone();
        if let (Some(session), Some(lines)) = (app.session.as_mut(), &self.lines) {
            let mut all_hidden = app.classifier_hidden.clone();
            all_hidden.extend(hidden.iter().cloned());
            rebuild_overlay(
                &mut self.display,
                lines,
                session,
                selected.as_deref(),
                &all_hidden,
                show_poles,
            );
        } else if let Some(lines) = &self.lines {
            lines.borrow_mut().batch.clear();
            self.display.labels.clear();
        }

        let render_camera = app.camera.render_camera();
        if let Some(view) = self.view.view.as_mut() {
            view.camera = render_camera.clone();
        }
        let window_hovered = ui.is_window_hovered();
        self.view.draw(ui, gpu, None, None);
        let (origin, size) = (self.view.origin, self.view.size);
        if app.camera.mode == CameraMode::ScopeView {
            draw_crosshair(ui, origin, size);
        }

        let aspect = size[0] / size[1].max(1.0);
        let (view_m, proj) = (
            render_camera.view_matrix(),
            render_camera.projection_matrix(aspect),
        );
        let projected = self.display.project_labels(proj * view_m, origin, size);
        SkeletonDisplay::draw_labels(ui, &projected, None);
        app.interact.projected_labels = projected;
        let mut cube_orbit = None;
        if let Some(session) = app.session.as_mut() {
            let eye = render_camera.eye_position();
            let input = GizmoInput {
                view: view_m,
                projection: proj,
                viewport: [origin[0], origin[1], size[0], size[1]],
                selected_world: None,
                eye_from_target: eye - render_camera.target,
                distance: render_camera.distance,
            };
            let out = app
                .interact
                .handle_input(ui, session, input, window_hovered);
            cube_orbit = out.cube_orbit;
        }
        if app.camera.mode == CameraMode::Orbit
            && !app.interact.gizmo_using
            && let Some(view) = &self.view.view
        {
            app.camera.orbit = view.camera.clone();
        }
        // After the copy above, or the view cube's orbit would be overwritten.
        if let Some(orbit) = cube_orbit.filter(|_| app.camera.mode == CameraMode::Orbit) {
            app.camera.orbit.elevation = orbit.elevation_deg;
            app.camera.orbit.azimuth = orbit.azimuth_deg;
            app.camera.orbit.clamp_elevation();
        }
        let load_body = draw_toolbar(ui, app, origin);

        let y = ui.window_size()[1] - ui.text_line_height_with_spacing() - scaled(ui, 4.0);
        ui.set_cursor_pos([ui.cursor_pos()[0], y]);
        ui.text(&app.status_text);
        load_body
    }
}

fn toggle_button(ui: &Ui, label: &str, active: bool) -> bool {
    let _c = active.then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
    ui.small_button(label)
}

fn draw_toolbar(ui: &Ui, app: &mut BoneEditorApp, origin: [f32; 2]) -> bool {
    ui.set_cursor_screen_pos([origin[0] + scaled(ui, 4.0), origin[1] + scaled(ui, 4.0)]);
    if toggle_button(ui, "Orbit", app.camera.mode == CameraMode::Orbit) {
        app.camera.mode = CameraMode::Orbit;
    }
    ui.same_line();
    // Scope view needs the Camera bone, or it collapses to the origin.
    let has_camera_bone = app
        .session
        .as_ref()
        .is_some_and(|s| s.skeleton.get_bone_index("Camera").is_some());
    {
        let _d = ui.begin_disabled_with_cond(!has_camera_bone);
        if toggle_button(ui, "1st Person", app.camera.mode == CameraMode::ScopeView) {
            app.camera.mode = CameraMode::ScopeView;
            app.update_camera_bone_pos();
        }
    }
    ui.same_line();
    ui.text(" | ");
    if let Some(session) = app.session.as_mut() {
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!session.can_undo());
            if ui.small_button("Undo") {
                session.undo();
            }
        }
        ui.same_line();
        {
            let _d = ui.begin_disabled_with_cond(!session.can_redo());
            if ui.small_button("Redo") {
                session.redo();
            }
        }
        ui.same_line();
        ui.text(" | ");
        ui.same_line();
        if ui.small_button("Reset All") {
            session.reset_all();
        }
        ui.same_line();
        ui.text(" | ");
        ui.same_line();
        let gizmo = &app.interact.gizmo;
        let translating = gizmo.manipulate_active && gizmo.operation == Operation::TRANSLATE;
        let rotating = gizmo.manipulate_active && gizmo.operation == Operation::ROTATE;
        if toggle_button(ui, "W Move", translating) {
            app.interact.set_translate_if_allowed(session);
        }
        ui.same_line();
        if toggle_button(ui, "E Rotate", rotating) {
            app.interact.gizmo.set_operation(Operation::ROTATE);
        }
    }
    let mut load_body = false;
    if app.settings.is_some() {
        ui.same_line();
        ui.text(" | ");
        ui.same_line();
        load_body = ui.small_button("Load Body...");
    }
    load_body
}
