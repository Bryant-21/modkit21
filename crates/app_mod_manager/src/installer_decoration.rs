use std::sync::Arc;

use mod_manager::controller::{Controller, PreparedInstall};
use ui_kit::dear_app::imgui::{StyleColor, Ui};
use ui_kit::image_inspector::TextureRegistry;
use ui_kit::widgets::{heading, scaled};

use crate::package_preview::PreviewImage;

/// A dark or transparent author colour would vanish against the dark theme.
fn readable(colour: [f64; 4]) -> bool {
    colour[..3].iter().copied().fold(0.0, f64::max) >= 0.35 && colour[3] >= 0.5
}

#[derive(Default)]
pub struct HeaderUi {
    image: PreviewImage,
    seen: Option<usize>,
}

impl HeaderUi {
    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry, ctl: &Controller) {
        let prepared = ctl.state.install.prepared.as_ref();
        let key = prepared.map(|prepared| Arc::as_ptr(&prepared.package) as usize);
        if key != self.seen {
            self.seen = key;
            let header = prepared.and_then(|prepared| prepared.header_image.as_ref());
            self.image.set(header.map(|image| (image.width(), image.height(), image.as_raw().clone())));
        }
        self.image.pre_frame(textures);
    }

    pub fn draw(&mut self, ui: &Ui, prepared: &PreparedInstall) {
        let Some(fomod) = &prepared.fomod else { return };
        let decoration = &fomod.decoration;
        let available = ui.content_region_avail()[0];
        let mut right_of_image = false;
        if let Some(header) = &prepared.header_image {
            right_of_image = decoration.position == "RightOfImage";
            let wanted = if decoration.height > 0 { decoration.height as f32 } else { 160.0 };
            let desired = scaled(ui, wanted.clamp(64.0, 240.0)).min(scaled(ui, 48.0).max(ui.content_region_avail()[1] * 0.38));
            let maximum = if right_of_image { available * 0.42 } else { available };
            let ratio = (maximum / header.width() as f32).min(desired / header.height() as f32);
            let bounds = [header.width() as f32 * ratio, header.height() as f32 * ratio];
            if self.image.draw(ui, "##installer_header", bounds) {
                ui.set_item_tooltip(format!("{} | Author-supplied first-frame artwork", decoration.image));
                if decoration.fade {
                    let (left, right) = (ui.item_rect_min(), ui.item_rect_max());
                    let solid = ui.get_color_u32(StyleColor::WindowBg);
                    let clear = solid & 0x00ff_ffff;
                    ui.get_window_draw_list().add_rect_filled_multicolor(
                        [left[0], left[1].max(right[1] - scaled(ui, 20.0))],
                        right,
                        clear,
                        clear,
                        solid,
                        solid,
                    );
                }
            }
        }
        if right_of_image {
            ui.same_line();
        }
        if decoration.position == "Right" {
            let width = ui.calc_text_size(&fomod.name)[0];
            ui.set_cursor_pos_x(ui.cursor_pos()[0] + (available - width).max(0.0));
        }
        match decoration.colour {
            Some(colour) if readable(colour) => {
                let _colour = ui.push_style_color(StyleColor::Text, colour.map(|c| c as f32));
                ui.text_wrapped(&fomod.name);
            }
            colour => {
                heading(ui, &fomod.name, 22.0);
                if colour.is_some() {
                    ui.set_item_tooltip("The package's title colour was adjusted for readability in this theme.");
                }
            }
        }
    }
}
