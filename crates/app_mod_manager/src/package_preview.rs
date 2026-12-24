//! Inert preview of one package file (never launches editors or installer scripts). The preview
//! image slot is shared with the archive preview and installer header.

use std::sync::{Arc, Mutex};

use mod_manager::controller::Controller;
use mod_manager::error::Error;
use mod_manager::installer_preview::{Preview, package_preview};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::image_inspector::{ImageInspector, TextureRegistry};
use ui_kit::widgets::scaled;

use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::testing::record;

/// `(width, height, rgba)`.
pub type Pixels = (u32, u32, Vec<u8>);

pub fn rgba(rgb: &[u8]) -> Vec<u8> {
    rgb.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect()
}

/// An image whose texture is (re)uploaded in the next `pre_frame`, the only place a texture
/// registry is available.
#[derive(Default)]
pub struct PreviewImage {
    inspector: Option<ImageInspector>,
    pending: Option<Option<Pixels>>,
}

impl PreviewImage {
    pub fn set(&mut self, pixels: Option<Pixels>) {
        self.pending = Some(pixels);
    }

    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        let Some(next) = self.pending.take() else { return };
        if let Some(old) = self.inspector.take() {
            old.release(textures);
        }
        self.inspector = next.and_then(|(width, height, pixels)| ImageInspector::new(textures, width, height, pixels).ok());
    }

    /// Draws the image scaled to fit `bounds`; false while nothing is uploaded.
    pub fn draw(&mut self, ui: &Ui, id: &str, bounds: [f32; 2]) -> bool {
        let Some(inspector) = &mut self.inspector else { return false };
        let [width, height] = inspector.size().map(|side| side as f32);
        let ratio = (bounds[0] / width).min(bounds[1] / height);
        inspector.draw(ui, id, [(width * ratio).max(1.0), (height * ratio).max(1.0)]);
        true
    }
}

pub fn summary(preview: &Preview) -> String {
    format!(
        "{} | {} bytes | {}{}",
        preview.source,
        thousands(preview.bytes as u64),
        format!("{:?}", preview.kind).to_lowercase(),
        if preview.truncated { " | truncated" } else { "" }
    )
}

pub fn pixels(preview: &Preview) -> Option<Pixels> {
    preview.pixels.as_ref().map(|image| (image.width(), image.height(), rgba(image.as_raw())))
}

fn package_id(ctl: &Controller) -> usize {
    ctl.state.install.prepared.as_ref().map_or(0, |prepared| Arc::as_ptr(&prepared.package) as usize)
}

#[derive(Default)]
pub struct PackagePreviewUi {
    package: usize,
    result: Option<Preview>,
    finished: Arc<Mutex<Option<Preview>>>,
    pub image: PreviewImage,
}

impl PackagePreviewUi {
    pub fn read(&mut self, ctl: &mut Controller, source: &str) -> mod_manager::error::Result<()> {
        let Some(prepared) = &ctl.state.install.prepared else {
            return Err(Error::invalid("Prepare a package first."));
        };
        let (package, source, expected) = (prepared.package.clone(), source.to_owned(), package_id(ctl));
        let slot = self.finished.clone();
        ctl.submit(
            "Reading bounded package preview",
            false,
            move |op| package_preview(&package, &source, op.cancel),
            move |ctl, preview| {
                if package_id(ctl) != expected {
                    return Err(Error::invalid("Package changed while previewing. Select its file again."));
                }
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(preview);
                ctl.state.status = "Read an inert package preview; no external application was launched.".into();
                Ok(())
            },
        )
    }

    fn close(&mut self) {
        self.result = None;
        self.image.set(None);
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, source: &str) {
        let current = package_id(cx.ctl);
        if self.package != current {
            self.package = current;
            self.close();
        }
        if let Some(preview) = self.finished.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.image.set(pixels(&preview));
            self.result = Some(preview);
        }
        if button(ui, "Preview selected package file##mm_package_preview", false, !source.is_empty() && !cx.busy()) {
            let read = self.read(cx.ctl, source);
            report(cx.ctl, read);
        }
        let Some(result) = &mut self.result else { return };
        ui.text_wrapped(summary(result));
        if result.pixels.is_some() {
            self.image.draw(ui, "##package_member_preview", [ui.content_region_avail()[0], scaled(ui, 160.0)]);
        } else {
            ui.input_text_multiline("##inert_package_preview", &mut result.text, [-1.0, scaled(ui, 160.0)]).read_only(true).build();
            record(ui, "##inert_package_preview");
        }
        if button(ui, "Close package preview##mm_package_preview", false, true) {
            self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn previews_a_package_file() {
        let mut fixture = Fixture::new();
        let package = fixture.dir.path().join("Previewed");
        std::fs::create_dir_all(package.join("Data")).unwrap();
        std::fs::write(package.join("Data/readme.txt"), b"hello preview").unwrap();
        fixture.ctl.prepare_install(&package, "", false, None, "").unwrap();
        fixture.settle();
        let mut preview = PackagePreviewUi::default();
        preview.read(&mut fixture.ctl, "Data/readme.txt").unwrap();
        fixture.settle();
        let result = preview.finished.lock().unwrap().take().expect("preview delivered");
        assert_eq!(result.text, "hello preview");
        assert!(summary(&result).ends_with("| 13 bytes | text"), "{}", summary(&result));
        assert_eq!(rgba(&[1, 2, 3, 4, 5, 6]), [1, 2, 3, 255, 4, 5, 6, 255]);
    }
}
