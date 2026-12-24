use glam::{Mat4, Vec2, Vec3};
use mesh_workspace::MeshViewport;
use mesh_workspace::lines::{LinesHandle, LinesOverlay, push_brush_ring};
use mesh_workspace::texture_dirs::asset_context;
use mesh_workspace::viewport::PickMesh;
use mk_core::paths::AppPaths;
use renderer::modes::RenderMode;
use renderer::overlay::{DrawStyle, HoverPick};
use renderer::scene::SceneNode;
use renderer::{Gpu, SceneRenderer, TextureCache, load_nif_to_scene, update_world_transforms};
use ui_kit::dear_app::imgui::{Key, MouseButton, Ui};
use ui_kit::dear_app::{GpuApi, wgpu};
use ui_kit::gizmo::GizmoInput;

use crate::app::ClothMakerApp;
use crate::capsule_gizmo::CapsuleGizmo;
use crate::overlays::capsule::{FILL_COLOR, WIRE_COLOR, collider_meshes};
use crate::overlays::constraint::constraint_vertices;
use crate::overlays::controls::ControlsOverlay;
use crate::overlays::particle::{draw_particles, particle_rows};
use crate::overlays::region::{PIN_COLOR, REGION_COLOR, lift_toward, pin_triangles, region_vertices};
use crate::overlays::velocity::velocity_vertices;
use crate::overlays::{SolidHandle, SolidOverlay, push_pairs, solid};

pub const MODES: [RenderMode; 3] = [RenderMode::Textured, RenderMode::Wireframe, RenderMode::Unlit];
const OVERLAY: DrawStyle = DrawStyle {
    depth_test: false,
    blend: true,
};
const ON_SURFACE: DrawStyle = DrawStyle {
    depth_test: true,
    blend: true,
};

/// One scene vertex buffer and its CPU copy; the first 8 floats per vertex are position, normal, uv.
struct DeformBuffer {
    buffer: wgpu::Buffer,
    cpu: Vec<f32>,
    stride: usize,
    n_verts: usize,
}

#[derive(Default)]
pub struct ClothViewport {
    pub view: MeshViewport,
    lines: Option<LinesHandle>,
    solids: Option<SolidHandle>,
    wire: Option<LinesHandle>,
    deform: Vec<DeformBuffer>,
    cursor: Option<HoverPick>,
    pub gizmo: CapsuleGizmo,
    pub controls: ControlsOverlay,
    textures: TextureCache,
}

fn read_buffer(gpu: &Gpu, buffer: &wgpu::Buffer) -> Option<Vec<f32>> {
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("deform readback"),
        size: buffer.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, buffer.size());
    gpu.queue.submit([encoder.finish()]);
    staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    let data = staging.slice(..).get_mapped_range().ok()?;
    Some(bytemuck_floats(&data))
}

