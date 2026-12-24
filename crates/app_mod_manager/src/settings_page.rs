use ui_kit::dear_app::imgui::{TabItemFlags, TreeNodeFlags, Ui};
use ui_kit::widgets::{begin_form, form_row_label};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::library_page::LibraryPage;
use crate::nav::{Dialog, Page};
use crate::testing::record;
use crate::toolbar::button;

const TABS: [&str; 4] = ["General", "Library location", "Nexus", "Runtime"];
const FIELDS: [(&str, &str); 5] =
    [("status", "Status icons"), ("category", "Category"), ("nexus", "Nexus ID"), ("version", "Version"), ("notes", "Notes")];

/// The Settings window's contents; `cx.nav.settings_tab` selects a tab once.
pub fn draw(ui: &Ui, cx: &mut Ctx<'_>, page: &mut LibraryPage) {
    page.draw_header(ui, cx, Page::Settings);
    if let Some(_bar) = ui.tab_bar("manager_settings_sections") {
        let requested = std::mem::take(&mut cx.nav.settings_tab);
        for label in TABS {
            let flags = if requested == label { TabItemFlags::SET_SELECTED } else { TabItemFlags::empty() };
            let tab = ui.tab_item_with_flags(label, None, flags);
            record(ui, label);
            let Some(_tab) = tab else { continue };
            ui.child_window("settings_content").build(ui, || match label {
                "General" => general(ui, cx, page),
                "Library location" => page.draw_library_destination(ui, cx),
                "Nexus" => page.nexus.draw_tab(ui, cx),
                _ => page.launcher.draw_settings(ui, cx, false),
            });
        }
    }
    page.route(cx);
}

pub fn general(ui: &Ui, cx: &mut Ctx<'_>, page: &mut LibraryPage) {
    if button(ui, "Configure mod columns", false, true) {
        page.columns.open(cx);
    }
    ui.same_line();
    if button(ui, "Configure shortcuts", false, true) {
        page.shortcuts.open(cx);
    }
    ui.same_line();
    if button(ui, "Source metadata notices", false, cx.ctl.library.is_some()) {
        page.notices.open(cx);
    }
    ui.same_line();
    let idle = !cx.ctl.busy() && !cx.ctl.runtime_active();
    if button(ui, "Manage categories", false, cx.ctl.library.is_some() && idle) && cx.act(|c| Ok(c.inspect_categories()?)).is_some() {
        cx.nav.dialog = Dialog::Categories;
    }
    let shared = &mut *cx.shared;
    let state = &mut cx.ctl.state;
    begin_form(ui, "##manager_general", 160.0, || {
        form_row_label(ui, "Row height");
        ui.set_next_item_width(-f32::MIN_POSITIVE);
        ui.slider("##row_height", 18, 46, &mut shared.row_height);
        record(ui, "Row height");
        form_row_label(ui, "Mod list text");
        let mut inherit = shared.list_font_size == 0;
        if ui.checkbox("Use Toolkit text size", &mut inherit) {
            shared.list_font_size = if inherit { 0 } else { 20 };
        }
        record(ui, "Use Toolkit text size");
        if shared.list_font_size != 0 {
            ui.same_line();
            ui.set_next_item_width(-f32::MIN_POSITIVE);
            ui.slider("##list_font_size", 18, 28, &mut shared.list_font_size);
            record(ui, "Mod list font size");
        }
        form_row_label(ui, "Nexus update interval");
        ui.set_next_item_width(-f32::MIN_POSITIVE);
        let mut hours = state.nexus.update_hours.round() as i32;
        if ui.slider("##update_hours", 1, 24, &mut hours) {
            state.nexus.update_hours = f64::from(hours);
        }
        record(ui, "Update interval (hours)");
    });
    ui.checkbox("Enable mods on install", &mut state.install.enable_on_install);
    record(ui, "Enable mods on install");
    ui.same_line();
    ui.checkbox("Automatic Nexus update checks", &mut state.nexus.auto_updates);
    record(ui, "Automatic Nexus update checks");
    ui.text_disabled("Visible mod metadata (narrow panes keep the highest-priority fields)");
    for (index, (name, label)) in FIELDS.into_iter().enumerate() {
        if index > 0 {
            ui.same_line();
        }
        let mut enabled = shared.metadata_fields.iter().any(|f| f == name);
        if ui.checkbox(label, &mut enabled) {
            if enabled {
                shared.metadata_fields.push(name.into());
            } else {
                shared.metadata_fields.retain(|f| f != name);
            }
        }
        record(ui, label);
    }
    if disclosure(ui, "Metadata adapters", TreeNodeFlags::empty()) {
        ui.text_wrapped("Versioned trusted application adapters. Packages and MO2 binaries are never automatically loaded.");
        for adapter in cx.ctl.extensions.adapters() {
            let _id = ui.push_id(&adapter.id);
            ui.text_wrapped(format!("{} | {} | API {}", adapter.name, adapter.game, adapter.api_version));
            ui.set_item_tooltip(format!("{}\n{}", adapter.id, adapter.summary));
        }
    }
}
