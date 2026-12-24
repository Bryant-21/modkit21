use mk_core::game_profiles::get_profile;
use sha1::{Digest, Sha1};
use ui_kit::audio_player::format_time;
use ui_kit::dear_app::imgui::{ListClipper, MouseButton, SelectableFlags, StyleColor, TableColumnFlags, TableFlags, Ui};
use ui_kit::dialogs::pick_folder;
use ui_kit::widgets::{scaled, status_indicator};

use crate::state::{ExportMode, VoiceBrowser, thousands};

pub const VOICES: &str = "Voices##voice_browser";
pub const LINES: &str = "Voice Lines##voice_browser";
pub const PREVIEW: &str = "Preview##voice_browser";

fn draw_status_summary(ui: &Ui, b: &VoiceBrowser) {
    if b.busy {
        let label = if b.job_label.is_empty() { "Working..." } else { &b.job_label };
        ui.progress_bar(b.progress).size([-1.0, 0.0]).overlay_text(label).build();
    } else if !b.error_msg.is_empty() {
        status_indicator(ui, &b.error_msg, "error");
    } else if !b.result_msg.is_empty() {
        status_indicator(ui, &b.result_msg, "success");
    } else {
        ui.text_disabled(&b.status_msg);
    }
}

pub fn draw_loading_mask(ui: &Ui, b: &VoiceBrowser) {
    if !b.busy {
        return;
    }
    let message = if b.job_label.is_empty() { &b.status_msg } else { &b.job_label };
    let fraction = (b.progress > 0.0).then_some(b.progress);
    let (pos, size) = (ui.window_pos(), ui.window_size());
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return;
    }
    let (pad, gap, bar_h, line_h) = (scaled(ui, 16.0), scaled(ui, 10.0), scaled(ui, 10.0), ui.text_line_height());
    let width = scaled(ui, 420.0).min(size[0] - 2.0 * pad).max(1.0);
    let height = 2.0 * pad + 3.0 * line_h + 3.0 * gap + bar_h;
    let (left, top) = (pos[0] + (size[0] - width) / 2.0, pos[1] + (size[1] - height) / 2.0);
    let max = [pos[0] + size[0], pos[1] + size[1]];
    let draw = ui.get_foreground_draw_list();
    let _clip = draw.push_clip_rect(pos, max, true);
    draw.add_rect(pos, max, ui.get_color_u32_from_rgba([0.0, 0.0, 0.0, 0.58])).filled(true).build();
    let corner = [left + width, top + height];
    draw.add_rect([left, top], corner, ui.get_color_u32(StyleColor::PopupBg)).filled(true).rounding(scaled(ui, 6.0)).build();
    draw.add_rect([left, top], corner, ui.get_color_u32(StyleColor::Border)).rounding(scaled(ui, 6.0)).build();
    let (text, muted) = (ui.get_color_u32(StyleColor::Text), ui.get_color_u32(StyleColor::TextDisabled));
    let (x, mut y) = (left + pad, top + pad);
    draw.add_text([x, y], text, "Working");
    y += line_h + gap;
    draw.add_text([x, y], text, message);
    y += line_h + gap;
    let bar_w = width - 2.0 * pad;
    draw.add_rect([x, y], [x + bar_w, y + bar_h], ui.get_color_u32(StyleColor::FrameBg)).filled(true).rounding(bar_h / 2.0).build();
    let (start, end) = match fraction {
        Some(f) => (0.0, f.clamp(0.0, 1.0)),
        None => {
            let phase = (ui.time() as f32 * 0.6).fract();
            (phase * 0.75, phase * 0.75 + 0.25)
        }
    };
    let fill = ui.get_color_u32(StyleColor::PlotHistogram);
    draw.add_rect([x + bar_w * start, y], [x + bar_w * end, y + bar_h], fill).filled(true).rounding(bar_h / 2.0).build();
    y += bar_h + gap;
    let caption = fraction.map_or("Progress will update as stages report back.".into(), |f| format!("{:.0}% complete", f * 100.0));
    draw.add_text([x, y], muted, caption);
}

