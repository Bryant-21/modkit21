use ui_kit::dear_app::imgui::Ui;

use crate::archive_model::{ArchiveDocument, thousands};
use crate::panel_files::colored_wrapped;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchivesAction {
    OpenDialog,
    Select(usize),
}

pub fn draw(ui: &Ui, archives: &[ArchiveDocument], selected: Option<usize>, busy_label: Option<&str>) -> Option<ArchivesAction> {
    let mut action = None;
    if ui.button("Open Archive...") {
        action = Some(ArchivesAction::OpenDialog);
    }
    ui.same_line();
    if let Some(label) = busy_label {
        colored_wrapped(ui, "muted", if label.is_empty() { "Working..." } else { label });
    }
    ui.separator();

    if archives.is_empty() {
        ui.text_wrapped("No archives open.");
        colored_wrapped(ui, "muted", "Use the toolbar or File > Open Archive...");
        return action;
    }

    for (idx, archive) in archives.iter().enumerate() {
        let node = ui
            .tree_node_config(format!("{}##archive_{idx}", archive.archive_name))
            .open_on_arrow(true)
            .span_avail_width(true)
            .selected(selected == Some(idx))
            .push();
        if ui.is_item_clicked() {
            action = Some(ArchivesAction::Select(idx));
        }
        if node.is_some() {
            ui.text_disabled(&archive.path);
            ui.text(format!("Files:   {}", thousands(archive.file_count)));
            ui.text(format!("Format:  {}", archive.format));
            ui.text(format!("Backend: {}", archive.backend));
            if let Some(version) = archive.version {
                ui.text(format!("Version: {version}"));
            }
        }
    }
    action
}