fn bytemuck_floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn floats_bytes(floats: &[f32]) -> Vec<u8> {
    floats.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn mesh_buffers(node: &SceneNode, out: &mut Vec<(wgpu::Buffer, usize)>) {
    for mesh in &node.meshes {
        out.push((mesh.vertex_buffer.clone(), (mesh.layout.stride / 4) as usize));
    }
    for child in &node.children {
        mesh_buffers(child, out);
    }
}

impl ClothViewport {
    pub fn rect(&self) -> Option<([f32; 2], [f32; 2])> {
        self.view.view.as_ref().map(|_| (self.view.origin, self.view.size))
    }

    fn build_deform(&mut self, gpu: &Gpu, root: &SceneNode, app: &ClothMakerApp) {
        self.deform.clear();
        let Some(sd) = &app.skin_data else { return };
        let mut buffers = Vec::new();
        mesh_buffers(root, &mut buffers);
        let mut offset = 0;
        for (buffer, stride) in buffers {
            let Some(cpu) = read_buffer(gpu, &buffer) else { continue };
            let n_verts = cpu.len() / stride.max(1);
            if n_verts == 0 || stride < 8 {
                continue;
            }
            if offset + n_verts > sd.vertices.len() {
                log::debug!("Deform VBO setup: vertex overflow, skipping");
                continue;
            }
            let mut buf = DeformBuffer { buffer, cpu, stride, n_verts };
            write_vertices(&mut buf, sd, offset);
            gpu.queue.write_buffer(&buf.buffer, 0, &floats_bytes(&buf.cpu));
            offset += n_verts;
            self.deform.push(buf);
        }
    }

    fn write_deform(&mut self, gpu: &Gpu, app: &ClothMakerApp) {
        let Some(sd) = &app.skin_data else { return };
        let mut offset = 0;
        for buf in &mut self.deform {
            write_vertices(buf, sd, offset);
            gpu.queue.write_buffer(&buf.buffer, 0, &floats_bytes(&buf.cpu));
            offset += buf.n_verts;
        }
    }

    pub fn load_scene(&mut self, gpu: &Gpu, app: &mut ClothMakerApp) -> Option<Option<SceneNode>> {
        let path = app.pending_scene.take()?;
        let mods = AppPaths::discover().app_root().join("mods");
        let assets = asset_context(app.settings.as_ref(), "fo4", Some(&path), Some(&mods));
        self.deform.clear();
        app.deform_buffers_ready = false;
        match load_nif_to_scene(gpu, &mut self.textures, &path, &assets) {
            Ok(mut root) => {
                update_world_transforms(&mut root, Mat4::IDENTITY);
                // Mesh, particles and capsules share world space once the skin data is baked in; bare skinned
                // NIFs too, so later generated cloth deforms the mesh.
                if app.bind_pose_matrices.is_some() {
                    self.build_deform(gpu, &root, app);
                    app.deform_buffers_ready = !self.deform.is_empty();
                }
                Some(Some(root))
            }
            Err(err) => {
                log::warn!("viewport load {}: {err}", path.display());
                Some(None)
            }
        }
    }

    fn load_pending(&mut self, app: &mut ClothMakerApp) {
        let Some(gpu) = self.view.view.as_ref().map(|v| v.gpu().clone()) else { return };
        if let Some(root) = self.load_scene(&gpu, app)
            && let Some(view) = self.view.view.as_mut()
        {
            view.renderer.scene_root = root;
        }
    }

    pub fn sync_mesh(&mut self, gpu: &Gpu, app: &mut ClothMakerApp) {
        if std::mem::take(&mut app.mesh_dirty) {
            self.write_deform(gpu, app);
        }
    }

    pub fn draw(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>, app: &mut ClothMakerApp) {
        let mut idx = MODES.iter().position(|m| *m == app.render_mode).unwrap_or(0);
        ui.set_next_item_width(ui_kit::widgets::scaled(ui, 110.0));
        if ui.combo_simple_string("##cm_render_mode", &mut idx, &MODES.map(RenderMode::label)) {
            app.render_mode = MODES[idx];
        }
        let (lines_slot, solids_slot, wire_slot) = (&mut self.lines, &mut self.solids, &mut self.wire);
        self.view.ensure(gpu, |view| {
            view.renderer.init_grid(0.0);
            let handles = install_overlays(&mut view.renderer);
            *lines_slot = Some(handles.lines);
            *solids_slot = Some(handles.solids);
            *wire_slot = Some(handles.wire);
        });
        self.load_pending(app);
        let Some(view) = self.view.view.as_mut() else { return };
        apply_settings(app, &mut view.renderer, &mut view.lighting);
        let gpu_handle = view.gpu().clone();
        self.sync_mesh(&gpu_handle, app);
        if let Some(view) = self.view.view.as_mut() {
            view.camera = app.camera.clone();
        }
        let eye = app.camera.eye_position();
        if let (Some(lines), Some(solids), Some(wire)) = (&self.lines, &self.solids, &self.wire) {
            let handles = OverlayHandles { lines: lines.clone(), solids: solids.clone(), wire: wire.clone() };
            fill_overlays(app, self.cursor, &handles, eye);
        }

        let pick = match (&app.picker, &app.skin_data) {
            (Some(picker), Some(sd)) => Some(PickMesh { picker, vertices: &sd.vertices, triangles: &sd.triangles }),
            _ => None,
        };
        self.view.draw(ui, gpu, None, pick);
        let (origin, size) = (self.view.origin, self.view.size);
        let aspect = size[0] / size[1].max(1.0);
        let (view_m, proj) = (app.camera.view_matrix(), app.camera.projection_matrix(aspect));
        let view_proj = proj * view_m;

        if let (true, Some(pd)) = (app.scene.loaded(), &app.scene.particle_data) {
            let scene = &app.scene;
            if scene.show_particles || scene.show_pins {
                draw_particles(ui, &particle_rows(pd), view_proj, origin, size, scene.show_pins, !scene.show_particles);
            }
        }

        let gizmo_input = GizmoInput {
            view: view_m,
            projection: proj,
            viewport: [origin[0], origin[1], size[0], size[1]],
            selected_world: None,
            eye_from_target: eye - app.camera.target,
            distance: app.camera.distance,
        };
        let out = self.gizmo.draw(ui, app, gizmo_input);
        let mut gizmo_using = out.using;
        let io = ui.io();
        let camera_drag = io.key_alt() || io.mouse_down(MouseButton::Middle) || io.mouse_down(MouseButton::Right);
        let brushing = io.mouse_down(MouseButton::Left) && app.is_brush_active() && !camera_drag;
        // The viewport fed the camera this frame's mouse input; a brush stroke or gizmo drag must not move it.
        if !gizmo_using && !brushing && let Some(view) = &self.view.view {
            app.camera = view.camera.clone();
        }
        // After the copy above, or the view cube's orbit would be overwritten.
        if let Some(orbit) = out.cube_orbit {
            app.camera.elevation = orbit.elevation_deg;
            app.camera.azimuth = orbit.azimuth_deg;
        }

        if self.view.hovered {
            self.handle_input(ui, app, view_proj, origin, size, &mut gizmo_using);
        }

        let y = ui.window_size()[1] - ui.text_line_height_with_spacing() - ui_kit::widgets::scaled(ui, 4.0);
        ui.set_cursor_pos([ui.cursor_pos()[0], y]);
        ui.text(&app.status_text);
    }

    fn handle_input(
        &mut self,
        ui: &Ui,
        app: &mut ClothMakerApp,
        view_proj: Mat4,
        origin: [f32; 2],
        size: [f32; 2],
        gizmo_using: &mut bool,
    ) {
        let io = ui.io();
        self.gizmo.handle_hotkeys(ui, app);
        *gizmo_using |= self.gizmo.is_using();
        let typing = io.want_text_input();
        if !typing {
            if ui.is_key_pressed(Key::H) {
                app.show_controls_overlay = !app.show_controls_overlay;
            }
            for (key, mode) in [(Key::Key1, RenderMode::Textured), (Key::Key2, RenderMode::Wireframe), (Key::Key5, RenderMode::Unlit)] {
                if ui.is_key_pressed(key) {
                    app.render_mode = mode;
                }
            }
            if ui.is_key_pressed(Key::F) {
                app.frame_on_content();
            }
        }
        let camera_drag = io.key_alt() || io.mouse_down(MouseButton::Middle) || io.mouse_down(MouseButton::Right);
        if camera_drag {
            self.cursor = None;
        } else if io.mouse_down(MouseButton::Left) && app.is_brush_active() {
            self.cursor = self.view.hover;
            if let Some(hit) = self.view.hover {
                app.handle_brush(hit.point.to_array(), hit.triangle, io.key_shift());
            }
        } else {
            self.cursor = self.view.hover;
            if !io.mouse_down(MouseButton::Left) {
                app.painting = false;
            }
            if !*gizmo_using && !app.is_brush_active() && ui.is_mouse_clicked(MouseButton::Left) {
                let [mx, my] = io.mouse_pos();
                let mouse = Vec2::new(mx - origin[0], my - origin[1]);
                self.gizmo.pick(app, view_proj, size, mouse);
            }
        }
    }
}

/// The frame's overlay geometry in draw order; the View menu's mesh wireframe is depth-tested on its own
/// batch, and particles are drawn separately ([`draw_particles`]).
pub fn fill_overlays(app: &ClothMakerApp, cursor: Option<HoverPick>, handles: &OverlayHandles, eye: Vec3) {
    let mut lines = handles.lines.borrow_mut();
    let mut solids = handles.solids.borrow_mut();
    let mut wire = handles.wire.borrow_mut();
    lines.batch.clear();
    solids.clear();
    wire.batch.clear();
    if let (true, Some(sd)) = (app.wireframe, &app.skin_data) {
        let mut pts = wireframe_vertices(&sd.vertices, &sd.triangles);
        lift_toward(&mut pts, eye, 0.05);
        wire.batch.push_pairs(&pts, WIREFRAME_COLOR);
    }
    if let Some(sd) = &app.skin_data {
        for (tris, color) in [
            (app.region.triangles.clone(), REGION_COLOR),
            (pin_triangles(&sd.triangles, &app.region.pins), PIN_COLOR),
        ] {
            if tris.is_empty() {
                continue;
            }
            let mut pts = region_vertices(&sd.vertices, &sd.triangles, &tris);
            lift_toward(&mut pts, eye, 0.05);
            solids.push((ON_SURFACE, solid(&pts, color)));
        }
    }
    let scene = &app.scene;
    if scene.loaded() {
        if let (true, Some(pd)) = (scene.show_constraints, &scene.particle_data) {
            push_pairs(&mut lines.batch, &constraint_vertices(&scene.constraint_links, &pd.positions));
        }
        if scene.show_capsules {
            let (tris, wires) = collider_meshes(&scene.capsules, &scene.spheres);
            solids.push((OVERLAY, solid(&tris, FILL_COLOR)));
            for pair in wires.chunks_exact(2) {
                lines.batch.push(pair[0], pair[1], WIRE_COLOR);
            }
        }
        if let (true, Some(solver)) = (app.preview.show_velocities, &app.preview.solver) {
            push_pairs(
                &mut lines.batch,
                &velocity_vertices(&solver.positions, &solver.velocities, app.preview.velocity_scale),
            );
        }
    }
    if let Some(hit) = cursor {
        push_brush_ring(&mut lines.batch, hit.point, hit.normal, app.active_brush_radius(), app.brush_color());
    }
}

const WIREFRAME_COLOR: [f32; 4] = [0.05, 0.05, 0.05, 0.6];

/// Every triangle's three edges as line pairs (shared edges twice; opaque enough not to show it).
pub fn wireframe_vertices(vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut out = Vec::with_capacity(triangles.len() * 6);
    for t in triangles {
        let [Some(a), Some(b), Some(c)] = t.map(|i| vertices.get(i as usize).copied()) else { continue };
        out.extend([a, b, b, c, c, a]);
    }
    out
}

pub fn apply_settings(app: &mut ClothMakerApp, renderer: &mut SceneRenderer, lighting: &mut renderer::LightingSetup) {
    app.scene_settings.apply_to(Some(lighting), Some(renderer), Some(&mut app.camera));
    renderer.mode = app.render_mode;
    renderer.toggles = frame_toggles(app);
}

pub fn frame_toggles(app: &ClothMakerApp) -> renderer::RenderToggles {
    renderer::RenderToggles {
        shading: renderer::ShadingTuning { exposure: app.exposure },
        double_sided: !app.backface_culling,
        ..app.toggles
    }
}

pub struct OverlayHandles {
    pub lines: LinesHandle,
    pub solids: SolidHandle,
    pub wire: LinesHandle,
}

/// Creates the mesh wireframe, then solids (fills are drawn first), then the always-on-top lines.
pub fn install_overlays(renderer: &mut SceneRenderer) -> OverlayHandles {
    let (overlay, wire) = LinesOverlay::new(1.0, ON_SURFACE);
    renderer.overlays.push(overlay);
    let (overlay, solids) = SolidOverlay::new();
    renderer.overlays.push(overlay);
    let (overlay, lines) = LinesOverlay::new(1.0, OVERLAY);
    renderer.overlays.push(overlay);
    OverlayHandles { lines, solids, wire }
}

fn write_vertices(buf: &mut DeformBuffer, sd: &nif_core::skinning::SkinData, offset: usize) {
    for i in 0..buf.n_verts {
        let row = &mut buf.cpu[i * buf.stride..i * buf.stride + 8];
        row[0..3].copy_from_slice(&sd.vertices[offset + i]);
        if let Some(n) = sd.normals.get(offset + i) {
            row[3..6].copy_from_slice(n);
        }
        if let Some(uv) = sd.uvs.get(offset + i) {
            row[6..8].copy_from_slice(uv);
        }
    }
}