pub fn draw_groups(ui: &Ui, b: &mut VoiceBrowser) {
    {
        let _disabled = ui.begin_disabled_with_cond(b.busy);
        let labels: Vec<&str> = b.games.iter().map(|g| get_profile(g).map_or(*g, |p| p.display_name)).collect();
        ui.text_disabled("Game");
        ui.set_next_item_width(-1.0);
        let mut idx = b.game_idx;
        if ui.combo_simple_string("##game##voice_browser", &mut idx, &labels) {
            b.set_game(b.games[idx]);
        }

        let options = b.plugin_options();
        if !b.selected_plugin.is_empty() && !options.contains(&b.selected_plugin) {
            b.selected_plugin.clear();
            b.dirty_filter = true;
        }
        let mut plugin_idx = options.iter().position(|p| *p == b.selected_plugin).unwrap_or(0);
        ui.text_disabled("Plugin");
        ui.set_next_item_width(-1.0);
        let refs: Vec<&str> = options.iter().map(String::as_str).collect();
        if ui.combo_simple_string("##plugin##voice_browser", &mut plugin_idx, &refs) {
            b.selected_plugin = if plugin_idx == 0 { String::new() } else { options[plugin_idx].clone() };
            b.selected_group.clear();
            b.selected_line_idx = None;
            b.dirty_filter = true;
        }
        if ui.input_text("##filter_voices##voice_browser", &mut b.group_query).hint("Filter voices").build() {
            b.selected_line_idx = None;
        }
        if ui.checkbox("Available only##voice_browser", &mut b.available_only) {
            b.dirty_filter = true;
        }
    }
    ui.separator();
    draw_status_summary(ui, b);
    ui.separator();
    if b.index.is_none() {
        ui.text_wrapped("No cached voice reference is loaded.");
        return;
    }
    b.ensure_filtered();
    if ui.selectable_config(format!("All voice lines ({})", b.all_line_count())).selected(b.selected_group.is_empty()).build() {
        b.selected_group.clear();
        b.selected_line_idx = None;
        b.dirty_filter = true;
    }
    let mut export = None;
    for (group, count) in b.filtered_groups() {
        let digest = Sha1::digest(group.as_bytes());
        let group_id: String = digest.iter().take(6).map(|x| format!("{x:02x}")).collect();
        if ui.selectable_config(format!("{group} ({count})##group_{group_id}")).selected(b.selected_group == group).build() {
            b.selected_group = group.clone();
            b.selected_line_idx = None;
            b.dirty_filter = true;
        }
        if let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("group_ctx_{group_id}##voice_browser"))) {
            ui.text_disabled(format!("{group} ({count})"));
            ui.separator();
            for (label, mode) in
                [("Export Voice FUZ", ExportMode::Fuz), ("Export Voice WAV", ExportMode::Wav), ("Export Voice WAV + LIP", ExportMode::WavLip)]
            {
                if ui.menu_item(label) {
                    export = Some((group.clone(), mode));
                }
            }
        }
    }
    if let Some((group, mode)) = export
        && let Some(lines) = b.group_export_lines(&group)
        && let Some(dir) = pick_folder(&format!("Export {group} voice lines to"), "")
    {
        b.start_group_export(&group, lines, dir, mode);
    }
}

