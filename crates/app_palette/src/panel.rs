use std::path::Path;

use ui_kit::dear_app::imgui::{ChildFlags, ColorButtonFlags, SliderFlags, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::{begin_form, field_label, path_row, scaled, semantic_color, value_column};

use crate::adjust::OVERLAY_MODES;
use crate::app::{MAX_VARIANTS, PaletteApp, WIDTHS, zone_max};
use crate::textures::Slot;

const NS: &str = "##palette_app";
const IMAGE_FILTERS: &[(&str, &str)] = &[("Images", "*.png *.jpg *.jpeg *.dds *.bmp *.tga"), ("All", "*.*")];
const LABEL_WIDTH: f32 = 70.0;

fn swatch(ui: &Ui, id: &str, rgb: [f32; 3], size: [f32; 2]) {
    let c = rgb.map(|v| v.clamp(0.0, 255.0) / 255.0);
    ui.color_button_config(id.to_owned(), [c[0], c[1], c[2], 1.0]).flags(ColorButtonFlags::NO_TOOLTIP).size(size).build();
}

fn error_text(ui: &Ui, msg: &str) {
    if !msg.is_empty() {
        let _c = ui.push_style_color(ui_kit::dear_app::imgui::StyleColor::Text, semantic_color(ui, "error"));
        ui.text_wrapped(msg);
    }
}

fn output_row(ui: &Ui, form_id: &str, path: &mut String) {
    let mut browse = false;
    begin_form(ui, form_id, LABEL_WIDTH, || browse = path_row(ui, "Output", path));
    if browse && let Some(p) = pick_folder("Select output folder", path) {
        *path = p.to_string_lossy().into_owned();
    }
}

impl PaletteApp {
    pub fn draw(&mut self, ui: &Ui) {
        self.poll_job();

        let mut source = self.source_path.clone();
        let mut browse = false;
        begin_form(ui, "##pal_src_form", LABEL_WIDTH, || browse = path_row(ui, "Source", &mut source));
        if source != self.source_path {
            self.set_source(source);
        }
        if browse && let Some(p) = pick_file("Select source texture", IMAGE_FILTERS, &self.source_path) {
            self.set_source(p.to_string_lossy().into_owned());
        }

        ui.text("Width");
        ui.same_line();
        for w in WIDTHS {
            if ui.radio_button_bool(format!("{w}##w{w}"), self.gradient_width == w) {
                self.set_gradient_width(w);
            }
            ui.same_line();
        }
        ui.same_line();
        ui.text("Zones");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 120.0));
        ui.slider(format!("##nzones{NS}"), 2, zone_max(self.gradient_width), &mut self.n_zones);
        ui.spacing();

        if let Some(_bar) = ui.tab_bar(format!("palette_tabs{NS}")) {
            if let Some(_t) = ui.tab_item("Auto") {
                self.active_tab = 0;
                self.draw_auto_tab(ui);
            }
            if let Some(_t) = ui.tab_item("Manual") {
                self.active_tab = 1;
                self.draw_manual_tab(ui);
            }
            if let Some(_t) = ui.tab_item("Variants") {
                self.active_tab = 2;
                self.draw_variants_tab(ui);
            }
            if let Some(_t) = ui.tab_item("Adjust") {
                self.active_tab = 3;
                self.draw_adjust_tab(ui);
            }
        }

        ui.spacing();
        ui.separator();
        self.draw_save_row(ui);
        ui.separator();
        self.draw_preview(ui);
    }

    fn draw_auto_tab(&mut self, ui: &Ui) {
        match &self.job {
            Some(job) if job.is_running() => {
                let p = job.progress();
                ui.progress_bar(p.fraction).size([-1.0, 0.0]).overlay_text(p.message).build();
            }
            _ => {
                if ui.button_with_size(format!("Generate{NS}"), [scaled(ui, 120.0), 0.0]) {
                    self.run_auto();
                }
            }
        }
        error_text(ui, &self.error_msg);
    }

    fn draw_manual_tab(&mut self, ui: &Ui) {
        if self.manual_zones.is_empty()
            && !self.source_path.is_empty()
            && Path::new(&self.source_path).is_file()
            && ui.button(format!("Detect Zones{NS}"))
        {
            self.detect_manual_zones();
        }
        if !self.manual_zones.is_empty() {
            self.draw_zone_list(ui);
            ui.spacing();
            if ui.button_with_size(format!("Apply & Generate{NS}"), [scaled(ui, 160.0), 0.0]) {
                self.run_manual();
            }
        }
        error_text(ui, &self.error_msg);
    }

    fn draw_zone_list(&mut self, ui: &Ui) {
        ui.text("Zones (drag to reorder):");
        let (mut remove, mut swap) = (None, None);
        let last = self.manual_zones.len() - 1;
        for (i, zone) in self.manual_zones.iter().enumerate() {
            swatch(ui, &format!("##swatch{i}{NS}"), zone.avg_color, [scaled(ui, 16.0); 2]);
            ui.same_line();
            ui.text(format!("Zone {i}"));
            ui.same_line();
            if i > 0 && ui.small_button(format!("Up{NS}{i}")) {
                swap = Some((i - 1, i));
            }
            ui.same_line();
            if i < last && ui.small_button(format!("Down{NS}{i}")) {
                swap = Some((i, i + 1));
            }
            ui.same_line();
            if ui.small_button(format!("X{NS}{i}")) {
                remove = Some(i);
            }
        }
        if let Some((a, b)) = swap {
            self.manual_zones.swap(a, b);
        }
        if let Some(i) = remove {
            self.manual_zones.remove(i);
        }
    }

    fn draw_variants_tab(&mut self, ui: &Ui) {
        ui.text("Remap Source");
        let has_result = self.result.as_ref().is_some_and(|r| !r.zones.is_empty());
        {
            let _d = ui.begin_disabled_with_cond(!has_result);
            if ui.button(format!("Use Current Result{NS}var_use")) {
                self.use_result_for_variants();
            }
        }
        ui.same_line();
        if ui.button(format!("Load Remap PNG{NS}var_load"))
            && let Some(p) = pick_file("Select remap texture", &[("PNG", "*.png"), ("All", "*.*")], "")
        {
            self.load_remap_from_file(&p.to_string_lossy());
        }
        if self.variant_remap.is_some() {
            ui.same_line();
            let n = self.variant_zones.as_ref().map_or(0, Vec::len);
            ui.text_colored(semantic_color(ui, "success"), format!("Loaded — {n} zones"));
        } else {
            ui.text_disabled("No remap loaded. Generate a palette first, or load a remap PNG.");
        }
        ui.spacing();
        ui.separator();

        if self.variant_remap.is_none() {
            return;
        }
        ui.text("Variants");
        self.draw_variant_list(ui);
        ui.spacing();
        if ui.button(format!("Add Variant{NS}var_add"))
            && let Some(p) = pick_file("Select recolored texture", IMAGE_FILTERS, "")
        {
            self.add_variant(&p.to_string_lossy());
        }
        if self.variants.len() >= MAX_VARIANTS {
            ui.same_line();
            ui.text_colored(semantic_color(ui, "warning"), format!("Max {MAX_VARIANTS} variants"));
        }
        ui.spacing();
        ui.separator();

        if !self.variants.is_empty() {
            if ui.button_with_size(format!("Build Gradient{NS}var_build"), [scaled(ui, 160.0), 0.0]) {
                self.build_variant_gradient();
            }
            ui.spacing();
            self.draw_variant_preview(ui);
            ui.separator();
            output_row(ui, "##var_output_form", &mut self.variant_output_path);
            let _d = ui.begin_disabled_with_cond(self.variant_gradient.is_none());
            if ui.button(format!("Save Gradient{NS}var_save")) {
                self.save_variant_gradient();
            }
        }
    }

    fn draw_variant_list(&mut self, ui: &Ui) {
        let (mut remove, mut swap) = (None, None);
        let last = self.variants.len().saturating_sub(1);
        for (i, var) in self.variants.iter().enumerate() {
            let _id = ui.push_id(format!("var_{i}").as_str());
            for (ci, c) in var.colors.iter().enumerate() {
                swatch(ui, &format!("##vs{ci}"), *c, [scaled(ui, 14.0); 2]);
                ui.same_line();
            }
            ui.text(&var.name);
            ui.same_line();
            if i > 0 {
                if ui.small_button("Up") {
                    swap = Some((i - 1, i));
                }
                ui.same_line();
            }
            if i < last {
                if ui.small_button("Down") {
                    swap = Some((i, i + 1));
                }
                ui.same_line();
            }
            if ui.small_button("X") {
                remove = Some(i);
            }
        }
        if let Some((a, b)) = swap {
            self.variants.swap(a, b);
        }
        if let Some(i) = remove {
            self.variants.remove(i);
        }
    }

    fn draw_variant_preview(&mut self, ui: &Ui) {
        if self.variant_gradient.is_none() {
            ui.text_disabled("Press Build Gradient to generate");
            return;
        }
        let n_bands = self.variant_band_count();
        ui.text("Band");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 200.0));
        let changed = ui.slider(format!("##var_band{NS}"), 0, (n_bands - 1).max(0), &mut self.var_band_index);
        if let Some(var) = self.variants.get(self.var_band_index.max(0) as usize) {
            ui.same_line();
            ui.text(&var.name);
        }
        if changed {
            self.compute_variant_applied();
        }
        let avail = ui.content_region_avail()[0];
        let half = ((avail - scaled(ui, 8.0)) / 2.0).max(scaled(ui, 64.0));
        if self.textures.has(Slot::VariantGradient) {
            self.textures.image(ui, Slot::VariantGradient, [half, scaled(ui, 128.0)]);
            ui.same_line();
        }
        if self.textures.has(Slot::VariantApplied) {
            self.textures.image(ui, Slot::VariantApplied, [half, scaled(ui, 128.0)]);
        } else {
            ui.text_disabled("Select a band to preview");
        }
    }

    fn draw_adjust_tab(&mut self, ui: &Ui) {
        ui.text("Source");
        ui.same_line();
        let has_result = self.result.is_some();
        {
            let _d = ui.begin_disabled_with_cond(!has_result);
            if ui.button(format!("Use Current Result{NS}adj_use")) {
                self.use_result_for_adjust();
            }
        }
        ui.same_line();
        if ui.button(format!("Load Palette{NS}adj_load"))
            && let Some(p) =
                pick_file("Select palette texture", &[("Images", "*.png *.dds *.bmp *.tga"), ("All", "*.*")], "")
        {
            self.load_adjust_palette_from_file(&p.to_string_lossy());
        }
        if self.adjust.palette.is_none() {
            ui.text_disabled("No palette loaded.");
            error_text(ui, &self.error_msg);
            return;
        }
        let n = self.adjust_palette_count();
        ui.same_line();
        ui.text_colored(semantic_color(ui, "success"), format!("Loaded - {n} palettes"));
        ui.spacing();
        ui.separator();

        if self.adjust.base_index >= n {
            self.adjust.base_index = (n - 1).max(0);
            self.adjust.dirty = true;
        }
        if self.adjust.dirty {
            self.refresh_adjust_preview();
        }

        let avail = ui.content_region_avail();
        let left = (avail[0] * 0.42).clamp(scaled(ui, 340.0), scaled(ui, 460.0));
        ui.child_window(format!("##adjust_controls{NS}")).size([left, 0.0]).child_flags(ChildFlags::BORDERS).build(
            ui,
            || {
                let changed = self.draw_adjust_controls(ui, n);
                self.adjust.dirty |= changed;
                ui.spacing();
                if ui.button_with_size(format!("Add{NS}adjust_add"), [scaled(ui, 100.0), 0.0]) {
                    self.append_adjust_palette();
                }
                ui.same_line();
                if ui.button_with_size(format!("Reset{NS}adjust_reset"), [scaled(ui, 100.0), 0.0]) {
                    self.reset_adjust_controls();
                    self.adjust.dirty = true;
                }
                ui.separator();
                output_row(ui, "##adjust_output_form", &mut self.adjust.output_path);
                {
                    let _d = ui.begin_disabled_with_cond(self.adjust.palette.is_none());
                    if ui.button(format!("Save Palette{NS}adjust_save")) {
                        self.save_adjust_palette();
                    }
                }
                error_text(ui, &self.error_msg);
            },
        );
        ui.same_line();
        ui.child_window(format!("##adjust_previews{NS}")).size([0.0, 0.0]).child_flags(ChildFlags::BORDERS).build(
            ui,
            || {
                if self.adjust.dirty {
                    self.refresh_adjust_preview();
                }
                let w = ui.content_region_avail()[0].max(scaled(ui, 96.0));
                for (label, slot) in [("Original", Slot::AdjustOriginal), ("Adjusted", Slot::AdjustPreview)] {
                    ui.text(label);
                    self.textures.image(ui, slot, [w, scaled(ui, 72.0)]);
                    ui.spacing();
                }
                ui.text("Applied Adjusted");
                if self.textures.has(Slot::AdjustApplied) {
                    self.textures.image(ui, Slot::AdjustApplied, [w, scaled(ui, 260.0)]);
                } else {
                    ui.text_disabled("Generate a remap/source result first.");
                }
            },
        );
    }

    fn draw_adjust_controls(&mut self, ui: &Ui, n_palettes: i32) -> bool {
        let p = &mut self.adjust.params;
        let mut changed = false;
        let x = value_column(ui);
        let row_f = |ui: &Ui, label: &str, id: &str, v: &mut f32, lo: f32, hi: f32| {
            ui.slider(field_label(ui, &format!("{label}##adjust_{id}{NS}"), x), lo, hi, v)
        };
        let row_i = |ui: &Ui, label: &str, id: &str, v: &mut i32, lo: i32, hi: i32| {
            ui.slider(field_label(ui, &format!("{label}##adjust_{id}{NS}"), x), lo, hi, v)
        };

        ui.text("Palette");
        changed |= ui.slider_config(field_label(ui, &format!("Base index##adjust_base_index{NS}"), x), 0, (n_palettes - 1).max(0)).flags(SliderFlags::ALWAYS_CLAMP).build(&mut self.adjust.base_index);

        ui.separator();
        ui.text("Color");
        changed |= row_f(ui, "Hue", "hue", &mut p.hue_shift, -180.0, 180.0);
        changed |= row_f(ui, "Saturation", "sat", &mut p.sat_scale, 0.0, 2.0);
        changed |= row_f(ui, "Vibrance", "vibrance", &mut p.vibrance, -1.0, 1.0);
        changed |= row_f(ui, "Value", "val", &mut p.val_scale, 0.0, 2.0);
        changed |= row_f(ui, "Temperature", "temperature", &mut p.temperature, -100.0, 100.0);
        changed |= row_f(ui, "Tint", "tint", &mut p.tint, -100.0, 100.0);

        ui.separator();
        ui.text("Tone");
        changed |= row_f(ui, "Brightness", "brightness", &mut p.brightness, -100.0, 100.0);
        changed |= row_f(ui, "Contrast", "contrast", &mut p.contrast, 0.0, 2.0);
        changed |= row_f(ui, "Luminosity", "luminosity", &mut p.luminosity, -100.0, 100.0);
        changed |= row_f(ui, "Exposure", "exposure", &mut p.exposure, -2.0, 2.0);
        changed |= row_f(ui, "Gamma", "gamma", &mut p.gamma, 0.1, 3.0);

        ui.separator();
        ui.text("Levels");
        changed |= row_i(ui, "Input black", "in_black", &mut p.input_black, 0, 254);
        changed |= row_i(ui, "Input white", "in_white", &mut p.input_white, 1, 255);
        if p.input_black >= p.input_white {
            p.input_black = (p.input_white - 1).max(0);
            changed = true;
        }
        changed |= row_i(ui, "Output black", "out_black", &mut p.output_black, 0, 254);
        changed |= row_i(ui, "Output white", "out_white", &mut p.output_white, 1, 255);
        if p.output_black >= p.output_white {
            p.output_black = (p.output_white - 1).max(0);
            changed = true;
        }

        ui.separator();
        ui.text("Overlay");
        changed |= ui.combo_simple_string(field_label(ui, &format!("Overlay mode##adjust_overlay_mode{NS}"), x), &mut p.overlay_mode, &OVERLAY_MODES);
        changed |= row_f(ui, "Overlay", "overlay_strength", &mut p.overlay_strength, 0.0, 1.0);
        for (i, label) in ["Red", "Green", "Blue"].iter().enumerate() {
            let id = format!("overlay_{}", label.to_lowercase());
            changed |= row_f(ui, label, &id, &mut p.overlay_color[i], 0.0, 255.0);
        }
        swatch(ui, &format!("##adjust_overlay_swatch{NS}"), p.overlay_color, [scaled(ui, 28.0), scaled(ui, 18.0)]);
        changed
    }

    fn draw_preview(&mut self, ui: &Ui) {
        if self.result.is_none() {
            ui.text_disabled("No result yet — press Generate");
            return;
        }
        if self.tex_dirty {
            self.refresh_textures();
        }
        let avail = ui.content_region_avail()[0];
        if self.applied_dirty {
            self.compute_applied();
        }
        if ui.checkbox(format!("Banded{NS}"), &mut self.banded) {
            self.tex_dirty = true;
        }
        let spacing = ui.clone_style().item_spacing()[0];
        let size = ((avail - spacing * 3.0) / 4.0).max(scaled(ui, 32.0));
        let slots = [Slot::Remap, Slot::Source, Slot::DebugGradient, Slot::Applied];
        for (i, slot) in slots.into_iter().enumerate() {
            self.textures.image(ui, slot, [size, size]);
            if i < 3 {
                ui.same_line();
            }
        }
        ui.text("Paint index");
        ui.same_line();
        ui.set_next_item_width(-1.0);
        if ui.slider(format!("##paint_index{NS}"), 0.0, 1.0, &mut self.paint_index) {
            self.applied_dirty = true;
        }
    }

    fn draw_save_row(&mut self, ui: &Ui) {
        output_row(ui, "##output_form", &mut self.output_path);
        let _d = ui.begin_disabled_with_cond(self.result.is_none());
        if ui.button(format!("Save Remap{NS}")) {
            self.save(true, false);
        }
        ui.same_line();
        if ui.button(format!("Save Grad{NS}")) {
            self.save(false, true);
        }
        ui.same_line();
        if ui.button(format!("Save Both{NS}")) {
            self.save(true, true);
        }
    }
}
