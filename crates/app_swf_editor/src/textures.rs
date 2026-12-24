//! Rendered stage and preview images as ImGui-managed textures, uploaded in `Workspace::pre_frame`.

use std::collections::HashMap;

use ui_kit::dear_app::imgui::{ManagedTextureId, TextureFormat, texture::OwnedTextureData};
use ui_kit::image_inspector::TextureRegistry;

pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
pub struct TextureSlots {
    live: HashMap<String, (ManagedTextureId, [u32; 2])>,
    pending: Vec<(String, Option<Pixels>)>,
}

impl TextureSlots {
    pub fn set(&mut self, key: &str, pixels: Pixels) {
        self.pending.push((key.to_string(), Some(pixels)));
    }

    pub fn clear(&mut self, key: &str) {
        self.pending.push((key.to_string(), None));
    }

    pub fn get(&self, key: &str) -> Option<(ManagedTextureId, [u32; 2])> {
        self.live.get(key).copied()
    }

    pub fn upload(&mut self, registry: &mut dyn TextureRegistry) {
        for (key, pixels) in self.pending.drain(..) {
            if let Some((old, _)) = self.live.remove(&key) {
                registry.remove_texture(old);
            }
            let Some(p) = pixels else { continue };
            match OwnedTextureData::from_pixels(TextureFormat::RGBA32, p.width, p.height, &p.rgba) {
                Ok(texture) => {
                    self.live.insert(key, (registry.register_texture(texture), [p.width, p.height]));
                }
                Err(err) => log::warn!("Texture upload failed: {err}"),
            }
        }
    }
}

pub fn decode_png(png: &[u8]) -> Result<Pixels, String> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png).map_err(|e| e.to_string())?.to_rgba8();
    Ok(Pixels { width: image.width(), height: image.height(), rgba: image.into_raw() })
}
