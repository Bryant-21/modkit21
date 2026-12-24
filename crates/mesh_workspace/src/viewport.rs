//! The mesh workspaces' viewport: a lazily created `Viewport3d` plus the hover pick
//! (`_update_hover` of cloth_maker and weight_painter).
use glam::Vec2;
use renderer::overlay::HoverPick;
use renderer::picking::{MeshPicker, Triangle};
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::Ui;
use toolkit_shell_modding::viewport3d::Viewport3d;

pub struct PickMesh<'a> {
    pub picker: &'a MeshPicker,
    pub vertices: &'a [[f32; 3]],
    pub triangles: &'a [Triangle],
}

#[derive(Default)]
pub struct MeshViewport {
    /// `None` until the first frame with a GPU.
    pub view: Option<Viewport3d>,
    pub hover: Option<HoverPick>,
    /// Screen-space top-left and size of the last drawn image.
    pub origin: [f32; 2],
    pub size: [f32; 2],
    pub hovered: bool,
}

impl MeshViewport {
    /// Creates the viewport on first use; `setup` runs once on the new one (scene settings, overlays).
    pub fn ensure(
        &mut self,
        gpu: &GpuApi<'_>,
        setup: impl FnOnce(&mut Viewport3d),
    ) -> &mut Viewport3d {
        self.view.get_or_insert_with(|| {
            let mut view = Viewport3d::new(gpu);
            setup(&mut view);
            view
        })
    }

    pub fn draw(
        &mut self,
        ui: &Ui,
        gpu: &mut GpuApi<'_>,
        size: Option<[f32; 2]>,
        pick: Option<PickMesh<'_>>,
    ) {
        let Some(view) = self.view.as_mut() else {
            return;
        };
        let size = size
            .unwrap_or_else(|| ui.content_region_avail())
            .map(|v| v.max(1.0));
        match view.draw(ui, gpu, size) {
            Ok(origin) => self.origin = origin,
            Err(err) => log::warn!("viewport texture: {err:?}"),
        }
        self.size = size;
        self.hovered = ui.is_item_hovered();
        self.hover = None;
        if let (true, Some(pick)) = (self.hovered, pick) {
            let [mx, my] = ui.io().mouse_pos();
            let mouse = Vec2::new(mx - self.origin[0], my - self.origin[1]);
            let aspect = size[0] / size[1];
            let (view_m, proj) = (
                view.camera.view_matrix(),
                view.camera.projection_matrix(aspect),
            );
            self.hover = HoverPick::at(
                mouse,
                Vec2::from(size),
                &view_m,
                &proj,
                pick.picker,
                pick.vertices,
                pick.triangles,
            );
        }
    }

    pub fn release(&mut self, gpu: &mut GpuApi<'_>) {
        if let Some(view) = self.view.as_mut() {
            view.release(gpu);
        }
    }
}
