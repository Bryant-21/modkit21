//! Preview images as ImGui-managed textures: queued while drawing, registered in `Workspace::pre_frame`.
use std::collections::HashMap;

use image::RgbaImage;
use ui_kit::dear_app::imgui::{ManagedTextureId, TextureFormat, Ui, texture::OwnedTextureData};
use ui_kit::image_inspector::TextureRegistry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Remap,
    Source,
    DebugGradient,
    Applied,
    VariantGradient,
    VariantApplied,
    AdjustOriginal,
    AdjustPreview,
    AdjustApplied,
}

#[derive(Default)]
pub struct TextureSlots {
    live: HashMap<Slot, ManagedTextureId>,
    pending: Vec<(Slot, Option<RgbaImage>)>,
}

impl TextureSlots {
    pub fn set(&mut self, slot: Slot, image: RgbaImage) {
        self.pending.push((slot, Some(image)));
    }

    pub fn clear(&mut self, slot: Slot) {
        self.pending.push((slot, None));
    }

    /// True when the slot holds (or is about to hold) an image.
    pub fn has(&self, slot: Slot) -> bool {
        match self.pending.iter().rev().find(|(s, _)| *s == slot) {
            Some((_, image)) => image.is_some(),
            None => self.live.contains_key(&slot),
        }
    }

    pub fn upload(&mut self, registry: &mut dyn TextureRegistry) {
        for (slot, image) in self.pending.drain(..) {
            if let Some(old) = self.live.remove(&slot) {
                registry.remove_texture(old);
            }
            let Some(image) = image else { continue };
            let (w, h) = image.dimensions();
            match OwnedTextureData::from_pixels(TextureFormat::RGBA32, w, h, image.as_raw()) {
                Ok(texture) => {
                    self.live.insert(slot, registry.register_texture(texture));
                }
                Err(err) => log::warn!("Texture upload failed: {err}"),
            }
        }
    }

    /// The image at `size`, or an empty space of that size (`imgui.dummy`) when there is none yet.
    pub fn image(&self, ui: &Ui, slot: Slot, size: [f32; 2]) {
        match self.live.get(&slot) {
            Some(id) => ui.image(*id, size),
            None => ui.dummy(size),
        }
    }
}
