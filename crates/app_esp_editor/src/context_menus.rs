//! Right-click menus of the navigation tree.

use dear_app::imgui::Ui;
use esp_authoring_core::plugin_api::RecordSummary;

use crate::master_ops::HeaderFlag;
use crate::state::{EspEditorApp, PluginRow};

impl EspEditorApp {
    pub(crate) fn draw_record_context_menu(&mut self, ui: &Ui, handle: u64, item: &RecordSummary) {
        let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("##rec_ctx_{handle}_{}", item.form_id))) else { return };
        ui.text_disabled(format!("{}  {}  [{:08X}]", item.signature, item.editor_id.as_deref().unwrap_or(""), item.form_id));
        ui.separator();
        if ui.menu_item("Check for Errors") {
            self.run_validation(Some(handle));
        }
        if let Some(_menu) = ui.begin_menu("Export") {
            let label = item.editor_id.clone().filter(|e| !e.is_empty()).unwrap_or_else(|| item.signature.clone());
            for (name, fmt) in [("YAML", "yaml"), ("JSON", "json")] {
                if ui.menu_item(name) {
                    self.export_record_text(handle, item.form_id, Some(&label), fmt, None);
                }
            }
        }
        ui.separator();
        self.draw_copy_submenu(ui, "Copy as override into...", handle, item.form_id, false, false);
        self.draw_copy_submenu(ui, "Deep copy as override into...", handle, item.form_id, false, true);
        ui.separator();
        self.draw_copy_submenu(ui, "Copy as new record into...", handle, item.form_id, true, false);
        self.draw_copy_submenu(ui, "Deep copy as new record into...", handle, item.form_id, true, true);
        ui.separator();
        if ui.menu_item("Change FormID...") {
            self.open_change_form_id_popup(handle, item.form_id);
        }
    }

    pub fn set_active(&mut self, handle: u64) {
        self.active = Some(handle);
        if let Ok(mut session) = self.session.try_write() {
            session.set_active(handle);
        }
    }

    pub(crate) fn draw_plugin_context_menu(&mut self, ui: &Ui, plugin: &PluginRow) {
        let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("##plugin_ctx_{}", plugin.handle))) else { return };
        let handle = plugin.handle;
        ui.text_disabled(&plugin.plugin_name);
        ui.separator();
        if ui.menu_item("Set Active") {
            self.set_active(handle);
        }
        if ui.menu_item("Check for Errors") {
            self.run_validation(Some(handle));
        }
        if let Some(_menu) = ui.begin_menu("Export") {
            for (name, fmt) in [("YAML", "yaml"), ("JSON", "json")] {
                if ui.menu_item(name) {
                    self.export_plugin_text(handle, fmt, None);
                }
            }
        }
        ui.separator();
        if ui.menu_item("Sort Masters") {
            self.run_sort_masters(handle);
        }
        if ui.menu_item("Clean Masters (Remove unused)") {
            self.run_clean_masters(handle);
        }
        if ui.menu_item("Add Masters...") {
            self.open_add_masters_popup(handle);
        }
        ui.separator();
        if ui.menu_item("Remove Identical to Master") {
            self.run_remove_itm(handle);
        }
        if ui.menu_item("Undelete and Disable References") {
            self.run_undelete_and_disable(handle);
        }
        ui.separator();
        if ui.menu_item("Compact FormIDs for ESL") {
            self.run_compact_for_esl(handle);
        }
        if ui.menu_item("Renumber FormIDs from...") {
            self.open_renumber_popup(handle);
        }
        if ui.menu_item("Inject into master...") {
            self.open_inject_popup(handle);
        }
        ui.separator();
        let mut flags = vec![(HeaderFlag::Light, "Light (ESL) Flag")];
        if plugin.game == "starfield" {
            flags.push((HeaderFlag::Medium, "Medium Flag"));
        }
        flags.push((HeaderFlag::Master, "Master (ESM) Flag"));
        for (flag, label) in flags {
            let on = self.header_flag(handle, flag);
            if ui.menu_item_enabled_selected_no_shortcut(label, on, true) {
                self.toggle_flag(handle, flag, !on);
            }
        }
    }
}
