use dear_app::imgui::{StyleColor as C, Ui, WindowFlags};
use ui_kit::widgets::{scaled, semantic_color};

use crate::app::ModBuilderApp;

const RELEASE_ERROR_POPUP: &str = "Release Error##mod_builder";
const VALIDATION_POPUP: &str = "Validation Errors##mod_builder";
const DELETE_POPUP: &str = "Delete Mod##mod_builder";
const NEXUS_POPUP: &str = "Publish to Nexus##mod_builder";

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    draw_release_error(app, ui);
    draw_nexus_confirm(app, ui);
    draw_validation_errors(app, ui);
    draw_delete(app, ui);
    draw_loading_overlay(app, ui);
}

fn draw_delete(app: &mut ModBuilderApp, ui: &Ui) {
    if std::mem::take(&mut app.delete_popup_open) {
        ui.open_popup(DELETE_POPUP);
    }
    let Some(_popup) = ui.begin_modal_popup_config(DELETE_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
        return;
    };
    let name = app.selected_mod().to_string();
    ui.text(format!("Delete '{name}'?"));
    ui.text("This cannot be undone.");
    if app.selected_mod_has_git_repo() {
        ui.spacing();
        ui.checkbox("Also delete remote Gitea repository##delete", &mut app.delete_also_gitea);
    }
    if app.delete_addon_count.is_none() || app.delete_addon_count_mod != name {
        app.delete_addon_count = Some(crate::actions::mod_lifecycle::mod_addon_count(&app.mods_dir, &name));
        app.delete_addon_count_mod = name;
    }
    let count = app.delete_addon_count.unwrap_or(0);
    if count > 0 {
        ui.spacing();
        ui.checkbox(
            format!("Remove {count} AddonNode index allocation(s) from global tracking##delete"),
            &mut app.delete_also_addon_nodes,
        );
    }
    ui.spacing();
    ui.separator();
    ui.spacing();
    let size = [scaled(ui, 120.0), 0.0];
    if ui.button_with_size("Delete##confirm_delete", size) {
        ui.close_current_popup();
        app.on_delete_mod();
    }
    ui.same_line();
    if ui.button_with_size("Cancel##confirm_delete", size) {
        ui.close_current_popup();
    }
}

fn draw_nexus_confirm(app: &mut ModBuilderApp, ui: &Ui) {
    if std::mem::take(&mut app.nexus_confirm_popup_open) {
        ui.open_popup(NEXUS_POPUP);
    }
    let Some(_popup) = ui.begin_modal_popup_config(NEXUS_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
        return;
    };
    let Some(confirm) = app.nexus_confirm.as_ref() else {
        ui.close_current_popup();
        return;
    };
    ui.child_window("##nexus_plan").size([scaled(ui, 720.0), scaled(ui, 360.0)]).build(ui, || ui.text(&confirm.text));
    ui.spacing();
    let size = [scaled(ui, 120.0), 0.0];
    if ui.button_with_size("Publish##nexus", size) {
        ui.close_current_popup();
        app.on_nexus_publish();
    }
    ui.same_line();
    if ui.button_with_size("Cancel##nexus", size) {
        app.nexus_confirm = None;
        ui.close_current_popup();
    }
}

fn draw_release_error(app: &mut ModBuilderApp, ui: &Ui) {
    if std::mem::take(&mut app.release_error_popup_open) {
        ui.open_popup(RELEASE_ERROR_POPUP);
    }
    let Some(_popup) = ui.begin_modal_popup_config(RELEASE_ERROR_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
        return;
    };
    let message = if app.release_error_message.is_empty() { "Release failed." } else { app.release_error_message.as_str() };
    ui.text_wrapped(message);
    ui.spacing();
    if ui.button_with_size("OK", [scaled(ui, 120.0), 0.0]) {
        app.release_error_message.clear();
        ui.close_current_popup();
    }
}

fn draw_validation_errors(app: &mut ModBuilderApp, ui: &Ui) {
    if std::mem::take(&mut app.validation_errors_popup_open) {
        ui.open_popup(VALIDATION_POPUP);
    }
    let Some(_popup) = ui.begin_modal_popup_config(VALIDATION_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
        return;
    };
    let count = app.validation_errors.len();
    ui.text_colored(semantic_color(ui, "warning"), format!("WARNING: {count} validation error(s) found — .esp was still built."));
    ui.spacing();
    ui.separator();
    ui.spacing();
    let height = scaled(ui, (count as f32 * 18.0 + 12.0).min(300.0));
    ui.child_window("##val_err_scroll").size([scaled(ui, 620.0), height]).build(ui, || {
        for error in &app.validation_errors {
            ui.text(error);
        }
    });
    ui.spacing();
    if ui.button_with_size("OK", [scaled(ui, 120.0), 0.0]) {
        app.validation_errors.clear();
        ui.close_current_popup();
    }
}

