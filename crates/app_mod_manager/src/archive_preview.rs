//! Read-only preview of one archive member from a chosen provider.

use std::sync::{Arc, Mutex};

use mod_manager::archive_index::{ArchiveIndex, Member, preview};
use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::installer_preview::Preview;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::image_inspector::TextureRegistry;
use ui_kit::widgets::scaled;

use crate::ctx::Ctx;
use crate::nexus::{button, report};
use crate::package_preview::{PreviewImage, pixels, summary};
use crate::testing::record;

/// Archive index identity and member path.
type Context = (usize, String);

fn index_id(index: &Arc<ArchiveIndex>) -> usize {
    Arc::as_ptr(index) as usize
}

#[derive(Default)]
pub struct ArchivePreviewUi {
    context: Option<Context>,
    pub provider: usize,
    result: Option<Preview>,
    finished: Arc<Mutex<Option<(Context, usize, Preview)>>>,
    image: PreviewImage,
}

impl ArchivePreviewUi {
    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        self.image.pre_frame(textures);
    }

    fn reset(&mut self) {
        self.result = None;
        self.image.set(None);
    }

    pub fn read(&self, ctl: &mut Controller, index: &Arc<ArchiveIndex>, member: &Member) -> Result<()> {
        let archive = member.archives.get(self.provider).cloned().ok_or_else(|| Error::invalid("Choose a preview provider."))?;
        let context = (index_id(index), member.path.clone());
        let (path, provider, slot) = (member.path.clone(), self.provider, self.finished.clone());
        ctl.submit(
            "Reading archive member",
            false,
            move |op| preview(&archive, &path, op),
            move |ctl, result| {
                if ctl.state.indexes.archive_index.as_ref().map(index_id) != Some(context.0) {
                    return Err(Error::invalid("Archive selection changed; preview the current selection again."));
                }
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((context, provider, result));
                Ok(())
            },
        )
    }

    /// Takes a finished preview; one for another selection is refused.
    fn receive(&mut self, ctl: &mut Controller) {
        let Some((context, provider, result)) = self.finished.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        if self.context.as_ref() != Some(&context) || self.provider != provider {
            ctl.state.error = "Archive selection changed; preview the current selection again.".into();
            return;
        }
        self.image.set(pixels(&result));
        self.result = Some(result);
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, index: &Arc<ArchiveIndex>, member: &Member) {
        let context = (index_id(index), member.path.clone());
        if self.context.as_ref() != Some(&context) {
            self.context = Some(context);
            self.provider = 0;
            self.reset();
        }
        self.receive(cx.ctl);
        let labels: Vec<String> = member.archives.iter().map(|archive| format!("{} / {}", archive.provider.name, archive.name)).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        if ui.combo_simple_string("Preview provider##mm_archive_preview", &mut self.provider, &labels) {
            self.reset();
        }
        if button(ui, "Preview member##mm_archive_preview", false, !cx.busy()) {
            let read = self.read(cx.ctl, index, member);
            report(cx.ctl, read);
        }
        let Some(result) = &mut self.result else {
            ui.text_wrapped("Select a provider and preview text, images or binary bytes. Files remain unchanged.");
            return;
        };
        ui.text_wrapped(summary(result));
        let height = scaled(ui, 40.0).max(scaled(ui, 135.0).min(ui.content_region_avail()[1] - scaled(ui, 4.0)));
        if result.pixels.is_some() {
            self.image.draw(ui, "##archive_image", [ui.content_region_avail()[0], height]);
        } else {
            ui.input_text_multiline("##archive_preview", &mut result.text, [-1.0, height]).read_only(true).build();
            record(ui, "##archive_preview");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn a_preview_for_another_selection_is_refused() {
        let mut fixture = Fixture::new();
        let mut ui = ArchivePreviewUi { context: Some((1, "a.dds".into())), ..Default::default() };
        let preview = Preview {
            source: "x".into(),
            bytes: 1,
            kind: mod_manager::installer_preview::PreviewKind::Text,
            text: "x".into(),
            pixels: None,
            truncated: false,
        };
        *ui.finished.lock().unwrap() = Some(((1, "b.dds".into()), 0, preview.clone()));
        ui.receive(&mut fixture.ctl);
        assert!(ui.result.is_none() && !fixture.ctl.state.error.is_empty());
        fixture.ctl.state.error.clear();
        *ui.finished.lock().unwrap() = Some(((1, "a.dds".into()), 0, preview));
        ui.receive(&mut fixture.ctl);
        assert!(ui.result.is_some() && fixture.ctl.state.error.is_empty());
    }
}
