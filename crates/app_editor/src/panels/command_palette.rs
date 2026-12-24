//! Commands are [`EditorAction`]s the app registers; picking one queues it.

use dear_app::imgui::{Condition, Ui, WindowFlags};
use ui_kit::widgets::scaled;

use super::EditorAction;
use super::toolbar::ToolbarCommand;

#[derive(Default)]
pub struct CommandPalette {
    pub visible: bool,
    search: String,
    commands: Vec<(String, String, EditorAction)>,
    filtered: Vec<usize>,
}

/// The File / Edit / View / Tools / Help menu commands the app carries out itself.
const MENU_COMMANDS: [(&str, &str, ToolbarCommand); 20] = [
    ("New NIF", "File", ToolbarCommand::NewNif),
    ("Open...", "File", ToolbarCommand::OpenDialog),
    ("Save", "File", ToolbarCommand::Save),
    ("Save All", "File", ToolbarCommand::SaveAll),
    ("Close NIF", "File", ToolbarCommand::CloseNif),
    ("Quit", "File", ToolbarCommand::Quit),
    ("Undo", "Edit", ToolbarCommand::Undo),
    ("Redo", "Edit", ToolbarCommand::Redo),
    ("Frame All", "View", ToolbarCommand::FrameAll),
    ("Front View", "View", ToolbarCommand::FrontView),
    ("Side View", "View", ToolbarCommand::SideView),
    ("Top View", "View", ToolbarCommand::TopView),
    ("Show Bones", "View", ToolbarCommand::ShowBones(true)),
    ("Hide Bones", "View", ToolbarCommand::ShowBones(false)),
    ("Show Skeleton Tools", "View", ToolbarCommand::ShowSkeletonTools),
    ("Deselect All", "Tools", ToolbarCommand::DeselectAll),
    ("Validate NIF", "Tools", ToolbarCommand::ValidateNif),
    ("Generate Collision", "Tools", ToolbarCommand::OpenRootCollisionDialog),
    ("Save Settings", "Tools", ToolbarCommand::SaveSettings),
    ("About", "Help", ToolbarCommand::ShowAbout),
];

impl CommandPalette {
    pub fn with_menu_commands() -> Self {
        let mut palette = Self::default();
        for (name, category, command) in MENU_COMMANDS {
            palette.register(name, category, EditorAction::Toolbar(command));
        }
        palette
    }

    pub fn register(&mut self, name: &str, category: &str, action: EditorAction) {
        self.commands.push((name.into(), category.into(), action));
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        if self.visible {
            self.search.clear();
            self.filtered = (0..self.commands.len()).collect();
        }
    }

    fn refilter(&mut self) {
        let q = self.search.to_lowercase();
        self.filtered = (0..self.commands.len())
            .filter(|&i| {
                let (name, category, _) = &self.commands[i];
                name.to_lowercase().contains(&q) || category.to_lowercase().contains(&q)
            })
            .collect();
    }

    pub fn filtered_names(&self) -> Vec<&str> {
        self.filtered.iter().map(|&i| self.commands[i].0.as_str()).collect()
    }

    pub fn set_search(&mut self, text: &str) {
        self.search = text.into();
        self.refilter();
    }

    pub fn draw(&mut self, ui: &Ui, actions: &mut Vec<EditorAction>) {
        if !self.visible {
            return;
        }
        let display = ui.io().display_size();
        let mut opened = true;
        let mut picked = None;
        ui.window("Command Palette")
            .opened(&mut opened)
            .flags(WindowFlags::NO_COLLAPSE)
            .size([scaled(ui, 500.0), scaled(ui, 400.0)], Condition::FirstUseEver)
            .position([display[0] / 2.0 - scaled(ui, 250.0), display[1] / 4.0], Condition::FirstUseEver)
            .build(|| {
                if ui.input_text("##cmd_search", &mut self.search).build() {
                    self.refilter();
                }
                ui.separator();
                ui.child_window("cmd_list").build(ui, || {
                    for &i in &self.filtered {
                        let (name, category, _) = &self.commands[i];
                        ui.text_disabled(format!("[{category}]"));
                        ui.same_line();
                        if ui.selectable(format!("{name}##cmd")) {
                            picked = Some(i);
                        }
                    }
                });
            });
        if let Some(i) = picked {
            actions.push(self.commands[i].2.clone());
            self.visible = false;
        }
        if !opened {
            self.visible = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_resets_search_and_filter_matches_name_or_category() {
        let mut p = CommandPalette::default();
        p.register("Save", "File", EditorAction::RebuildScene);
        p.register("Frame All", "View", EditorAction::RebuildScene);
        p.toggle();
        assert_eq!(p.filtered_names(), ["Save", "Frame All"]);
        p.set_search("view");
        assert_eq!(p.filtered_names(), ["Frame All"]);
        p.toggle();
        p.toggle();
        assert_eq!(p.filtered_names().len(), 2);
    }
}