pub fn loading_overlay_content(app: &ModBuilderApp) -> Option<(&str, &str, Option<f64>, &[String])> {
    app.running.then(|| {
        let title = if app.loading_label.is_empty() { "Working" } else { app.loading_label.as_str() };
        let message = if app.progress_message.is_empty() { "Starting..." } else { app.progress_message.as_str() };
        (title, message, app.progress_fraction, app.progress_lines.as_slice())
    })
}

fn draw_loading_overlay(app: &ModBuilderApp, ui: &Ui) {
    let Some((title, message, fraction, history)) = loading_overlay_content(app) else { return };
    let (pos, size) = (ui.window_pos(), ui.window_size());
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return;
    }
    let (pad, gap, bar_h) = (scaled(ui, 16.0), scaled(ui, 10.0), scaled(ui, 10.0));
    let line_h = ui.text_line_height();
    let width = scaled(ui, 560.0).min(size[0] - 2.0 * scaled(ui, 24.0)).max(1.0);
    let height = 2.0 * pad + line_h * (3.0 + history.len() as f32) + 3.0 * gap + bar_h;
    let (left, top) = (pos[0] + (size[0] - width) / 2.0, pos[1] + (size[1] - height) / 2.0);
    let max = [pos[0] + size[0], pos[1] + size[1]];

    let draw = ui.get_foreground_draw_list();
    let _clip = draw.push_clip_rect(pos, max, true);
    draw.add_rect(pos, max, ui.get_color_u32_from_rgba([0.0, 0.0, 0.0, 0.58])).filled(true).build();
    let rounding = scaled(ui, 6.0);
    draw.add_rect([left, top], [left + width, top + height], ui.get_color_u32(C::PopupBg)).filled(true).rounding(rounding).build();
    draw.add_rect([left, top], [left + width, top + height], ui.get_color_u32(C::Border)).rounding(rounding).build();

    let (text, muted) = (ui.get_color_u32(C::Text), ui.get_color_u32(C::TextDisabled));
    let (x, mut y) = (left + pad, top + pad);
    draw.add_text([x, y], text, title);
    y += line_h + gap;
    draw.add_text([x, y], text, message);
    y += line_h + gap;
    let bar_w = width - 2.0 * pad;
    draw.add_rect([x, y], [x + bar_w, y + bar_h], ui.get_color_u32(C::FrameBg)).filled(true).rounding(bar_h / 2.0).build();
    let (start, end) = match fraction {
        Some(f) => (0.0, f.clamp(0.0, 1.0) as f32),
        None => {
            let phase = (ui.time() as f32 * 0.6).fract();
            (phase * 0.75, phase * 0.75 + 0.25)
        }
    };
    let fill = ui.get_color_u32(C::PlotHistogram);
    draw.add_rect([x + bar_w * start, y], [x + bar_w * end, y + bar_h], fill).filled(true).rounding(bar_h / 2.0).build();
    y += bar_h + gap;
    let caption = match fraction {
        Some(f) => format!("{:.0}% complete", f.clamp(0.0, 1.0) * 100.0),
        None => "Progress will update as stages report back.".into(),
    };
    draw.add_text([x, y], muted, &caption);
    for line in history {
        y += line_h;
        draw.add_text([x, y], muted, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn overlay_shows_only_while_running() {
        let mut app = ModBuilderApp::blank(PathBuf::new(), None);
        app.reset_progress_state("Deploying B21_Test");
        app.record_progress_line("[2/5] Packing BA2 archives...");
        for idx in 0..5 {
            app.record_progress_line(&format!("Copied file {idx}"));
        }
        assert_eq!(loading_overlay_content(&app), None);
        app.running = true;
        let history = ["Copied file 2", "Copied file 3", "Copied file 4"].map(String::from);
        assert_eq!(loading_overlay_content(&app), Some(("Deploying B21_Test", "Copied file 4", Some(0.2), &history[..])));
    }
}
