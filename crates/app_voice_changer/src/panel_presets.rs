use ui_kit::dear_app::imgui::{ChildFlags, MouseButton, StyleColor, Ui, WindowFlags};
use ui_kit::widgets::{scaled, semantic_color};

use crate::app::VoiceChangerApp;
use crate::presets::{PresetInfo, slugify};

fn same_line_fit(ui: &Ui, label: &str) {
    ui.same_line();
    let width = ui.calc_text_size(label)[0] + ui.clone_style().frame_padding()[0] * 2.0;
    if ui.content_region_avail()[0] < width {
        ui.new_line();
    }
}

const SAVE_POPUP: &str = "Save Preset##vc";

#[derive(Default)]
pub struct PresetPanel {
    pub list: Vec<PresetInfo>,
    save_name: String,
    save_desc: String,
}

/// Stack actions are collected while drawing and applied after, so the lists are not mutated mid-loop.
enum Action {
    Move(String, i32),
    MoveTo(String, usize),
    Remove(String),
    Add(String),
    Preview(String),
    ClearPreview,
    DeleteUser(String),
}

impl PresetPanel {
    pub fn refresh(&mut self, app: &VoiceChangerApp) {
        self.list = app.preset_manager.list_presets();
    }

    fn info<'a>(&'a self, slug: &str) -> Option<&'a PresetInfo> {
        self.list.iter().find(|p| p.slug == slug)
    }

    /// The stacked list wins over the legacy single preset.
    pub fn restore(&mut self, app: &mut VoiceChangerApp, active_preset: &str, active_presets: &[String]) {
        if !active_presets.is_empty() {
            active_presets.iter().for_each(|s| app.add_preset(s));
        } else if !active_preset.is_empty() {
            app.add_preset(active_preset);
        }
        self.refresh(app);
    }

    pub fn draw(&mut self, ui: &Ui, app: &mut VoiceChangerApp) {
        let mut actions = Vec::new();
        let active: Vec<String> = app.active_preset_slugs.clone();
        let count = active.len();
        let avail = ui.content_region_avail();

        ui.text_colored(semantic_color(ui, "success"), format!("Active ({count})"));
        ui.same_line();
        ui.text_disabled("  order = apply order");
        ui.separator();
        let active_height = scaled(ui, 80.0).max((avail[1] * 0.40).min(scaled(ui, 40.0) * count.max(2) as f32));
        ui.child_window("##active_presets").size([0.0, active_height]).child_flags(ChildFlags::BORDERS).build(ui, || {
            if count == 0 {
                ui.text_disabled("No active presets \u{2014} double-click below to add");
            }
            for (i, slug) in active.iter().enumerate() {
                let info = self.info(slug);
                let name = info.map_or(slug.as_str(), |p| p.name.as_str());
                ui.text_disabled(format!("{}.", i + 1));
                ui.same_line();
                {
                    let _d = ui.begin_disabled_with_cond(i == 0);
                    if ui.small_button(format!("^##up_{i}")) {
                        actions.push(Action::Move(slug.clone(), -1));
                    }
                }
                ui.same_line();
                {
                    let _d = ui.begin_disabled_with_cond(i + 1 == count);
                    if ui.small_button(format!("v##dn_{i}")) {
                        actions.push(Action::Move(slug.clone(), 1));
                    }
                }
                ui.same_line();
                {
                    let _c = ui.push_style_color(StyleColor::Text, semantic_color(ui, "success"));
                    ui.selectable_config(format!("{name}##active_{i}")).selected(true).build();
                }
                if ui.is_item_hovered() && ui.is_mouse_double_clicked(MouseButton::Left) {
                    actions.push(Action::Remove(slug.clone()));
                } else if ui.is_item_hovered() && ui.is_mouse_clicked(MouseButton::Left) {
                    actions.push(Action::ClearPreview);
                }
                if let Some(_menu) = ui.begin_popup_context_item_with_label(Some(&format!("##ctx_active_{i}"))) {
                    if i > 0 && ui.menu_item("Move up") {
                        actions.push(Action::Move(slug.clone(), -1));
                    }
                    if i + 1 < count && ui.menu_item("Move down") {
                        actions.push(Action::Move(slug.clone(), 1));
                    }
                    if ui.menu_item("Move to top") {
                        actions.push(Action::MoveTo(slug.clone(), 0));
                    }
                    if ui.menu_item("Move to bottom") {
                        actions.push(Action::MoveTo(slug.clone(), count - 1));
                    }
                    ui.separator();
                    if ui.menu_item("Deactivate") {
                        actions.push(Action::Remove(slug.clone()));
                    }
                }
                if ui.is_item_hovered()
                    && let Some(p) = info.filter(|p| !p.description.is_empty())
                {
                    ui.tooltip_text(&p.description);
                }
            }
        });

        ui.spacing();
        let inactive: Vec<&PresetInfo> = self.list.iter().filter(|p| !active.contains(&p.slug)).collect();
        ui.text_disabled(format!("Available ({})", inactive.len()));
        ui.separator();
        let list_height = (ui.content_region_avail()[1] - scaled(ui, 80.0)).max(scaled(ui, 40.0));
        ui.child_window("##available_presets").size([0.0, list_height]).child_flags(ChildFlags::BORDERS).build(ui, || {
            if inactive.is_empty() {
                ui.text_disabled("All presets are active");
            }
            for (i, p) in inactive.iter().enumerate() {
                let previewing = app.preview_preset_slug.as_deref() == Some(p.slug.as_str());
                let label = if p.builtin { format!("{}  [built-in]##avail_{i}", p.name) } else { format!("{}##avail_{i}", p.name) };
                {
                    let _c = previewing.then(|| ui.push_style_color(StyleColor::Text, semantic_color(ui, "accent")));
                    ui.selectable_config(&label).selected(previewing).build();
                }
                if ui.is_item_hovered() && ui.is_mouse_double_clicked(MouseButton::Left) {
                    actions.push(Action::Add(p.slug.clone()));
                } else if ui.is_item_hovered() && ui.is_mouse_clicked(MouseButton::Left) {
                    actions.push(Action::Preview(p.slug.clone()));
                }
                if let Some(_menu) = ui.begin_popup_context_item_with_label(Some(&format!("##ctx_avail_{i}"))) {
                    if ui.menu_item("Activate") {
                        actions.push(Action::Add(p.slug.clone()));
                    }
                    ui.separator();
                    if !p.builtin && ui.menu_item("Delete preset") {
                        actions.push(Action::DeleteUser(p.slug.clone()));
                    }
                }
                if ui.is_item_hovered() && !p.description.is_empty() {
                    ui.tooltip_text(&p.description);
                }
            }
        });

        ui.separator();
        if ui.button("New Preset") {
            app.clear_all_presets();
            app.focus_filter_builder = true;
        }
        same_line_fit(ui, "Save As...");
        if ui.button("Save As...") {
            self.save_name = "Custom Mix".into();
            self.save_desc.clear();
            ui.open_popup(SAVE_POPUP);
        }
        same_line_fit(ui, "Clear All");
        {
            let _d = ui.begin_disabled_with_cond(count == 0);
            if ui.button("Clear All") {
                app.clear_all_presets();
            }
        }
        same_line_fit(ui, "Delete");
        let delete_target = active.iter().find(|s| self.info(s).is_some_and(|p| !p.builtin)).cloned();
        {
            let _d = ui.begin_disabled_with_cond(delete_target.is_none());
            if ui.button("Delete")
                && let Some(slug) = &delete_target
            {
                app.remove_preset(slug);
                actions.push(Action::DeleteUser(slug.clone()));
            }
        }
        self.draw_save_popup(ui, app);

        for action in actions {
            match action {
                Action::Move(s, d) => app.move_preset(&s, d),
                Action::MoveTo(s, i) => app.move_preset_to(&s, i),
                Action::Remove(s) => app.remove_preset(&s),
                Action::Add(s) => app.add_preset(&s),
                Action::Preview(s) => app.preview_preset(&s),
                Action::ClearPreview => app.clear_preview(),
                Action::DeleteUser(s) => {
                    app.preset_manager.delete_preset(&s);
                    self.refresh(app);
                }
            }
        }
    }

    fn draw_save_popup(&mut self, ui: &Ui, app: &mut VoiceChangerApp) {
        let Some(_popup) = ui.begin_modal_popup_config(SAVE_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        ui.input_text("Name", &mut self.save_name).build();
        ui.input_text("Description", &mut self.save_desc).build();
        let slug = slugify(&self.save_name);
        ui.separator();
        if ui.button("Save") && !slug.is_empty() {
            match app.preset_manager.save_preset(&slug, &self.save_name, &self.save_desc, &app.active_chain) {
                Ok(()) => {
                    app.active_preset_slug = Some(slug);
                    app.active_preset_name = self.save_name.clone();
                    self.refresh(app);
                }
                Err(e) => app.log(format!("Save preset failed: {e}")),
            }
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button("Cancel") {
            ui.close_current_popup();
        }
    }
}
