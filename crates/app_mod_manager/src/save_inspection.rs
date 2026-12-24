//! The screenshot uploads in the shell's `pre_frame` hook.

use std::path::Path;

use mod_manager::controller::Controller;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::image_inspector::{ImageInspector, TextureRegistry};
use ui_kit::widgets::{heading, scaled};

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::testing::record;
use crate::toolbar::button;

#[derive(Default)]
pub struct SaveInspection {
    pub path: String,
    /// Another save's path to compare with; empty compares with the profile.
    pub compare_target: String,
    image: Option<ImageInspector>,
    /// `(save path, pixel buffer address, byte length)` of the uploaded screenshot.
    seen: Option<(String, usize, usize)>,
}

fn screenshot_key(ctl: &Controller, path: &str) -> Option<(String, usize, usize)> {
    let image = ctl.state.saves.save_images.get(path)?;
    let raw = image.as_raw();
    Some((path.to_owned(), raw.as_ptr() as usize, raw.len()))
}

impl SaveInspection {
    pub fn open(&mut self, cx: &mut Ctx<'_>, path: &str) {
        self.path = path.into();
        cx.nav.dialog = Dialog::SavePlugins;
        let path = path.to_owned();
        cx.act(|c| Ok(c.inspect_save_plugins(&path)?));
    }

    /// Uploads a new screenshot and drops a hidden or replaced one; a failed upload keeps the
    /// previous image.
    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry, ctl: &Controller) {
        let key = screenshot_key(ctl, &self.path);
        if key == self.seen {
            return;
        }
        let uploaded = match (&key, ctl.state.saves.save_images.get(&self.path)) {
            (Some(_), Some(image)) => {
                let rgba: Vec<u8> = image.as_raw().chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
                match ImageInspector::new(textures, image.width(), image.height(), rgba) {
                    Ok(inspector) => Some(inspector),
                    Err(_) => return,
                }
            }
            _ => None,
        };
        if let Some(old) = std::mem::replace(&mut self.image, uploaded) {
            old.release(textures);
        }
        self.seen = key;
    }

    pub fn release(&mut self, textures: &mut dyn TextureRegistry) {
        if let Some(old) = self.image.take() {
            old.release(textures);
        }
        self.seen = None;
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let path = self.path.clone();
        heading(ui, "Saved plugins", 20.0);
        ui.text_wrapped(Path::new(&path).file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
        let height = -ui.frame_height_with_spacing() * 4.0;
        let has_data = cx.ctl.state.saves.save_inspections.get(&path).is_some();
        ui.child_window("save_plugin_details").size([0.0, height]).build(ui, || self.details(ui, cx.ctl));
        let mut choices: Vec<(String, String)> = vec![("Current local profile".into(), String::new())];
        if let Some(index) = &cx.ctl.state.indexes.save_index {
            choices.extend(index.files.iter().filter(|s| s.path != path).map(|s| (s.name.clone(), s.path.clone())));
        }
        let mut position = choices.iter().position(|(_, v)| *v == self.compare_target).unwrap_or(0);
        let labels: Vec<&str> = choices.iter().map(|(l, _)| l.as_str()).collect();
        ui.set_next_item_width(-1.0);
        if ui.combo_simple_string("##save_compare_target", &mut position, &labels) {
            self.compare_target = choices[position].1.clone();
        }
        record(ui, "##save_compare_target");
        let target = choices[position].1.clone();
        let idle = !cx.ctl.busy() && !cx.ctl.runtime_active();
        if button(ui, "Compare plugins", true, has_data && idle) {
            cx.act(|c| Ok(if target.is_empty() { c.compare_save_profile(&path) } else { c.compare_save_to(&path, &target) }?));
        }
        if ui.content_region_avail()[0] >= scaled(ui, 120.0) {
            ui.same_line();
        }
        if button(ui, "Inspect again", false, !path.is_empty() && idle) {
            cx.act(|c| Ok(c.inspect_save_plugins(&path)?));
        }
        ui.same_line();
        if button(ui, "Close", false, !cx.ctl.busy()) {
            cx.nav.dialog = Dialog::None;
        }
        let offset = cx.ctl.state.saves.save_inspections.get(&path).is_some_and(|d| d.image_offset != 0);
        if button(ui, "Preview screenshot", false, offset && idle) {
            cx.act(|c| Ok(c.preview_save_screenshot(&path)?));
        }
        if cx.ctl.state.saves.save_images.contains_key(&path) {
            ui.same_line();
            if button(ui, "Hide screenshot", false, true) {
                cx.ctl.state.saves.save_images.remove(&path);
            }
        }
    }

    fn details(&mut self, ui: &Ui, ctl: &Controller) {
        let Some(data) = ctl.state.saves.save_inspections.get(&self.path) else {
            ui.text_wrapped("Inspect this save's plugin tables first. Unsupported or damaged metadata produces an explicit error above.");
            return;
        };
        let basic = &data.basic;
        ui.text_wrapped(format!("{} | Level {} | {}", basic.player, basic.level, basic.location));
        ui.text_disabled(format!(
            "Game {} | Form {} | {} x {} screenshot",
            data.game_version, data.form_version, data.width, data.height
        ));
        ui.text_wrapped(&basic.coverage);
        for notice in &data.notices {
            ui.text_wrapped(notice);
        }
        if let (Some(image), true) = (self.image.as_mut(), ctl.state.saves.save_images.contains_key(&self.path)) {
            let [width, height] = image.size().map(|v| v as f32);
            let ratio = (scaled(ui, 384.0) / width).min(scaled(ui, 220.0) / height).min(ui.content_region_avail()[0] / width).min(1.0);
            image.draw(ui, "##save_screenshot", [(width * ratio).max(1.0), (height * ratio).max(1.0)]);
        }
        if let Some(comparison) = ctl.state.saves.save_comparisons.get(&self.path) {
            ui.separator();
            ui.text_wrapped(format!("Compared with: {}", comparison.target));
            ui.text_wrapped(if comparison.same_plugins {
                "Plugin names and indices match."
            } else {
                "Plugin metadata differs. Review the differences below."
            });
            for (label, values) in [
                ("Missing", &comparison.missing),
                ("Disabled", &comparison.disabled),
                ("Added", &comparison.added),
                ("Changed full/light type", &comparison.type_changed),
                ("Unknown headers", &comparison.unknown),
            ] {
                if !values.is_empty() {
                    ui.text_wrapped(format!("{label}: {}", values.join(", ")));
                }
            }
            for (name, old, new) in &comparison.moved {
                ui.text(format!("{name}: {old} -> {new}"));
            }
            for issue in &comparison.issues {
                ui.text_wrapped(issue);
            }
        }
        ui.separator();
        ui.text_disabled(format!("{} full / {} light plugins", data.regular.len(), data.light.len()));
        let entries: Vec<String> = data
            .regular
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{i:02X} | {n}"))
            .chain(data.light.iter().enumerate().map(|(i, n)| format!("FE:{i:03X} | {n}")))
            .collect();
        let mut clipper = ui_kit::dear_app::imgui::ListClipper::new(entries.len()).begin(ui);
        while clipper.step() {
            for index in clipper.display_range() {
                let _id = ui.push_id(index as i32);
                let label = format!("{}###saved_plugin", entries[index]);
                ui.selectable(&label);
                record(ui, &label);
            }
        }
    }
}
