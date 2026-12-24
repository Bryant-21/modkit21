use std::path::Path;

use ui_kit::audio_player::InlineAudioPlayer;
use ui_kit::dear_app::imgui::texture::OwnedTextureData;
use ui_kit::dear_app::imgui::{ManagedTextureId, TextureFormat, Ui};
use ui_kit::image_inspector::TextureRegistry;

use crate::archive_model::{ArchiveDocument, is_audio_member, is_texture_member};
use crate::panel_files::colored_wrapped;
use crate::preview_jobs::{Key, PreviewJobs, member_name};

/// The GPU copy of `PreviewJobs::texture`, synced in the workspace's `pre_frame`.
#[derive(Debug, Default)]
pub struct TexturePreview {
    id: Option<ManagedTextureId>,
    size: (u32, u32),
    revision: u64,
}

impl TexturePreview {
    pub fn sync(&mut self, textures: &mut dyn TextureRegistry, jobs: &PreviewJobs) {
        if self.revision == jobs.texture_revision {
            return;
        }
        self.revision = jobs.texture_revision;
        self.release(textures);
        if let Some(image) = &jobs.texture {
            match OwnedTextureData::from_pixels(TextureFormat::RGBA32, image.width, image.height, &image.rgba) {
                Ok(data) => {
                    self.id = Some(textures.register_texture(data));
                    self.size = (image.width, image.height);
                }
                Err(e) => log::error!("DDS preview upload failed: {e}"),
            }
        }
    }

    pub fn release(&mut self, textures: &mut dyn TextureRegistry) {
        if let Some(id) = self.id.take() {
            textures.remove_texture(id);
        }
        self.size = (0, 0);
    }
}

#[derive(Default)]
pub struct AudioPreview {
    pub player: InlineAudioPlayer,
}

impl AudioPreview {
    pub fn toggle(&mut self, jobs: &mut PreviewJobs, key: Key) {
        if jobs.audio_loaded.as_ref() == Some(&key) && self.player.has_audio() {
            if self.player.is_playing() {
                self.player.pause();
            } else if let Err(e) = self.player.play(None) {
                self.player.set_error(&e);
            }
            jobs.audio_error_msg.clear();
            return;
        }
        if let Some(path) = jobs.request_audio(key.clone()) {
            self.load(jobs, key, &path, true);
        }
    }

    pub fn load(&mut self, jobs: &mut PreviewJobs, key: Key, path: &Path, autoplay: bool) {
        let result = self.player.load_file(path, &member_name(&key.1));
        if let Err(e) = &result {
            self.player.set_error(e);
        }
        let ok = result.is_ok();
        jobs.audio_load_finished(key, result);
        if ok && autoplay && let Err(e) = self.player.play(Some(0.0)) {
            self.player.set_error(&e);
        }
    }

    pub fn stop(&mut self) {
        self.player.stop();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioAction {
    Toggle,
    Stop,
}

pub fn draw_audio_section(ui: &Ui, archive: Option<&ArchiveDocument>, member: &str, jobs: &PreviewJobs, audio: &mut AudioPreview) -> Option<AudioAction> {
    ui.separator();
    ui.text_disabled("Audio Preview");
    let Some(archive) = archive.filter(|_| !member.is_empty()) else {
        ui.text_disabled("Select an audio file to preview.");
        return None;
    };
    if !is_audio_member(member) {
        ui.text_disabled("Selected file is not a previewable audio format.");
        return None;
    }
    let key: Key = (archive.path.clone(), member.into());
    let loaded_for_selected = jobs.audio_loaded.as_ref() == Some(&key);
    let mut action = None;
    let play_label = if loaded_for_selected && audio.player.is_playing() { "Pause Preview" } else { "Play Preview" };
    if ui.button(format!("{play_label}##audio_play_panel##bsa_viewer")) {
        action = Some(AudioAction::Toggle);
    }
    ui.same_line();
    {
        let _disabled = ui.begin_disabled_with_cond(!audio.player.has_audio());
        if ui.button("Stop##audio_stop_panel##bsa_viewer") {
            action = Some(AudioAction::Stop);
        }
    }
    ui.same_line();
    ui.text(member_name(member));

    let pending_here = jobs.audio_pending.as_ref() == Some(&key);
    if jobs.audio_busy() && pending_here {
        ui.text_disabled(if jobs.audio_label.is_empty() { "Preparing preview..." } else { &jobs.audio_label });
    } else if !jobs.audio_error_msg.is_empty() && (jobs.audio_pending.is_none() || pending_here) {
        colored_wrapped(ui, "error", &jobs.audio_error_msg);
    } else if !jobs.audio_result_msg.is_empty() && loaded_for_selected {
        colored_wrapped(ui, "success", &jobs.audio_result_msg);
    }

    if loaded_for_selected {
        audio.player.draw(ui, "##bsa_viewer");
    } else {
        ui.text_disabled("Preview will extract just this file into a temporary cache.");
    }
    action
}

pub fn draw(ui: &Ui, archive: Option<&ArchiveDocument>, member: &str, jobs: &PreviewJobs, texture: &TexturePreview) {
    ui.text("Preview");
    ui.separator();
    let Some(archive) = archive.filter(|_| !member.is_empty()) else {
        colored_wrapped(ui, "muted", "Select a file to preview.");
        return;
    };
    ui.text(member_name(member));
    ui.text_disabled(member);
    ui.separator();
    if !is_texture_member(member) {
        ui.text_disabled("DDS preview is available when a .dds texture is selected.");
        return;
    }

    let key: Key = (archive.path.clone(), member.into());
    let pending_here = jobs.texture_pending.as_ref() == Some(&key);
    if jobs.texture_busy() && pending_here {
        ui.text_disabled(if jobs.texture_label.is_empty() { "Loading DDS preview..." } else { &jobs.texture_label });
        return;
    }
    let loaded_here = jobs.texture_loaded.as_ref() == Some(&key);
    if !jobs.texture_error_msg.is_empty() && (jobs.texture_pending.is_none() || pending_here) {
        colored_wrapped(ui, "error", &jobs.texture_error_msg);
    } else if !jobs.texture_result_msg.is_empty() && loaded_here {
        colored_wrapped(ui, "success", &jobs.texture_result_msg);
    }

    let Some(id) = texture.id.filter(|_| loaded_here) else {
        ui.text_disabled("Preview will load automatically for the selected DDS.");
        return;
    };
    let (width, height) = texture.size;
    ui.text_disabled(format!("{width} x {height}"));
    if width == 0 || height == 0 {
        ui.text_disabled("Preview dimensions unavailable.");
        return;
    }
    ui.image(id, fit_size((width, height), ui.content_region_avail(), ui.text_line_height_with_spacing()));
}

/// Shrink to the panel, never below 1:1 when the panel is wider than the image.
pub fn fit_size((width, height): (u32, u32), avail: [f32; 2], line_height: f32) -> [f32; 2] {
    let (w, h) = (width as f32, height as f32);
    let max_w = avail[0].max(64.0);
    let max_h = (avail[1] - line_height - 8.0).max(64.0);
    let scale = (max_w / w).min(max_h / h).max((max_w / w).min(1.0));
    [(w * scale).max(1.0), (h * scale).max(1.0)]
}