pub fn draw_lines(ui: &Ui, b: &mut VoiceBrowser) {
    if ui.input_text("Search##voice_browser", &mut b.query).hint("Search voice lines").build() {
        b.dirty_filter = true;
        b.selected_line_idx = None;
    }
    ui.same_line();
    ui.text_disabled(if b.index.is_some() { format!("{} lines", thousands(b.results.len())) } else { "No index".into() });
    b.ensure_filtered();
    let table_height = (ui.content_region_avail()[1] - scaled(ui, 48.0)).max(scaled(ui, 120.0));
    let flags = TableFlags::ROW_BG | TableFlags::RESIZABLE | TableFlags::SCROLL_Y;
    let mut toggle = false;
    if let Some(_table) = ui.begin_table_with_sizing("voice_lines_table##voice_browser", 4, flags, [0.0, table_height], 0.0) {
        ui.table_setup_column_stretch_weight("Text", TableColumnFlags::NONE, 0.62);
        ui.table_setup_column_stretch_weight("Voice", TableColumnFlags::NONE, 0.18);
        ui.table_setup_column_fixed_width("Plugin", TableColumnFlags::NONE, scaled(ui, 110.0));
        ui.table_setup_column_fixed_width("File", TableColumnFlags::NONE, scaled(ui, 120.0));
        ui.table_headers_row();
        let mut clipper = ListClipper::new(b.results.len()).begin(ui);
        while clipper.step() {
            for row in clipper.display_range() {
                let line = b.line(row).clone();
                ui.table_next_row();
                ui.table_next_column();
                let mut text = if line.response_text.is_empty() { "(blank response)".to_string() } else { line.response_text.clone() };
                if !line.available() {
                    text = format!("[missing] {text}");
                }
                let clicked = ui
                    .selectable_config(format!("{text}##line_{row}"))
                    .selected(b.selected_line_idx == Some(row))
                    .flags(SelectableFlags::SPAN_ALL_COLUMNS)
                    .build();
                if clicked {
                    b.selected_line_idx = Some(row);
                    toggle |= ui.is_mouse_double_clicked(MouseButton::Left);
                }
                ui.table_next_column();
                ui.text(if line.voice_type.is_empty() { "-" } else { &line.voice_type });
                ui.table_next_column();
                ui.text(&line.plugin);
                ui.table_next_column();
                ui.text(&line.response_filename);
            }
        }
    }
    if toggle {
        b.toggle_preview();
    }
    ui.separator();
    draw_status_summary(ui, b);
}

pub fn draw_preview(ui: &Ui, b: &mut VoiceBrowser) {
    let Some(line) = b.selected_line().cloned() else {
        ui.text_wrapped("Select a voice line.");
        return;
    };
    ui.text_wrapped(if line.response_text.is_empty() { "(blank response)" } else { &line.response_text });
    ui.separator();
    ui.text(format!("Voice: {}", if line.voice_type.is_empty() { "-" } else { &line.voice_type }));
    ui.text(format!("Plugin: {}", line.plugin));
    ui.text(format!("INFO: {}", line.info_form_id));
    ui.text(format!("File: {}", line.response_filename));
    if !line.member_path.is_empty() {
        ui.text_wrapped(&line.member_path);
    }
    if !line.available() {
        ui.spacing();
        ui.text_wrapped("No matching archive member was found for this response.");
        return;
    }
    ui.spacing();
    if ui.button_with_size("Play / Pause##voice_browser", [-1.0, 0.0]) {
        b.toggle_preview();
    }
    if ui.button_with_size("Stop##voice_browser", [-1.0, 0.0]) {
        b.audio_player.stop();
    }
    if b.audio_player.has_audio() {
        let mut pos = b.audio_player.position() as f32;
        let label =
            format!("{} / {}##voice_browser", format_time(f64::from(pos) * b.audio_duration), format_time(b.audio_duration));
        if ui.slider(label, 0.0, 1.0, &mut pos)
            && let Err(e) = b.audio_player.seek(f64::from(pos))
        {
            b.error_msg = e;
        }
    }
    ui.separator();
    for (label, mode) in [
        ("Export FUZ##voice_browser", ExportMode::Fuz),
        ("Export WAV##voice_browser", ExportMode::Wav),
        ("Export WAV + LIP##voice_browser", ExportMode::WavLip),
    ] {
        if ui.button_with_size(label, [-1.0, 0.0])
            && let Some(dir) = pick_folder("Export voice line to", "")
        {
            b.export_selected(mode, &dir);
        }
    }
}
